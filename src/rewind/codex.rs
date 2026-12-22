//! Codex CLI owns its history. Never edit rollout files or infer a revert
//! depth from a UI index. Resolve the boundary from validated server turns.
use super::Failure;
use crate::{
    agents::Agent,
    engine::{TurnProcess, command},
    history::{identity, image_prompt},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Failure>;
const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_LINE: u64 = 32 * 1024 * 1024;

fn valid_id(raw: &str) -> bool {
    raw.len() == 36
        && raw.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn metadata<'a>(thread: &'a Value, cwd: &Path, id: &str) -> Result<&'a str> {
    if thread["id"] != id
        || thread["cwd"]
            .as_str()
            .is_none_or(|s| identity(Path::new(s)) != identity(cwd))
    {
        return Err(Failure::Mismatch);
    }
    if thread["historyMode"] != "paginated" || thread["ephemeral"] == true {
        return Err(Failure::Unsupported);
    }
    match thread["status"]["type"].as_str() {
        Some(state @ ("notLoaded" | "idle" | "systemError")) => Ok(state),
        _ => Err(Failure::Mismatch),
    }
}

fn match_turn<'a>(turn: &'a Value, expected: &(String, String)) -> Result<&'a str> {
    let id = turn["id"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
        .ok_or(Failure::Mismatch)?;
    if !matches!(
        turn["status"].as_str(),
        Some("completed" | "interrupted" | "failed")
    ) {
        return Err(Failure::Mismatch);
    }
    if !turn["itemsView"].is_null() && turn["itemsView"] != "full" {
        return Err(Failure::Unsupported);
    }
    let mut prompt = None;
    let mut answer = vec![];
    for item in turn["items"].as_array().ok_or(Failure::Unsupported)? {
        match item["type"].as_str() {
            Some("userMessage") => {
                if prompt.is_some() {
                    return Err(Failure::Mismatch);
                }
                let mut text = vec![];
                let mut images = 0;
                for block in item["content"].as_array().ok_or(Failure::Unsupported)? {
                    match block["type"].as_str() {
                        Some("text") => text.push(block["text"].as_str().ok_or(Failure::Mismatch)?),
                        Some("image" | "localImage") => images += 1,
                        _ => return Err(Failure::Unsupported),
                    }
                }
                prompt = Some(image_prompt(text.join("\n"), images));
            }
            Some("agentMessage" | "plan") => {
                answer.push(item["text"].as_str().ok_or(Failure::Mismatch)?);
            }
            _ => {}
        }
    }
    // Live deltas concatenate phases. Imported history inserts a blank line
    // between complete messages. Compare the entire text in either form.
    if expected.0.trim().is_empty()
        || prompt.as_deref().map(str::trim) != Some(expected.0.trim())
        || (answer.concat().trim() != expected.1.trim()
            && answer.join("\n\n").trim() != expected.1.trim())
    {
        return Err(Failure::Mismatch);
    }
    Ok(id)
}

struct Client<'a> {
    child: TurnProcess,
    input: Option<SyncSender<Vec<u8>>>,
    output: Receiver<Value>,
    stop: &'a AtomicBool,
    deadline: Instant,
    sequence: u32,
    submitted: bool,
    provider: Option<String>,
}

impl Drop for Client<'_> {
    fn drop(&mut self) {
        self.input.take();
        for _ in 0..12 {
            if matches!(self.child.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.interrupt();
        let _ = self.child.child.wait();
    }
}

impl<'a> Client<'a> {
    fn open(exe: &Path, cwd: &Path, stop: &'a AtomicBool) -> Result<Self> {
        if stop.load(Ordering::Acquire) {
            return Err(Failure::Cancelled);
        }
        if !exe.is_absolute() || !exe.is_file() || !cwd.is_absolute() || !cwd.is_dir() {
            return Err(Failure::Unsupported);
        }
        let mut cmd = command(exe);
        // The chat launcher defines deckiyo_custom for the child process
        // only. Codex requires that ID on resume, even for an offline
        // metadata operation. Supply no credential or live destination.
        // These flags are process-local and this client never calls turn/start.
        cmd.args(["app-server", "--listen", "stdio://", "-c", "mcp_servers={}",
            "-c", r#"model_providers.deckiyo_custom={ name="Deckiyo", base_url="http://127.0.0.1:1/v1", wire_api="responses", supports_websockets=false }"#])
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = TurnProcess::spawn(cmd).map_err(|_| Failure::Unsupported)?;
        #[cfg(windows)]
        child.kill_with_owner();
        let mut stdin = child.child.stdin.take().ok_or(Failure::Unsupported)?;
        let mut stdout = BufReader::new(child.child.stdout.take().ok_or(Failure::Unsupported)?);
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(4);
        let (responses, output) = mpsc::sync_channel(2);
        // A CLI can stop consuming either pipe. The supervising worker
        // retains its deadline and can always interrupt the subprocess.
        thread::spawn(move || {
            for body in writes {
                if stdin.write_all(&body).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            loop {
                let mut buf = Vec::new();
                if stdout
                    .by_ref()
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut buf)
                    .is_err()
                    || buf.len() as u64 > MAX_LINE
                    || !buf.ends_with(b"\n")
                {
                    break;
                }
                let Ok(message) = serde_json::from_slice(&buf) else {
                    break;
                };
                if responses.send(message).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input: Some(input),
            output,
            stop,
            deadline: Instant::now() + TIMEOUT,
            sequence: 0,
            submitted: false,
            provider: None,
        };
        client.rpc("initialize", json!({
            "clientInfo":{"name":"deckiyo","title":"Deckiyo","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }))?;
        client.send(json!({"jsonrpc":"2.0","method":"initialized"}))?;
        Ok(client)
    }

    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            Err(Failure::Cancelled)
        } else if Instant::now() >= self.deadline {
            Err(Failure::Unsupported)
        } else {
            Ok(())
        }
    }

    fn send(&self, body: Value) -> Result<()> {
        self.check()?;
        let mut bytes = serde_json::to_vec(&body).map_err(|_| Failure::Unsupported)?;
        bytes.push(b'\n');
        self.input
            .as_ref()
            .ok_or(Failure::Unsupported)?
            .try_send(bytes)
            .map_err(|_| Failure::Unsupported)
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.sequence += 1;
        let id = self.sequence;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let mutation = matches!(method, "thread/revert" | "thread/fork");
        self.submitted |= mutation;
        loop {
            self.check()?;
            let mut msg = match self.output.recv_timeout(Duration::from_millis(40)) {
                Ok(v) => v,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err(Failure::Unsupported),
            };
            if let Some(name) = msg["method"].as_str() {
                if name == "turn/started" || msg["params"]["status"]["type"] == "active" {
                    return Err(Failure::Mismatch);
                }
                if !msg["id"].is_null() {
                    // Rewinding is not an interactive tool execution channel.
                    self.send(json!({"jsonrpc":"2.0","id":msg["id"],"error":{
                        "code":-32601,"message":"Method not supported"
                    }}))?;
                }
                continue;
            }
            if msg["id"] != id {
                return Err(Failure::Mismatch);
            }
            if !msg["error"].is_null() {
                if mutation
                    && (msg["error"]["code"] == -32601
                        || msg["error"]["message"]
                            == "thread/revert only supports paginated threads")
                {
                    self.submitted = false;
                }
                return Err(Failure::Unsupported);
            }
            if msg["result"].is_null() {
                return Err(Failure::Unsupported);
            }
            return Ok(msg["result"].take());
        }
    }

    fn inspect(
        &mut self,
        id: &str,
        cwd: &Path,
        expected: &[(String, String)],
    ) -> Result<Vec<String>> {
        let read = self.rpc("thread/read", json!({"threadId":id,"includeTurns":false}))?;
        metadata(&read["thread"], cwd, id)?;
        let provider = read["thread"]["modelProvider"]
            .as_str()
            .filter(|s| !s.is_empty());
        if self
            .provider
            .as_deref()
            .is_some_and(|value| Some(value) != provider)
        {
            return Err(Failure::Mismatch);
        }
        self.provider = provider.map(str::to_owned);
        let mut cursor = None::<String>;
        let mut seen = HashSet::new();
        let mut unique = HashSet::new();
        let mut ids = vec![];
        loop {
            let page = self.rpc("thread/turns/list",json!({
                "threadId":id,"sortDirection":"asc","itemsView":"full","limit":24,"cursor":cursor
            }))?;
            for turn in page["data"].as_array().ok_or(Failure::Unsupported)? {
                let key = match_turn(turn, expected.get(ids.len()).ok_or(Failure::Mismatch)?)?;
                if !unique.insert(key.to_owned()) {
                    return Err(Failure::Mismatch);
                }
                ids.push(key.to_owned());
            }
            if page["nextCursor"].is_null() {
                break;
            }
            let next = page["nextCursor"].as_str().ok_or(Failure::Unsupported)?;
            if next.is_empty() || !seen.insert(next.to_owned()) || seen.len() > expected.len() {
                return Err(Failure::Mismatch);
            }
            cursor = Some(next.to_owned());
        }
        if ids.len() != expected.len() {
            return Err(Failure::Mismatch);
        }
        Ok(ids)
    }
}

fn original(session: &str, count: usize, keep: usize) -> Result<&str> {
    if keep == 0 || keep >= count {
        return Err(Failure::Mismatch);
    }
    Agent::Codex
        .raw(session)
        .filter(|raw| valid_id(raw))
        .ok_or(Failure::Mismatch)
}

pub(super) fn verify(
    exe: &Path,
    cwd: &Path,
    session: &str,
    expected: &[(String, String)],
    keep: usize,
    stop: &AtomicBool,
) -> Result<()> {
    let id = original(session, expected.len(), keep)?;
    Client::open(exe, cwd, stop)?
        .inspect(id, cwd, expected)
        .map(drop)
}

pub(super) fn rewind(
    exe: &Path,
    cwd: &Path,
    session: &str,
    expected: &[(String, String)],
    keep: usize,
    stop: &AtomicBool,
    preserve: bool,
) -> Result<String> {
    let id = original(session, expected.len(), keep)?;
    let mut client = Client::open(exe, cwd, stop)?;
    let ids = client.inspect(id, cwd, expected)?;
    let result = (|| {
        let mut params = json!({
            "threadId":id,"excludeTurns":true,"cwd":cwd,"sandbox":"read-only","approvalPolicy":"never",
        });
        if let Some(provider) = &client.provider {
            params["modelProvider"] = json!(provider);
        }
        let reply = if preserve {
            params["lastTurnId"] = json!(ids[keep - 1]);
            client.rpc("thread/fork", params)?
        } else {
            // A fresh stdio app-server knows the rollout, but thread/revert
            // requires the thread to be loaded on this particular connection.
            let resumed = client.rpc("thread/resume", params)?;
            metadata(&resumed["thread"], cwd, id)?;
            if client.inspect(id, cwd, expected)? != ids {
                return Err(Failure::Mismatch);
            }
            client.rpc(
                "thread/revert",
                json!({"threadId":id,"beforeTurnId":ids[keep]}),
            )?
        };
        let thread = &reply["thread"];
        let target = thread["id"]
            .as_str()
            .filter(|s| valid_id(s))
            .ok_or(Failure::Uncertain)?;
        if (preserve && (target == id || thread["forkedFromId"] != id))
            || (!preserve && target != id)
        {
            return Err(Failure::Uncertain);
        }
        // Never retry a mutation after losing a reply. Verify the exact
        // retained IDs and full visible history on the target before success.
        if client.inspect(target, cwd, &expected[..keep])? != ids[..keep] {
            return Err(Failure::Uncertain);
        }
        Ok(Agent::Codex.key(target))
    })();
    result.map_err(|e| {
        if client.submitted {
            Failure::Uncertain
        } else {
            e
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, path::PathBuf};

    #[test]
    fn rejects_foreign_threads_wrong_directories_and_busy_or_partial_history() {
        let id = "12345678-abcd-1234-1234-123456789abc";
        let cwd = Path::new("test");
        assert!(original(&Agent::Claude.key(id), 2, 1).is_err());
        assert!(original(&Agent::Codex.key(id), 2, 2).is_err());
        assert!(original(&Agent::Codex.key(id), 2, 0).is_err());
        let mut thread =
            json!({"id":id,"cwd":cwd,"historyMode":"paginated","status":{"type":"idle"}});
        assert!(metadata(&thread, cwd, id).is_ok());
        assert_eq!(
            metadata(&thread, Path::new("other"), id),
            Err(Failure::Mismatch)
        );
        thread["status"]["type"] = json!("active");
        assert_eq!(metadata(&thread, cwd, id), Err(Failure::Mismatch));
        thread["historyMode"] = json!("legacy");
        assert_eq!(metadata(&thread, cwd, id), Err(Failure::Unsupported));
        let mut turn = json!({"id":"one","status":"completed","itemsView":"full","items":[
            {"type":"userMessage","content":[{"type":"text","text":"question"},{"type":"localImage","path":"ignored.png"}]},
            {"type":"agentMessage","text":"first"},{"type":"commandExecution"},
            {"type":"agentMessage","text":"second"}
        ]});
        let expected = ("question\n🖼".to_owned(), "first\n\nsecond".to_owned());
        assert_eq!(match_turn(&turn, &expected), Ok("one"));
        assert_eq!(
            match_turn(&turn, &(expected.0.clone(), "first".into())),
            Err(Failure::Mismatch)
        );
        turn["itemsView"] = json!("summary");
        assert_eq!(match_turn(&turn, &expected), Err(Failure::Unsupported));
    }

    #[test]
    #[ignore = "requires scripts/test-agents.py isolated Codex loopback"]
    fn codex_rewind_loopback() {
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        assert_eq!(env::var("TEST_AGENT").as_deref(), Ok("codex"));
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        let home = PathBuf::from(env::var_os("CODEX_HOME").unwrap());
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        assert!(cwd.join(".deckiyo-loopback").is_file());
        assert_eq!(home, cwd.parent().unwrap().join("CODEX_HOME"));
        assert!(home.is_absolute() && !home.is_symlink());
        let expected = vec![
            ("local-test-0".to_owned(), "local-ok".to_owned()),
            ("local-test-1".to_owned(), "local-ok".to_owned()),
        ];
        let mut candidates = vec![];
        crate::agents::history::visit(
            &home.join("sessions"),
            Agent::Codex,
            4,
            &mut |id, path, meta| {
                if let Some(chat) =
                    crate::agents::history::parse(Agent::Codex, id, path, meta, false)
                    && identity(&chat.cwd) == identity(&cwd)
                    && chat.turns.len() == expected.len()
                    && chat
                        .turns
                        .iter()
                        .zip(&expected)
                        .all(|(t, (q, a))| &t.prompt == q && t.answer.trim() == a)
                {
                    candidates.push(Agent::Codex.key(id));
                }
            },
        );
        assert_eq!(candidates.len(), 1);
        let session = &candidates[0];
        let stop = AtomicBool::new(false);
        let mut changed = expected.clone();
        changed[1].0.push('!');
        assert_eq!(
            rewind(&exe, &cwd, session, &changed, 1, &stop, false),
            Err(Failure::Mismatch)
        );
        verify(&exe, &cwd, session, &expected, 1, &stop).unwrap();
        let fork = rewind(&exe, &cwd, session, &expected, 1, &stop, true).unwrap();
        assert_ne!(&fork, session);
        let mut client = Client::open(&exe, &cwd, &stop).unwrap();
        let key = Agent::Codex.raw(&fork).unwrap();
        assert_eq!(client.inspect(key, &cwd, &expected[..1]).unwrap().len(), 1);
        drop(client);
        assert_eq!(
            &rewind(&exe, &cwd, session, &expected, 1, &stop, false).unwrap(),
            session
        );
        let mut client = Client::open(&exe, &cwd, &stop).unwrap();
        let key = Agent::Codex.raw(session).unwrap();
        assert_eq!(client.inspect(key, &cwd, &expected[..1]).unwrap().len(), 1);
        drop(client);
        // Deckiyo also imports from disk, including the earlier rollout that
        // Codex retains after a revert. Neither the index nor detail pass
        // may reintroduce the discarded second turn.
        let mut imported = HashSet::new();
        crate::agents::history::visit_indexed(
            &home.join("sessions"),
            Agent::Codex,
            4,
            &mut |id, path, meta, index| {
                let key = Agent::Codex.key(id);
                if key != *session && key != fork {
                    return;
                }
                assert!(imported.insert(key));
                for details in [false, true] {
                    let chat = crate::agents::history::parse_indexed(
                        Agent::Codex,
                        id,
                        path,
                        meta,
                        details,
                        if details { None } else { index },
                    )
                    .expect("incomplete inherited rollout");
                    assert_eq!(chat.turns.len(), 1);
                    assert_eq!(chat.turns[0].prompt, expected[0].0);
                    assert_eq!(chat.turns[0].answer.trim(), expected[0].1);
                }
            },
        );
        assert_eq!(imported.len(), 2);
    }
}
