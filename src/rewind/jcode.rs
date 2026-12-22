//! Jcode 1.11 exposes rewind on the daemon connection, not ACP. Run the
//! daemon on a copy of one closed session. It never gets the live profile,
//! credentials, MCP configuration, or a connection to the shared daemon.
use super::Failure;
use crate::{
    agents::{Agent, history},
    engine::{TurnProcess, command},
};
use serde_json::{Value as V, json};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Failure>;
const LIMIT: u64 = 32 * 1024 * 1024;

fn cancelled(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

fn id_for(session: &str) -> Result<&str> {
    Agent::Jcode
        .raw(session)
        .filter(|id| {
            id.starts_with("session_")
                && id.len() <= 200
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .ok_or(Failure::Mismatch)
}

fn regular(path: &Path, dir: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(|_| Failure::Unsupported)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Failure::Mismatch);
        }
    }
    if m.is_symlink() || !(if dir { m.is_dir() } else { m.is_file() }) {
        return Err(Failure::Mismatch);
    }
    Ok(m)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let len = regular(path, false)?.len();
    if len == 0 || len > LIMIT {
        return Err(Failure::Unsupported);
    }
    let mut bytes = Vec::with_capacity(len as usize);
    File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| Failure::Unsupported)?;
    if bytes.len() as u64 != len {
        return Err(Failure::Mismatch);
    }
    Ok(bytes)
}

fn check_owner(home: &Path, id: &str) -> Result<PathBuf> {
    regular(home, true)?;
    let sessions = home.join("sessions");
    regular(&sessions, true)?;
    let absent = |path: &Path| matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
    for marker in ["active_pids", "streaming_pids", "internal_pids"] {
        if !absent(&home.join(marker).join(id)) {
            return Err(Failure::Mismatch);
        }
    }
    // A snapshot is not authoritative while a journal is outstanding.
    let journal = sessions.join(format!("{id}.journal.jsonl"));
    if !absent(&journal) && regular(&journal, false)?.len() != 0 {
        return Err(Failure::Unsupported);
    }
    Ok(sessions.join(format!("{id}.json")))
}

struct Original {
    home: PathBuf,
    path: PathBuf,
    bytes: Vec<u8>,
    data: V,
}

fn source(
    exe: &Path,
    cwd: &Path,
    id: &str,
    expected: &[(String, String)],
    keep: usize,
    temporary: bool,
    stop: &AtomicBool,
) -> Result<Original> {
    cancelled(stop)?;
    if !exe.is_absolute() || !exe.is_file() || !cwd.is_absolute() || !cwd.is_dir() || keep == 0 {
        return Err(Failure::Unsupported);
    }
    if keep >= expected.len() {
        return Err(Failure::Mismatch);
    }
    let home = if temporary {
        cwd.join(".jcode-private")
    } else {
        history::home(Agent::Jcode).ok_or(Failure::Unsupported)?
    };
    let path = check_owner(&home, id)?;
    let bytes = read(&path)?;
    let data: V = serde_json::from_slice(&bytes).map_err(|_| Failure::Unsupported)?;
    if data["id"] != id
        || !data["parent_id"].is_null()
        || data["working_dir"].as_str().map(Path::new) != Some(cwd)
    {
        return Err(Failure::Mismatch);
    }
    if data["status"] != "Closed"
        || !data["compaction"].is_null()
        || data["migration_epoch"].as_u64().unwrap_or(0) != 0
        || data["is_debug"] == true
        || data["is_canary"] == true
    {
        return Err(Failure::Unsupported);
    }
    let chat = history::parse(Agent::Jcode, id, &path, &regular(&path, false)?, false)
        .ok_or(Failure::Unsupported)?;
    if chat.turns.len() != expected.len()
        || chat
            .turns
            .iter()
            .zip(expected)
            .any(|(turn, (question, answer))| {
                turn.prompt.trim() != question.trim() || turn.answer.trim() != answer.trim()
            })
    {
        return Err(Failure::Mismatch);
    }
    if expected
        .iter()
        .any(|(q, a)| q.trim().is_empty() || a.trim().is_empty())
    {
        return Err(Failure::Unsupported);
    }
    cancelled(stop)?;
    Ok(Original {
        home,
        path,
        bytes,
        data,
    })
}

pub(super) fn verify(
    exe: &Path,
    cwd: &Path,
    session: &str,
    expected: &[(String, String)],
    keep: usize,
    temporary: bool,
    stop: &AtomicBool,
) -> Result<()> {
    source(exe, cwd, id_for(session)?, expected, keep, temporary, stop).map(|_| ())
}

#[cfg(windows)]
fn connect(socket: &Path) -> std::io::Result<File> {
    use sha2::{Digest, Sha256};
    // jcode-transport 1.11 uses a normalized path hash and a sanitized stem.
    let name = socket
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let digest = format!("{:x}", Sha256::digest(name.as_bytes()));
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!(r"\\.\pipe\deckiyo-{}", &digest[..16]))
}

#[cfg(unix)]
fn connect(socket: &Path) -> std::io::Result<std::os::unix::net::UnixStream> {
    let stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(6)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    Ok(stream)
}

struct Server(TurnProcess);
impl Drop for Server {
    fn drop(&mut self) {
        if !matches!(self.0.child.try_wait(), Ok(Some(_))) {
            let _ = self.0.interrupt();
            let _ = self.0.child.wait();
        }
    }
}

fn spawn(exe: &Path, home: &Path, socket: &Path) -> Result<Server> {
    let mut cmd = command(exe);
    cmd.env_clear();
    for name in [
        "SYSTEMROOT",
        "WINDIR",
        "SYSTEMDRIVE",
        "COMSPEC",
        "PATH",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
    ] {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    for name in [
        "JCODE_HOME",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "TMPDIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
    ] {
        cmd.env(name, home);
    }
    for (name, v) in [
        ("JCODE_TOOLS", ""),
        ("JCODE_NO_BROWSER", "1"),
        ("JCODE_NO_UPDATE", "1"),
        ("JCODE_NO_TELEMETRY", "1"),
        ("JCODE_DISABLE_TELEMETRY", "1"),
        ("ANTHROPIC_BASE_URL", "http://127.0.0.1:1"),
        ("ANTHROPIC_API_KEY", "isolated-rewind"),
        ("HTTP_PROXY", "http://127.0.0.1:1"),
        ("HTTPS_PROXY", "http://127.0.0.1:1"),
    ] {
        cmd.env(name, v);
    }
    cmd.current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .arg("--socket")
        .arg(socket)
        .args(["serve", "--temporary-server", "--owner-pid"])
        .arg(std::process::id().to_string())
        .args([
            "--provider",
            "anthropic-api",
            "--no-update",
            "--no-selfdev",
            "--tool-profile",
            "none",
        ]);
    let p = TurnProcess::spawn(cmd).map_err(|_| Failure::Unsupported)?;
    #[cfg(windows)]
    p.kill_with_owner();
    Ok(Server(p))
}

fn send(io: &mut impl Write, value: V) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value).map_err(|_| Failure::Unsupported)?;
    bytes.push(b'\n');
    io.write_all(&bytes)
        .and_then(|_| io.flush())
        .map_err(|_| Failure::Unsupported)
}

// The wire index counts user/assistant entries, not turns. A tool card
// may separate two assistant entries in a single turn. Require an exact
// correspondence before choosing a boundary, even on the isolated copy.
fn boundary(messages: &[V], expected: &[(String, String)], keep: usize) -> Result<usize> {
    let mut seen = 0;
    let mut answers = Vec::<String>::new();
    let mut visible = 0;
    let mut index = None;
    for m in messages {
        match m["role"].as_str() {
            Some("user") => {
                if seen == keep {
                    index = Some(visible)
                }
                let body = m["content"].as_str().ok_or(Failure::Unsupported)?;
                let body = if body.starts_with("<deckiyo-instructions>") {
                    body.split_once("</deckiyo-instructions>\n\n")
                        .map_or(body, |(_, s)| s)
                } else {
                    body
                };
                if expected.get(seen).is_none_or(|t| t.0.trim() != body.trim()) {
                    return Err(Failure::Unsupported);
                }
                seen += 1;
                visible += 1;
                answers.push(String::new());
            }
            Some("assistant") => {
                let a = answers.last_mut().ok_or(Failure::Unsupported)?;
                let text = m["content"].as_str().ok_or(Failure::Unsupported)?;
                if !a.is_empty() && !text.is_empty() {
                    a.push_str("\n\n");
                }
                a.push_str(text);
                visible += 1;
            }
            Some("system" | "tool" | "tool_call" | "tool_result") => {}
            _ => return Err(Failure::Unsupported),
        }
    }
    if seen != expected.len()
        || answers
            .iter()
            .zip(expected)
            .any(|(actual, (_, a))| a.trim() != actual.trim())
    {
        return Err(Failure::Unsupported);
    }
    if seen == keep {
        index = Some(visible)
    }
    index.filter(|n| *n > 0).ok_or(Failure::Unsupported)
}

fn dialog(
    io: impl Read + Write,
    cwd: &Path,
    id: &str,
    expected: &[(String, String)],
    keep: usize,
) -> Result<()> {
    let mut reader = BufReader::new(io.take(3 * LIMIT));
    send(
        reader.get_mut().get_mut(),
        json!({"type":"subscribe","id":1,"target_session_id":id,"working_dir":cwd,
        "client_instance_id":"deckiyo-rewind","allow_session_takeover":false}),
    )?;
    let mut index = None;
    let mut sent = false;
    for _ in 0..256 {
        let mut line = String::new();
        if reader
            .read_line(&mut line)
            .map_err(|_| Failure::Unsupported)?
            == 0
        {
            return Err(Failure::Unsupported);
        }
        let v: V = serde_json::from_str(&line).map_err(|_| Failure::Unsupported)?;
        if v["session_id"].as_str().is_some_and(|s| s != id) {
            return Err(Failure::Mismatch);
        }
        match v["type"].as_str() {
            Some("error") => return Err(Failure::Unsupported),
            Some("history") => {
                if v["session_id"] != id
                    || v["is_processing"] == true
                    || v["messages_base_count"].as_u64().unwrap_or(0) != 0
                    || v["client_count"].as_u64().is_some_and(|n| n > 1)
                {
                    return Err(Failure::Mismatch);
                }
                let messages = v["messages"].as_array().ok_or(Failure::Unsupported)?;
                if !sent && v["id"] == 1 && index.is_none() {
                    index = Some(boundary(messages, expected, keep)?);
                } else if sent && v["id"] == 2 {
                    if Some(boundary(messages, &expected[..keep], keep)?) != index {
                        return Err(Failure::Mismatch);
                    }
                    return Ok(());
                } else {
                    return Err(Failure::Mismatch);
                }
            }
            Some("done") if v["id"] == 1 && !sent => {
                let n = index.ok_or(Failure::Unsupported)?;
                send(
                    reader.get_mut().get_mut(),
                    json!({"type":"rewind","id":2,"message_index":n}),
                )?;
                sent = true;
            }
            _ => {}
        }
    }
    Err(Failure::Unsupported)
}

fn request(
    exe: &Path,
    dir: &Path,
    cwd: &Path,
    id: &str,
    expected: &[(String, String)],
    keep: usize,
    stop: &AtomicBool,
) -> Result<()> {
    let socket = dir.join("deckiyo.sock");
    let mut server = spawn(exe, dir, &socket)?;
    let started = Instant::now();
    let deadline = Duration::from_secs(16);
    let io = loop {
        cancelled(stop)?;
        if started.elapsed() >= deadline || !matches!(server.0.child.try_wait(), Ok(None)) {
            return Err(Failure::Unsupported);
        }
        match connect(&socket) {
            Ok(io) => break io,
            Err(_) => std::thread::sleep(Duration::from_millis(35)),
        }
    };
    let (tx, rx) = mpsc::sync_channel(1);
    // Terminating the owned daemon closes its pipe and unblocks the reader
    // on Windows, including when a malformed peer never sends a newline.
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = tx.send(dialog(io, cwd, id, expected, keep));
        });
        let wait = || loop {
            cancelled(stop)?;
            if started.elapsed() >= deadline {
                return Err(Failure::Unsupported);
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(Failure::Unsupported),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        let result = wait();
        drop(server);
        result
    })
}

impl Original {
    fn install(&mut self, copy: &Path, id: &str, stop: &AtomicBool) -> Result<()> {
        cancelled(stop)?;
        let mut after: V =
            serde_json::from_slice(&read(copy)?).map_err(|_| Failure::Unsupported)?;
        if after["id"] != id
            || !after["provider_session_id"].is_null()
            || after["working_dir"] != self.data["working_dir"]
            || !after["compaction"].is_null()
        {
            return Err(Failure::Unsupported);
        }
        let kept = after["messages"].as_array().ok_or(Failure::Unsupported)?;
        let all = self.data["messages"]
            .as_array()
            .ok_or(Failure::Unsupported)?;
        if kept.is_empty() || kept.len() >= all.len() || !all.starts_with(kept) {
            return Err(Failure::Unsupported);
        }
        // Never install the sandbox daemon's runtime PID, status, test-model
        // metadata, captured environment, or launcher settings.
        self.data["messages"] = after["messages"].take();
        self.data["updated_at"] = after["updated_at"].take();
        let map = self.data.as_object_mut().ok_or(Failure::Unsupported)?;
        map.remove("provider_session_id");
        map.remove("model_usage_turn_id");
        let parent = self.path.parent().ok_or(Failure::Mismatch)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|_| Failure::Unsupported)?;
        serde_json::to_writer(&mut tmp, &self.data).map_err(|_| Failure::Unsupported)?;
        tmp.as_file().sync_all().map_err(|_| Failure::Unsupported)?;
        let old = File::open(&self.path).map_err(|_| Failure::Mismatch)?;
        old.try_lock().map_err(|_| Failure::Mismatch)?;
        // Windows byte-range locking prevents a second handle from reading
        // the locked file. Compare via the locked handle instead.
        let mut current = vec![];
        (&old)
            .take(LIMIT + 1)
            .read_to_end(&mut current)
            .map_err(|_| Failure::Mismatch)?;
        if current != self.bytes || check_owner(&self.home, id)? != self.path {
            return Err(Failure::Mismatch);
        }
        let named = regular(&self.path, false)?;
        let locked = old.metadata().map_err(|_| Failure::Mismatch)?;
        if named.len() != locked.len() || named.modified().ok() != locked.modified().ok() {
            return Err(Failure::Mismatch);
        }
        cancelled(stop)?;
        // Keep the lock through the swap. On Windows std::fs::rename
        // supports replacing an open destination via FileRenameInfoEx.
        // tempfile::persist uses only MoveFileExW, which rejects that case.
        let (_file, staged) = tmp.keep().map_err(|_| Failure::Unsupported)?;
        if fs::rename(&staged, &self.path).is_err() {
            let _ = fs::remove_file(staged);
            return Err(Failure::Unsupported);
        }
        drop(old);
        let installed = read(&self.path).map_err(|_| Failure::Uncertain)?;
        if !serde_json::from_slice::<V>(&installed).is_ok_and(|v| v == self.data) {
            return Err(Failure::Uncertain);
        }
        Ok(())
    }
}

pub(super) fn rewind(
    exe: &Path,
    cwd: &Path,
    session: &str,
    expected: &[(String, String)],
    keep: usize,
    temporary: bool,
    stop: &AtomicBool,
) -> Result<()> {
    let id = id_for(session)?;
    let mut original = source(exe, cwd, id, expected, keep, temporary, stop)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("deckiyo-rw-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().map_err(|_| Failure::Unsupported)?;
    let sessions = dir.path().join("sessions");
    fs::create_dir(&sessions).map_err(|_| Failure::Unsupported)?;
    let copy = sessions.join(format!("{id}.json"));
    fs::write(&copy, &original.bytes).map_err(|_| Failure::Unsupported)?;
    cancelled(stop)?;
    request(exe, dir.path(), cwd, id, expected, keep, stop)?;
    let chat = history::parse(Agent::Jcode, id, &copy, &regular(&copy, false)?, false)
        .ok_or(Failure::Unsupported)?;
    if chat.turns.len() != keep
        || chat
            .turns
            .iter()
            .zip(expected)
            .any(|(t, (q, a))| t.prompt.trim() != q.trim() || t.answer.trim() != a.trim())
    {
        return Err(Failure::Unsupported);
    }
    original.install(&copy, id, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn transcript() -> Vec<(String, String)> {
        vec![
            ("first".into(), "before\n\nafter".into()),
            ("second".into(), "done".into()),
        ]
    }
    #[test]
    fn strict_session_and_transcript_boundaries() {
        for raw in [
            "x",
            "../x",
            "session_../x",
            "session_x:stream",
            "session_foo.bar",
            "session_x\\y",
        ] {
            assert!(id_for(&Agent::Jcode.key(raw)).is_err());
        }
        assert!(id_for(&Agent::Codex.key("session_example")).is_err());
        let messages = json!([
            {"role":"user","content":"<deckiyo-instructions>\nexample\n</deckiyo-instructions>\n\nfirst"},
            {"role":"assistant","content":"before"},
            {"role":"tool","content":"reading"},
            {"role":"assistant","content":"after"},
            {"role":"user","content":"second"},
            {"role":"assistant","content":"done"}
        ]);
        let rows = messages.as_array().unwrap();
        assert!(matches!(boundary(rows, &transcript(), 1), Ok(3)));
        assert!(matches!(boundary(&rows[..4], &transcript()[..1], 1), Ok(3)));
        assert!(boundary(&rows[..5], &transcript(), 1).is_err());
        assert!(boundary(&rows[..4], &transcript(), 1).is_err());
        let mut changed = transcript();
        changed[1].0 = "different".into();
        assert!(boundary(rows, &changed, 1).is_err())
    }

    #[test]
    fn rejects_busy_or_journaled_sources_before_starting_daemon() {
        let cwd = tempfile::tempdir().unwrap();
        let private = cwd.path().join(".jcode-private");
        let sessions = private.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let id = "session_example";
        let file = sessions.join("session_example.json");
        fs::write(&file, b"{}").unwrap();
        fs::write(sessions.join("session_example.journal.jsonl"), b"changes").unwrap();
        assert!(matches!(
            check_owner(&private, id),
            Err(Failure::Unsupported)
        ));
        fs::create_dir(private.join("streaming_pids")).unwrap();
        fs::write(private.join("streaming_pids").join(id), b"123").unwrap();
        assert!(matches!(check_owner(&private, id), Err(Failure::Mismatch)));
        assert!(matches!(
            cancelled(&AtomicBool::new(true)),
            Err(Failure::Cancelled)
        ));
        assert_eq!(fs::read(&file).unwrap(), b"{}");
    }

    #[test]
    fn install_requires_unchanged_closed_session() {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let id = "session_example";
        let path = sessions.join("session_example.json");
        let copy = root.path().join("copy.json");
        let before = json!({"id":id,"status":"Closed","messages":["a","b"],"provider_session_id":"previous"});
        let after = json!({"id":id,"status":"Active","messages":["a"],"updated_at":"new"});
        let bytes = serde_json::to_vec(&before).unwrap();
        let original = || Original {
            home: root.path().to_owned(),
            path: path.clone(),
            bytes: bytes.clone(),
            data: before.clone(),
        };
        fs::write(&copy, serde_json::to_vec(&after).unwrap()).unwrap();
        fs::write(&path, b"changed during preview").unwrap();
        assert_eq!(
            original().install(&copy, id, &AtomicBool::new(false)),
            Err(Failure::Mismatch)
        );
        assert_eq!(fs::read(&path).unwrap(), b"changed during preview");
        fs::write(&path, &bytes).unwrap();
        original()
            .install(&copy, id, &AtomicBool::new(false))
            .unwrap();
        let latest: V = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(latest["messages"], after["messages"]);
        assert_eq!(latest["status"], before["status"]);
        assert!(latest["provider_session_id"].is_null());
    }

    #[test]
    #[ignore = "requires the isolated Jcode loopback transcript"]
    fn isolated_daemon() {
        use std::env;
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        assert_eq!(env::var("TEST_AGENT").as_deref(), Ok("jcode"));
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        let home = history::home(Agent::Jcode).unwrap();
        assert_eq!(home, cwd.parent().unwrap().join("JCODE_HOME"));
        assert!(cwd.join(".deckiyo-loopback").is_file());
        assert_eq!(env::var("ANTHROPIC_API_KEY").as_deref(), Ok("offline-test"));
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        let expected = vec![
            ("local-test-0".into(), "local-ok".into()),
            ("local-test-1".into(), "local-ok".into()),
        ];
        let sessions = home.join("sessions");
        let (id, path) = fs::read_dir(&sessions)
            .unwrap()
            .flatten()
            .find_map(|item| {
                let path = item.path();
                let id = path.file_stem()?.to_str()?.to_owned();
                if path.extension()? != "json" || !id.starts_with("session_") {
                    return None;
                }
                let chat = history::parse(Agent::Jcode, &id, &path, &item.metadata().ok()?, false)?;
                (chat.turns.len() == 2
                    && chat.turns[0].prompt == "local-test-0"
                    && chat.turns[1].prompt == "local-test-1")
                    .then_some((id, path))
            })
            .expect("isolated two-turn CLI session");
        let session = Agent::Jcode.key(&id);
        let stop = AtomicBool::new(false);
        let previous = fs::read(&path).unwrap();
        let before: V = serde_json::from_slice(&previous).unwrap();
        let mut changed = expected.clone();
        changed[1].0 = "changed".into();
        assert!(matches!(
            verify(&exe, &cwd, &session, &changed, 1, false, &stop),
            Err(Failure::Mismatch)
        ));
        assert_eq!(fs::read(&path).unwrap(), previous);
        verify(&exe, &cwd, &session, &expected, 1, false, &stop).unwrap();
        rewind(&exe, &cwd, &session, &expected, 1, false, &stop).unwrap();
        let after: V = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(before["env_snapshots"], after["env_snapshots"]);
        assert_eq!(before["status"], after["status"]);
        assert_eq!(before["provider_key"], after["provider_key"]);
        assert!(after["provider_session_id"].is_null());
        assert_eq!(after["id"], id);
        let chat = history::parse(
            Agent::Jcode,
            &id,
            &path,
            &fs::metadata(&path).unwrap(),
            false,
        )
        .unwrap();
        assert_eq!(chat.turns.len(), 1);
        assert_eq!(chat.turns[0].prompt, "local-test-0");
        assert_eq!(chat.turns[0].answer, "local-ok");
    }
}
