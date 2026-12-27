//! Read-only ACP history. Listing never creates a session. Loading never
//! submits a prompt, grants permissions or advertises editor file access.
use super::*;
use crate::{
    activity::{Status, Tool, pretty},
    state::{Chat, Live, Turn},
};
use std::sync::mpsc;

#[derive(Default)]
struct Replay {
    turns: Vec<Turn>,
    opencode: bool,
    user_chunk: bool,
    message_id: String,
}
impl Replay {
    fn update(&mut self, u: &V) {
        let content = &u["content"];
        let kind = s(u, "sessionUpdate");
        if kind == "user_message_chunk" {
            let id = s(u, "messageId");
            if !self.user_chunk || !id.is_empty() && id != self.message_id {
                self.turns.push(Turn {
                    imported: true,
                    ..Default::default()
                });
            }
            self.user_chunk = true;
            self.message_id = id.into();
            let t = self.turns.last_mut().unwrap();
            if content["type"] == "image" {
                t.prompt.push('🖼');
            } else if content["type"] == "text" {
                t.prompt.push_str(s(content, "text"));
            }
            return;
        }
        let Some(t) = self.turns.last_mut() else {
            return;
        };
        match kind {
            "agent_message_chunk" => {
                self.user_chunk = false;
                t.activity.text(&mut t.answer, s(content, "text"));
            }
            "agent_thought_chunk" => {
                self.user_chunk = false;
                t.activity.think(s(content, "text"));
            }
            "tool_call" | "tool_call_update" => {
                self.user_chunk = false;
                let id = s(u, "toolCallId");
                if id.is_empty() {
                    return;
                }
                let pos = t.activity.tools.iter().position(|call| call.id == id);
                let i = pos.unwrap_or_else(|| {
                    let name = u["name"]
                        .as_str()
                        .or_else(|| u["title"].as_str())
                        .or_else(|| u["kind"].as_str())
                        .unwrap_or("tool");
                    t.tools.push(name.into());
                    t.activity.append(Tool {
                        id: id.into(),
                        name: name.into(),
                        ..Default::default()
                    });
                    t.activity.tools.len() - 1
                });
                let tool = &mut t.activity.tools[i];
                if !u["rawInput"].is_null() {
                    tool.input = crate::short(&pretty(u["rawInput"].clone()), 16000)
                }
                tool.status = match s(u, "status") {
                    "completed" => Status::Success,
                    "failed" => Status::Failed,
                    "cancelled" => Status::Stopped,
                    _ => tool.status,
                };
                if let Some(v) = [&u["rawOutput"]["output"], &u["rawOutput"], content]
                    .into_iter()
                    .find(|v| !v.is_null())
                {
                    tool.output = crate::short(&pretty(v.clone()), 16000);
                }
                if self.opencode
                    && let Some(task) = super::shell(u)
                {
                    t.activity.append(task);
                }
            }
            _ => {}
        }
    }
    fn finish(mut self) -> Vec<Turn> {
        for t in &mut self.turns {
            if t.prompt.starts_with("<deckiyo-instructions>")
                && let Some((_, p)) = t.prompt.split_once("</deckiyo-instructions>\n\n")
            {
                t.prompt = p.to_string();
            }
            t.activity.finish(false);
        }
        self.turns.retain(|t| !t.prompt.trim().is_empty());
        self.turns
    }
}

#[derive(Clone, Copy)]
struct Discovery<'a> {
    dir: &'a Path,
    model: &'a str,
    provider: &'a str,
}

struct Reader<'a> {
    id: Option<&'a str>,
    discovery: Option<Discovery<'a>>,
    pages: usize,
    result: &'a mut Vec<Chat>,
    replay: Replay,
}
fn summary(agent: Agent, row: &V) -> Option<Chat> {
    let id = s(row, "sessionId");
    let key = agent.key(id);
    agent.raw(&key)?;
    let cwd = PathBuf::from(s(row, "cwd"));
    if !cwd.is_absolute() || !row["parentId"].is_null() {
        return None;
    }
    let stamp = chrono::DateTime::parse_from_rfc3339(s(row, "updatedAt"))
        .ok()
        .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
        .unwrap_or(0);
    let title = s(row, "title").trim();
    Some(Chat {
        agent,
        title: crate::short(if title.is_empty() { id } else { title }, 140),
        stamp,
        cwd,
        session: Some(key),
        provider: String::new(),
        local_pin: false,
        external: true,
        turns: vec![],
        live: Live {
            needs_details: true,
            ..Default::default()
        },
    })
}
impl Protocol for Reader<'_> {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        super::configure(cmd, c.launch.agent, Mode::Read);
        if let Some(query) = self.discovery {
            super::isolate(cmd, c.launch.agent, query.dir);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        ch.rpc(1,"initialize",json!({"protocolVersion":1,"clientCapabilities":super::client_capabilities(ch.cx.launch.agent),"clientInfo":{"name":"Deckiyo","version":env!("CARGO_PKG_VERSION")}}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let p = &v["params"];
        let r = &v["result"];
        if !v["method"].is_null() {
            if let Some(id) = self.id
                && let Some((child, text, task)) = super::child_update(ch.cx.launch.agent, id, v)
                && let Some(t) = self.replay.turns.last_mut()
            {
                if let Some(task) = task {
                    t.activity.append(task)
                }
                t.trace.child(child, text);
                if v["id"].is_null() {
                    return Ok(());
                }
            }
            if v["method"] == "session/update"
                && self.id == p["sessionId"].as_str()
                && self.id.is_some()
            {
                self.replay.update(&p["update"]);
            }
            if !v["id"].is_null() {
                return ch.unsupported(v);
            }
            return Ok(());
        }
        match v["id"].as_u64() {
            Some(1) => {
                if r["protocolVersion"] != 1 {
                    return Err(ch.error());
                }
                if self.discovery.is_some() {
                    return ch.rpc(
                        2,
                        "session/new",
                        json!({"cwd":ch.cx.req.cwd,"mcpServers":[]}),
                    );
                }
                if let Some(id) = self.id {
                    if r["agentCapabilities"]["loadSession"] != true {
                        return Err(ch.error());
                    }
                    ch.rpc(
                        2,
                        "session/load",
                        json!({"sessionId":id,"cwd":ch.cx.req.cwd,"mcpServers":[]}),
                    )
                } else {
                    ch.rpc(2, "session/list", json!({}))
                }
            }
            Some(2 | 3) if self.discovery.is_some() => {
                let model = self.discovery.unwrap().model;
                if v["id"] == 2 {
                    let item = summary(
                        ch.cx.launch.agent,
                        &json!({"sessionId":r["sessionId"],"cwd":ch.cx.req.cwd}),
                    )
                    .ok_or_else(|| ch.error())?;
                    self.result.push(item);
                }
                let Some(chat) = self.result.last_mut() else {
                    return Err(ch.error());
                };
                let caps = &mut chat.live.acp;
                caps.update(r);
                let (model, _) = caps.resolve_model(ch.cx.launch.agent, model);
                if v["id"] == 2
                    && !model.is_empty()
                    && model != caps.model
                    && caps.models.iter().any(|id| id == model)
                    && let Some(option) = r["configOptions"]
                        .as_array()
                        .and_then(|items| items.iter().find(|o| o["category"] == "model"))
                {
                    return ch.rpc(
                        3,
                        "session/set_config_option",
                        json!({"sessionId":r["sessionId"],"configId":option["id"],"value":model}),
                    );
                }
                ch.done = true;
                Ok(())
            }
            Some(2) if self.id.is_some() => {
                if r["sessionId"]
                    .as_str()
                    .is_some_and(|id| Some(id) != self.id)
                {
                    return Err(ch.error());
                }
                let mut item = summary(
                    ch.cx.launch.agent,
                    &json!({"sessionId":self.id,"cwd":ch.cx.req.cwd}),
                )
                .ok_or_else(|| ch.error())?;
                item.turns = std::mem::take(&mut self.replay).finish();
                item.live.acp.update(r);
                item.live.acp.load_session = Some(true);
                item.live.needs_details = false;
                self.result.push(item);
                ch.done = true;
                Ok(())
            }
            Some(2) => {
                let rows = r["sessions"].as_array().ok_or_else(|| ch.error())?;
                self.result.extend(
                    rows.iter()
                        .filter_map(|row| summary(ch.cx.launch.agent, row)),
                );
                self.pages += 1;
                if let Some(cursor) = r["nextCursor"].as_str().filter(|s| !s.is_empty()) {
                    if self.pages >= 128 || rows.is_empty() {
                        return Err(ch.error());
                    }
                    return ch.rpc(2, "session/list", json!({"cursor":cursor}));
                }
                ch.done = true;
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn reply(&mut self, _: &mut Channel<'_>, _: &V, _: &[V]) -> Result<(), String> {
        unreachable!()
    }
    fn cancel(&self) -> Option<V> {
        None
    }
}

fn read(
    agent: Agent,
    exe: &Path,
    cwd: &Path,
    id: Option<&str>,
    discovery: Option<Discovery<'_>>,
) -> Option<Vec<Chat>> {
    let jcode = agent == Agent::Jcode
        && id.is_none()
        && discovery.is_some_and(|q| !q.provider.is_empty() && cwd == q.dir);
    if !(agent.builtin_acp() || jcode) || !agent.valid_path(exe) {
        return None;
    }
    let launch = Launch {
        agent,
        profile: Default::default(),
        args: vec![],
        images: vec![],
        acp_mode: None,
    };
    let req = Request {
        exe: exe.into(),
        cwd: cwd.into(),
        lang: Lang::En,
        model: discovery.map_or("", |q| q.model).into(),
        prompt: String::new(),
        provider: discovery.map_or("", |q| q.provider).into(),
        session: None,
        effort: None,
        temporary: jcode,
        extra_dirs: vec![],
        mode: if jcode { Mode::Chat } else { Mode::Read },
    };
    let (tx, _) = mpsc::channel();
    let (_reply, input) = mpsc::channel();
    let stop = AtomicBool::new(false);
    let cx = Context {
        req: &req,
        launch: &launch,
        stop: &stop,
        capture: None,
        tx: &tx,
        input: &input,
        wake: None,
    };
    let mut chats = vec![];
    Channel::run(
        cx,
        Reader {
            id,
            discovery,
            pages: 0,
            result: &mut chats,
            replay: Replay {
                opencode: agent == Agent::OpenCode,
                ..Default::default()
            },
        },
    )
    .ok()?;
    Some(chats)
}
// A first-turn model query must never create a row in the normal CLI history.
pub(in crate::agents) fn options(
    agent: Agent,
    exe: &Path,
    cwd: &Path,
    model: &str,
    provider: &str,
) -> Option<Capabilities> {
    let tmp = tempfile::Builder::new()
        .prefix("deckiyo-options-")
        .tempdir()
        .ok()?;
    // Jcode 1.0.3 reports effort only through ACP. Scope its private daemon,
    // provider projection and session to an empty disposable working directory.
    let query = Discovery {
        dir: tmp.path(),
        model,
        provider,
    };
    let root = if matches!(agent, Agent::Muse | Agent::Jcode) {
        tmp.path()
    } else {
        cwd
    };
    let mut result = read(agent, exe, root, None, Some(query))?;
    Some(result.pop()?.live.acp)
}
pub(crate) fn list(agent: Agent, exe: &Path) -> Option<Vec<Chat>> {
    let dir = tempfile::tempdir().ok()?;
    read(agent, exe, dir.path(), None, None)
}
pub(crate) fn load(agent: Agent, exe: &Path, cwd: &Path, key: &str) -> Option<Chat> {
    read(agent, exe, cwd, Some(agent.raw(key)?), None)?.pop()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loading_and_failed_replay_name_the_backend_and_preserve_the_draft() {
        use crate::i18n::Lang;
        for a in [Agent::Antigravity, Agent::OpenCode, Agent::Muse] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = Deck::new();
            app.data
                .agents
                .paths
                .insert(a, std::env::current_exe().unwrap());
            let mut chat = summary(a, &json!({"sessionId":"fixture","cwd":dir.path()})).unwrap();
            chat.live.revision = crate::history::Revision::from(
                &std::env::current_exe().unwrap().metadata().unwrap(),
            );
            app.data.chats.push(chat);
            app.switch(Some(0));
            app.draft = "keep this".into();
            for lang in [Lang::Zh, Lang::En] {
                app.data.lang = lang;
                app.send();
                assert_eq!(
                    app.notice,
                    lang.t("acp_history_loading").replace("{agent}", a.name())
                );
                assert!(app.notice.contains(a.name()));
                assert!(!app.notice.contains("CodeWhale"));
                assert_eq!(app.draft, "keep this");
                assert!(!app.any_running());
            }
            let chat = &mut app.data.chats[0];
            chat.live.needs_details = false;
            assert!(chat.history_notice(Lang::En, false).is_none());
            chat.live.revision = None;
            assert!(chat.history_notice(Lang::En, true).unwrap().loading);
            app.send();
            assert_eq!(app.draft, "keep this");
            assert!(!app.any_running());
            assert_eq!(
                app.notice,
                Lang::En.t("acp_history_error").replace("{agent}", a.name())
            );
            assert!(app.agents.pending_origin.is_none());
        }
    }
    #[test]
    fn imported_tools_are_attached_to_their_chat_without_authorizing_file_access() {
        let mut replay = Replay::default();
        replay.update(&json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"<deckiyo-instructions>\ninternal\n</deckiyo-instructions>\n\nTask"}}));
        replay.update(&json!({"sessionUpdate":"tool_call","toolCallId":"id1","name":"read","rawInput":{"path":"photo.png"}}));
        replay.update(&json!({"sessionUpdate":"tool_call_update","toolCallId":"id1","status":"completed","rawOutput":{"output":"ok"}}));
        replay.update(&json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Reply"}}));
        let turns = replay.finish();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].prompt, "Task");
        let t = &turns[0].activity.tools[0];
        assert_eq!(t.status, Status::Success);
        assert!(t.output.contains("ok") && t.presented.is_empty() && t.image.is_none());
        assert_eq!(turns[0].answer, "Reply");
    }

    #[test]
    fn background_receipts_do_not_complete_the_shell_until_exit() {
        let mut replay = Replay {
            opencode: true,
            ..Default::default()
        };
        replay.update(
            &json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Run"}}),
        );
        let mut receipt = json!({"sessionUpdate":"tool_call_update","toolCallId":"launch","status":"completed","rawInput":{"command":"echo test"},"rawOutput":{"metadata":{"shellID":"sh_1","status":"running"}}});
        replay.update(&receipt);
        let tools = &replay.turns[0].activity.tools;
        assert_eq!(tools[0].status, Status::Success);
        assert_eq!(tools[1].status, Status::Running);
        assert_eq!(tools[1].background_id(), Some("sh_1"));
        receipt["rawOutput"]["metadata"] = json!({"shellID":"sh_1","status":"exited","exit":9});
        replay.update(&receipt);
        let turns = replay.finish();
        assert_eq!(turns[0].activity.tools.len(), 2);
        assert_eq!(turns[0].activity.tools[1].status, Status::Failed);
    }

    #[test]
    #[ignore = "Run scripts/test-builtin-acp.py with isolated CLI homes"]
    fn builtin_cli_loopback() {
        use std::time::{Duration, Instant};
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        assert!(cwd.join(".deckiyo-loopback").is_file());
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        let agent = if env::var("TEST_AGENT").unwrap() == "agy" {
            Agent::Antigravity
        } else {
            Agent::OpenCode
        };
        if agent == Agent::Antigravity {
            let mut cmd = crate::engine::command(&exe);
            configure(&mut cmd, agent, Mode::Read);
            assert_eq!(cmd.get_args().next().unwrap(), "acp");
            let (_replies, input) = mpsc::channel();
            let (tx, _) = mpsc::channel();
            let req = Request {
                exe,
                cwd,
                lang: Lang::En,
                model: String::new(),
                prompt: String::new(),
                provider: String::new(),
                session: None,
                effort: None,
                temporary: false,
                extra_dirs: vec![],
                mode: Mode::Read,
            };
            let launch = Launch {
                agent,
                profile: Default::default(),
                args: vec![],
                images: vec![],
                acp_mode: None,
            };
            let stop = AtomicBool::new(false);
            let cx = Context {
                req: &req,
                launch: &launch,
                stop: &stop,
                capture: None,
                tx: &tx,
                input: &input,
                wake: None,
            };
            Channel::run(cx, crate::agents::controls::probe::Handshake).unwrap();
            return;
        }
        assert!(
            env::var("OPENCODE_CONFIG_CONTENT")
                .unwrap()
                .contains("http://127.0.0.1:")
        );
        crate::agents::picker::check_catalog(agent, &exe, &cwd);
        let mut deck = Deck::new();
        deck.data.cwd = cwd.clone();
        deck.data.agents.paths.insert(agent, exe.clone());
        deck.select_agent(agent);
        deck.choose_agent_model("decktest/local-test".into(), String::new());
        let mut session = None;
        for text in ["first-message", "second-message"] {
            deck.draft = text.into();
            deck.send();
            assert!(deck.any_running(), "{}", deck.notice);
            let start = Instant::now();
            while deck.any_running() {
                deck.poll();
                assert!(start.elapsed() < Duration::from_secs(40));
                std::thread::sleep(Duration::from_millis(15));
            }
            let chat = &deck.data.chats[0];
            let t = chat.turns.last().unwrap();
            assert!(t.error.is_empty(), "{}", t.error);
            assert_eq!(t.answer.trim(), "local-answer");
            assert_eq!(chat.live.acp.current, "plan");
            if session.is_some() {
                assert_eq!(session, chat.session);
            }
            session = chat.session.clone();
        }
        let key = session.unwrap();
        let mut library = Deck::new();
        library.data.agents.paths.insert(agent, exe.clone());
        library.data.agents.import.insert(agent);
        library.select_agent(agent);
        library.sync_history();
        let start = Instant::now();
        while library.syncing.is_some() {
            library.poll_history();
            assert!(start.elapsed() < Duration::from_secs(40));
            std::thread::sleep(Duration::from_millis(10));
        }
        let index = library
            .timeline()
            .into_iter()
            .find(|&i| library.data.chats[i].session.as_deref() == Some(&key))
            .expect("listed native session");
        assert!(library.data.chats[index].turns.is_empty());
        library.switch(Some(index));
        while library.data.chats[index].live.needs_details {
            library.poll_history();
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(10));
        }
        let history = &library.data.chats[index];
        assert_eq!(history.turns.len(), 2);
        assert_eq!(history.turns[1].prompt, "second-message");
        assert_eq!(history.turns[1].answer.trim(), "local-answer");
        let prior = library.binding_at(agent, "", &cwd);
        let old = std::fs::read_to_string(cwd.join("opencode.json")).unwrap();
        std::fs::write(
            cwd.join("opencode.json"),
            r#"{"provider":{"test":{"options":{"baseURL":"http://127.0.0.1:2"}}}}"#,
        )
        .unwrap();
        assert_ne!(prior, library.binding_at(agent, "", &cwd));
        assert!(
            library
                .validate_provider_binding(agent, &cwd, &prior)
                .is_err()
        );
        std::fs::write(cwd.join("opencode.json"), old).unwrap();
        let expected = history
            .turns
            .iter()
            .map(|t| (t.prompt.clone(), t.answer.clone()))
            .collect::<Vec<_>>();
        let fork = crate::rewind::opencode::rewind(
            &exe,
            &cwd,
            &key,
            &expected,
            1,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_ne!(key, fork);
        let retained = load(agent, &exe, &cwd, &fork).unwrap();
        assert_eq!(retained.turns.len(), 1);
        assert_eq!(retained.turns[0].prompt, "first-message");
        assert_eq!(load(agent, &exe, &cwd, &key).unwrap().turns.len(), 2);
        let test =
            crate::agents::controls::probe::local_model_check(&exe, agent, "decktest/local-test");
        assert_eq!(test, "route_test_ok");
        let root = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.workspaces = crate::workspaces::Workspaces::recover(root.path(), None);
        app.data.agents.paths.insert(agent, exe.clone());
        app.select_agent(agent);
        app.fresh_workspace(true);
        let private = crate::workspaces::Workspaces::private_store(&app.data.cwd).unwrap();
        app.choose_agent_model("decktest/local-test".into(), String::new());
        app.draft = "temporary-message".into();
        app.send();
        assert!(app.any_running(), "{}", app.notice);
        let start = Instant::now();
        while app.any_running() {
            app.poll();
            assert!(start.elapsed() < Duration::from_secs(35));
            std::thread::sleep(Duration::from_millis(20));
        }
        let private_chat = &app.data.chats[0];
        assert_eq!(
            private_chat.turns[0].answer.trim(),
            "local-answer",
            "{}",
            private_chat.turns[0].error
        );
        assert!(private.join("opencode.db").is_file());
        assert!(
            !list(agent, &exe)
                .unwrap()
                .iter()
                .any(|c| c.session == private_chat.session)
        );
        drop(app);
        assert!(!private.exists());
    }
}
