//! Jcode's ACP adapter gets its tools from the daemon, not session/set_mode.
use super::*;
use std::process::Command;

pub(crate) mod background;
mod private;
pub(super) use private::configure;
#[cfg(unix)]
use std::{
    process::Stdio,
    time::{Duration, Instant},
};

pub(super) fn provider(cmd: &mut Command, value: &str) {
    cmd.args(["--no-update", "--no-selfdev"]);
    if let Some(id) = value.strip_prefix("profile:") {
        cmd.arg("--provider-profile").arg(id);
    } else if !value.is_empty() {
        cmd.arg("--provider").arg(value);
    }
}

fn tools(cmd: &mut Command, mode: Mode) {
    let allowed = match mode {
        Mode::Chat => "",
        Mode::Read => "read,ls,agentgrep",
        Mode::Edit => "read,ls,agentgrep,write,edit,apply_patch",
        Mode::Yolo => {
            // Keep native disabled tools and any administrative restrictions.
            cmd.args(["--tool-profile", "full"]);
            return;
        }
    };
    // Explicitly clear inherited [tools].enabled for chat. It takes precedence
    // over the profile, including the 'none' profile.
    cmd.args(["--tool-profile", "none"])
        .env("JCODE_TOOLS", allowed);
}

pub(super) struct Runtime {
    #[cfg(unix)]
    server: std::process::Child,
    _dir: tempfile::TempDir,
}
#[cfg(unix)]
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}
pub(super) fn isolate(cx: &Context<'_>, cmd: &mut Command) -> Result<Runtime, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("deckiyo-jc-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().map_err(|e| e.to_string())?;
    let socket = dir.path().join("agent.sock");
    cmd.arg("--socket").arg(&socket);
    tools(cmd, cx.mode());
    // Windows puts the ACP child and its daemon in the same kill-on-close
    // job. Unix daemons detach with setsid, so own the server directly.
    #[cfg(unix)]
    {
        let mut server = crate::engine::command(&cx.req.exe);
        server
            .current_dir(&cx.req.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .arg("--socket")
            .arg(&socket)
            .args(["serve", "--temporary-server", "--owner-pid"])
            .arg(std::process::id().to_string());
        cx.extra(&mut server)?;
        tools(&mut server, cx.mode());
        let mut runtime = Runtime {
            server: server.spawn().map_err(|e| e.to_string())?,
            _dir: dir,
        };
        let start = Instant::now();
        while !socket.exists() {
            if runtime
                .server
                .try_wait()
                .map_err(|e| e.to_string())?
                .is_some()
                || cx.stop.load(std::sync::atomic::Ordering::Acquire)
                || start.elapsed() > Duration::from_secs(45)
            {
                return Err(cx.lang().t("jc_start_error").into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(runtime)
    }
    #[cfg(windows)]
    Ok(Runtime { _dir: dir })
}
