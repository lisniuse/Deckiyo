//! Muse uses a versioned executable beside the official launcher.
//! Never pass ACP arguments through a shell or a launcher that may self-update.
use super::*;
use semver::Version;

pub(super) fn build(text: &str) -> Option<Version> {
    let (base, revision) = text.trim().split_once("-R")?;
    let mut parts = revision.split('.');
    let number = |s: &str| !s.is_empty() && s.len() <= 16 && s.bytes().all(|c| c.is_ascii_digit());
    if !number(parts.next()?) || parts.next().is_some_and(|s| !number(s)) || parts.next().is_some()
    {
        return None;
    }
    let parsed = Version::parse(base).ok()?;
    if !parsed.pre.is_empty() || !parsed.build.is_empty() {
        return None;
    }
    Version::parse(text.trim()).ok()
}

pub(super) fn stable() -> Option<Version> {
    let data = crate::app_update::fetch(
        "https://api.meta.ai/muse-code/channels/muse-stable",
        65536,
        10,
    )
    .ok()?;
    let doc: serde_json::Value = serde_json::from_slice(&data).ok()?;
    if doc["channel"] != "muse-stable" || doc["state"] != "public" {
        return None;
    }
    build(doc["version"].as_str()?)
}

pub(super) fn binary(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let name = path.file_name()?;
    if name.eq_ignore_ascii_case(if cfg!(windows) { "muse.cmd" } else { "muse" }) {
        let resolved = path.canonicalize().ok()?;
        let dir = resolved.parent()?;
        let file = dir.join(".muse-version");
        match std::fs::symlink_metadata(&file) {
            Ok(meta) if meta.is_file() && meta.len() <= 128 => {
                let id = std::fs::read_to_string(file).ok()?;
                build(&id)?;
                let exe = dir.join(format!("muse-bin-{}{}", id.trim(), env::consts::EXE_SUFFIX));
                return std::fs::symlink_metadata(&exe)
                    .ok()?
                    .is_file()
                    .then_some(exe);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    ui::valid(path).then(|| path.to_owned())
}

pub(super) fn active_version(exe: &Path) -> Option<Version> {
    let path = binary(exe)?;
    if path == exe {
        return None;
    }
    let version = path
        .file_name()?
        .to_str()?
        .strip_prefix("muse-bin-")?
        .strip_suffix(env::consts::EXE_SUFFIX)?;
    build(version)
}

pub(super) fn compare(left: &Version, right: &Version) -> std::cmp::Ordering {
    let key = |v: &Version| {
        let mut numbers = v.pre.as_str().strip_prefix('R')?.split('.');
        Some((
            v.major,
            v.minor,
            v.patch,
            numbers.next()?.parse::<u64>().ok()?,
            numbers.next().unwrap_or("0").parse::<u64>().ok()?,
        ))
    };
    if let (Some(a), Some(b)) = (key(left), key(right)) {
        a.cmp(&b)
    } else {
        left.cmp_precedence(right)
    }
}

// Older Muse versions may interpret an unknown subcommand as a paid prompt.
pub(super) fn supports_acp(path: &Path) -> bool {
    releases::installed(Agent::Muse, path)
        .is_some_and(|v| (v.major, v.minor, v.patch) >= (1, 4, 25))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_confines_the_selected_build_to_its_own_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let shim = root.join(if cfg!(windows) { "muse.cmd" } else { "muse" });
        std::fs::write(&shim, []).unwrap();
        let exe = root.join(format!(
            "muse-bin-1.5.5-R11585.1{}",
            env::consts::EXE_SUFFIX
        ));
        std::fs::write(&exe, []).unwrap();
        let state = root.join(".muse-version");
        std::fs::write(&state, "1.5.5-R11585.1\n").unwrap();
        assert_eq!(binary(&shim).unwrap(), exe.canonicalize().unwrap());
        for bad in [
            "../other",
            "1.4.25-R3\\evil",
            "1.5.5-R",
            "1.5.5-R1.4.4",
            "1.5.5-R0\n--options",
            "1.5.5-R11585.2",
        ] {
            std::fs::write(&state, bad).unwrap();
            assert!(binary(&shim).is_none());
        }
    }
}
