//! Only install through a recognized user-local distribution. Never infer a
//! package name from a path, a server reply or an editable field.
use super::*;
use crate::engine;
use serde_json::Value;
use std::{
    fs,
    io::Read,
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Origin {
    Npm(Npm),
    Muse(PathBuf),
    Native { path: PathBuf, verb: &'static str },
    Managed(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Npm {
    package: &'static str,
    root: PathBuf,
    node: PathBuf,
    cli: PathBuf,
    version: Version,
}

fn packages(a: Agent) -> &'static [&'static str] {
    match a {
        Agent::Pi => &[
            "@earendil-works/pi-coding-agent",
            "@mariozechner/pi-coding-agent",
        ],
        Agent::Codex => &["@openai/codex"],
        Agent::Claude => &["@anthropic-ai/claude-code"],
        Agent::OpenCode => &["@opencode/cli", "opencode-ai"],
        _ => &[],
    }
}

impl Grant {
    // A stable channel is not a version pin. Older preferences may contain
    // approvals for launchers that resolve their own target at run time.
    pub(super) fn pinned(&self) -> bool {
        packages(self.agent).contains(&self.source.as_str())
            || (self.agent == Agent::OpenCode && self.source == "upgrade")
    }
}

fn manifest(dir: &Path, name: &str) -> Option<Version> {
    let path = dir.join("package.json");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return None;
    }
    let data: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    if data["name"] != name {
        return None;
    }
    let version = Version::parse(data["version"].as_str()?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn actual_file(path: PathBuf) -> Option<PathBuf> {
    let result = path.canonicalize().ok()?;
    (result == path && result.is_file()).then_some(result)
}

impl Npm {
    fn detect(a: Agent, exe: &Path) -> Option<Self> {
        let installed = exe.canonicalize().ok()?;
        let shim = cfg!(windows)
            && a == Agent::Pi
            && installed.file_name()?.eq_ignore_ascii_case("pi.cmd");
        let entry = installed.file_name()?.to_str()?.to_ascii_lowercase();
        let names: &[&str] = match a {
            Agent::Codex => &["codex", "codex.js", "codex.exe"],
            Agent::Claude => &["claude", "cli.js", "claude.exe"],
            Agent::Pi => &["pi", "cli.js", "pi.cmd"],
            Agent::OpenCode => &["opencode", "opencode2", "opencode.exe", "opencode.js"],
            _ => return None,
        };
        if !names.contains(&entry.as_str()) {
            return None;
        }
        let windows = cfg!(windows);
        let modules = if shim {
            installed.parent()?.join("node_modules")
        } else {
            installed
                .ancestors()
                .filter(|p| p.file_name().is_some_and(|n| n == "node_modules"))
                .last()?
                .to_owned()
        };
        let parent = modules.parent()?;
        let root = if windows {
            parent
        } else {
            if parent.file_name()? != "lib" {
                return None;
            }
            parent.parent()?
        };
        // Project-local node_modules, package-manager shims and split npm
        // prefixes are not enough evidence to own the global installation.
        let node = actual_file(root.join(if windows { "node.exe" } else { "bin/node" }))?;
        let npm = modules.join("npm");
        let cli = actual_file(npm.join("bin/npm-cli.js"))?;
        manifest(&npm, "npm")?;
        for &package in packages(a) {
            let dir = modules.join(package);
            if !shim && !installed.starts_with(&dir) {
                continue;
            }
            if let Some(version) = manifest(&dir, package)
                && dir.canonicalize().ok().as_deref() == Some(&dir)
                && (!shim
                    || ["dist/bundle/cli.js", "dist/cli.js"]
                        .iter()
                        .any(|f| actual_file(dir.join(f)).is_some()))
            {
                return Some(Self {
                    package,
                    node,
                    cli,
                    version,
                    root: root.into(),
                });
            }
        }
        None
    }
    fn command(&self, v: &Version, dir: &Path) -> Option<Command> {
        if v.major != self.version.major
            || v <= &self.version
            || !v.pre.is_empty()
            || !v.build.is_empty()
        {
            return None;
        }
        let mut cmd = engine::command(&self.node);
        let user_config = dir.join("user.npmrc");
        let global_config = dir.join("global.npmrc");
        fs::write(&user_config, []).ok()?;
        fs::write(&global_config, []).ok()?;
        // Use the npm shipped with this exact Node prefix, not npm on PATH.
        // Discard overrides and credentials. Lifecycle scripts still come from
        // the selected package (some CLIs use them to install the executable).
        cmd.env_clear();
        copy_system_env(&mut cmd);
        cmd.env("APPDATA", dir.join("profile"))
            .env("LOCALAPPDATA", dir.join("data"))
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("PATH", tool_path(self.node.parent()?)?)
            .arg(&self.cli)
            .arg("install")
            .arg("--global")
            .arg("--prefix")
            .arg(&self.root)
            .arg("--userconfig")
            .arg(user_config)
            .arg("--globalconfig")
            .arg(global_config)
            .arg("--cache")
            .arg(dir.join("cache"))
            .args([
                "--registry=https://registry.npmjs.org/",
                "--no-audit",
                "--no-fund",
                "--no-update-notifier",
                "--engine-strict",
            ])
            .arg(format!("{}@{v}", self.package));
        Some(cmd)
    }
}

fn copy_system_env(cmd: &mut Command) {
    for name in [
        "SystemRoot",
        "WINDIR",
        "ComSpec",
        "PATHEXT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
}
fn tool_path(bin: &Path) -> Option<std::ffi::OsString> {
    let mut paths = vec![bin.to_owned()];
    #[cfg(windows)]
    {
        let sys = PathBuf::from(env::var_os("SystemRoot")?);
        paths.extend([sys.join("System32"), sys]);
    }
    #[cfg(not(windows))]
    paths.extend([PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);
    env::join_paths(paths).ok()
}

pub(super) fn detect(a: Agent, exe: &Path) -> Origin {
    if a == Agent::CodeWhale {
        return Origin::Managed("cli_managed_whale");
    }
    if a == Agent::Muse {
        return launcher::verified_path(exe)
            .map_or(Origin::Managed("cli_managed_muse"), Origin::Muse);
    }
    let manual = Origin::Managed("cli_managed_custom");
    let Ok(path) = exe.canonicalize() else {
        return manual;
    };
    let lower = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if lower.contains("/winget/")
        || lower.contains("/windowsapps/")
        || lower.contains("/scoop/")
        || lower.contains("/chocolatey/")
    {
        return Origin::Managed("cli_managed_system");
    }
    if lower.contains("/caskroom/") || lower.contains("/cellar/") {
        return Origin::Managed("cli_managed_brew");
    }
    if lower.contains("/node_modules/") || lower.ends_with("/pi.cmd") {
        return Npm::detect(a, exe).map_or(Origin::Managed("cli_managed_npm"), Origin::Npm);
    }
    if lower.contains(".app/contents/") || lower.contains("/resources/") {
        return Origin::Managed("cli_managed_app");
    }
    let Some(home) = env::home_dir().and_then(|h| h.canonicalize().ok()) else {
        return manual;
    };
    let name = match a {
        Agent::Antigravity => "agy",
        Agent::Jcode => return Origin::Managed("cli_managed_jcode"),
        Agent::Claude => "claude",
        Agent::OpenCode => "opencode",
        Agent::Codex => "codex",
        _ => return manual,
    };
    let binary = format!("{name}{}", env::consts::EXE_SUFFIX);
    let mut roots = vec![home.join(format!(".{name}/bin"))];
    if a == Agent::Antigravity
        && let Some(local) = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    {
        roots.push(local.join("agy/bin"));
    }
    let local = home.join(".local/bin").join(&binary);
    let linked_claude = a == Agent::Claude
        && path.starts_with(home.join(".local/share/claude/versions"))
        && local.canonicalize().ok().as_deref() == Some(&path)
        && exe.canonicalize().ok().as_deref() == Some(&path);
    let known_path = roots.iter().any(|dir| {
        dir.join(&binary).canonicalize().ok().is_some_and(|file| {
            file == path
                && dir
                    .canonicalize()
                    .is_ok_and(|d| file.parent() == Some(d.as_path()))
        })
    });
    // The OpenCode curl installer owns ~/.opencode/bin. A separate copy in
    // ~/.local/bin may select a different package manager or another binary.
    if a == Agent::OpenCode && path != home.join(".opencode/bin").join(&binary) {
        return manual;
    }
    if linked_claude || known_path || local == path {
        return Origin::Native {
            path,
            verb: if a == Agent::OpenCode {
                "upgrade"
            } else {
                "update"
            },
        };
    }
    manual
}

pub(in crate::agents) fn stable(
    a: Agent,
    path: &Path,
    local: impl FnOnce() -> Option<Version>,
) -> Option<Version> {
    let package = if let Origin::Npm(npm) = detect(a, path) {
        npm.package
    } else if a == Agent::OpenCode {
        if !a.valid_path(path) {
            return releases::stable(a);
        }
        if local()?.major >= 2 {
            "@opencode/cli"
        } else {
            "opencode-ai"
        }
    } else {
        return releases::stable(a);
    };
    let url = format!(
        "https://registry.npmjs.org/-/package/{}/dist-tags",
        package.replace('/', "%2f")
    );
    let data = crate::app_update::fetch(&url, 65536, 10).ok()?;
    let doc: Value = serde_json::from_slice(&data).ok()?;
    let version = Version::parse(
        doc[if a == Agent::Claude {
            "stable"
        } else {
            "latest"
        }]
        .as_str()?,
    )
    .ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

impl Origin {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Npm(_) => "cli_via_npm",
            Self::Muse(_) => "cli_via_muse",
            Self::Native { .. } => "cli_via_vendor",
            Self::Managed(key) => key,
        }
    }
    pub(super) fn grant(&self, a: Agent, exe: &Path, version: &Version) -> Option<Grant> {
        if (!version.pre.is_empty() && a != Agent::Muse) || !version.build.is_empty() {
            return None;
        }
        let (kind, base) = match self {
            Self::Muse(path) if a == Agent::Muse && muse::build(&version.to_string()).is_some() => {
                ("muse-stable", path.clone())
            }
            Self::Npm(package) if package.version == *version => {
                (package.package, package.root.clone())
            }
            Self::Native { path, verb }
                if a != Agent::Codex || version >= &Version::new(0, 126, 0) =>
            {
                (*verb, path.clone())
            }
            _ => return None,
        };
        Some(Grant {
            agent: a,
            path: exe.to_owned(),
            source: kind.into(),
            root: base,
            major: version.major,
        })
    }
    fn command(&self, version: &Version, dir: &Path) -> Option<Command> {
        match self {
            Self::Npm(npm) => npm.command(version, dir),
            Self::Native { path, verb } => {
                let mut cmd = engine::command(path);
                cmd.env_remove("NODE_OPTIONS")
                    .env_remove("NODE_PATH")
                    .arg(verb);
                if *verb == "upgrade" {
                    cmd.arg(format!("v{version}"));
                }
                Some(cmd)
            }
            _ => None,
        }
    }
}

fn run(mut cmd: Command, dir: &Path, help: bool) -> Result<String, &'static str> {
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(if help { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null());
    let mut proc = engine::TurnProcess::spawn(cmd).map_err(|_| "cli_install_failed")?;
    #[cfg(windows)]
    proc.kill_with_owner();
    let (tx, rx) = mpsc::channel();
    if let Some(pipe) = proc.child.stdout.take() {
        thread::spawn(move || {
            let mut line = String::new();
            if pipe.take(512 * 1024).read_to_string(&mut line).is_ok() {
                let _ = tx.send(line);
            }
        });
    }
    let started = Instant::now();
    let budget = Duration::from_secs(if help { 12 } else { 300 });
    loop {
        match proc.child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return Ok(if help {
                    rx.recv_timeout(Duration::from_secs(1)).unwrap_or_default()
                } else {
                    String::new()
                });
            }
            Ok(Some(_)) => return Err("cli_install_failed"),
            Ok(None) if started.elapsed() < budget => thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = proc.interrupt();
                let _ = proc.child.wait();
                return Err("cli_install_timeout");
            }
        }
    }
}

fn advertises_update(output: &str, verb: &str) -> bool {
    output.lines().any(|line| {
        let mut words = line.split_whitespace();
        let first = words.next();
        let action = if first == Some("opencode") {
            words.next()
        } else {
            first
        };
        action == Some(verb)
            && (verb != "upgrade"
                || matches!(
                    words.next(),
                    Some("[target]" | "<target>" | "[version]" | "<version>")
                ))
    })
}

pub(super) fn install(
    a: Agent,
    request: &RequestUpdate,
    automatic: bool,
) -> Result<Version, &'static str> {
    let path = &request.grant.path;
    let dir = tempfile::tempdir().map_err(|_| "cli_install_failed")?;
    let new = detect(a, path);
    if (automatic && !request.grant.pinned())
        || new.grant(a, path, &request.local).as_ref() != Some(&request.grant)
        || !allowed(a, &request.local, &request.target)
    {
        return Err("cli_changed");
    }
    let old = releases::version(a, path).ok_or("cli_changed")?;
    if old != request.local {
        return Err("cli_changed");
    }
    if let Origin::Native { path, verb } = &new {
        let mut help = engine::command(path);
        builtin_acp::environment(&mut help, a);
        help.env("DISABLE_AUTOUPDATER", "1").arg("--help");
        let output = run(help, dir.path(), true)?;
        if !advertises_update(&output, verb) {
            return Err("cli_native_unsupported");
        }
    }
    let cmd = if let Origin::Muse(launcher) = &new {
        launcher::command(launcher, &request.target)?
    } else {
        new.command(&request.target, dir.path())
            .ok_or("cli_changed")?
    };
    run(cmd, dir.path(), false)?;
    let after = releases::version(a, path).ok_or("cli_install_unverified")?;
    if after != request.target
        || (matches!(&new, Origin::Npm(_))
            && !matches!(detect(a,path),Origin::Npm(pkg) if pkg.version==after))
    {
        return Err("cli_install_unverified");
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_requires_explicit_target_support() {
        for help in [
            "opencode upgrade [target]  Upgrade",
            " upgrade <version>  Upgrade",
        ] {
            assert!(advertises_update(help, "upgrade"));
        }
        for help in [
            "upgrade  Get the latest",
            "update [target]",
            "help upgrade [target]",
        ] {
            assert!(!advertises_update(help, "upgrade"));
        }
        assert!(advertises_update(" update     Check and install", "update"));
        let origin = Origin::Native {
            path: "fixture".into(),
            verb: "upgrade",
        };
        let command = origin
            .command(&Version::new(2, 1, 7), Path::new("."))
            .unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["upgrade", "v2.1.7"]
        );
    }
}
