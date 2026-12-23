//! OpenCode 2's ACP fork copies the entire conversation. Build a new native
//! session from a verified export, leaving the source and its IDs untouched.
use super::*;
use serde_json::{Value as V, json};
use std::{
    io::Read,
    process::Stdio,
    time::{Duration, Instant},
};
fn command(
    exe: &Path,
    cwd: &Path,
    op: &str,
    arg: &std::ffi::OsStr,
    stop: &AtomicBool,
) -> Result<Vec<u8>, Failure> {
    if stop.load(Ordering::Acquire) {
        return Err(Failure::Cancelled);
    }
    let mut cmd = crate::engine::command(exe);
    cmd.current_dir(cwd)
        .env("OPENCODE_DISABLE_AUTOUPDATE", "1")
        .env("OPENCODE_DISABLE_MODELS_FETCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args(["session", op, "--standalone"]);
    if op == "import" {
        cmd.arg("--directory").arg(cwd);
    }
    cmd.arg(arg);
    let mut child = crate::engine::TurnProcess::spawn(cmd).map_err(|_| Failure::Unsupported)?;
    #[cfg(windows)]
    child.kill_with_owner();
    let stdout = child.child.stdout.take().ok_or(Failure::Unsupported)?;
    let (tx, rx) = mpsc::channel();
    const MAX: u64 = 32 * 1024 * 1024;
    thread::spawn(move || {
        let mut buf = Vec::new();
        if stdout.take(MAX + 1).read_to_end(&mut buf).is_ok() && buf.len() <= MAX as usize {
            let _ = tx.send(buf);
        }
    });
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = child.child.try_wait() {
            if !status.success() {
                return Err(Failure::Unsupported);
            }
            return rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| Failure::Unsupported);
        }
        if start.elapsed() > Duration::from_secs(24) || stop.load(Ordering::Acquire) {
            let _ = child.interrupt();
            let _ = child.child.wait();
            return Err(if op == "import" {
                Failure::Uncertain
            } else {
                Failure::Cancelled
            });
        }
        thread::sleep(Duration::from_millis(25));
    }
}
fn export(exe: &Path, cwd: &Path, sid: &str, stop: &AtomicBool) -> Result<V, Failure> {
    let raw = Agent::OpenCode
        .raw(sid)
        .filter(|s| {
            s.starts_with("ses_") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
        .ok_or(Failure::Unsupported)?;
    let bytes = command(exe, cwd, "export", raw.as_ref(), stop)?;
    let doc: V = serde_json::from_slice(&bytes).map_err(|_| Failure::Unsupported)?;
    if doc["info"]["id"] != raw
        || doc["info"]["location"]["directory"].as_str().map(Path::new) != Some(cwd)
    {
        return Err(Failure::Unsupported);
    }
    Ok(doc)
}
fn prefix(doc: &V, expected: &[(String, String)], keep: usize) -> Result<usize, Failure> {
    if keep == 0 || keep >= expected.len() {
        return Err(Failure::Unsupported);
    }
    let mut turns = Vec::<(String, String)>::new();
    let mut cut = None;
    for (i, m) in doc["messages"]
        .as_array()
        .ok_or(Failure::Unsupported)?
        .iter()
        .enumerate()
    {
        match m["type"].as_str() {
            Some("user") => {
                if turns.len() == keep {
                    cut = Some(i);
                }
                let prompt = m["text"].as_str().ok_or(Failure::Unsupported)?;
                let prompt = prompt
                    .strip_prefix("<deckiyo-instructions>")
                    .and_then(|v| v.split_once("</deckiyo-instructions>\n\n"))
                    .map_or(prompt, |(_, p)| p);
                turns.push((prompt.into(), String::new()));
            }
            Some("assistant") => {
                let t = turns.last_mut().ok_or(Failure::Mismatch)?;
                for part in m["content"].as_array().ok_or(Failure::Unsupported)? {
                    if part["type"] == "text" {
                        t.1.push_str(part["text"].as_str().ok_or(Failure::Unsupported)?)
                    }
                }
            }
            Some("idle" | "agent-switched" | "model-switched" | "synthetic") => {}
            _ => return Err(Failure::Unsupported),
        }
    }
    if turns.len() != expected.len()
        || turns
            .iter()
            .zip(expected)
            .any(|((p, a), (x, y))| p.trim() != x.trim() || a.trim() != y.trim())
    {
        return Err(Failure::Mismatch);
    }
    cut.ok_or(Failure::Unsupported)
}
pub(super) fn verify(
    exe: &Path,
    cwd: &Path,
    sid: &str,
    expected: &[(String, String)],
    keep: usize,
    stop: &AtomicBool,
) -> Result<(), Failure> {
    prefix(&export(exe, cwd, sid, stop)?, expected, keep).map(|_| ())
}
pub(crate) fn rewind(
    exe: &Path,
    cwd: &Path,
    sid: &str,
    expected: &[(String, String)],
    keep: usize,
    stop: &AtomicBool,
) -> Result<String, Failure> {
    use std::io::Write;
    let mut doc = export(exe, cwd, sid, stop)?;
    let n = prefix(&doc, expected, keep)?;
    let mut seed = [0u8; 10];
    getrandom::fill(&mut seed).map_err(|_| Failure::Unsupported)?;
    let salt = u128::from_le_bytes({
        let mut b = [0; 16];
        b[..10].copy_from_slice(&seed);
        b
    });
    let raw = format!("ses_{salt:026x}");
    let key = Agent::OpenCode.key(&raw);
    let rows = doc["messages"].as_array_mut().ok_or(Failure::Mismatch)?;
    rows.truncate(n);
    for (i, m) in rows.iter_mut().enumerate() {
        m["id"] = json!(format!("msg_{i:06x}{salt:020x}"));
    }
    // Do not carry the original title, aggregate counters or metadata about later turns.
    let old = &doc["info"];
    let now = chrono::Utc::now().timestamp_millis();
    let title = crate::short(&expected[0].0, 60);
    doc["info"] = json!({"id":raw,"location":{"directory":cwd},"title":title,"time":{"created":now,"updated":now},"projectID":old["projectID"],"cost":0,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}});
    let mut file = tempfile::Builder::new()
        .suffix(".json")
        .tempfile()
        .map_err(|_| Failure::Unsupported)?;
    serde_json::to_writer(&mut file, &doc).map_err(|_| Failure::Unsupported)?;
    file.flush().map_err(|_| Failure::Unsupported)?;
    let file = file.into_temp_path();
    command(exe, cwd, "import", file.as_os_str(), stop)?;
    let verified = export(exe, cwd, &key, stop).map_err(|_| Failure::Uncertain)?;
    if verified["messages"] != doc["messages"] {
        return Err(Failure::Uncertain);
    }
    Ok(key)
}
