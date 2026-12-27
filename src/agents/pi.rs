//! Pi runs one JSONL RPC process per turn. Only agent_settled ends a prompt.
use super::{
    transport::{allowed, choices, image, s, tool},
    *,
};
use crate::{activity::Status, studio::Signal};
use serde_json::{Value as V, json};
use std::{process::Command, sync::mpsc};

#[cfg(windows)]
fn npm(path: &Path) -> Option<Command> {
    if !path.is_absolute() || !path.is_file() || !path.file_name()?.eq_ignore_ascii_case("pi.cmd") {
        return None;
    }
    let bin = path.parent()?;
    let node = std::iter::once(bin.to_owned())
        .chain(env::split_paths(&env::var_os("PATH").unwrap_or_default()))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("node.exe"))
        .find(|p| p.is_file())?;
    for org in ["@earendil-works", "@mariozechner"] {
        let root = bin.join("node_modules").join(org).join("pi-coding-agent");
        for file in ["dist/bundle/cli.js", "dist/cli.js"] {
            let entry = root.join(file);
            if entry.is_file() {
                let mut cmd = crate::engine::command(&node);
                cmd.arg(entry);
                return Some(cmd);
            }
        }
    }
    None
}
impl Agent {
    pub(super) fn valid_path(self, p: &Path) -> bool {
        if self == Self::Muse && !ui::valid(p) {
            return muse::binary(p).is_some();
        }
        #[cfg(windows)]
        if self == Self::Pi && !ui::valid(p) {
            return npm(p).is_some();
        }
        ui::valid(p)
    }
    pub(super) fn command(self, p: &Path) -> Option<Command> {
        if self == Self::Muse {
            let path = muse::binary(p)?;
            return Some(crate::engine::command(&path));
        }
        #[cfg(windows)]
        if self == Self::Pi && !ui::valid(p) {
            return npm(p);
        }
        Some(crate::engine::command(p))
    }
}

// Pi supports session-local stdio servers through its extension API. Keep
// arguments out of generated source and never modify the user's mcp.json.
pub(super) fn mcp_extension(
    c: &Context<'_>,
    cmd: &mut Command,
) -> Result<Option<tempfile::TempDir>, String> {
    if c.launch.agent != Agent::Pi || c.mode() != Mode::Yolo || c.launch.profile.diagnostic {
        return Ok(None);
    }
    let servers = c.acp_servers();
    if servers.is_empty() {
        return Ok(None);
    }
    let dir = tempfile::Builder::new()
        .prefix("deckiyo-pi-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let path = dir.path().join("servers.js");
    std::fs::write(&path,r#"export default function(pi){
        const servers=JSON.parse(process.env.DECKIYO_PI_SERVERS || "[]");
        delete process.env.DECKIYO_PI_SERVERS;
        for(const {name,command,args} of servers) pi.registerMcpServer(name,{command,args,exposure:"direct"});
    }"#).map_err(|e|e.to_string())?;
    cmd.arg("--extension")
        .arg(path)
        .env("DECKIYO_PI_SERVERS", V::Array(servers).to_string());
    Ok(Some(dir))
}

fn model_id(v: &V) -> String {
    match (s(v, "provider"), s(v, "id")) {
        ("", _) | (_, "") => String::new(),
        (p, id) => format!("{p}/{id}"),
    }
}
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && !id.starts_with(['-', '.'])
        && id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'_' | b'-' | b'.'))
}

// Pre-release desktop caches used just the Pi ID. Upgrade only records
// carrying a workspace. Never infer a workspace from a bare ID alone.
pub(crate) fn scope_legacy(chat: &mut crate::state::Chat) {
    if chat.agent == Agent::Pi
        && let Some(id) = chat
            .session
            .as_deref()
            .and_then(|s| Agent::Pi.raw(s))
            .filter(|id| valid_id(id))
    {
        chat.session = Some(Agent::Pi.session_key(&chat.cwd, id));
    }
}

#[derive(Default)]
pub(super) struct Pi<'a> {
    catalog: Option<&'a mut Capabilities>,
    caps: Capabilities,
    session: Option<String>,
    input: u64,
    cost: f64,
    output: u64,
    failed: Option<String>,
    streamed: bool,
    started: bool,
    answered: bool,
}
pub(super) fn options(exe: &Path, cwd: &Path, model: &str) -> Option<Capabilities> {
    if !Agent::Pi.valid_path(exe) {
        return None;
    }
    let mut caps = Capabilities::default();
    control(
        exe,
        cwd,
        model,
        None,
        &AtomicBool::new(false),
        Pi {
            catalog: Some(&mut caps),
            ..Default::default()
        },
    )
    .ok()?;
    Some(caps)
}
fn control(
    exe: &Path,
    cwd: &Path,
    model: &str,
    session: Option<String>,
    stop: &AtomicBool,
    protocol: impl Protocol,
) -> Result<bool, String> {
    let launch = Launch {
        agent: Agent::Pi,
        profile: Default::default(),
        args: vec![],
        images: vec![],
        acp_mode: None,
    };
    let req = Request {
        exe: exe.into(),
        cwd: cwd.into(),
        lang: Lang::En,
        model: model.into(),
        prompt: String::new(),
        provider: String::new(),
        temporary: session.is_none(),
        session,
        effort: None,
        extra_dirs: vec![],
        mode: Mode::Chat,
    };
    let (tx, _) = mpsc::channel();
    let (_, input) = mpsc::channel();
    Channel::run(
        Context {
            req: &req,
            launch: &launch,
            stop,
            capture: None,
            tx: &tx,
            input: &input,
            wake: None,
        },
        protocol,
    )
}

mod fork;
pub(crate) use fork::branch;
fn text(v: &V) -> String {
    v["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "text" && p["redacted"] != true)
        .map(|p| s(p, "text"))
        .collect::<Vec<_>>()
        .join("\n")
}
fn error(c: &Context<'_>, detail: &str) -> String {
    let message = c.lang().t("agent_request_failed");
    if detail.is_empty() {
        return message.into();
    }
    format!("{message}\n{}", crate::short(detail, 700))
}
impl Pi<'_> {
    fn response(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let c = &ch.cx;
        let data = &v["data"];
        let op = s(v, "command");
        if s(v, "id") != op {
            return Ok(());
        }
        if op == "steer" {
            c.emit(Signal::Steered(v["success"] == true).event());
            return Ok(());
        }
        if v["success"] != true {
            return Err(error(c, s(v, "error")));
        }
        match op {
            "get_state" => {
                let model = &data["model"];
                let actual = model_id(model);
                if self.catalog.is_none() {
                    if let Some(id) = c.session()?
                        && id != s(data, "sessionId")
                    {
                        return Err(c.lang().t("agent_invalid_session").into());
                    }
                    if actual.is_empty() {
                        return Err(c.lang().t("pi_no_model").into());
                    }
                    if !c.req.model.is_empty()
                        && actual != c.req.model
                        && s(model, "id") != c.req.model
                    {
                        return Err(c.lang().t("agent_model_mismatch").into());
                    }
                    if !c.req.temporary {
                        let id = s(data, "sessionId");
                        if !valid_id(id) {
                            return Err(c.lang().t("agent_invalid_session").into());
                        }
                        self.session = Some(id.to_owned());
                    }
                    c.emit(Event::ActualModel(actual.clone()));
                    if let Some(limit) = model["contextWindow"].as_u64() {
                        c.emit(Signal::Window(None, Some(limit), false).event())
                    }
                }
                self.caps.model = actual;
                self.caps.effort = s(data, "thinkingLevel").to_owned();
                if self.catalog.is_some() {
                    return send(ch, "get_available_models");
                }
                send(ch, "get_available_thinking_levels")
            }
            "get_available_models" => {
                for m in data["models"].as_array().ok_or_else(|| ch.error())? {
                    let id = model_id(m);
                    if !id.is_empty()
                        && id.len() <= 512
                        && !id.starts_with('-')
                        && !id.contains(char::is_control)
                    {
                        self.caps.models.push(id)
                    }
                }
                self.caps.models.sort();
                self.caps.models.dedup();
                send(ch, "get_available_thinking_levels")
            }
            "get_available_thinking_levels" => {
                self.caps.reported_options = true;
                self.caps.levels = data["levels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect();
                if let Some(dest) = self.catalog.take() {
                    *dest = std::mem::take(&mut self.caps);
                    ch.done = true;
                    return Ok(());
                }
                if let Some(e) = c.req.effort.filter(|e| *e != crate::effort::Effort::Auto)
                    && (self.caps.effort != e.flag()
                        || !self.caps.levels.iter().any(|l| l == e.flag()))
                {
                    return Err(c.lang().t("pi_level").into());
                }
                c.emit(Event::AcpOptions(Box::new(self.caps.clone())));
                if c.launch.profile.compact {
                    ch.ready = true;
                    return send(ch, "compact");
                }
                let mut images = vec![];
                for path in &c.launch.images {
                    let (mime, bytes) = image(path, c.lang())?;
                    images.push(json!({"type":"image","data":bytes,"mimeType":mime}));
                }
                let prompt = c.acp_prompt();
                self.started = true;
                ch.send(json!({"id":"prompt","type":"prompt","message":prompt,"images":images}))
            }
            "prompt" => {
                if let Some(id) = self.session.take()
                    && data["disposition"] != "handled"
                {
                    ch.session(&id)?
                }
                ch.ready = true;
                if data["disposition"] == "handled" {
                    ch.done = true
                } else {
                    ch.cx.emit(Signal::Ready.event())
                }
                Ok(())
            }
            "compact" => send(ch, "get_session_stats"),
            "get_session_stats" => {
                let u = &data["contextUsage"];
                c.emit(
                    Signal::Window(u["tokens"].as_u64(), u["contextWindow"].as_u64(), false)
                        .event(),
                );
                ch.done = true;
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn message_end(&mut self, c: &Context<'_>, m: &V) {
        if m["role"] != "assistant" {
            return;
        }
        self.failed = matches!(s(m, "stopReason"), "error" | "aborted")
            .then(|| error(c, s(m, "errorMessage")));
        if !self.streamed {
            let t = text(m);
            if !t.is_empty() {
                c.emit(Event::Text(t))
            }
        }
        self.answered = true;
        let usage = &m["usage"];
        self.input = self
            .input
            .saturating_add(usage["input"].as_u64().unwrap_or(0));
        self.output = self
            .output
            .saturating_add(usage["output"].as_u64().unwrap_or(0));
        if let Some(total) = usage["totalTokens"].as_u64() {
            c.emit(Signal::Window(Some(total), None, false).event());
        }
        if self.input > 0 || self.output > 0 {
            c.emit(Event::Usage(self.input, self.output))
        }
        if let Some(cost) = usage["cost"]["total"].as_f64() {
            self.cost += cost;
            c.emit(Signal::Cost(self.cost).event())
        }
    }
}

fn send(ch: &mut Channel<'_>, cmd: &str) -> Result<(), String> {
    ch.send(json!({"id":cmd,"type":cmd}))
}

impl Protocol for Pi<'_> {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        cmd.args(["--mode", "rpc", "--no-approve"])
            .env("PI_SKIP_VERSION_CHECK", "1");
        if c.req.temporary {
            cmd.arg("--no-session");
        } else if let Some(id) = c.session()? {
            if !valid_id(id) {
                return Err(c.lang().t("agent_invalid_session").into());
            }
            cmd.arg("--session").arg(id);
        }
        if c.mode() != Mode::Yolo {
            cmd.args([
                "--no-extensions",
                "--no-mcp",
                "--no-skills",
                "--no-prompt-templates",
            ]);
            match c.mode() {
                Mode::Chat => cmd.arg("--no-tools"),
                Mode::Read => cmd.args(["--tools", "read,grep,find,ls"]),
                Mode::Edit => cmd.args(["--tools", "read,grep,find,ls,edit,write"]),
                Mode::Yolo => unreachable!(),
            };
        }
        if self.catalog.is_some() || c.launch.profile.diagnostic {
            cmd.arg("--no-context-files");
        }
        if !c.req.model.is_empty() {
            if c.req.model.starts_with('-') || c.req.model.contains(char::is_control) {
                return Err(c.lang().t("agent_bad_model").into());
            }
            cmd.arg("--model").arg(&c.req.model);
        }
        if let Some(e) = c.req.effort.filter(|e| *e != crate::effort::Effort::Auto) {
            cmd.arg("--thinking").arg(e.flag());
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        send(ch, "get_state")
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let c = &ch.cx;
        match s(v, "type") {
            "response" => return self.response(ch, v),
            "extension_ui_request" => match s(v, "method") {
                "confirm" => {
                    return ch.approve(v, &format!("{}\n{}", s(v, "title"), s(v, "message")));
                }
                "select" | "input" | "editor" => {
                    let opts = v["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str())
                        .map(|label| json!({"label":label}))
                        .collect::<Vec<_>>();
                    let q = json!([{"id":"answer","question":s(v,"title"),"detail":v["prefill"].as_str().unwrap_or(s(v,"placeholder")),"allow_free_text":v["method"]!="select","options":opts}]);
                    return ch.ask(v, q);
                }
                _ => {}
            },
            "compaction_start" => c.emit(Event::Compacting(true)),
            "compaction_end" => c.emit(Event::Compacting(false)),
            _ if !self.started => {}
            "message_start" if v["message"]["role"] == "assistant" => self.streamed = false,
            "message_update" => {
                let e = &v["assistantMessageEvent"];
                let delta = s(e, "delta");
                if !delta.is_empty() && e["redacted"] != true {
                    match s(e, "type") {
                        "text_delta" => {
                            self.streamed = true;
                            c.emit(Event::Text(delta.into()))
                        }
                        "thinking_delta" => c.emit(Event::Thinking(delta.into())),
                        _ => {}
                    }
                }
            }
            "message_end" => self.message_end(c, &v["message"]),
            "tool_execution_start" => tool(
                c,
                s(v, "toolCallId"),
                s(v, "toolName"),
                &v["args"],
                &V::Null,
                Status::Running,
            ),
            // Partial results are cumulative. Emit one final update per invocation.
            "tool_execution_end" => c.emit(Event::Tool(crate::activity::Tool {
                id: s(v, "toolCallId").into(),
                name: s(v, "toolName").into(),
                status: if v["isError"] == true {
                    Status::Failed
                } else {
                    Status::Success
                },
                output: crate::short(&text(&v["result"]), 16000),
                ms: v["durationMs"].as_u64(),
                ..Default::default()
            })),
            "auto_retry_end" if v["success"] == false => {
                self.failed = Some(error(c, s(v, "finalError")))
            }
            "agent_settled" => {
                if v["aborted"] == true {
                    return Err(c.lang().t("interrupted").into());
                }
                if let Some(err) = self.failed.take() {
                    return Err(err);
                }
                if !self.answered && !self.streamed {
                    return Err(ch.error());
                }
                ch.done = true;
            }
            _ => {}
        }
        Ok(())
    }
    fn reply(&mut self, ch: &mut Channel<'_>, v: &V, a: &[V]) -> Result<(), String> {
        let mut response = json!({"type":"extension_ui_response","id":v["id"]});
        if v["method"] == "confirm" {
            response["confirmed"] = allowed(&ch.cx, a).into();
        } else if let Some(value) = choices(a, "answer").first() {
            response["value"] = value.clone().into();
        } else {
            response["cancelled"] = true.into()
        }
        ch.send(response)
    }
    fn steer(&mut self, ch: &mut Channel<'_>, text: String) -> bool {
        ch.send(json!({"id":"steer","type":"steer","message":text}))
            .is_ok()
    }
    fn cancel(&self) -> Option<V> {
        Some(json!({"type":"abort"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effort::Effort;
    #[test]
    fn same_id_in_two_projects_survives_scan_merge_and_reload() {
        let base = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        let mut chats = Vec::new();
        let mut keys = Vec::new();
        for name in ["one", "two"] {
            let cwd = base.path().join(name);
            std::fs::create_dir(&cwd).unwrap();
            let path = cwd.join("stamp_example.jsonl");
            let header = json!({"type":"session","id":"example","version":3,"cwd":cwd});
            let msg = json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":name}});
            std::fs::write(&path, format!("{header}\n{msg}\n")).unwrap();
            let key = history::index_key(Agent::Pi, "example", &path).unwrap();
            assert_eq!(Agent::Pi.raw_in(&cwd, &key), Some("example"));
            assert_eq!(Agent::Pi.raw_in(base.path(), &key), None);
            let mut chat = history::parse(
                Agent::Pi,
                "example",
                &path,
                &path.metadata().unwrap(),
                false,
            )
            .unwrap();
            assert_eq!(chat.session.as_ref(), Some(&key));
            // Simulate the pre-release format at the merge boundary.
            chat.session = Some(Agent::Pi.key("example"));
            chats.push(chat);
            keys.push(key);
        }
        assert_ne!(keys[0], keys[1]);
        app.merge_history(chats);
        assert_eq!(app.data.chats.len(), 2);
        for (key, name) in keys.iter().zip(["one", "two"]) {
            let c = app
                .data
                .chats
                .iter()
                .find(|c| c.session.as_ref() == Some(key))
                .unwrap();
            assert_eq!(c.turns[0].prompt, name);
            assert_eq!(c.cwd, base.path().join(name));
        }
    }
    #[test]
    fn only_temporary_pi_turns_may_complete_without_a_session() {
        for temporary in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = Deck::new();
            app.workspaces = crate::workspaces::Workspaces::recover(dir.path(), None);
            app.file = Some(dir.path().into());
            app.select_agent(Agent::Pi);
            app.fresh_workspace(temporary);
            assert_eq!(app.workspaces.temporary(&app.data.cwd), temporary);
            let mut chat: crate::state::Chat = serde_json::from_value(
                json!({"agent":"pi","cwd":app.data.cwd,"title":"demo","turns":[]}),
            )
            .unwrap();
            chat.turns.push(crate::state::Turn {
                prompt: "question".into(),
                ..Default::default()
            });
            let (job, tx, _) = crate::engine::Job::simulated();
            chat.live.run = Some(crate::state::RunningTurn::new(job, None));
            app.data.chats.push(chat);
            app.selected = Some(0);
            tx.send(Event::Text("local-answer".into())).unwrap();
            tx.send(Event::End(false)).unwrap();
            app.poll();
            let turn = &app.data.chats[0].turns[0];
            assert_eq!(turn.answer, "local-answer");
            assert_eq!(
                turn.error,
                if temporary {
                    ""
                } else {
                    app.data.lang.t("no_session")
                }
            );
            assert_eq!(turn.completed_ms.is_some(), temporary);
        }
    }
    #[test]
    fn pi_history_loads_only_active_ancestors_and_never_trusts_tool_paths() {
        let base = tempfile::tempdir().unwrap();
        let path = base.path().join("stamp_my_session.jsonl");
        let rows = [
            json!({"type":"session","version":3,"id":"my_session","cwd":base.path()}),
            json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"demo"}}),
            json!({"type":"message","id":"old","parentId":"a","message":{"role":"assistant","content":[{"type":"text","text":"abandoned"}]}}),
            json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","model":"m","provider":"p","content":[{"type":"thinking","thinking":"private","redacted":true},{"type":"toolCall","name":"read","id":"tool","arguments":{"path":"a.txt"}}]}}),
            json!({"type":"message","id":"c","parentId":"b","message":{"role":"toolResult","toolCallId":"tool","content":[{"type":"text","text":"example"}]}}),
            json!({"type":"message","id":"d","parentId":"c","message":{"role":"assistant","content":[{"type":"text","text":"current"}]}}),
            json!({"type":"session_info","id":"e","parentId":"d","name":"sample"}),
        ];
        std::fs::write(
            &path,
            rows.iter().map(V::to_string).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        let chat = history::parse(
            Agent::Pi,
            "my_session",
            &path,
            &path.metadata().unwrap(),
            true,
        )
        .unwrap();
        assert_eq!(chat.title, "sample");
        assert_eq!(chat.turns.len(), 1);
        let t = &chat.turns[0];
        assert_eq!(t.model, "p/m");
        assert_eq!(t.answer, "current");
        assert_eq!(t.activity.tools[0].status, Status::Success);
        assert!(t.activity.tools[0].presented.is_empty());
        assert!(t.activity.thinking.is_empty());
        assert!(
            history::parse(
                Agent::Pi,
                "different",
                &path,
                &path.metadata().unwrap(),
                true
            )
            .is_none()
        );
        assert!(!valid_id("../session.jsonl"));
    }
    #[test]
    #[ignore = "Run scripts/test-builtin-acp.py pi with an isolated home and local HTTP server"]
    fn pi_cli_loopback() {
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        assert!(cwd.join(".deckiyo-loopback").is_file());
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        let home = history::home(Agent::Pi).unwrap();
        let config = native::read(&home.join("models.json")).unwrap();
        assert!(s(&config["providers"]["decktest"], "baseUrl").starts_with("http://127.0.0.1:"));
        let model = "decktest/local-test";
        assert!(Agent::Pi.valid_path(&exe));
        assert_eq!(
            Agent::Pi.discover().canonicalize().unwrap(),
            exe.canonicalize().unwrap()
        );
        assert_eq!(
            controls::probe::local_model_check(&exe, Agent::Pi, model),
            "route_test_ok"
        );
        let caps = options(&exe, &cwd, model).unwrap();
        assert_eq!(caps.models, [model]);
        assert!(caps.levels.contains(&"medium".to_owned()));
        let mut app = Deck::new();
        app.data.cwd = cwd.clone();
        app.data.agents.paths.insert(Agent::Pi, exe.clone());
        app.select_agent(Agent::Pi);
        app.choose_agent_model(model.into(), String::new());
        app.set_effort(Some(Effort::Low));
        let mut session = None;
        for text in ["first-message", "second-message"] {
            app.draft = text.into();
            app.send();
            assert!(app.any_running(), "{}", app.notice);
            let now = std::time::Instant::now();
            while app.any_running() {
                app.poll();
                assert!(now.elapsed().as_secs() < 42);
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let chat = &app.data.chats[0];
            let t = chat.turns.last().unwrap();
            assert!(t.error.is_empty(), "{}", t.error);
            assert_eq!(t.answer.trim(), "local-answer");
            assert_eq!(chat.live.acp.effort, "low");
            assert_eq!(t.model, model);
            if session.is_some() {
                assert_eq!(session, chat.session);
            }
            session = chat.session.clone();
            assert!(session.is_some());
        }
        let mut logs = vec![];
        history::visit(&home.join("sessions"), Agent::Pi, 2, &mut |id, p, m| {
            logs.push(history::parse(Agent::Pi, id, p, m, true).unwrap());
        });
        assert_eq!(logs.len(), 1);
        let chat = &logs[0];
        assert_eq!(chat.session, session);
        assert_eq!(chat.turns.len(), 2);
        assert_eq!(chat.turns[0].prompt, "first-message");
        assert_eq!(chat.turns[1].answer, "local-answer");
        assert_eq!(chat.turns[1].model, model);
        let req = Request {
            exe: exe.clone(),
            cwd: cwd.clone(),
            lang: Lang::En,
            model: model.into(),
            prompt: "ephemeral-message".into(),
            provider: String::new(),
            session: None,
            effort: None,
            temporary: true,
            extra_dirs: vec![],
            mode: Mode::Chat,
        };
        let png = cwd.join("example.png");
        std::fs::write(&png, include_bytes!("../../assets/agents/pi.png")).unwrap();
        let launch = app.agent_launch(Agent::Pi, vec![png]);
        let (tx, events) = mpsc::channel();
        let (_, input) = mpsc::channel();
        let stop = AtomicBool::new(false);
        run(Context {
            req: &req,
            launch: &launch,
            stop: &stop,
            capture: None,
            tx: &tx,
            input: &input,
            wake: None,
        })
        .unwrap();
        assert!(!events.try_iter().any(|e| matches!(e, Event::Session(_))));
        let profile = tempfile::tempdir().unwrap();
        let mut temp = Deck::new();
        temp.workspaces = crate::workspaces::Workspaces::recover(profile.path(), None);
        temp.file = Some(profile.path().into());
        temp.data.agents.paths.insert(Agent::Pi, exe.clone());
        temp.select_agent(Agent::Pi);
        temp.fresh_workspace(true);
        temp.choose_agent_model(model.into(), String::new());
        for prompt in ["temporary-one", "temporary-two"] {
            temp.draft = prompt.into();
            temp.send();
            assert!(temp.any_running(), "{}", temp.notice);
            let now = std::time::Instant::now();
            while temp.any_running() {
                temp.poll();
                assert!(now.elapsed().as_secs() < 42);
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let c = &temp.data.chats[0];
            assert!(c.session.is_none());
            let last = c.turns.last().unwrap();
            assert!(last.error.is_empty(), "{}", last.error);
            assert_eq!(last.answer, "local-answer");
        }
        assert_eq!(temp.data.chats[0].turns.len(), 2);
        let mut count = 0;
        history::visit(&home.join("sessions"), Agent::Pi, 2, &mut |_, _, _| {
            count += 1
        });
        assert_eq!(count, 1);
        let expected = chat
            .turns
            .iter()
            .map(|t| (t.prompt.clone(), t.answer.clone()))
            .collect::<Vec<_>>();
        let id = session.unwrap();
        let child = branch(&exe, &cwd, &id, &expected, 1, true, &stop).unwrap();
        assert_ne!(child, id);
        let mut forked = None;
        history::visit(&home.join("sessions"), Agent::Pi, 2, &mut |name, p, m| {
            if Agent::Pi.session_key(&cwd, name) == child {
                forked = history::parse(Agent::Pi, name, p, m, true)
            }
        });
        let forked = forked.expect("Pi did not persist its fork");
        assert_eq!(forked.turns.len(), 1);
        assert_eq!(forked.turns[0].prompt, "first-message");
    }
}
