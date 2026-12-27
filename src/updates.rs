//! CodeWhale owns release discovery. Never run the updater without --check.
use super::*;
use semver::Version;
use std::{
    env,
    io::Read,
    path::Path,
    process::Stdio,
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

const RELEASES: &str = "https://github.com/codewhale-hq/CodeWhale/releases/latest";
const GUIDE: &str = "https://github.com/codewhale-hq/CodeWhale/blob/main/docs/INSTALL.md";

fn download(os: &str, arch: &str) -> String {
    let arch = match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return RELEASES.into(),
    };
    let suffix = match os {
        "windows" => "-portable.zip",
        "linux" | "macos" => ".tar.gz",
        _ => return RELEASES.into(),
    };
    format!("{RELEASES}/download/codewhale-{os}-{arch}{suffix}")
}

fn stable_version(text: &str) -> Option<Version> {
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("Latest stable release:"))?
        .split_whitespace()
        .next()?
        .trim_start_matches('v');
    Version::parse(value).ok().filter(|v| v.pre.is_empty())
}

fn check(exe: &Path) -> Option<Version> {
    let mut child = engine::codewhale_command(exe)
        .args(["--no-project-config", "update", "--check"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let pipe = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut text = String::new();
        pipe.take(65536).read_to_string(&mut text).ok()?;
        stable_version(&text)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return reader.join().ok().flatten(),
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                thread::sleep(Duration::from_millis(100))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[derive(Default)]
pub enum Updates {
    #[default]
    Idle,
    Checking(Receiver<Option<Version>>),
    Available(Version),
    Failed,
}
impl Updates {
    pub fn poll(&mut self, ui: &mut Ui<'_>) {
        self.collect();
        if matches!(self, Self::Checking(_)) {
            ui.request_repaint_after(Duration::from_millis(100));
        }
    }
    pub(crate) fn collect(&mut self) {
        if let Self::Checking(rx) = self {
            match rx.try_recv() {
                Ok(Some(v)) => *self = Self::Available(v),
                Err(mpsc::TryRecvError::Empty) => {}
                _ => *self = Self::Failed,
            }
        }
    }
    pub(crate) fn start(&mut self, exe: PathBuf, wake: cpui::Waker) {
        let (tx, rx) = mpsc::channel();
        *self = Self::Checking(rx);
        thread::spawn(move || {
            let _ = tx.send(check(&exe));
            wake.wake();
        });
    }
}
pub(crate) fn browse(ui: &mut Ui<'_>, url: &str, l: Lang) {
    if open::that_detached(url).is_err() {
        ui.copy_text(url);
        ui.toast(l.t("open_link_error"));
    }
}
impl Deck {
    pub fn missing_cli(&self) -> bool {
        self.probing.is_none() && self.version.is_empty()
    }

    pub fn install_hint(&mut self, ui: &mut Ui<'_>, w: f32) {
        if !self.missing_cli() {
            return;
        }
        let l = self.data.lang;
        let t = ui.theme();
        ui.row().w(w).pt(10).gap(8).justify_center().children(|ui| {
            ui.icon(I::Info).size(15).text_color(t.muted_foreground);
            ui.text(l.t(if self.data.exe.is_file() {
                "cli_invalid"
            } else {
                "cli_missing"
            }))
            .text_size(13)
            .muted();
            if ui
                .button(l.t("cli_setup_button"))
                .icon_end(I::ChevronRight)
                .small()
                .clicked()
            {
                self.engine_settings(ui);
            }
        });
    }

    pub fn release_controls(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let t = ui.theme();
        if self.probing.is_some() {
            ui.row().w_fill().h(48).gap(8).children(|ui| {
                ui.spinner().size(15);
                ui.text(l.t("checking")).muted();
            });
            return;
        }
        let missing = self.missing_cli();
        let mut offer = missing;
        ui.row().w_fill().min_h(54).py(8).gap(10).children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                if missing {
                    ui.text(l.t(if self.data.exe.is_file() {
                        "cli_invalid"
                    } else {
                        "cli_missing"
                    }))
                    .font_medium()
                    .w_fill();
                    ui.text(l.t("cli_setup")).muted().text_size(12).w_fill();
                    return;
                }
                ui.text(format!("CodeWhale  v{}", self.version))
                    .font_medium();
                match &self.updates {
                    Updates::Available(latest) => {
                        let local = Version::parse(self.version.trim_start_matches('v')).ok();
                        let status = match local.as_ref().map(|v| v.cmp_precedence(latest)) {
                            Some(std::cmp::Ordering::Less) => {
                                offer = true;
                                Some("update_available")
                            }
                            Some(std::cmp::Ordering::Equal) => Some("up_to_date"),
                            Some(std::cmp::Ordering::Greater) => Some("version_newer"),
                            None => None,
                        };
                        let mut desc = format!("{}  v{latest}", l.t("latest_stable"));
                        if let Some(key) = status {
                            desc.push_str(&format!("  ·  {}", l.t(key)));
                        }
                        ui.text(desc).text_size(12).w_fill().text_color(if offer {
                            t.ring
                        } else {
                            t.muted_foreground
                        });
                    }
                    Updates::Failed => {
                        ui.text(l.t("version_error"))
                            .text_size(12)
                            .text_color(t.danger)
                            .w_fill();
                    }
                    Updates::Idle => {
                        ui.text(l.t("check_stable_note"))
                            .text_size(12)
                            .muted()
                            .w_fill();
                    }
                    Updates::Checking(_) => {
                        ui.text(l.t("checking")).text_size(12).muted();
                    }
                }
            });
            if missing {
                if ui.button(l.t("check_again")).icon(I::Refresh).clicked() {
                    let suggested = state::locate();
                    if suggested.is_file() && suggested != self.data.exe {
                        self.edit_exe = suggested.display().to_string();
                        ui.toast(l.t("cli_found"));
                    } else {
                        self.probe();
                    }
                }
            } else if matches!(self.updates, Updates::Checking(_)) {
                ui.spinner().size(17);
            } else if ui.button(l.t("check_version")).icon(I::Refresh).clicked() {
                self.updates.start(self.data.exe.clone(), ui.waker());
                ui.request_repaint();
            }
        });
        if !missing {
            self.cli_update_panel(ui, crate::agents::Agent::CodeWhale);
        }
        if offer {
            let url = download(env::consts::OS, env::consts::ARCH);
            ui.column().w_fill().py(8).gap(8).children(|ui| {
                ui.row().w_fill().gap(6).children(|ui| {
                    if ui
                        .button(l.t("download_package"))
                        .icon(I::Download)
                        .primary()
                        .tooltip(&url)
                        .clicked()
                    {
                        browse(ui, &url, l);
                    }
                    if ui
                        .button(l.t("install_help"))
                        .icon_end(I::ExternalLink)
                        .ghost()
                        .clicked()
                    {
                        browse(ui, GUIDE, l);
                    }
                });
                ui.text(l.t("cli_start")).text_size(12).w_fill().muted();
            });
        }
        ui.row().w_fill().h(36).gap(6).children(|ui| {
            ui.text(format!("{} · {}", env::consts::OS, env::consts::ARCH))
                .text_size(12)
                .muted();
            ui.spacer();
            if ui
                .button(l.t("release_page"))
                .icon_end(I::ExternalLink)
                .small()
                .ghost()
                .clicked()
            {
                browse(ui, RELEASES, l);
            }
        });
    }
}

#[test]
fn release_contract() {
    assert_eq!(
        stable_version(
            "Current version: v0.9.9\nLatest stable release: v0.10.5\nAlready up to date."
        ),
        Some(Version::new(0, 10, 5))
    );
    assert!(stable_version("Latest stable release: v1.0.0-beta.1").is_none());
    assert!(stable_version("Current version: v0.10.5").is_none());
    assert!(download("windows", "x86_64").ends_with("codewhale-windows-x64-portable.zip"));
    assert!(download("macos", "aarch64").ends_with("codewhale-macos-arm64.tar.gz"));
    assert!(download("linux", "x86_64").ends_with("codewhale-linux-x64.tar.gz"));
    assert!(download("windows", "aarch64").ends_with("codewhale-windows-arm64-portable.zip"));
    assert!(download("linux", "aarch64").ends_with("codewhale-linux-arm64.tar.gz"));
    assert!(download("macos", "x86_64").ends_with("codewhale-macos-x64.tar.gz"));
    assert_eq!(download("unknown", "unknown"), RELEASES);
}
#[test]
#[ignore = "requires CodeWhale and access to its stable release feed"]
fn live_update_check() {
    let exe = PathBuf::from(std::env::var_os("PILOTDECK_CLI").unwrap());
    let v = check(&exe).expect("stable release");
    println!("Stable release v{v}");
}
