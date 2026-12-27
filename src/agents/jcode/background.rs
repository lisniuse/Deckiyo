//! Jcode gates whole tools. Never grant bg (which can cancel/clean up) for
//! a read-only query. Project only the current chat's reported IDs and states.
use super::*;
use crate::{
    activity::Status,
    state::{Chat, Turn},
};
use serde_json::Value as V;
use std::fs;

const TITLE: &str = "Managing background tasks";
const DENIED: &str = "Tool 'bg' is not allowed";

pub(crate) fn denied(error: &str) -> bool {
    error == DENIED
        || [Lang::En, Lang::Zh].iter().any(|lang| {
            error
                .strip_prefix(lang.t("agent_request_failed"))
                .and_then(|s| s.strip_prefix('\n'))
                == Some(DENIED)
        })
}

pub(crate) fn reported(chat: &Chat) -> Vec<(String, Status)> {
    let mut rows = Vec::new();
    for tool in chat
        .turns
        .iter()
        .rev()
        .filter(|t| !t.trace.inherited)
        .flat_map(|t| t.activity.tools.iter().rev())
    {
        let Some(id) = tool.background_id() else {
            continue;
        };
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || rows.iter().any(|(key, _)| key == id)
        {
            continue;
        }
        rows.push((id.to_owned(), tool.status));
        if rows.len() == 32 {
            break;
        }
    }
    rows
}

fn regular_json(path: &Path, max: u64) -> Option<V> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > max {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn receipt(dir: &Path, session: &str, id: &str) -> Option<Status> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !m.is_symlink()) {
        return None;
    }
    let row = regular_json(&dir.join(format!("{id}.status.json")), 256 * 1024)?;
    if row["session_id"] != session || row["task_id"] != id {
        return None;
    }
    Some(match row["status"].as_str()? {
        "completed" => Status::Success,
        "failed" => Status::Failed,
        "superseded" | "cancelled" => Status::Stopped,
        "running" => Status::Running,
        _ => Status::Unknown,
    })
}

pub(in crate::agents) fn guidance(cx: &Context<'_>) -> String {
    let l = cx.lang();
    if cx.mode() == Mode::Chat {
        return l.t("jc_no_tools_guide").into();
    }
    let dir = env::temp_dir().join("jcode-bg-tasks");
    let session = cx.session().ok().flatten();
    let rows: BTreeMap<_, _> = cx
        .launch
        .profile
        .jcode_tasks
        .iter()
        .map(|(id, last)| {
            let status = session.and_then(|s| receipt(&dir, s, id)).unwrap_or(*last);
            (id, status)
        })
        .collect();
    l.t("jc_bg_guide")
        .replace("{tasks}", &serde_json::json!(rows).to_string())
}

fn is_bg(title: &str) -> bool {
    matches!(title, TITLE | "bg" | "functions.bg")
}
fn list_only(v: &V) -> bool {
    v["action"] == "list"
        && v.as_object().is_some_and(|map| {
            map.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "action" | "intent" | "session_only" | "status_filter"
                )
            })
        })
}
fn valid_session(session: &str) -> bool {
    !session.is_empty()
        && session.len() <= 200
        && session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn transcript(home: &Path, session: &str) -> Option<V> {
    if !valid_session(session) {
        return None;
    }
    let path = home.join("sessions").join(format!("{session}.json"));
    let data = regular_json(&path, 128 * 1024 * 1024)?;
    (data["id"] == session).then_some(data)
}
fn text(m: &V) -> Option<&str> {
    let mut blocks = m["content"]
        .as_array()?
        .iter()
        .filter(|b| b["type"] != "reasoning");
    let b = blocks.next()?;
    if b["type"] != "text" || blocks.next().is_some() {
        return None;
    }
    b["text"].as_str()
}
// A user may paste the same text. Only a native system-role follow-up
// directly after a text reply, followed by one list call, qualifies.
fn followup(messages: &[V]) -> Option<&str> {
    let [reply, note, call] = messages else {
        return None;
    };
    if reply["role"] != "assistant"
        || text(reply)?.trim().is_empty()
        || note["role"] != "user"
        || note["display_role"] != "system"
        || !text(note)?.starts_with("Sync wait: ")
        || !text(note)?.contains("went to waiting on tools.")
        || call["role"] != "assistant"
    {
        return None;
    }
    let mut blocks = call["content"]
        .as_array()?
        .iter()
        .filter(|b| b["type"] != "reasoning");
    let b = blocks.next()?;
    if blocks.next().is_some()
        || b["type"] != "tool_use"
        || b["name"] != "bg"
        || !list_only(&b["input"])
    {
        return None;
    }
    b["id"].as_str().filter(|id| !id.is_empty())
}
pub(crate) fn restore(chat: &mut Chat) {
    if let Some(home) = history::home(Agent::Jcode) {
        restore_from(chat, &home)
    }
}
fn restore_from(chat: &mut Chat, home: &Path) {
    let Some(session) = chat.session.as_deref().and_then(|s| Agent::Jcode.raw(s)) else {
        return;
    };
    let mut source = None;
    for turn in chat.turns.iter_mut().filter(|t| denied(&t.error)) {
        let Some(tool) = turn.activity.tools.last_mut().filter(|tool| {
            is_bg(&tool.name) && matches!(tool.status, Status::Unknown | Status::Denied)
        }) else {
            continue;
        };
        tool.status = Status::Denied;
        if !matches!(turn.mode, Mode::Read | Mode::Edit) || turn.answer.trim().is_empty() {
            continue;
        }
        let Some(data) = source.get_or_insert_with(|| transcript(home, session)) else {
            continue;
        };
        if confirmed(data, turn) {
            turn.trace.jcode_bg_warning = std::mem::take(&mut turn.error);
            turn.activity.process_open = false;
            turn.save_calls(Agent::Jcode);
        }
    }
}
fn matches_prompt(prompt: &str, expected: &str) -> bool {
    prompt == expected
        || prompt.starts_with("<deckiyo-instructions>")
            && prompt
                .split_once("</deckiyo-instructions>\n\n")
                .is_some_and(|(_, p)| p == expected)
}
fn confirmed(data: &V, t: &Turn) -> bool {
    data["messages"].as_array().is_some_and(|messages| {
        let mut prompts = messages.iter().enumerate().filter(|(_, user)| {
            user["role"] == "user"
                && user["display_role"].is_null()
                && text(user).is_some_and(|prompt| matches_prompt(prompt, &t.prompt))
        });
        // Older caches have no tool IDs. An ambiguous repeated prompt must
        // not turn an unrelated failure into a warning.
        let Some((index, _)) = prompts.next() else {
            return false;
        };
        prompts.next().is_none()
            && messages.get(index + 1..index + 4).is_some_and(|window| {
                text(&window[0]) == Some(t.answer.as_str()) && followup(window).is_some()
            })
    })
}

// The daemon can send the RPC error before atomically replacing its
// transcript. Wait only on the transport thread and never retry the turn.
fn persisted_followup(c: &Context<'_>, session: &str, id: &str) -> bool {
    let home = if c.req.temporary {
        Some(c.req.cwd.join(".jcode-private"))
    } else {
        history::home(Agent::Jcode)
    };
    let Some(home) = home else { return false };
    if !valid_session(session) {
        return false;
    }
    let file = home.join("sessions").join(format!("{session}.json"));
    let mut seen = None;
    for delay in [0, 20, 40, 80, 120, 160, 200] {
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if c.stop.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let Ok(meta) = file.symlink_metadata() else {
            continue;
        };
        let revision = (meta.len(), meta.modified().ok());
        if seen == Some(revision) {
            continue;
        }
        let Some(data) = transcript(&home, session) else {
            continue;
        };
        seen = Some(revision);
        let Some(messages) = data["messages"].as_array() else {
            return false;
        };
        if let [user, tail @ ..] = &messages[messages.len().saturating_sub(4)..]
            && user["role"] == "user"
            && user["display_role"].is_null()
            && text(user).is_some_and(|prompt| matches_prompt(prompt, &c.req.prompt))
            && followup(tail) == Some(id)
        {
            return true;
        }
    }
    false
}

#[derive(Default)]
pub(in crate::agents) struct Monitor {
    answered: bool,
    sync_wait: bool,
    pending: Option<String>,
    list: Option<bool>,
}
impl Monitor {
    pub(in crate::agents) fn observe(&mut self, u: &V) {
        match u["sessionUpdate"].as_str() {
            Some("notice") => {
                let title = u["title"].as_str().unwrap_or_default();
                let body = u["description"].as_str().unwrap_or_default();
                self.sync_wait = self.answered
                    && title == "Runtime"
                    && crate::background::jcode(title, body)
                        .is_some_and(|t| t.background_id() == Some("runtime:wait"));
            }
            Some("agent_message_chunk") => {
                let text = u["content"]["text"].as_str().unwrap_or_default();
                if text.trim().is_empty() {
                    return;
                }
                if let Some((_, len)) = crate::background::legacy(text.trim_start())
                    && text.trim_start()[len..].trim().is_empty()
                {
                    // Text can quote an old notice. Require the transcript
                    // for this legacy format, never infer system origin.
                    self.sync_wait = false;
                } else {
                    self.answered = true;
                    self.sync_wait = false;
                    self.pending = None;
                }
            }
            Some("tool_call" | "tool_call_update") => {
                let Some(id) = u["toolCallId"].as_str().filter(|s| !s.is_empty()) else {
                    return;
                };
                if self.pending.as_deref() != Some(id) {
                    if self.pending.take().is_some() {
                        self.answered = false;
                        self.sync_wait = false;
                    }
                    self.list = None;
                    if !u["title"].as_str().is_some_and(is_bg) {
                        self.sync_wait = false;
                        self.answered = false;
                        return;
                    }
                    self.pending = Some(id.into());
                }
                if !u["rawInput"].is_null() {
                    self.list = Some(list_only(&u["rawInput"]))
                }
                if matches!(
                    u["status"].as_str(),
                    Some("completed" | "cancelled" | "failed")
                ) {
                    self.pending = None;
                    self.sync_wait = false;
                    self.answered = false;
                }
            }
            _ => {}
        }
    }
    pub(in crate::agents) fn handle(&self, c: &Context<'_>, session: &str, message: &str) -> bool {
        if message != DENIED {
            return false;
        }
        let Some(id) = self.pending.as_deref() else {
            return false;
        };
        transport::tool(
            c,
            id,
            TITLE,
            &V::Null,
            &V::String(message.to_string()),
            Status::Denied,
        );
        if !matches!(c.mode(), Mode::Read | Mode::Edit)
            || !self.answered
            || self.list == Some(false)
        {
            return false;
        }
        // Some Jcode builds only persist the nudge in the session, without
        // sending an ACP notice. Match the exact live call ID in that case.
        let auxiliary =
            self.sync_wait && self.list == Some(true) || persisted_followup(c, session, id);
        if auxiliary {
            c.emit(crate::studio::Signal::JcodeBackgroundWarning(message.into()).event());
        }
        auxiliary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Chat {
        serde_json::from_value(
            json!({"title":"example","cwd":"workspace","session":Agent::Jcode.key("fixture"),
    "agent":"jcode","turns":[] }),
        )
        .unwrap()
    }
    #[test]
    fn status_projection_is_session_scoped_and_excludes_system_events() {
        let home = tempfile::tempdir().unwrap();
        let mut c = fixture();
        let mut t = Turn::default();
        for id in ["abc", "runtime:wait", "runtime:todo", "xyz", "abc"] {
            t.activity.append(
                crate::background::task(id, "private command", Status::Success, "private output")
                    .unwrap(),
            );
        }
        c.turns.push(t);
        let rows = reported(&c);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|(id, _)| id == "abc" || id == "xyz"));
        let path = home.path().join("abc.status.json");
        fs::write(&path,json!({"task_id":"abc","session_id":"fixture","status":"completed","output":"private output"}).to_string()).unwrap();
        assert_eq!(
            receipt(home.path(), "fixture", "abc"),
            Some(Status::Success)
        );
        assert_eq!(receipt(home.path(), "other", "abc"), None);
        fs::write(
            &path,
            json!({"task_id":"other","session_id":"fixture","status":"completed"}).to_string(),
        )
        .unwrap();
        assert_eq!(receipt(home.path(), "fixture", "abc"), None);
    }
    #[test]
    fn repair_only_verified_runtime_list_after_a_matching_reply() {
        let home = tempfile::tempdir().unwrap();
        let sessions = home.path().join("sessions");
        fs::create_dir(&sessions).unwrap();
        let mut data = json!({"id":"fixture","messages":[
         {"role":"user","content":[{"type":"text","text":"Model?"}]},
         {"role":"assistant","content":[{"type":"text","text":"Example."}]},
         {"role":"user","display_role":"system","content":[{"type":"text","text":"Sync wait: 95% of recent working time (9m of 9m) went to waiting on tools."}]},
         {"role":"assistant","content":[{"type":"tool_use","name":"bg","input":{"action":"list","intent":"Check tasks"},"id":"test"}]}
        ]});
        let mut t = Turn {
            error: format!("{}\n{DENIED}", Lang::Zh.t("agent_request_failed")),
            prompt: "Model?".into(),
            answer: "Example.".into(),
            mode: Mode::Read,
            ..Default::default()
        };
        t.activity.text(&mut String::new(), &t.answer);
        t.activity.append(crate::activity::Tool {
            name: TITLE.into(),
            status: Status::Unknown,
            ..Default::default()
        });
        t.save_calls(Agent::Jcode);
        let mut c = fixture();
        c.turns.push(t);
        let path = sessions.join("fixture.json");
        for action in ["cancel", "cleanup", "delivery", "wait", "output", "start"] {
            data["messages"][3]["content"][0]["input"]["action"] = json!(action);
            assert!(!confirmed(&data, &c.turns[0]));
        }
        data["messages"][3]["content"][0]["input"]["action"] = json!("list");
        data["messages"][2]["display_role"] = json!("user");
        assert!(!confirmed(&data, &c.turns[0]));
        data["messages"][2]["display_role"] = json!("system");
        fs::write(&path, data.to_string()).unwrap();
        restore_from(&mut c, home.path());
        assert!(!crate::studio::inbox::failed(&c));
        let t = &c.turns[0];
        assert!(t.error.is_empty());
        assert!(denied(&t.trace.jcode_bg_warning));
        assert_eq!(t.answer, "Example.");
        assert_eq!(t.activity.tools[0].status, Status::Denied);
        assert_eq!(fs::read_to_string(path).unwrap(), data.to_string());
        let mut saved: Turn = serde_json::from_value(serde_json::to_value(t).unwrap()).unwrap();
        saved.restore_calls(Agent::Jcode);
        assert_eq!(saved.activity.tools[0].status, Status::Denied);
        assert!(denied(&saved.trace.jcode_bg_warning));
    }
}

#[test]
#[ignore = "Uses the isolated Jcode CLI and loopback model in scripts/test-agents.py"]
fn sync_wait_loopback() {
    use serde_json::json;
    use std::time::{Duration, Instant};
    assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
    let home = history::home(Agent::Jcode).unwrap();
    let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
    assert_eq!(home.parent(), cwd.parent());
    assert!(cwd.join(".deckiyo-loopback").is_file());
    let mut app = Deck::new();
    app.data.cwd = cwd.clone();
    app.data
        .agents
        .paths
        .insert(Agent::Jcode, env::var_os("TEST_AGENT_EXE").unwrap().into());
    app.select_agent(Agent::Jcode);
    app.choose_agent_model("claude-opus-4-6".into(), "anthropic-api".into());
    let send = |app: &mut Deck, prompt: &str| {
        app.draft = prompt.into();
        assert_eq!(app.mode(), Mode::Read);
        app.send();
        assert!(app.any_running(), "{}", app.notice);
        let start = Instant::now();
        while app.any_running() {
            app.poll();
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(12));
        }
    };
    send(&mut app, "bg-fixture-first");
    let chat = &app.data.chats[0];
    assert!(chat.turns[0].error.is_empty(), "{}", chat.turns[0].error);
    let id = Agent::Jcode.raw(chat.session.as_deref().unwrap()).unwrap();
    let file = home.join("sessions").join(format!("{id}.json"));
    assert_eq!(
        file.canonicalize().unwrap().parent(),
        Some(home.join("sessions").canonicalize().unwrap().as_path())
    );
    // Simulate an earlier slow tool in a disposable history, without
    // executing a command or making a test sleep for a minute.
    let mut data = transcript(&home, id).unwrap();
    let messages = data["messages"].as_array_mut().unwrap();
    let earlier = (chrono::Utc::now() - chrono::Duration::seconds(72)).to_rfc3339();
    for msg in messages.iter_mut() {
        msg["timestamp"] = json!(earlier);
    }
    messages.push(json!({"role":"assistant","id":"fixture-call","timestamp":earlier,"content":[{"type":"tool_use","name":"wait","id":"wait-call","input":{}}]}));
    messages.push(json!({"role":"user","id":"fixture-result","timestamp":chrono::Utc::now().to_rfc3339(),"tool_duration_ms":71000,"content":[{"type":"tool_result","tool_use_id":"wait-call","content":"finished"}]}));
    fs::write(&file, data.to_string()).unwrap();
    // Some releases queue a Sync wait nudge at the end of this turn.
    // Jcode 1.0.3 has no such event. In that case require an actual failed
    // bg call on the next turn rather than treating it as a harmless nudge.
    send(&mut app, "bg-fixture-slow");
    let slow = app.data.chats[0].turns.last().unwrap();
    assert!(slow.error.is_empty(), "{}", slow.error);
    assert_eq!(slow.answer.trim(), "local-ok");
    let nudged = slow
        .activity
        .tools
        .iter()
        .any(|tool| tool.background_id() == Some("runtime:wait"));
    if nudged {
        send(&mut app, "bg-fixture-question");
    } else {
        assert!(slow.activity.tools.is_empty());
        assert!(slow.trace.jcode_bg_warning.is_empty());
        send(&mut app, "bg-fixture-direct");
    }
    let t = app.data.chats[0].turns.last().unwrap();
    if nudged {
        assert_eq!(t.answer.trim(), "local-ok", "{}", t.error);
        assert!(t.error.is_empty(), "{}", t.error);
        assert!(
            denied(&t.trace.jcode_bg_warning),
            "missing warning, tools: {:?}",
            t.tools
        );
        assert!(t.completed_ms.is_some());
    } else {
        assert!(
            denied(&t.error),
            "unexpected direct call: {:?} {:?}",
            t.error,
            t.activity.tools
        );
        assert!(t.trace.jcode_bg_warning.is_empty());
    }
    assert!(
        t.activity
            .tools
            .iter()
            .any(|tool| is_bg(&tool.name) && tool.status == Status::Denied)
    );
    send(&mut app, "bg-fixture-next");
    let t = app.data.chats[0].turns.last().unwrap();
    assert!(t.error.is_empty(), "{}", t.error);
    assert_eq!(t.answer.trim(), "local-ok");
    assert!(t.trace.jcode_bg_warning.is_empty());
}
