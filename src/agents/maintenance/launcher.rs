//! The vendor installer delegates to an existing launcher in install-only
//! mode. Verify that copy against the official HTTPS bytes; never execute a
//! downloaded shell script or fall through to a chat/login.
use super::*;
use std::{fs, process::Command};

#[cfg(windows)]
const LAUNCHER: &str = "https://api.meta.ai/muse-launcher.ps1";
#[cfg(not(windows))]
const LAUNCHER: &str = "https://api.meta.ai/muse-launcher.sh";

#[cfg(windows)]
fn powershell() -> Option<PathBuf> {
    let path = PathBuf::from(env::var_os("ProgramFiles")?).join("PowerShell/7/pwsh.exe");
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub(super) fn verified_path(exe: &Path) -> Option<PathBuf> {
    if !exe
        .file_name()?
        .eq_ignore_ascii_case(if cfg!(windows) { "muse.cmd" } else { "muse" })
        || muse::active_version(exe).is_none()
        || env::var_os("MUSE_NO_AUTO_UPDATE").is_some_and(|s| s == "1")
        || env::var_os("MUSE_CHANNEL").is_some_and(|s| s != "muse-stable")
    {
        return None;
    }
    #[cfg(windows)]
    powershell()?;
    let resolved = exe.canonicalize().ok()?;
    let dir = resolved.parent()?;
    let channel = dir.join(".muse-channel");
    let meta = fs::symlink_metadata(&channel).ok()?;
    if !meta.is_file()
        || meta.len() > 80
        || fs::read_to_string(channel).ok()?.trim() != "muse-stable"
    {
        return None;
    }
    let launcher = dir.join(if cfg!(windows) {
        ".muse-launcher.ps1"
    } else {
        "muse"
    });
    let meta = fs::symlink_metadata(&launcher).ok()?;
    (meta.is_file() && meta.len() < 512 * 1024).then_some(launcher)
}

fn matches_vendor(local: &[u8], official: &[u8]) -> bool {
    local == official
        && std::str::from_utf8(local)
            .is_ok_and(|text| text.contains("MUSE_LAUNCHER_INSTALL") && text.contains("MUSE_LOGIN"))
}

pub(super) fn command(launcher: &Path, expected: &Version) -> Result<Command, &'static str> {
    let remote =
        crate::app_update::fetch(LAUNCHER, 512 * 1024, 15).map_err(|_| "cli_install_failed")?;
    if muse::stable().as_ref() != Some(expected)
        || !matches_vendor(&fs::read(launcher).map_err(|_| "cli_changed")?, &remote)
    {
        return Err("cli_muse_refresh");
    }
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = crate::engine::command(&powershell().ok_or("cli_native_unsupported")?);
        cmd.args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(launcher);
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = crate::engine::command(launcher);
    cmd.env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("MUSE_INTERNAL_UPDATE")
        .env_remove("MUSE_LAUNCHER_URL")
        .env_remove("MUSE_INSTALL_DIR")
        .env("MUSE_LAUNCHER_INSTALL", "1")
        .env("MUSE_LOGIN", "0")
        .env("MUSE_CHANNEL", "muse-stable");
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_install_only_support_and_an_exact_match() {
        let known = b"MUSE_LAUNCHER_INSTALL MUSE_LOGIN";
        assert!(matches_vendor(known, known));
        assert!(!matches_vendor(known, b"other"));
        assert!(!matches_vendor(b"old", b"old"));
        let previous = muse::build("1.5.5-R999.1").unwrap();
        let next = muse::build("1.5.5-R1000.1").unwrap();
        assert!(allowed(Agent::Muse, &previous, &next));
        assert!(!allowed(Agent::Muse, &next, &previous));
        assert!(!allowed(Agent::Codex, &previous, &next));
        assert!(!allowed(
            Agent::Muse,
            &previous,
            &Version::parse("1.6.0-beta.1").unwrap()
        ));
    }
}
