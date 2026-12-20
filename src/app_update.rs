//! PilotDeck stable releases. CodeWhale has a separate CLI update check.
use crate::Deck;
use cpui::Waker;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::Path,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const API: &str = "https://api.github.com/repos/lisniuse/PilotDeck/releases/latest";
pub const RELEASES: &str = "https://github.com/lisniuse/PilotDeck/releases";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;
const BINARY_LIMIT: u64 = 128 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone)]
pub struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}
pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("package version")
}
fn package(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("windows", "x86_64") => Some("windows-x64.zip"),
        ("windows", "aarch64") => Some("windows-arm64.zip"),
        ("linux", "x86_64") => Some("linux-x64.tar.gz"),
        ("linux", "aarch64") => Some("linux-arm64.tar.gz"),
        ("macos", "x86_64" | "aarch64") => Some("macos-universal.tar.gz"),
        _ => None,
    }
}
fn parse(bytes: &[u8]) -> Result<(Version, Option<Asset>)> {
    let r: Release = serde_json::from_slice(bytes).map_err(|_| "app_feed_error")?;
    let tag = &r.tag_name;
    let v = Version::parse(tag.strip_prefix('v').ok_or("app_feed_error")?)
        .map_err(|_| "app_feed_error")?;
    if r.draft || r.prerelease || !v.pre.is_empty() || !v.build.is_empty() {
        return Err("app_feed_error");
    }
    let Some(platform) = package(env::consts::OS, env::consts::ARCH) else {
        return Ok((v, None));
    };
    let name = format!("PilotDeck-{tag}-{platform}");
    let url = format!("{RELEASES}/download/{tag}/{name}");
    let asset = r.assets.into_iter().find(|a| {
        a.name == name
            && a.browser_download_url == url
            && (1..=ARCHIVE_LIMIT).contains(&a.size)
            && a.digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    Ok((v, asset))
}

fn fetch(url: &str, limit: u64, seconds: u64) -> Result<Vec<u8>> {
    let cfg = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .user_agent(concat!("PilotDeck/", env!("CARGO_PKG_VERSION")))
        .build();
    let mut response = ureq::Agent::new_with_config(cfg)
        .get(url)
        .call()
        .map_err(|_| "app_network_error")?;
    if response.status() != 200 {
        return Err("app_network_error");
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| "app_network_error")
}
fn lookup() -> Result<(Version, Option<Asset>)> {
    parse(&fetch(API, 1024 * 1024, 25)?)
}
fn verify(asset: &Asset, data: &[u8]) -> Result<()> {
    let digest = format!("sha256:{:x}", Sha256::digest(data));
    if asset.size != data.len() as u64 || asset.digest.as_deref() != Some(&digest) {
        return Err("app_integrity_error");
    }
    Ok(())
}

// Only copy the expected regular file to a private temp file. Archive
// member paths and permissions are never used as extraction destinations.
fn copy_binary(input: impl Read, output: &mut NamedTempFile, size: u64) -> Result<()> {
    if !(1..=BINARY_LIMIT).contains(&size) {
        return Err("app_integrity_error");
    }
    let bytes = io::copy(&mut input.take(size + 1), output).map_err(|_| "app_integrity_error")?;
    if bytes != size {
        return Err("app_integrity_error");
    }
    output.flush().map_err(|_| "app_install_error")?;
    output.as_file().sync_all().map_err(|_| "app_install_error")
}
#[cfg(windows)]
fn unpack(data: &[u8], out: &mut NamedTempFile) -> Result<()> {
    let mut archive =
        zip::ZipArchive::new(io::Cursor::new(data)).map_err(|_| "app_integrity_error")?;
    let file = archive
        .by_name("PilotDeck.exe")
        .map_err(|_| "app_integrity_error")?;
    if !file.is_file() || file.name_raw() != b"PilotDeck.exe" {
        return Err("app_integrity_error");
    }
    let size = file.size();
    copy_binary(file, out, size)
}
#[cfg(unix)]
fn unpack(data: &[u8], out: &mut NamedTempFile) -> Result<()> {
    let stream = flate2::read::GzDecoder::new(data).take(BINARY_LIMIT + 8 * 1024 * 1024);
    let mut archive = tar::Archive::new(stream);
    for item in archive.entries().map_err(|_| "app_integrity_error")? {
        let file = item.map_err(|_| "app_integrity_error")?;
        if file.path_bytes().as_ref() == b"pilotdeck" && file.header().entry_type().is_file() {
            let size = file.size();
            return copy_binary(file, out, size);
        }
    }
    Err("app_integrity_error")
}
fn stage(asset: &Asset, dir: &Path) -> Result<NamedTempFile> {
    let bytes = fetch(&asset.browser_download_url, asset.size, 300)?;
    verify(asset, &bytes)?;
    let mut tmp = NamedTempFile::new_in(dir).map_err(|_| "app_install_error")?;
    unpack(&bytes, &mut tmp)?;
    let mut magic = [0; 4];
    fs::File::open(tmp.path())
        .and_then(|mut f| f.read_exact(&mut magic))
        .map_err(|_| "app_integrity_error")?;
    let valid = if cfg!(windows) {
        magic.starts_with(b"MZ")
    } else if cfg!(target_os = "macos") {
        magic == [0xca, 0xfe, 0xba, 0xbe]
    } else {
        magic == *b"\x7fELF"
    };
    if !valid {
        return Err("app_integrity_error");
    }
    Ok(tmp)
}
fn replace(file: NamedTempFile) -> io::Result<()> {
    // On Windows the running executable must first be moved away. Keep
    // an independent copy until the new executable is in place.
    #[cfg(windows)]
    {
        let exe = env::current_exe()?;
        let parent = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let backup = tempfile::tempdir_in(parent)?;
        let old = backup.path().join("PilotDeck.exe");
        fs::copy(&exe, &old)?;
        if let Err(error) = self_replace::self_replace(file.path()) {
            if !exe.exists() && fs::rename(old, &exe).is_err() {
                let _ = backup.keep();
            }
            return Err(error);
        }
        Ok(())
    }
    #[cfg(unix)]
    self_replace::self_replace(file.path())
}

#[derive(Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Checked(Version, Option<Asset>),
    Downloading(Version),
    Installing(Version),
    Installed(Version),
    Failed(&'static str),
}

enum Completion {
    Checked(Version, Option<Asset>),
    Prepared(Version, NamedTempFile),
    Installed(Version),
}

#[derive(Default)]
pub struct Updater {
    pub status: Status,
    next: Option<Instant>,
    result: Option<Receiver<Result<Completion>>>,
    install: Option<thread::JoinHandle<()>>,
}
impl Drop for Updater {
    fn drop(&mut self) {
        // Only the short file replacement must finish before process exit.
        if let Some(job) = self.install.take() {
            let _ = job.join();
        }
    }
}
impl Updater {
    pub fn busy(&self) -> bool {
        self.result.is_some()
    }
    fn launch(&mut self, wake: Waker, task: impl FnOnce() -> Result<Completion> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.result = Some(rx);
        let thread = thread::spawn(move || {
            let _ = tx.send(task());
            wake.wake();
        });
        if matches!(self.status, Status::Installing(_)) {
            self.install = Some(thread);
        }
    }
    pub fn check(&mut self, wake: Waker) {
        if self.busy() || matches!(self.status, Status::Installed(_)) {
            return;
        }
        self.status = Status::Checking;
        self.launch(wake, || lookup().map(|(v, a)| Completion::Checked(v, a)));
    }
    pub fn download(&mut self, dir: &Path, wake: Waker) {
        let Status::Checked(v, Some(asset)) = &self.status else {
            return;
        };
        if v.cmp_precedence(&current()).is_le() || self.busy() {
            return;
        }
        let (v, asset, dir) = (v.clone(), asset.clone(), dir.to_owned());
        self.status = Status::Downloading(v.clone());
        self.launch(wake, move || {
            stage(&asset, &dir).map(|f| Completion::Prepared(v, f))
        });
    }
}

impl Deck {
    pub fn tick_app_updates(&mut self, wake: Waker) {
        let Some(dir) = self.file.as_deref() else {
            return;
        };
        let l = self.data.lang;
        let updates = &mut self.app_update;
        if self.data.auto_check && updates.next.is_none_or(|due| Instant::now() >= due) {
            updates.next = Some(Instant::now() + DAY);
            let timer = wake.clone();
            thread::spawn(move || {
                thread::sleep(DAY);
                timer.wake();
            });
            updates.check(wake.clone());
        }
        let Some(rx) = &updates.result else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(x) => x,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("app_install_error"),
        };
        updates.result = None;
        match result {
            Ok(Completion::Checked(v, a)) => {
                let newer = v.cmp_precedence(&current()).is_gt();
                let auto = newer && a.is_some() && self.data.auto_check && self.data.auto_install;
                if newer && !auto {
                    self.notice = format!("PilotDeck v{v} · {}", l.t("app_available_notice"));
                }
                updates.status = Status::Checked(v, a);
                if auto {
                    updates.download(dir, wake);
                }
            }
            Ok(Completion::Prepared(v, f)) => {
                updates.status = Status::Installing(v.clone());
                updates.launch(wake, move || {
                    replace(f)
                        .map(|_| Completion::Installed(v))
                        .map_err(|_| "app_install_error")
                });
            }
            Ok(Completion::Installed(v)) => {
                self.notice = format!("PilotDeck v{v} · {}", l.t("app_installed"));
                updates.status = Status::Installed(v);
            }
            Err(e) => {
                if matches!(
                    updates.status,
                    Status::Downloading(_) | Status::Installing(_)
                ) {
                    self.notice = l.t(e).into();
                }
                updates.status = Status::Failed(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn opt_in_installs_only_newer_stable_versions() {
        let mut app = Deck::new();
        let tmp = tempfile::tempdir().unwrap();
        app.file = Some(tmp.path().into());
        app.data.auto_check = true;
        app.app_update.next = Some(Instant::now() + DAY);
        let wake = Waker::new(|| {});
        for (auto, version) in [
            (false, Version::new(9, 0, 0)),
            (true, current()),
            (true, Version::new(0, 1, 0)),
        ] {
            app.data.auto_install = auto;
            let (tx, rx) = mpsc::channel();
            let a = Asset {
                name: String::new(),
                size: 0,
                browser_download_url: String::new(),
                digest: None,
            };
            tx.send(Ok(Completion::Checked(version.clone(), Some(a))))
                .unwrap();
            app.app_update.result = Some(rx);
            app.tick_app_updates(wake.clone());
            assert!(matches!(&app.app_update.status,Status::Checked(v,_) if *v==version));
            assert!(!app.app_update.busy());
        }
        // An opt-in plus a newer release starts the background download.
        // A deliberately unusable URI cannot reach the network.
        let (tx, rx) = mpsc::channel();
        let asset = Asset {
            name: String::new(),
            size: 1,
            browser_download_url: String::new(),
            digest: None,
        };
        tx.send(Ok(Completion::Checked(Version::new(9, 0, 0), Some(asset))))
            .unwrap();
        app.app_update.result = Some(rx);
        let (notify, done) = mpsc::channel();
        app.tick_app_updates(Waker::new(move || {
            let _ = notify.send(());
        }));
        assert!(matches!(app.app_update.status, Status::Downloading(_)));
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        app.tick_app_updates(wake);
        assert!(matches!(
            app.app_update.status,
            Status::Failed("app_network_error")
        ));
    }

    #[test]
    fn stable_feed_only() {
        let suffix = package(env::consts::OS, env::consts::ARCH).unwrap();
        let name = format!("PilotDeck-v2.0.0-{suffix}");
        let mut r = json!({"tag_name":"v2.0.0","draft":false,"prerelease":false,
            "assets":[{"name":name,"browser_download_url":format!("{RELEASES}/download/v2.0.0/{name}"),"size":3,"digest":format!("sha256:{:x}",Sha256::digest(b"abc"))}]});
        let (version, asset) = parse(&serde_json::to_vec(&r).unwrap()).unwrap();
        assert!(version > current());
        let asset = asset.unwrap();
        verify(&asset, b"abc").unwrap();
        assert!(verify(&asset, b"ab").is_err() && verify(&asset, b"abd").is_err());
        let decode = |v: &serde_json::Value| parse(&serde_json::to_vec(v).unwrap());
        for key in ["draft", "prerelease"] {
            r[key] = json!(true);
            assert!(decode(&r).is_err());
            r[key] = json!(false);
        }
        for tag in ["v2.0.0-rc.1", "bad", "v2.0.0+ci"] {
            r["tag_name"] = json!(tag);
            assert!(decode(&r).is_err());
        }
        r["tag_name"] = json!("v2.0.0");
        for (field, value) in [
            ("browser_download_url", json!("https://example.org/unsafe")),
            ("size", json!(0)),
            ("size", json!(ARCHIVE_LIMIT + 1)),
            ("digest", json!(null)),
            ("name", json!("other.zip")),
        ] {
            let mut changed = r.clone();
            changed["assets"][0][field] = value;
            assert!(decode(&changed).unwrap().1.is_none());
        }
        assert_eq!(package("windows", "aarch64"), Some("windows-arm64.zip"));
        assert_eq!(package("linux", "aarch64"), Some("linux-arm64.tar.gz"));
        assert_eq!(package("windows", "x86_64"), Some("windows-x64.zip"));
        assert_eq!(package("linux", "x86_64"), Some("linux-x64.tar.gz"));
        assert!(package("windows", "x86").is_none());
        assert!(package("linux", "arm").is_none());
        assert_eq!(package("macos", "aarch64"), package("macos", "x86_64"));
        let mut updater = Updater::default();
        updater.status = Status::Checked(Version::new(0, 1, 0), Some(asset));
        updater.download(Path::new("."), Waker::new(|| {}));
        assert!(!updater.busy());
        let mut tmp = NamedTempFile::new().unwrap();
        assert!(unpack(b"invalid archive", &mut tmp).is_err());
        assert!(copy_binary(&b"abc"[..], &mut tmp, BINARY_LIMIT + 1).is_err());
    }
    #[test]
    #[ignore = "uses the public GitHub API and downloads the release to a temporary directory"]
    fn live_pilotdeck_release() {
        let (version, asset) = lookup().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = stage(&asset.unwrap(), dir.path()).unwrap();
        eprintln!(
            "Verified and staged PilotDeck {version}, {} bytes",
            file.as_file().metadata().unwrap().len()
        );
    }

    #[test]
    fn replace_disposable_copy() {
        let exe = env::current_exe().unwrap();
        if let Some(test_dir) = env::var_os("PILOTDECK_REPLACE_TEST") {
            assert_eq!(exe.file_stem().unwrap(), "update-fixture");
            assert_eq!(
                exe.parent().unwrap().canonicalize().unwrap(),
                Path::new(&test_dir).canonicalize().unwrap()
            );
            let mut new = NamedTempFile::new_in(test_dir).unwrap();
            new.write_all(b"fixture only").unwrap();
            let mut app = Deck::new();
            app.file = Some(exe.parent().unwrap().into());
            app.data.auto_check = false;
            let (tx, rx) = mpsc::channel();
            let v = Version::new(9, 0, 0);
            tx.send(Ok(Completion::Prepared(v.clone(), new))).unwrap();
            app.app_update.result = Some(rx);
            let (done, signal) = mpsc::channel();
            let wake = Waker::new(move || {
                let _ = done.send(());
            });
            app.tick_app_updates(wake.clone());
            assert!(matches!(app.app_update.status, Status::Installing(_)));
            signal.recv_timeout(Duration::from_secs(20)).unwrap();
            app.tick_app_updates(wake);
            assert!(matches!(&app.app_update.status,Status::Installed(actual) if *actual==v));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let copy = dir
            .path()
            .join(format!("update-fixture{}", env::consts::EXE_SUFFIX));
        fs::copy(exe, &copy).unwrap();
        let status = std::process::Command::new(&copy)
            .args(["--exact", "app_update::tests::replace_disposable_copy"])
            .env("PILOTDECK_REPLACE_TEST", dir.path())
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(fs::read(copy).unwrap(), b"fixture only");
    }
}
