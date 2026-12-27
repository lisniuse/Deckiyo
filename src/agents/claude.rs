use super::{
    transport::{allowed, choices, image, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::process::Command;

#[derive(Default)]
pub(super) struct Claude {
    children: children::Tracker,
    text: bool,
    thought: bool,
    answered: bool,
    input: u64,
    output: u64,
}
impl Claude {
    fn decision(ch: &mut Channel<'_>, v: &V, allow: bool, input: V) -> Result<(), String> {
        let r = if allow {
            json!({"behavior":"allow","updatedInput":input})
        } else {
            json!({"behavior":"deny","message":ch.cx.lang().t("agent_deny")})
        };
        ch.send(json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":r}}))
    }
}
impl Protocol for Claude {
    fn children(&mut self) -> Option<&mut children::Tracker> {
        Some(&mut self.children)
    }
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        cmd.args([
            "-p",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            match c.mode() {
                Mode::Edit => "acceptEdits",
                Mode::Yolo => "bypassPermissions",
                _ => "plan",
            },
        ]);
        if let Some(fork) = &c.launch.profile.fork {
            if c.req.temporary || c.req.session.is_some() || c.launch.profile.diagnostic {
                return Err(c.lang().t("agent_invalid_session").into());
            }
            fork.configure(&c.req.cwd, cmd)
                .map_err(|_| c.lang().t("agent_invalid_session"))?;
        } else if let Some(id) = c.session()? {
            cmd.args(["--resume", id]);
        }
        if !c.req.model.is_empty() {
            cmd.arg("--model").arg(&c.req.model);
        }
        if let Some(level) = c.req.effort
            && matches!(level.flag(), "low" | "medium" | "high" | "xhigh" | "max")
        {
            cmd.args(["--effort", level.flag()]);
        }
        for dir in &c.req.extra_dirs {
            cmd.arg("--add-dir").arg(dir);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        let mut content = vec![];
        for path in &ch.cx.launch.images {
            let (mime, data) = image(path, ch.cx.lang())?;
            content.push(
                json!({"type":"image","source":{"type":"base64","media_type":mime,"data":data}}),
            )
        }
        if !ch.cx.req.prompt.is_empty() {
            content.push(json!({"type":"text","text":ch.cx.req.prompt}))
        }
        ch.send(json!({"type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null,"session_id":ch.cx.session()?.unwrap_or_default()}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let c = &ch.cx;
        self.children.claude(c, v);
        let msg = &v["message"];
        use crate::studio::Signal;
        if let Some(id) = v["parent_tool_use_id"].as_str()
            && v["type"] == "assistant"
            && let Some(items) = msg["content"].as_array()
        {
            for part in items {
                if let Some(text) = part["text"].as_str().or_else(|| part["name"].as_str()) {
                    c.emit(Signal::Child(crate::short(id, 180), crate::short(text, 1500)).event());
                }
            }
        }
        match s(v, "type") {
            "system"
                if matches!(
                    s(v, "subtype"),
                    "task_started" | "task_progress" | "task_notification"
                ) =>
            {
                if self.children.claude_owner(v)
                    && let Some(task) = crate::background::claude(v)
                {
                    c.emit(Event::Tool(task));
                }
            }
            "system" if s(v, "subtype") == "init" => {
                let id = s(v, "session_id");
                if let Some(fork) = &c.launch.profile.fork
                    && !fork.accepts_session(id)
                {
                    return Err(c.lang().t("agent_invalid_session").into());
                }
                ch.session(id)?;
                if let Some(rows) = v["mcp_servers"].as_array() {
                    c.emit(Signal::servers(rows).event());
                }
                if (c.req.model.is_empty() || c.launch.profile.diagnostic)
                    && !s(v, "model").is_empty()
                {
                    c.emit(Event::ActualModel(s(v, "model").into()));
                }
                ch.ready = true
            }
            "system" if s(v, "subtype") == "status" => {
                c.emit(Event::Compacting(s(v, "status") == "compacting"))
            }
            "control_cancel_request" => ch.withdraw("request_id", &v["request_id"]),
            "control_request" => {
                let req = &v["request"];
                if s(req, "subtype") != "can_use_tool" {
                    return ch.send(json!({"type":"control_response","response":{"subtype":"error","request_id":v["request_id"],"error":"Unsupported request"}}));
                }
                let name = s(req, "tool_name");
                if name == "AskUserQuestion" {
                    let mut qs = req["input"]["questions"].clone();
                    for (idx, q) in qs
                        .as_array_mut()
                        .ok_or_else(|| ch.error())?
                        .iter_mut()
                        .enumerate()
                    {
                        q["id"] = json!(idx.to_string());
                        q["multi_select"] = json!(q["multiSelect"] == true);
                        q["allow_free_text"] = json!(true);
                    }
                    return ch.ask(v, qs);
                }
                if name == "ExitPlanMode" {
                    return Self::decision(ch, v, false, V::Null);
                }
                ch.approve(v, &format!("{name}\n{}", req["input"]))?;
            }
            "stream_event" if v["parent_tool_use_id"].is_null() => {
                let event = &v["event"];
                match s(event, "type") {
                    "message_start" => {
                        self.text = false;
                        self.thought = false
                    }
                    "content_block_delta" => {
                        let d = &event["delta"];
                        match s(d, "type") {
                            "text_delta" => {
                                self.text = true;
                                self.answered = true;
                                c.emit(Event::Text(s(d, "text").into()))
                            }
                            "thinking_delta" => {
                                self.thought = true;
                                c.emit(Event::Thinking(s(d, "thinking").into()))
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            "assistant" | "user" => {
                if s(v, "type") == "assistant"
                    && let Some(f) = crate::studio::Failure::claude(v)
                {
                    c.emit(Signal::Failure(f).event());
                    if let Some(row) = v["api_error_params"].get("rate_limit_info") {
                        c.emit(Signal::quota(row).event());
                    }
                }
                let receipt = self.children.claude_result(v);
                for part in msg["content"].as_array().into_iter().flatten() {
                    match s(part, "type") {
                        "text"
                            if s(v, "type") == "assistant"
                                && !self.text
                                && v["parent_tool_use_id"].is_null() =>
                        {
                            self.answered = true;
                            c.emit(Event::Text(s(part, "text").into()))
                        }
                        "thinking" if !self.thought && v["parent_tool_use_id"].is_null() => {
                            c.emit(Event::Thinking(s(part, "thinking").into()))
                        }
                        "tool_use" => tool(
                            c,
                            s(part, "id"),
                            s(part, "name"),
                            &part["input"],
                            &V::Null,
                            Status::Running,
                        ),
                        "tool_result" => {
                            let id = s(part, "tool_use_id");
                            let mut record = transport::tool_record(
                                id,
                                "tool",
                                &V::Null,
                                &part["content"],
                                if part["is_error"] == true {
                                    Status::Failed
                                } else {
                                    Status::Success
                                },
                            );
                            record.child_usage = receipt
                                .filter(|(call, _)| *call == id)
                                .map(|(_, u)| Box::new(u));
                            c.emit(Event::Tool(record));
                        }
                        _ => {}
                    }
                }
                if v["type"] == "assistant"
                    && self.children.claude_owner(v)
                    && let (Some(i), Some(o)) = (
                        msg["usage"]["input_tokens"].as_u64(),
                        msg["usage"]["output_tokens"].as_u64(),
                    )
                {
                    let current = i
                        .saturating_add(
                            msg["usage"]["cache_read_input_tokens"]
                                .as_u64()
                                .unwrap_or(0),
                        )
                        .saturating_add(
                            msg["usage"]["cache_creation_input_tokens"]
                                .as_u64()
                                .unwrap_or(0),
                        )
                        .saturating_add(o);
                    c.emit(Signal::Window(Some(current), None, true).event());
                    self.input += i;
                    self.output += o;
                    c.emit(Event::Usage(self.input, self.output))
                }
            }
            "rate_limit_event" if v["parent_tool_use_id"].is_null() => {
                c.emit(Signal::quota(&v["rate_limit_info"]).event())
            }
            "result" => {
                if let Some(cost) = v["total_cost_usd"].as_f64() {
                    c.emit(Signal::Cost(cost).event());
                }
                if let Some(models) = v["modelUsage"].as_object()
                    && models.len() == 1
                {
                    c.emit(
                        Signal::Window(
                            None,
                            models
                                .values()
                                .next()
                                .and_then(|m| m["contextWindow"].as_u64()),
                            true,
                        )
                        .event(),
                    );
                }
                if v["is_error"] == true || s(v, "subtype") != "success" {
                    if let Some(f) = crate::studio::Failure::claude(v) {
                        c.emit(Signal::Failure(f).event());
                    }
                    return Err(v["errors"][0]
                        .as_str()
                        .or_else(|| v["result"].as_str())
                        .unwrap_or(c.lang().t("agent_protocol"))
                        .into());
                }
                if !self.answered {
                    c.emit(Event::Text(s(v, "result").into()))
                }
                if let (Some(i), Some(o)) = (
                    v["usage"]["input_tokens"].as_u64(),
                    v["usage"]["output_tokens"].as_u64(),
                ) {
                    c.emit(Event::Usage(i, o))
                }
                ch.done = true
            }
            _ => {}
        }
        Ok(())
    }
    fn reply(&mut self, ch: &mut Channel<'_>, v: &V, a: &[V]) -> Result<(), String> {
        let mut input = v["request"]["input"].clone();
        let allow = if s(&v["request"], "tool_name") == "AskUserQuestion" {
            let mut answers = json!({});
            for (i, q) in input["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let ans = choices(a, &i.to_string());
                if !ans.is_empty() {
                    answers[s(q, "question")] = json!(ans.join(", "))
                }
            }
            input["answers"] = answers;
            input["answers"].as_object().is_some_and(|o| !o.is_empty())
        } else {
            allowed(&ch.cx, a)
        };
        Self::decision(ch, v, allow, input)
    }
    fn cancel(&self) -> Option<V> {
        Some(
            json!({"type":"control_request","request_id":"interrupt","request":{"subtype":"interrupt"}}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rewind::claude::{Fork, prepare};
    use std::sync::mpsc;

    #[test]
    #[ignore = "requires an isolated Claude CLI and scripts/test-agents.py loopback provider"]
    fn claude_fork_loopback() {
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        assert_eq!(env::var("TEST_AGENT").as_deref(), Ok("claude"));
        assert_eq!(env::var("ANTHROPIC_API_KEY").as_deref(), Ok("offline-test"));
        assert!(
            env::var("ANTHROPIC_BASE_URL")
                .unwrap()
                .strip_prefix("http://127.0.0.1:")
                .is_some_and(|s| s.parse::<u16>().is_ok())
        );
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        let home = history::home(Agent::Claude).unwrap();
        assert!(cwd.join(".deckiyo-loopback").is_file());
        assert_eq!(home.parent(), cwd.parent());
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        let turn = |prompt: &str, session: Option<String>, fork: Option<Fork>| {
            let launch = Launch {
                agent: Agent::Claude,
                images: vec![],
                args: vec![],
                acp_mode: None,
                profile: controls::Profile {
                    fork,
                    ..Default::default()
                },
            };
            let req = Request {
                temporary: false,
                extra_dirs: vec![],
                lang: Lang::En,
                exe: exe.clone(),
                cwd: cwd.clone(),
                model: String::new(),
                mode: Mode::Read,
                effort: None,
                session,
                provider: String::new(),
                prompt: prompt.to_owned(),
            };
            let (tx, rx) = mpsc::channel();
            let (_, input) = mpsc::channel();
            let outcome = crate::agents::run(Context {
                capture: None,
                tx: &tx,
                req: &req,
                launch: &launch,
                stop: &AtomicBool::new(false),
                input: &input,
                wake: None,
            });
            assert_eq!(outcome, Ok(false));
            let mut reply = String::new();
            let mut session = None;
            for event in rx.try_iter() {
                match event {
                    Event::Session(id) => session = Some(id),
                    Event::Text(text) => reply.push_str(&text),
                    _ => {}
                }
            }
            assert_eq!(reply.trim(), "local-ok");
            session.unwrap()
        };
        let source = turn("fork-keep", None, None);
        assert_eq!(source, turn("fork-discard", Some(source.clone()), None));
        let expected = [
            ("fork-keep".to_owned(), "local-ok".to_owned()),
            ("fork-discard".to_owned(), "local-ok".to_owned()),
        ];
        let fork = prepare(&cwd, &source, &expected, 1).unwrap();
        let branch = turn("fork-new", None, Some(fork));
        assert_ne!(source, branch);
        let raw = Agent::Claude.raw(&branch).unwrap();
        let mut logs = Vec::new();
        history::visit(
            &home.join("projects"),
            Agent::Claude,
            1,
            &mut |name, path, meta| {
                if name == raw {
                    let parsed = history::parse(Agent::Claude, name, path, meta, false).unwrap();
                    logs.push(
                        parsed
                            .turns
                            .into_iter()
                            .map(|turn| turn.prompt)
                            .collect::<Vec<_>>(),
                    );
                }
            },
        );
        assert_eq!(
            logs,
            vec![vec!["fork-keep".to_owned(), "fork-new".to_owned()]]
        );
        assert!(prepare(&cwd, &source, &expected, 1).is_ok());
    }
}
