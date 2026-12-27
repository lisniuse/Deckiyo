//! Use the user's existing GitHub CLI login. Only a plain github.com origin is
//! eligible. No repository scripts, user text in argv, or credential storage.
use super::*;
use std::{
    env,
    io::{Read, Write},
    process::{Command, Stdio},
};

pub(super) trait Api {
    fn request(&self, method: &str, route: &str, body: Option<V>) -> Result<V>;
}

fn name(url: &str) -> Result<String> {
    let url = url.trim_end_matches(['\n', '\r']).trim_end_matches('/');
    let name = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|pre| url.strip_prefix(pre))
    .ok_or("pr_origin")?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let (owner, repo) = name.split_once('/').ok_or("pr_origin")?;
    if owner.is_empty()
        || owner.len() > 39
        || owner.starts_with('-')
        || owner.ends_with('-')
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || repo.is_empty()
        || repo.len() > 100
        || matches!(repo, "." | "..")
        || !repo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
    {
        return Err("pr_origin");
    }
    Ok(name.to_owned())
}

pub(super) fn origin(cwd: &Path) -> Result<String> {
    let read = |args: &[&str]| {
        let raw = git(cwd, args).map_err(|_| "pr_origin")?;
        name(std::str::from_utf8(&raw).map_err(|_| "pr_origin")?)
    };
    let repo = read(&["config", "--local", "--get-all", "remote.origin.url"])?;
    let effective = read(&["remote", "get-url", "--all", "origin"])?;
    if !repo.eq_ignore_ascii_case(&effective) {
        return Err("pr_origin");
    }
    Ok(repo)
}

pub(super) fn branch(cwd: &Path) -> Option<Branch> {
    let read = |args: &[&str]| {
        String::from_utf8(git(cwd, args).ok()?)
            .ok()
            .map(|s| s.trim_end_matches(['\n', '\r']).to_string())
    };
    let name = read(&["branch", "--show-current"])?;
    let sha = read(&["rev-parse", "--verify", "HEAD"])?;
    (valid_branch(&name) && valid_sha(&sha)).then_some(Branch { name, sha })
}

pub(super) struct Gh {
    exe: PathBuf,
}

impl Gh {
    pub(super) fn detect() -> Result<Self> {
        let name = if cfg!(windows) { "gh.exe" } else { "gh" };
        let mut dirs =
            env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect::<Vec<_>>();
        #[cfg(windows)]
        if let Some(path) = env::var_os("ProgramFiles") {
            dirs.push(PathBuf::from(path).join("GitHub CLI"));
        }
        #[cfg(unix)]
        dirs.extend([
            "/usr/local/bin".into(),
            "/opt/homebrew/bin".into(),
            "/usr/bin".into(),
        ]);
        let exe = dirs
            .into_iter()
            .filter(|p| p.is_absolute())
            .map(|path| path.join(name))
            .find(|p| p.is_file())
            .ok_or("pr_cli")?;
        Ok(Self { exe })
    }
    fn command(&self, method: &str, route: &str, payload: bool) -> Command {
        let mut cmd = crate::engine::command(&self.exe);
        cmd.env("GH_HOST", "github.com")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["api", "--hostname", "github.com", "--method", method, route]);
        if payload {
            cmd.args(["--input", "-"]);
        }
        cmd
    }
}

impl Api for Gh {
    fn request(&self, method: &str, route: &str, body: Option<V>) -> Result<V> {
        let mut cmd = self.command(method, route, body.is_some());
        // A missing receipt must not cause a write to be retried automatically.
        let uncertain = if method != "GET" && route != "graphql" {
            "pr_uncertain"
        } else {
            "pr_read_error"
        };
        let mut child = cmd
            .stdin(if body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| "pr_cli")?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or(uncertain)?;
        let stderr = child.stderr.take().ok_or(uncertain)?;
        let writer = thread::spawn(move || {
            if let (Some(mut pipe), Some(data)) = (stdin, body) {
                pipe.write_all(data.to_string().as_bytes()).is_ok()
            } else {
                true
            }
        });
        let out = thread::spawn(move || {
            let mut bytes = vec![];
            stdout
                .take(8 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        });
        let err = thread::spawn(move || {
            let mut bytes = vec![];
            let _ = stderr.take(16384).read_to_end(&mut bytes);
            bytes
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if start.elapsed() < Duration::from_secs(40) => {
                    thread::sleep(Duration::from_millis(30))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(uncertain);
                }
            }
        };
        let written = writer.join().unwrap_or(false);
        let output = out.join().ok().and_then(|r| r.ok()).ok_or(uncertain)?;
        let error = err.join().unwrap_or_default();
        if output.len() > 8 * 1024 * 1024 {
            return Err(if uncertain == "pr_uncertain" {
                uncertain
            } else {
                "pr_large"
            });
        }
        if !status.success() {
            // Never copy CLI diagnostics, remote response bodies or tokens to the UI.
            let msg = String::from_utf8_lossy(&error).to_ascii_lowercase();
            return Err(
                if msg.contains("gh auth login")
                    || msg.contains("http 401")
                    || msg.contains("bad credentials")
                {
                    "pr_auth"
                } else if msg.contains("http 403")
                    || msg.contains("http 404")
                    || msg.contains("http 405")
                {
                    "pr_denied"
                } else if msg.contains("http 409") || msg.contains("http 422") {
                    "pr_changed"
                } else {
                    uncertain
                },
            );
        }
        if !written {
            return Err(uncertain);
        }
        serde_json::from_slice(&output).map_err(|_| uncertain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allow_only_single_unambiguous_github_origins() {
        for url in [
            "git@github.com:Atlas/Lens.git",
            "https://github.com/Atlas/Lens/",
            "ssh://git@github.com/Atlas/Lens",
        ] {
            assert_eq!(name(url).unwrap(), "Atlas/Lens");
        }
        for url in [
            "https://github.com.invalid/a/b",
            "https://token@github.com/a/b",
            "git@github.com:a/..",
            "https://github.com/a/b/extra",
            "git@github.com:a/b?a=b",
            "https://github.com/a/../b",
            "git@github.com:a/b\ngit@github.com:a/b",
            "file:///tmp/repo",
            "https://github.com/a/{repo}",
        ] {
            assert!(name(url).is_err(), "{url}");
        }
    }

    #[test]
    fn resolve_local_owner_repo_and_branch_without_contacting_remote() {
        let d = tempfile::tempdir().unwrap();
        let cwd = d.path();
        git(cwd, &["init", "-q", "-b", "main"]).unwrap();
        assert_eq!(origin(cwd).unwrap_err(), "pr_origin");
        git(
            cwd,
            &["remote", "add", "origin", "git@github.com:Atlas/Lens.git"],
        )
        .unwrap();
        assert_eq!(origin(cwd).unwrap(), "Atlas/Lens");
        assert!(branch(cwd).is_none());
        git(
            cwd,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "test",
            ],
        )
        .unwrap();
        assert_eq!(branch(cwd).unwrap().name, "main");
        git(
            cwd,
            &[
                "remote",
                "set-url",
                "--add",
                "origin",
                "https://github.com/different/remote",
            ],
        )
        .unwrap();
        assert_eq!(origin(cwd).unwrap_err(), "pr_origin");
    }
}
