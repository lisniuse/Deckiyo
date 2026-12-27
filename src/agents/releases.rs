//! CLI version checks. Only fixed vendor endpoints receive HTTPS requests.
use super::Agent;
use crate::{I, Lang, Ui, app_update, engine, updates};
use semver::Version;
use std::{
    cmp::Ordering,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Stdio,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

fn links(a: Agent) -> Option<(&'static str, &'static str)> {
    match a {
        Agent::Codex => Some((
            "https://developers.openai.com/codex/cli/",
            "https://github.com/openai/codex/releases/latest",
        )),
        Agent::Claude => Some((
            "https://code.claude.com/docs/en/setup",
            "https://github.com/anthropics/claude-code/releases/latest",
        )),
        Agent::Jcode => Some((
            "https://github.com/1jehuang/jcode#installation",
            "https://github.com/1jehuang/jcode/releases/latest",
        )),
        Agent::Antigravity => Some((
            "https://antigravity.google/docs/getting-started?tab=cli",
            "https://antigravity.google/changelog",
        )),
        Agent::Muse => Some((
            "https://dev.meta.ai/docs/muse-code",
            "https://dev.meta.ai/docs/muse-code/changelog",
        )),
        Agent::Pi => Some((
            "https://pi.dev/",
            "https://github.com/earendil-works/pi/releases",
        )),
        Agent::OpenCode => Some((
            "https://opencode.ai/docs/",
            "https://github.com/anomalyco/opencode/releases/latest",
        )),
        Agent::Acp | Agent::CodeWhale => None,
    }
}

fn official_version(s: &str) -> Option<Version> {
    Version::parse(s.trim())
        .ok()
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
}

fn github_tag(data: &[u8], prefix: &str) -> Option<Version> {
    #[derive(serde::Deserialize)]
    struct Release {
        draft: bool,
        prerelease: bool,
        tag_name: String,
    }
    let release: Release = serde_json::from_slice(data).ok()?;
    if release.draft || release.prerelease {
        return None;
    }
    official_version(release.tag_name.strip_prefix(prefix)?)
}

fn agy_manifest(os: &str, arch: &str) -> Option<String> {
    let os = match os {
        "macos" => "darwin",
        "windows" | "linux" => os,
        _ => return None,
    };
    let arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!(
        "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{os}_{arch}.json"
    ))
}
pub(super) fn stable(a: Agent) -> Option<Version> {
    let (url, prefix) = match a {
        Agent::Muse => return super::muse::stable(),
        Agent::Pi => {
            let bytes = app_update::fetch(
                "https://registry.npmjs.org/@earendil-works%2fpi-coding-agent/latest",
                512 * 1024,
                10,
            )
            .ok()?;
            let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            return official_version(v["version"].as_str()?);
        }
        Agent::Antigravity => {
            let url = agy_manifest(std::env::consts::OS, std::env::consts::ARCH)?;
            let bytes = app_update::fetch(&url, 65536, 10).ok()?;
            let manifest: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            return official_version(manifest["version"].as_str()?);
        }
        Agent::OpenCode => (
            "https://api.github.com/repos/anomalyco/opencode/releases/latest",
            "v",
        ),
        Agent::Codex => (
            "https://api.github.com/repos/openai/codex/releases/latest",
            "rust-v",
        ),
        Agent::Jcode => (
            "https://api.github.com/repos/1jehuang/jcode/releases/latest",
            "v",
        ),
        Agent::Claude => {
            return claude_channel("https://downloads.claude.ai/claude-code-releases/stable");
        }
        _ => return None,
    };
    github_tag(&app_update::fetch(url, 2 * 1024 * 1024, 10).ok()?, prefix)
}

fn claude_channel(url: &str) -> Option<Version> {
    let bytes = app_update::fetch(url, 128, 10).ok()?;
    official_version(std::str::from_utf8(&bytes).ok()?)
}

// Never put arbitrary output or diagnostics from a custom executable in the UI.
fn local_version(line: &str) -> Option<Version> {
    let line = line.lines().next()?;
    // A patch marker can sit outside the semver token, e.g. "1.2.3 (dev)".
    // Never strip that marker and authorize a stable replacement.
    if line
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "dev"
                    | "development"
                    | "dirty"
                    | "patched"
                    | "patch"
                    | "custom"
                    | "local"
                    | "unreleased"
                    | "snapshot"
                    | "nightly"
                    | "debug"
            )
        })
    {
        return None;
    }
    line.split_whitespace()
        .find_map(|word| Version::parse(word.strip_prefix('v').unwrap_or(word)).ok())
}

pub(super) fn installed(a: Agent, exe: &Path) -> Option<Version> {
    let _read = super::maintenance::Lease::using(a, exe)?;
    version(a, exe)
}
pub(super) fn version(a: Agent, exe: &Path) -> Option<Version> {
    if !a.valid_path(exe) {
        return None;
    }
    if a == Agent::Muse
        && let Some(version) = super::muse::active_version(exe)
    {
        return Some(version);
    }
    let mut cmd = a.command(exe)?;
    let dir = tempfile::tempdir().ok()?;
    cmd.current_dir(dir.path());
    if a == Agent::Jcode {
        cmd.args(["--no-update", "--no-selfdev"])
            .env("JCODE_NO_TELEMETRY", "1");
    } else if a == Agent::Claude {
        cmd.env("DISABLE_AUTOUPDATER", "1");
    }
    super::builtin_acp::environment(&mut cmd, a);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = engine::TurnProcess::spawn(cmd).ok()?;
    #[cfg(windows)]
    process.kill_with_owner();
    let out = process.child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        if BufReader::new(out.take(2048)).read_line(&mut line).is_ok() {
            let _ = tx.send(local_version(&line));
        }
    });
    for _ in 0..80 {
        match process.child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return rx.recv_timeout(Duration::from_millis(500)).ok().flatten();
            }
            Ok(Some(_)) => return None,
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    let _ = process.interrupt();
    let _ = process.child.wait();
    None
}

enum Source {
    Installed,
    Stable,
    Latest,
}

#[derive(Default)]
pub(super) struct Releases {
    target: Option<(Agent, PathBuf)>,
    pending: Option<Receiver<(Source, Option<Version>)>>,
    local: Option<Version>,
    stable: Option<Version>,
    latest: Option<Version>,
}

impl Releases {
    pub(super) fn check(&mut self, wake: cpui::Waker, a: Agent, exe: &Path) {
        let (tx, rx) = mpsc::channel();
        *self = Self {
            target: Some((a, exe.to_owned())),
            pending: Some(rx),
            ..Self::default()
        };
        // OpenCode routes 1.x and 2.x through different package feeds.
        // Reuse the version probe already needed for the local label.
        let probe = std::sync::Arc::new(std::sync::OnceLock::new());
        for source in [Source::Installed, Source::Stable, Source::Latest] {
            match source {
                Source::Installed if !a.valid_path(exe) => continue,
                Source::Stable if !a.features().stable_release || links(a).is_none() => continue,
                Source::Latest if a != Agent::Claude => continue,
                _ => {}
            }
            let path = exe.to_owned();
            let tx = tx.clone();
            let wake = wake.clone();
            let probe = probe.clone();
            thread::spawn(move || {
                let local = || probe.get_or_init(|| installed(a, &path)).clone();
                let result = match source {
                    Source::Installed => local(),
                    Source::Stable => super::maintenance::stable(a, &path, local),
                    Source::Latest => {
                        claude_channel("https://downloads.claude.ai/claude-code-releases/latest")
                    }
                };
                let _ = tx.send((source, result));
                drop(tx);
                wake.wake();
            });
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(a: Agent, path: &Path, local: Version, stable: Version) -> Self {
        Self {
            target: Some((a, path.into())),
            local: Some(local),
            stable: Some(stable),
            ..Self::default()
        }
    }
    pub(super) fn checking(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn versions(&self) -> Option<(&Version, &Version)> {
        Some((self.local.as_ref()?, self.stable.as_ref()?))
    }
    pub(super) fn poll(&mut self, a: Agent, exe: &Path) {
        if self
            .target
            .as_ref()
            .is_some_and(|(agent, path)| *agent != a || path != exe)
        {
            *self = Self::default();
        }
        if let Some(rx) = &self.pending {
            loop {
                match rx.try_recv() {
                    Ok((Source::Installed, v)) => self.local = v,
                    Ok((Source::Stable, v)) => self.stable = v,
                    Ok((Source::Latest, v)) => self.latest = v,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.pending = None;
                        break;
                    }
                }
            }
        }
    }

    fn description(&self, a: Agent, l: Lang) -> String {
        if a == Agent::Acp {
            return l.t("agent_release_acp").into();
        }
        if self.target.is_none() {
            return l.t("check_stable_note").into();
        }
        let mut parts = vec![];
        if let Some(stable) = &self.stable {
            parts.push(format!("{} v{stable}", l.t("latest_stable")));
            if let Some(local) = &self.local {
                match super::maintenance::compare(a, local, stable) {
                    Ordering::Less => parts.push(l.t("update_available").into()),
                    Ordering::Equal if a != Agent::Claude => parts.push(l.t("up_to_date").into()),
                    Ordering::Greater if a != Agent::Claude => {
                        parts.push(l.t("version_newer").into())
                    }
                    _ => {}
                }
            }
        } else if self.pending.is_none() {
            parts.push(l.t("version_error").into());
        }
        if let Some(latest) = &self.latest
            && self.stable.as_ref() != Some(latest)
        {
            parts.push(format!("{} v{latest}", l.t("agent_release_latest")));
        }
        if self.pending.is_some() {
            parts.push(l.t("checking").into());
        }
        parts.join("  ·  ")
    }

    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, a: Agent, exe: &Path, l: Lang) -> bool {
        let mut checked = false;
        self.poll(a, exe);
        let found = a.valid_path(exe);
        if !found {
            self.local = None;
        }
        let title = match &self.local {
            Some(v) => format!("{}  v{v}", l.t("app_now")),
            None if !found => format!("{}  ·  {}", l.t("prefs_version"), l.t("agent_not_found")),
            None if self.target.is_some() && self.pending.is_none() => {
                l.t("agent_release_local_error").into()
            }
            None => l.t("prefs_version").into(),
        };
        ui.row().w_fill().min_h(54).py(8).gap(10).children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text(title).font_medium().w_fill();
                ui.text(self.description(a, l))
                    .text_size(12)
                    .muted()
                    .w_fill();
            });
            if self.pending.is_some() {
                ui.spinner().size(17);
            } else if ui
                .button(l.t(if a == Agent::Acp {
                    "agent_check"
                } else {
                    "check_version"
                }))
                .icon(I::Refresh)
                .disabled(a == Agent::Acp && !found)
                .clicked()
            {
                self.check(ui.waker(), a, exe);
                checked = true;
                ui.request_repaint();
            }
        });
        if let Some((guide, releases)) = links(a) {
            ui.row().w_fill().gap(6).children(|ui| {
                for (label, url) in [("install_help", guide), ("release_page", releases)] {
                    if ui
                        .button(l.t(label))
                        .small()
                        .ghost()
                        .icon_end(I::ExternalLink)
                        .tooltip(url)
                        .clicked()
                    {
                        updates::browse(ui, url, l);
                    }
                }
            });
        }
        checked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_cli_versions_without_echoing_diagnostics() {
        for (line, want) in [
            ("codex-cli 0.169.0", "0.169.0"),
            ("2.1.353 (Claude Code)", "2.1.353"),
            ("jcode v1.11.7 (632b29e76)", "1.11.7"),
            ("agent 1.3.2-beta.3", "1.3.2-beta.3"),
        ] {
            assert_eq!(local_version(line).unwrap().to_string(), want);
        }
        assert_eq!(local_version("error\n1.2.3"), None);
        assert_eq!(local_version("unrecognized"), None);
        for banner in [
            "cli 1.2.3 (dev)",
            "cli v1.2.3 [Patched]",
            "v1.2.3 local-build",
            "cli 1.2.3 (sha-dirty)",
            "1.2.3+custom",
        ] {
            assert_eq!(local_version(banner), None, "{banner}");
        }
    }

    #[test]
    fn manifest_is_specific_to_the_installed_platform() {
        assert!(
            agy_manifest("macos", "aarch64")
                .unwrap()
                .ends_with("/darwin_arm64.json")
        );
        assert!(
            agy_manifest("windows", "x86_64")
                .unwrap()
                .ends_with("/windows_amd64.json")
        );
        assert!(
            agy_manifest("linux", "aarch64")
                .unwrap()
                .ends_with("/linux_arm64.json")
        );
        assert!(agy_manifest("linux", "x86").is_none());
    }
    #[test]
    fn validates_release_source_and_channel() {
        for (prefix, version) in [("rust-v", "0.179.0"), ("v", "1.11.7")] {
            let mut data = serde_json::json!({
                "draft": false, "prerelease": false, "tag_name": format!("{prefix}{version}")
            });
            let parse = |v: &serde_json::Value| github_tag(v.to_string().as_bytes(), prefix);
            assert_eq!(parse(&data).unwrap().to_string(), version);
            assert_eq!(github_tag(data.to_string().as_bytes(), "tag-"), None);
            for key in ["draft", "prerelease"] {
                data[key] = true.into();
                assert_eq!(parse(&data), None);
                data[key] = false.into();
            }
            data["tag_name"] = format!("{prefix}{version}-alpha.1").into();
            assert_eq!(parse(&data), None);
        }
        assert_eq!(official_version("2.1.352\n"), Some(Version::new(2, 1, 352)));
        assert_eq!(official_version("<html>fail</html>"), None);
        assert_eq!(links(Agent::Acp), None);
    }

    #[test]
    fn local_results_survive_remote_errors_and_late_results_cannot_replace_a_new_path() {
        let (tx, rx) = mpsc::channel();
        let path = Path::new("agent");
        let mut releases = Releases {
            target: Some((Agent::Jcode, path.into())),
            pending: Some(rx),
            ..Releases::default()
        };
        tx.send((Source::Installed, Some(Version::new(3, 1, 4))))
            .unwrap();
        tx.send((Source::Stable, None)).unwrap();
        drop(tx);
        releases.poll(Agent::Jcode, path);
        assert_eq!(releases.local, Some(Version::new(3, 1, 4)));
        assert_eq!(
            releases.description(Agent::Jcode, Lang::Zh),
            Lang::Zh.t("version_error")
        );
        let (tx, rx) = mpsc::channel();
        releases.pending = Some(rx);
        releases.poll(Agent::Jcode, Path::new("changed"));
        assert!(
            tx.send((Source::Installed, Some(Version::new(9, 1, 2))))
                .is_err()
        );
        assert!(releases.local.is_none());
    }

    #[test]
    fn claude_channels_are_separate() {
        let releases = Releases {
            target: Some((Agent::Claude, "agent".into())),
            local: Some(Version::new(2, 1, 353)),
            stable: Some(Version::new(2, 1, 352)),
            latest: Some(Version::new(2, 1, 353)),
            ..Releases::default()
        };
        let info = releases.description(Agent::Claude, Lang::En);
        assert!(info.contains("2.1.352") && info.contains("2.1.353"));
        assert!(!info.contains(Lang::En.t("update_available")));
    }
}
