use super::*;
use crate::{
    activity::{Status, Tool},
    engine::TurnProcess,
    questions::Form,
};
use serde_json::{Value as V, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::{atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

pub(super) trait Protocol {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String>;
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String>;
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String>;
    fn reply(&mut self, ch: &mut Channel<'_>, request: &V, answers: &[V]) -> Result<(), String>;
    fn steer(&mut self, _: &mut Channel<'_>, _: String) -> bool {
        false
    }
    fn recover_rpc_error(&mut self, _: &Context<'_>, _: u64, _: &str) -> bool {
        false
    }
    fn children(&mut self) -> Option<&mut children::Tracker> {
        None
    }
    fn cancel(&self) -> Option<V>;
}

pub(super) fn s<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(super) fn allowed(c: &Context<'_>, a: &[V]) -> bool {
    a.len() == 1 && s(&a[0], "kind") == "choice" && s(&a[0], "value") == c.lang().t("agent_allow")
}
pub(super) fn choices(a: &[V], id: &str) -> Vec<String> {
    a.iter()
        .filter(|v| s(v, "id") == id && s(v, "kind") != "skipped")
        .map(|v| s(v, "value").to_owned())
        .collect()
}
pub(super) fn image(path: &Path, l: Lang) -> Result<(String, String), String> {
    use base64::Engine;
    let data = std::fs::read(path).map_err(|_| l.t("file_unavailable").to_string())?;
    if data.len() as u64 > crate::attachments::IMAGE_LIMIT {
        return Err(l.t("image_limit").into());
    }
    let mime = match image::guess_format(&data) {
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => return Err(l.t("file_unavailable").into()),
    };
    Ok((
        mime.into(),
        base64::engine::general_purpose::STANDARD.encode(data),
    ))
}
pub(super) fn tool(c: &Context<'_>, id: &str, name: &str, input: &V, output: &V, status: Status) {
    c.emit(Event::Tool(tool_record(id, name, input, output, status)))
}
pub(super) fn tool_record(id: &str, name: &str, input: &V, output: &V, status: Status) -> Tool {
    fn detail(v: &V) -> String {
        crate::short(&crate::activity::pretty(v.clone()), 16000)
    }
    Tool {
        id: id.into(),
        name: name.into(),
        input: detail(input),
        output: detail(output),
        status,
        ..Default::default()
    }
}
// The protocol loop must stay responsive even if the CLI stops reading stdin.
// One writer preserves line ordering; the protocol loop owns the process and
// never blocks on a pipe or waits for the writer to exit.
enum Input {
    Pipe {
        tx: mpsc::SyncSender<Vec<u8>>,
        written: Receiver<bool>,
        shutdown: Sender<Option<Vec<u8>>>,
        queued: std::collections::VecDeque<Instant>,
    },
    #[cfg(test)]
    Capture(Box<dyn Write>),
}

impl Input {
    fn pipe(mut stdin: impl Write + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(32);
        let (ack, written) = mpsc::channel();
        let (shutdown, done) = mpsc::channel::<Option<Vec<u8>>>();
        thread::spawn(move || {
            // Shutdown takes priority over unsent requests. Finish the current
            // line, then write only the protocol's cancellation frame, if any.
            let last = loop {
                let frame = rx.recv();
                if let Ok(last) = done.try_recv() {
                    break last;
                }
                let Ok(frame) = frame else { return };
                let ok = stdin.write_all(&frame).and_then(|_| stdin.flush()).is_ok();
                let _ = ack.send(ok);
                if !ok {
                    return;
                }
            };
            if let Some(bytes) = last {
                let _ = stdin.write_all(&bytes).and_then(|_| stdin.flush());
            }
        });
        Self::Pipe {
            tx,
            written,
            shutdown,
            queued: Default::default(),
        }
    }

    fn finish(self, cancel: Option<V>) {
        match self {
            Self::Pipe { tx, shutdown, .. } => {
                let bytes = cancel
                    .and_then(|v| serde_json::to_vec(&v).ok())
                    .map(|mut b| {
                        b.push(b'\n');
                        b
                    });
                let _ = shutdown.send(bytes);
                drop(tx);
            }
            #[cfg(test)]
            Self::Capture(_) => {}
        }
    }

    fn queue(&mut self, buf: Vec<u8>, l: Lang) -> Result<(), String> {
        match self {
            Self::Pipe { tx, queued, .. } => {
                tx.try_send(buf)
                    .map_err(|_| l.t("agent_pipe_failed").to_string())?;
                queued.push_back(Instant::now());
                Ok(())
            }
            #[cfg(test)]
            Self::Capture(out) => out.write_all(&buf).map_err(|e| e.to_string()),
        }
    }

    fn check(&mut self, timeout: Duration, l: Lang) -> Result<(), String> {
        match self {
            Self::Pipe {
                written, queued, ..
            } => {
                while let Some(start) = queued.front() {
                    match written.try_recv() {
                        Ok(true) => {
                            queued.pop_front();
                        }
                        Err(mpsc::TryRecvError::Empty) if start.elapsed() < timeout => break,
                        _ => return Err(l.t("agent_pipe_failed").into()),
                    }
                }
                Ok(())
            }
            #[cfg(test)]
            Self::Capture(_) => Ok(()),
        }
    }
}

pub(super) struct Channel<'a> {
    pub cx: Context<'a>,
    stdin: Input,
    pub ready: bool,
    pub done: bool,
    requests: Vec<(Form, V)>,
    next: u64,
}
impl Channel<'_> {
    pub fn send(&mut self, v: V) -> Result<(), String> {
        let mut buf = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
        buf.push(b'\n');
        self.stdin.queue(buf, self.cx.lang())
    }
    pub fn rpc(&mut self, id: u32, method: &str, params: V) -> Result<(), String> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
    }
    pub fn result(&mut self, v: &V, result: V) -> Result<(), String> {
        self.send(json!({"jsonrpc":"2.0","id":v["id"],"result":result}))
    }
    pub fn unsupported(&mut self, v: &V) -> Result<(), String> {
        self.send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"Method not supported"}}))
    }
    pub fn error(&self) -> String {
        self.cx.lang().t("agent_protocol").to_owned()
    }
    pub fn session(&self, raw: &str) -> Result<(), String> {
        let a = self.cx.launch.agent;
        let key = format!("{}{raw}", self.cx.prefix());
        if raw.is_empty()
            || a.raw(&key).is_none()
            || self.cx.session()?.is_some_and(|expected| expected != raw)
        {
            return Err(self.cx.lang().t("agent_invalid_session").into());
        }
        self.cx.emit(Event::Session(key));
        Ok(())
    }
    pub fn approve(&mut self, v: &V, detail: &str) -> Result<(), String> {
        let l = self.cx.lang();
        if detail.len() > 32768 {
            return Err(l.t("agent_oversize").into());
        }
        let q = json!([{"id":"permission","question":l.t("agent_approval"),"detail":detail,
            "options":[{"label":l.t("agent_deny")},{"label":l.t("agent_allow")}]}]);
        self.ask(v, q)
    }
    pub fn ask(&mut self, v: &V, questions: V) -> Result<(), String> {
        if self.cx.launch.profile.unattended || self.cx.launch.profile.compact {
            return Err(self.cx.lang().t("backend_interactive_task").into());
        }
        self.next += 1;
        let form=Form::parse(&json!({"id":format!("agent-{}",self.next),"request":{"questions":questions,"require_typed_answers":true}})).ok_or_else(||self.error())?;
        self.requests.push((form, v.clone()));
        self.refresh();
        Ok(())
    }
    fn refresh(&self) {
        self.cx.emit(Event::Questions(
            self.requests.iter().map(|(f, _)| f.clone()).collect(),
        ))
    }
    pub fn withdraw(&mut self, key: &str, id: &V) {
        self.requests.retain(|(_, v)| v[key] != *id);
        self.refresh()
    }
    pub fn run(cx: Context<'_>, mut protocol: impl Protocol) -> Result<bool, String> {
        if cx.stop.load(Ordering::Acquire) {
            return Ok(true);
        }
        let _lease = maintenance::Lease::using(cx.launch.agent, &cx.req.exe)
            .ok_or_else(|| cx.lang().t("cli_installing").to_owned())?;
        if cx.launch.agent == Agent::Muse && !muse::supports_acp(&cx.req.exe) {
            return Err(cx.lang().t("muse_version").into());
        }
        let mut cmd = cx
            .launch
            .agent
            .command(&cx.req.exe)
            .ok_or_else(|| cx.lang().t("agent_bad_path").to_owned())?;
        cmd.current_dir(&cx.req.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        protocol.configure(&cx, &mut cmd)?;
        cx.extra(&mut cmd)?;
        let _pi_extension = pi::mcp_extension(&cx, &mut cmd)?;
        // Jcode applies its tool filter when the daemon starts. Never reuse
        // the user's daemon or another turn's (possibly broader) tool set.
        let _runtime = (cx.launch.agent == Agent::Jcode)
            .then(|| jcode::isolate(&cx, &mut cmd))
            .transpose()?;
        let mut process = TurnProcess::spawn(cmd).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        process.kill_with_owner();
        cx.emit(Event::Child(process.child.id()));
        let mut ch = Channel {
            cx,
            stdin: Input::pipe(process.child.stdin.take().unwrap()),
            ready: false,
            done: false,
            requests: vec![],
            next: 0,
        };
        let stdout = process.child.stdout.take().unwrap();
        let stderr = process.child.stderr.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(128);
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let (errors, log) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut tail = String::new();
            let mut buf = [0; 2048];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.push_str(&String::from_utf8_lossy(&buf[..n]));
                if tail.len() > 4096 {
                    tail = tail[tail.ceil_char_boundary(tail.len() - 2048)..].to_string()
                }
            }
            let _ = errors.send(tail);
        });
        let mut rpc_failure = None;
        let result = (|| {
            let timeout = ch.cx.launch.profile.limits.timeout();
            let started = Instant::now();
            protocol.start(&mut ch)?;
            while !ch.done {
                if ch.cx.stop.load(Ordering::Acquire) {
                    return Ok(true);
                }
                if ch.cx.launch.profile.compact && started.elapsed() > Duration::from_secs(180) {
                    return Err(ch.cx.lang().t("desk_unconfirmed").into());
                }
                if !ch.ready && started.elapsed() > Duration::from_secs(timeout) {
                    return Err(ch
                        .cx
                        .lang()
                        .t("agent_timeout")
                        .replace("{seconds}", &timeout.to_string()));
                }
                ch.stdin.check(Duration::from_secs(timeout), ch.cx.lang())?;
                if let Some(tracker) = protocol.children() {
                    tracker.expire(&ch.cx);
                }
                while let Ok(reply) = ch.cx.input.try_recv() {
                    if let Reply::StopChild(ticket) = reply {
                        if !ch.ready
                            || !protocol
                                .children()
                                .is_some_and(|t| t.request(&mut ch, ticket))
                        {
                            ch.cx
                                .emit(Event::ChildControl(children::Change::Refused(ticket)));
                        }
                    } else if let Reply::Steer(text) = reply {
                        if !ch.ready || !ch.requests.is_empty() || !protocol.steer(&mut ch, text) {
                            ch.cx.emit(crate::studio::Signal::Steered(false).event());
                        }
                    } else if let Reply::Answers { id, body } = reply
                        && let Some(index) = ch.requests.iter().position(|(f, _)| f.id == id)
                    {
                        let (_, v) = ch.requests.remove(index);
                        protocol.reply(
                            &mut ch,
                            &v,
                            body["answers"].as_array().map_or(&[], Vec::as_slice),
                        )?;
                        ch.refresh()
                    }
                }
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(line) => {
                        if line.trim().is_empty() {
                            continue;
                        }
                        let Ok(v) = serde_json::from_str::<V>(&line) else {
                            continue;
                        };
                        if !v["error"].is_null()
                            && v["id"].is_number()
                            && v["method"].is_null()
                            && !(ch.cx.launch.agent == Agent::Codex
                                && matches!(v["id"].as_u64(), Some(61..=63)))
                        {
                            let message = s(&v["error"], "message");
                            if ch.cx.launch.agent.builtin_acp() && !ch.cx.launch.profile.diagnostic
                            {
                                return Err(builtin_acp::failure(ch.cx.lang(), message));
                            }
                            if message.is_empty() {
                                return Err(ch.error());
                            }
                            if ch.ready
                                && ch.cx.launch.agent == Agent::Jcode
                                && let Some(id) = v["id"].as_u64()
                            {
                                rpc_failure = Some((id, message.to_owned()));
                            }
                            return Err(format!(
                                "{}\n{}",
                                ch.cx.lang().t("agent_request_failed"),
                                message
                            ));
                        }
                        protocol.read(&mut ch, &v)?;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => {
                        let note = log
                            .recv_timeout(Duration::from_millis(120))
                            .unwrap_or_default();
                        if ch.cx.launch.agent.builtin_acp() {
                            return Err(builtin_acp::failure(ch.cx.lang(), &note));
                        }
                        return Err(format!("{} {}", ch.error(), crate::short(note.trim(), 512)));
                    }
                }
            }
            Ok(false)
        })();
        let cancel =
            if matches!(result, Ok(true)) || (result.is_err() && ch.cx.launch.profile.unattended) {
                protocol.cancel()
            } else {
                None
            };
        ch.stdin.finish(cancel);
        for _ in 0..20 {
            if matches!(process.child.try_wait(), Ok(Some(_))) {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        if !matches!(process.child.try_wait(), Ok(Some(_))) {
            let _ = process.interrupt();
            let _ = process.child.wait();
        }
        // ACP can report a denied call before flushing the last messages.
        // Close the channel first, then check for a verified runtime follow-up.
        if let Some((id, message)) = rpc_failure
            && protocol.recover_rpc_error(&ch.cx, id, &message)
        {
            return Ok(false);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    mod children_tests;
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Capture {
        fn last(&self) -> V {
            let bytes = std::mem::take(&mut *self.0.lock().unwrap());
            serde_json::from_slice(bytes.split(|b| *b == 10).rfind(|l| !l.is_empty()).unwrap())
                .unwrap()
        }
    }
    fn exchange(
        agent: Agent,
        mode: Mode,
        f: impl FnOnce(&mut Channel<'_>, Capture, Receiver<Event>),
    ) {
        exchange_model(agent, mode, "", f)
    }
    fn exchange_model(
        agent: Agent,
        mode: Mode,
        model: &str,
        f: impl FnOnce(&mut Channel<'_>, Capture, Receiver<Event>),
    ) {
        let (tx, rx) = mpsc::channel();
        let (_, input) = mpsc::channel();
        let launch = Launch {
            agent,
            acp_mode: None,
            images: vec![],
            profile: Default::default(),
            args: vec![],
        };
        let req = Request {
            exe: "dummy".into(),
            cwd: std::env::current_dir().unwrap(),
            lang: Lang::En,
            prompt: "test".into(),
            model: model.into(),
            mode,
            effort: None,
            provider: String::new(),
            session: None,
            temporary: false,
            extra_dirs: vec![],
        };
        let out = Capture::default();
        let mut ch = Channel {
            cx: Context {
                capture: None,
                tx: &tx,
                input: &input,
                req: &req,
                stop: &AtomicBool::new(false),
                launch: &launch,
                wake: None,
            },
            stdin: Input::Capture(Box::new(out.clone())),
            ready: false,
            done: false,
            requests: vec![],
            next: 0,
        };
        f(&mut ch, out, rx)
    }
    #[test]
    fn pi_waits_for_settlement_and_keeps_one_result_per_tool() {
        exchange(Agent::Pi, Mode::Read, |ch, out, rx| {
            let mut p = pi::Pi::default();
            p.start(ch).unwrap();
            assert_eq!(out.last()["type"], "get_state");
            let mut emit = |v: V| p.read(ch, &v).unwrap();
            emit(
                json!({"type":"response","command":"get_state","id":"get_state","success":true,"data":{"sessionId":"abc","model":{"id":"small","provider":"demo"}}}),
            );
            assert_eq!(out.last()["type"], "get_available_thinking_levels");
            emit(
                json!({"type":"response","command":"get_available_thinking_levels","id":"get_available_thinking_levels","success":true,"data":{"levels":["off","medium"]}}),
            );
            assert_eq!(out.last()["message"], "test");
            emit(
                json!({"type":"response","command":"prompt","id":"prompt","success":true,"data":{"disposition":"started"}}),
            );
            emit(
                json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","delta":"work"}}),
            );
            emit(
                json!({"type":"tool_execution_start","toolCallId":"c","toolName":"read","args":{"path":"x"}}),
            );
            emit(
                json!({"type":"tool_execution_update","toolCallId":"c","toolName":"read","partialResult":{"content":[{"type":"text","text":"a"}]}}),
            );
            emit(
                json!({"type":"tool_execution_end","toolCallId":"c","toolName":"read","durationMs":12,"result":{"content":[{"type":"text","text":"abc"}]}}),
            );
            emit(
                json!({"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"retry"}}),
            );
            emit(json!({"type":"agent_end","willRetry":true}));
            assert!(!ch.done);
            p.read(ch,&json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"done"}})).unwrap();
            p.read(ch,&json!({"type":"message_end","message":{"role":"assistant","stopReason":"stop","content":[{"type":"text","text":"done"}]}})).unwrap();
            p.read(ch, &json!({"type":"agent_settled","aborted":false}))
                .unwrap();
            assert!(ch.done);
            let events = rx.try_iter().collect::<Vec<_>>();
            assert_eq!(
                events
                    .iter()
                    .filter(|v| matches!(v, Event::Text(_)))
                    .count(),
                1
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|v| matches!(v, Event::Tool(_)))
                    .count(),
                2
            );
            assert!(
                events
                    .iter()
                    .any(|v| matches!(v,Event::Tool(t) if t.output=="abc"&& t.ms==Some(12)))
            );
            assert!(events.contains(&Event::Thinking("work".into())));
            assert!(events.contains(&Event::Session(
                Agent::Pi.session_key(&ch.cx.req.cwd, "abc")
            )));
        });
    }
    #[test]
    fn pi_permissions_and_answers_stay_scoped() {
        for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
            exchange(Agent::Pi, mode, |ch, out, _| {
                let mut p = pi::Pi::default();
                let mut command = Command::new("fixture");
                p.configure(&ch.cx, &mut command).unwrap();
                let has = |v: &str| command.get_args().any(|x| x == v);
                assert_eq!(has("--no-tools"), mode == Mode::Chat);
                assert_eq!(
                    has("--no-mcp") && has("--no-extensions"),
                    mode != Mode::Yolo
                );
                assert_eq!(has("read,grep,find,ls"), mode == Mode::Read);
                assert_eq!(has("read,grep,find,ls,edit,write"), mode == Mode::Edit);
                let v = json!({"type":"extension_ui_request","id":"q","method":"input","title":"Filename?"});
                p.read(ch, &v).unwrap();
                assert_eq!(ch.requests.len(), 1);
                p.reply(
                    ch,
                    &v,
                    &[json!({"id":"answer","kind":"text","value":"file.md"})],
                )
                .unwrap();
                assert_eq!(
                    out.last(),
                    json!({"type":"extension_ui_response","id":"q","value":"file.md"})
                );
                assert_eq!(p.cancel().unwrap()["type"], "abort");
            });
        }
    }
    #[test]
    fn jcode_passes_model_and_selected_provider_together() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            "[providers.Team]\nbase_url='https://example.invalid/v1'\napi_key='fixture'\n",
        )
        .unwrap();
        exchange(Agent::Jcode, Mode::Read, |ch, _, _| {
            for (provider, flag, value) in [
                ("opencode", "--provider", "opencode"),
                ("profile:Team", "--provider-profile", "Team"),
            ] {
                let req = Request {
                    provider: provider.into(),
                    model: "example-model".into(),
                    exe: "dummy".into(),
                    cwd: ".".into(),
                    lang: Lang::En,
                    prompt: "test".into(),
                    mode: Mode::Read,
                    effort: None,
                    session: None,
                    temporary: false,
                    extra_dirs: vec![],
                };
                let cx = Context {
                    capture: None,
                    req: &req,
                    tx: ch.cx.tx,
                    stop: ch.cx.stop,
                    input: ch.cx.input,
                    wake: None,
                    launch: ch.cx.launch,
                };
                let mut cmd = std::process::Command::new("dummy");
                cmd.env("JCODE_HOME", home.path());
                cx.extra(&mut cmd).unwrap();
                let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
                assert!(args.ends_with(&[flag, value, "--model", "example-model"]));
            }
        });
    }

    #[test]
    fn codex_requires_explicit_approval_and_avoids_duplicate_text() {
        let request = json!({"id":7,"method":"item/commandExecution/requestApproval","params":{"command":"echo ok"}});
        exchange(Agent::Codex, Mode::Read, |ch, out, _| {
            codex::Codex::default().read(ch, &request).unwrap();
            assert_eq!(out.last()["result"]["decision"], "decline");
        });
        exchange(Agent::Codex, Mode::Edit, |ch, out, rx| {
            let mut client = codex::Codex::default();
            client
                .read(ch, &json!({"id":2,"result":{"thread":{"id":"t"}}}))
                .unwrap();
            assert_eq!(out.last()["method"], "turn/start");
            client.read(ch, &request).unwrap();
            assert_eq!(ch.requests.len(), 1);
            client
                .reply(ch, &request, &[json!({"kind":"skipped"})])
                .unwrap();
            assert_eq!(out.last()["result"]["decision"], "decline");
            client
                .reply(
                    ch,
                    &request,
                    &[json!({"kind":"choice","value":Lang::En.t("agent_allow")})],
                )
                .unwrap();
            assert_eq!(out.last()["result"]["decision"], "accept");
            for event in [
                json!({"method":"item/agentMessage/delta","params":{"itemId":"a","delta":"ok"}}),
                json!({"method":"item/completed","params":{"item":{"id":"a","type":"agentMessage","text":"ok"}}}),
            ] {
                client.read(ch, &event).unwrap();
            }
            assert_eq!(
                rx.try_iter()
                    .filter(|e| matches!(e, Event::Text(_)))
                    .count(),
                1
            )
        })
    }
    #[test]
    fn claude_question_replies_use_the_matching_control_id() {
        exchange(Agent::Claude, Mode::Read, |ch, out, _| {
            let mut client = claude::Claude::default();
            let q = json!({"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Color?","options":[{"label":"Blue"}]}]}}});
            client.read(ch, &q).unwrap();
            assert_eq!(ch.requests.len(), 1);
            client
                .reply(ch, &q, &[json!({"id":"0","kind":"choice","value":"Blue"})])
                .unwrap();
            let answer = out.last();
            assert_eq!(answer["response"]["request_id"], "q1");
            assert_eq!(
                answer["response"]["response"]["updatedInput"]["answers"]["Color?"],
                "Blue"
            );
        })
    }
    #[test]
    fn full_access_is_scoped_to_the_explicit_agent() {
        exchange(Agent::Codex, Mode::Yolo, |ch, out, _| {
            codex::Codex::default()
                .read(ch, &json!({"id":1,"result":{}}))
                .unwrap();
            let p = &out.last()["params"];
            assert_eq!(p["sandbox"], "danger-full-access");
            assert_eq!(p["approvalPolicy"], "never");
        });
        for (mode, expected) in [
            (Mode::Read, "plan"),
            (Mode::Edit, "acceptEdits"),
            (Mode::Yolo, "bypassPermissions"),
        ] {
            exchange(Agent::Claude, mode, |ch, _, _| {
                let mut cmd = Command::new("fixture");
                claude::Claude::default()
                    .configure(&ch.cx, &mut cmd)
                    .unwrap();
                assert!(cmd.get_args().any(|arg| arg == expected));
            });
        }
        exchange(Agent::Jcode, Mode::Yolo, |ch, out, _| {
            let mut acp = acp::Acp::default();
            acp.read(ch, &json!({"id":2,"result":{"sessionId":"a"}}))
                .unwrap();
            let mut request = json!({"id":9,"method":"session/request_permission","params":{"sessionId":"b",
                "options":[{"kind":"allow_always","optionId":"always"},{"kind":"allow_once","optionId":"once"}]}});
            acp.read(ch, &request).unwrap();
            assert_eq!(out.last()["result"]["outcome"]["outcome"], "cancelled");
            request["params"]["sessionId"] = json!("a");
            acp.read(ch, &request).unwrap();
            assert_eq!(out.last()["result"]["outcome"]["optionId"], "once");
        })
    }

    #[test]
    fn acp_modes_models_and_effort_are_negotiated_before_prompt() {
        exchange(Agent::Acp, Mode::Read, |ch, out, _| {
            let mut client = acp::Acp::default();
            let launch = Launch {
                agent: Agent::Acp,
                acp_mode: Some("review".into()),
                images: vec![],
                args: vec![],
                profile: Default::default(),
            };
            let req = Request {
                exe: "fixture".into(),
                cwd: ".".into(),
                lang: Lang::En,
                prompt: "test".into(),
                model: "beta".into(),
                mode: Mode::Read,
                effort: Some(crate::effort::Effort::High),
                provider: String::new(),
                session: None,
                temporary: false,
                extra_dirs: vec![],
            };
            let mut ch = Channel {
                cx: Context {
                    capture: None,
                    launch: &launch,
                    req: &req,
                    tx: ch.cx.tx,
                    stop: ch.cx.stop,
                    input: ch.cx.input,
                    wake: None,
                },
                stdin: Input::Capture(Box::new(out.clone())),
                ready: false,
                done: false,
                requests: vec![],
                next: 0,
            };
            let options = json!([{"id":"access","category":"mode","currentValue":"normal","options":[{"value":"review","name":"Review"}]},
                {"id":"brain","category":"model","currentValue":"alpha","options":[{"value":"beta"}]},
                {"id":"depth","category":"thought_level","options":[{"value":"high"}]}]);
            client
                .read(
                    &mut ch,
                    &json!({"id":2,"result":{"sessionId":"a","configOptions":options}}),
                )
                .unwrap();
            assert_eq!(out.last()["params"]["value"], "review");
            client.read(&mut ch, &json!({"id":6,"result":{}})).unwrap();
            assert_eq!(out.last()["params"]["value"], "beta");
            assert_eq!(
                client
                    .read(&mut ch, &json!({"id":3,"result":{"configOptions":options}}))
                    .unwrap_err(),
                Lang::En.t("agent_model_mismatch")
            );
            assert!(!ch.ready);
            let mut options = options;
            options[1]["currentValue"] = json!("beta");
            client
                .read(&mut ch, &json!({"id":3,"result":{"configOptions":options}}))
                .unwrap();
            assert_eq!(out.last()["params"]["configId"], "depth");
            client.read(&mut ch, &json!({"id":5,"result":{}})).unwrap();
            assert_eq!(out.last()["method"], "session/prompt");
        });
    }

    #[test]
    fn jcode_notices_are_scoped_to_the_live_session_and_not_appended_to_text() {
        exchange(Agent::Jcode, Mode::Read, |ch, out, rx| {
            let mut client = acp::Acp::default();
            client.start(ch).unwrap();
            assert!(out.last()["params"]["clientCapabilities"]["session"]["notices"].is_object());
            client
                .read(ch, &json!({"id":2,"result":{"sessionId":"one"}}))
                .unwrap();
            for session in ["other", "one"] {
                client.read(ch,&json!({"method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"notice","title":"Background task","description":"Background task started abc123 · Build"}}})).unwrap();
            }
            let events: Vec<_> = rx
                .try_iter()
                .filter(|e| matches!(e, Event::Tool(_) | Event::Text(_)))
                .collect();
            assert!(
                matches!(events.as_slice(),[Event::Tool(t)] if t.background_id()==Some("abc123"))
            );
        })
    }

    #[test]
    fn antigravity_splits_variant_only_for_grouped_session_selectors() {
        exchange_model(
            Agent::Antigravity,
            Mode::Read,
            "gemini-test-high",
            |ch, out, _| {
                let mut acp = acp::Acp::default();
                let report = |model: &str, level: &str| {
                    json!({"sessionId":"s1","configOptions":[
                        {"id":"mode","category":"mode","currentValue":"plan","options":[{"value":"plan"}]},
                        {"id":"model","category":"model","currentValue":model,"options":[{"value":"gemini-test"}]},
                        {"id":"thinking_level","category":"thought_level","currentValue":level,"options":[{"value":"low"},{"value":"high"}]}
                    ]})
                };
                acp.read(ch, &json!({"id":2,"result":report("previous","low")}))
                    .unwrap();
                assert_eq!(out.last()["params"]["value"], "gemini-test");
                acp.read(ch, &json!({"id":3,"result":report("gemini-test","low")}))
                    .unwrap();
                assert_eq!(out.last()["params"]["value"], "high");
                acp.read(ch, &json!({"id":5,"result":report("gemini-test","high")}))
                    .unwrap();
                assert_eq!(out.last()["method"], "session/prompt");
                let mut caps = Capabilities::default();
                caps.models = vec!["gemini-test".into(), "gemini-test-high".into()];
                assert_eq!(
                    caps.resolve_model(Agent::Antigravity, "gemini-test-high"),
                    ("gemini-test-high", None)
                );
            },
        )
    }

    #[test]
    fn builtin_acp_selects_mode_before_prompt_and_never_auto_answers_questions() {
        for (a, mode, initial, wanted) in [
            (Agent::Muse, Mode::Read, "allowAll", "promptUnmatched"),
            (Agent::Muse, Mode::Yolo, "promptUnmatched", "allowAll"),
            (Agent::OpenCode, Mode::Read, "build", "plan"),
            (Agent::OpenCode, Mode::Edit, "plan", "build"),
            (Agent::Antigravity, Mode::Read, "default", "plan"),
            (Agent::Antigravity, Mode::Edit, "default", "accept-edits"),
            (Agent::Antigravity, Mode::Yolo, "plan", "default"),
        ] {
            exchange(a, mode, |ch, out, rx| {
                let mut acp = acp::Acp::default();
                let mut cmd = Command::new("stub");
                acp.configure(&ch.cx, &mut cmd).unwrap();
                assert_eq!(cmd.get_args().next().unwrap(), "acp");
                assert_eq!(
                    cmd.get_args()
                        .any(|arg| arg == "--dangerously-skip-permissions"),
                    a == Agent::Antigravity && mode == Mode::Yolo
                );
                let report = |active: &str| {
                    json!({"configOptions":[
                      {"id":"mode","category":"mode","currentValue":active,"options":[{"value":initial},{"value":wanted}]},
                      {"id":"model","category":"model","currentValue":"fixture/model","options":[{"value":"fixture/model"}]},
                      {"id":"thinking_level","category":"thought_level","currentValue":"medium","options":[{"value":"low"},{"value":"medium"}]}
                    ]})
                };
                let mut options = report(initial);
                options["sessionId"] = json!("s1");
                acp.read(ch, &json!({"id":2,"result":options})).unwrap();
                let request = out.last();
                assert_eq!(request["method"], "session/set_config_option");
                assert_eq!(request["params"]["value"], wanted);
                acp.read(ch, &json!({"id":6,"result":report(wanted)}))
                    .unwrap();
                assert_eq!(out.last()["method"], "session/prompt");
                assert!(rx.try_iter().any(|event|matches!(event,Event::AcpOptions(opt) if opt.levels==["low","medium"]&&opt.current==wanted)));
                let ask = json!({"id":"q","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"interaction_123","title":"Which?"},"options":[{"kind":"allow_once","optionId":"a","name":"Alpha"}]}});
                acp.read(ch, &ask).unwrap();
                assert!(
                    rx.try_iter()
                        .any(|e| matches!(e,Event::Questions(q) if q.len()==1))
                );
                acp.reply(
                    ch,
                    &ask,
                    &[json!({"kind":"choice","id":"question","value":"Alpha"})],
                )
                .unwrap();
                assert_eq!(out.last()["result"]["outcome"]["optionId"], "a");
                let form = json!({"id":20,"method":"elicitation/create","params":{"sessionId":"s1","mode":"form","message":"Inputs","requestedSchema":{"type":"object","required":["title"],"properties":{"title":{"type":"string"}}}}});
                acp.read(ch, &form).unwrap();
                acp.reply(
                    ch,
                    &form,
                    &[json!({"kind":"custom","id":"f0","value":"example"})],
                )
                .unwrap();
                assert_eq!(
                    out.last()["result"],
                    json!({"action":"accept","content":{"title":"example"}})
                );
            });
        }
    }
    #[test]
    fn muse_requires_acknowledged_permissions_even_when_current_mode_matches() {
        exchange(Agent::Muse, Mode::Read, |ch, out, _| {
            let mut acp = acp::Acp::default();
            let options = json!({"sessionId":"s1","configOptions":[{
                "id":"approval-policy","category":"mode","currentValue":"promptUnmatched",
                "options":[{"value":"promptUnmatched"},{"value":"allowAll"}]
            }]});
            acp.read(ch, &json!({"id":2,"result":options})).unwrap();
            let message = out.last();
            assert_eq!(message["method"], "session/set_config_option");
            assert_eq!(message["params"]["configId"], "approval-policy");
            assert!(acp.read(ch, &json!({"id":6,"result":{}})).is_err());
            assert!(!ch.ready);
        });
    }
    #[test]
    fn unattended_requests_never_wait_on_a_hidden_approval() {
        for agent in Agent::ALL.into_iter().filter(|a| !a.native()) {
            exchange(agent, Mode::Read, |ch, out, _| {
                let mut profile = Deck::new().agent_launch(agent, vec![]);
                profile.profile.unattended = true;
                let mut local = Channel {
                    cx: Context {
                        launch: &profile,
                        req: ch.cx.req,
                        input: ch.cx.input,
                        stop: ch.cx.stop,
                        tx: ch.cx.tx,
                        wake: None,
                        capture: None,
                    },
                    stdin: Input::Capture(Box::new(out)),
                    ready: true,
                    done: false,
                    requests: vec![],
                    next: 0,
                };
                assert_eq!(
                    local.approve(&json!({"id":1}), "test").unwrap_err(),
                    Lang::En.t("backend_interactive_task")
                );
                assert!(local.requests.is_empty());
            })
        }
    }
    #[test]
    fn builtin_read_mode_does_not_fall_back_to_build() {
        exchange(Agent::OpenCode, Mode::Read, |ch, _, _| {
            let mut client = acp::Acp::default();
            assert!(client.read(ch,&json!({"id":2,"result":{"sessionId":"x","configOptions":[{"id":"mode","category":"mode","currentValue":"build","options":[{"value":"build"}]}]}})).is_err());
            assert!(!ch.ready)
        })
    }
    #[test]
    fn jcode_recovers_only_the_automatic_list_after_an_answer() {
        for (mode, answer, notice, action, soft) in [
            (Mode::Read, true, true, "list", true),
            (Mode::Edit, true, true, "list", true),
            (Mode::Read, true, false, "list", false),
            (Mode::Read, false, true, "list", false),
            (Mode::Read, true, true, "cancel", false),
            (Mode::Edit, true, true, "cleanup", false),
            (Mode::Chat, true, true, "list", false),
            (Mode::Yolo, true, true, "list", false),
        ] {
            exchange(Agent::Jcode, mode, |ch, out, rx| {
                let mut client = acp::Acp::default();
                client
                    .read(ch, &json!({"id":2,"result":{"sessionId":"test:local"}}))
                    .unwrap();
                let prompt = out.last()["params"]["prompt"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                assert_eq!(prompt.contains("Sync wait"), mode != Mode::Yolo);
                let mut update = |u: V| {
                    client.read(ch,&json!({"method":"session/update","params":{"sessionId":"test:local","update":u}})).unwrap()
                };
                if answer {
                    update(
                        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Example."}}),
                    );
                }
                if notice {
                    update(
                        json!({"sessionUpdate":"notice","title":"Runtime","description":"⏳ Sync wait flag injected: 95% of recent working time spent waiting on tools."}),
                    );
                }
                update(
                    json!({"sessionUpdate":"tool_call","toolCallId":"call-1","title":"Managing background tasks","status":"pending"}),
                );
                update(
                    json!({"sessionUpdate":"tool_call_update","toolCallId":"call-1","rawInput":{"action":action}}),
                );
                assert!(!client.recover_rpc_error(&ch.cx, 4, "network error"));
                assert!(!client.recover_rpc_error(&ch.cx, 2, "Tool 'bg' is not allowed"));
                assert_eq!(
                    client.recover_rpc_error(&ch.cx, 4, "Tool 'bg' is not allowed"),
                    soft
                );
                let events = rx.try_iter().collect::<Vec<_>>();
                assert_eq!(events.iter().any(|ev|matches!(ev,Event::Signal(sig) if matches!(**sig,crate::studio::Signal::JcodeBackgroundWarning(_)))),soft);
                assert_eq!(
                    events.iter().any(
                        |ev| matches!(ev,Event::Tool(t) if t.id=="call-1"&&t.status==Status::Denied)
                    ),
                    mode != Mode::Yolo
                );
            })
        }
    }

    #[test]
    fn acp_suppresses_replay_and_never_grants_always() {
        exchange(Agent::Jcode, Mode::Read, |ch, out, rx| {
            let mut client = acp::Acp::default();
            let msg = json!({"method":"session/update","params":{"sessionId":"session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}}});
            client.read(ch, &msg).unwrap();
            assert!(rx.try_recv().is_err());
            client
                .read(ch, &json!({"id":2,"result":{"sessionId":"session"}}))
                .unwrap();
            assert_eq!(out.last()["method"], "session/prompt");
            client.read(ch, &msg).unwrap();
            assert_eq!(
                rx.try_iter()
                    .filter(|e| matches!(e, Event::Text(_)))
                    .count(),
                1
            );
            client.read(ch,&json!({"method":"session/request_permission","id":"p","params":{"sessionId":"session","options":[{"kind":"allow_always","optionId":"forever"}]}})).unwrap();
            assert_eq!(out.last()["result"]["outcome"]["outcome"], "cancelled");
            assert_eq!(client.cancel().unwrap()["method"], "session/cancel")
        })
    }
    // Deliberately do not read stdin. A synchronous write of a multi-MiB
    // request would block the same thread that has to stop this process.
    #[test]
    fn non_reading_child() {
        if std::env::var_os("DECKIYO_PIPE_FIXTURE").is_some() {
            std::thread::sleep(Duration::from_secs(8));
        }
    }

    #[test]
    fn full_stdin_pipe_does_not_block_cancel_or_handshake_timeout() {
        struct SendLarge;
        impl Protocol for SendLarge {
            fn configure(&self, _: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
                cmd.env("DECKIYO_PIPE_FIXTURE", "1")
                    .args(["--exact", "agents::transport::tests::non_reading_child"]);
                Ok(())
            }
            fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
                ch.send(json!({"payload":"x".repeat(2*1024*1024)}))
            }
            fn read(&mut self, _: &mut Channel<'_>, _: &V) -> Result<(), String> {
                Ok(())
            }
            fn reply(&mut self, _: &mut Channel<'_>, _: &V, _: &[V]) -> Result<(), String> {
                unreachable!()
            }
            fn cancel(&self) -> Option<V> {
                Some(json!({"cancel":true}))
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        for cancel in [true, false] {
            let (tx, rx) = mpsc::channel();
            let (_, input) = mpsc::channel();
            let mut launch = Deck::new().agent_launch(Agent::Acp, vec![]);
            launch.profile.limits =
                serde_json::from_value(json!({"handshake":if cancel {30} else {1}})).unwrap();
            let req = Request {
                exe: std::env::current_exe().unwrap(),
                cwd: tmp.path().into(),
                lang: Lang::En,
                prompt: String::new(),
                model: String::new(),
                mode: Mode::Read,
                effort: None,
                provider: String::new(),
                session: None,
                temporary: false,
                extra_dirs: vec![],
            };
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let watchdog = thread::spawn(move || {
                assert!(matches!(
                    rx.recv_timeout(Duration::from_secs(4)),
                    Ok(Event::Child(_))
                ));
                if cancel {
                    thread::sleep(Duration::from_millis(160));
                    flag.store(true, Ordering::Release);
                }
            });
            let started = Instant::now();
            let result = Channel::run(
                Context {
                    capture: None,
                    req: &req,
                    launch: &launch,
                    tx: &tx,
                    stop: &stop,
                    input: &input,
                    wake: None,
                },
                SendLarge,
            );
            watchdog.join().unwrap();
            assert!(started.elapsed() < Duration::from_secs(5));
            if cancel {
                assert_eq!(result, Ok(true));
            } else {
                assert_eq!(
                    result,
                    Err(Lang::En.t("agent_timeout").replace("{seconds}", "1"))
                );
            }
        }
    }

    #[test]
    fn cancellation_takes_priority_when_a_blocked_pipe_wakes() {
        struct Slow {
            tx: Sender<Vec<u8>>,
            resume: Receiver<()>,
        }
        impl Write for Slow {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.tx.send(bytes.to_vec()).unwrap();
                if bytes == b"first" {
                    self.resume.recv_timeout(Duration::from_secs(3)).unwrap();
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (tx, observed) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let mut pipe = Input::pipe(Slow { tx, resume });
        pipe.queue(b"first".to_vec(), Lang::En).unwrap();
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(3)).unwrap(),
            b"first"
        );
        pipe.queue(b"queued".to_vec(), Lang::En).unwrap();
        pipe.finish(Some(json!({"cancel":true})));
        release.send(()).unwrap();
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(3)).unwrap(),
            b"{\"cancel\":true}\n"
        );
        assert!(observed.recv_timeout(Duration::from_secs(3)).is_err());
    }
}
