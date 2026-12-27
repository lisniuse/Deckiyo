//! One live CodeWhale turn per job. The authenticated service owns the
//! conversation, pending requests and saved-session checkpoint.
use super::*;
use crate::manage::{assistant, segment};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::RecvTimeoutError;

fn settings(req: &Request) -> Value {
    let mut v = json!({"mode":"agent","allow_shell":req.mode==Mode::Yolo,
    "trust_mode":req.mode==Mode::Yolo,
    "permission_posture":match req.mode {
        Mode::Read|Mode::Chat=>"ask",Mode::Edit=>"accept_edits",Mode::Yolo=>"full_access"
    }});
    // CodeWhale defers non-core tools. Exact names make the four
    // desktop tools visible on the first request even in full access.
    let mut tools = match req.mode {
        Mode::Chat => vec![],
        Mode::Read => vec!["read", "list_dir", "file_search", "grep_files"],
        Mode::Edit => vec![
            "read",
            "list_dir",
            "file_search",
            "grep_files",
            "edit",
            "write",
        ],
        Mode::Yolo => vec!["*"],
    };
    if req.mode != Mode::Chat {
        tools.push("present");
    }
    tools.push("request_user_input");
    tools.extend(assistant::TOOLS);
    v["allowed_tools"] = json!(tools);
    v["dynamic_tools"] = assistant::specs();
    if !req.provider.is_empty() {
        v["model_provider"] = json!(req.provider);
    }
    if !req.model.is_empty() {
        v["model"] = json!(req.model);
    }
    if let Some(level) = req.effort {
        v["reasoning_effort"] = json!(level.flag());
    }
    v
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}
fn visible(v: &Value) -> bool {
    !matches!(field(v, "visibility"), "internal" | "hidden" | "private") && v["redacted"] != true
}

pub(crate) fn completed_image(item: &Value) -> Option<Tool> {
    let meta = &item["metadata"];
    let name = field(meta, "tool_name");
    if !visible(item)
        || !visible(meta)
        || meta["response_redacted"] == true
        || meta["is_error"] == true
        || !matches!(name, "read" | "read_file" | "view_image")
        || item["status"] != "completed"
    {
        return None;
    }
    let mut tool = Tool::start(
        field(item, "id").into(),
        name.into(),
        meta["tool_input"].clone(),
    );
    tool.image.as_ref()?;
    tool.status = Status::Success;
    Some(tool)
}

#[derive(Default)]
struct Output<'a> {
    snapshot: Option<&'a mut crate::rewind::files::Capture>,
    // Item details are cumulative on replay. Keep byte offsets so reconnecting
    // or receiving a final item after deltas cannot repeat the response.
    seen: HashMap<String, usize>,
    tools: HashMap<String, Status>,
    compactions: HashSet<String>,
    has_text: [bool; 2],
}
impl Output<'_> {
    fn text(&mut self, tx: &Sender<Event>, id: &str, kind: &str, text: &str, delta: bool) {
        if id.is_empty() || !matches!(kind, "agent_message" | "agent_reasoning") {
            return;
        }
        let stream = usize::from(kind == "agent_reasoning");
        let n = self.seen.entry(id.into()).or_default();
        let Some(part) = (if delta { Some(text) } else { text.get(*n..) }) else {
            return;
        };
        if part.is_empty() {
            return;
        }
        let separate = *n == 0 && self.has_text[stream];
        self.has_text[stream] = true;
        *n += part.len();
        let text = if separate {
            format!("\n\n{part}")
        } else {
            part.to_owned()
        };
        let _ = tx.send(if kind == "agent_reasoning" {
            Event::Thinking(text)
        } else {
            Event::Text(text)
        });
    }
    fn item(&mut self, tx: &Sender<Event>, item: &Value, l: Lang) {
        let meta = &item["metadata"];
        if !visible(item) || !visible(meta) {
            return;
        }
        let id = field(item, "id");
        let detail = field(item, "detail");
        let kind = field(item, "kind");
        if kind == "context_compaction" {
            // Snapshots can replay completed items while a later compaction is active.
            let active = !self.compactions.is_empty();
            match field(item, "status") {
                "in_progress" => {
                    self.compactions.insert(id.to_owned());
                }
                "completed" | "failed" | "interrupted" | "canceled" | "cancelled" => {
                    self.compactions.remove(id);
                }
                _ => return,
            }
            let now_active = !self.compactions.is_empty();
            if active != now_active {
                let _ = tx.send(Event::Compacting(now_active));
            }
            return;
        }
        if kind != "tool_call" {
            self.text(tx, id, kind, detail, false);
            return;
        }
        let name = field(meta, "tool_name");
        if name.is_empty() || id.is_empty() {
            return;
        }
        let status = match field(item, "status") {
            "completed" if meta["is_error"] == true => Status::Failed,
            "completed" if name == "present" && meta["response_redacted"] == true => {
                Status::Unknown
            }
            "completed" => Status::Success,
            "interrupted" | "canceled" => Status::Stopped,
            "failed" => Status::Failed,
            "denied" => Status::Denied,
            _ => Status::Running,
        };
        let old = self.tools.insert(id.into(), status);
        if let Some(c) = &mut self.snapshot
            && old != Some(status)
            && matches!(
                name,
                "write"
                    | "edit"
                    | "write_file"
                    | "edit_file"
                    | "apply_patch"
                    | "delete_file"
                    | "file"
                    | "delete"
                    | "multiedit"
            )
            && meta["input_redacted"] != true
            && meta["response_redacted"] != true
        {
            // Use the structured call input for verification, never the result
            // text. Do not put private metadata in the displayed activity.
            let input = match &meta["tool_input"] {
                Value::String(raw) => raw.clone(),
                Value::Null if status == Status::Running => detail.to_owned(),
                Value::Null => String::new(),
                value => value.to_string(),
            };
            c.observe(&Tool {
                id: id.into(),
                name: name.into(),
                input,
                status,
                ..Default::default()
            });
        }
        if old.is_none() {
            let mut call = completed_image(item).unwrap_or_else(|| {
                let input = if name == "present" && !meta["tool_input"].is_null() {
                    meta["tool_input"].clone()
                } else if status == Status::Running && name != "request_user_input" {
                    serde_json::from_str(detail).unwrap_or_default()
                } else {
                    Value::Null
                };
                Tool::start(id.into(), name.into(), input)
            });
            call.status = Status::Running;
            let _ = tx.send(Event::Tool(call));
        }
        if status != Status::Running && old != Some(status) {
            let output = if name == "request_user_input" || meta["response_redacted"] == true {
                if status == Status::Success && name == "request_user_input" {
                    l.t("ask_sent").into()
                } else {
                    String::new()
                }
            } else {
                pretty(Value::String(detail.into()))
            };
            let _ = tx.send(Event::Tool(Tool {
                id: id.into(),
                name: name.into(),
                status,
                output,
                presented: if name == "present" && status == Status::Success {
                    crate::deliverables::paths(&meta["tool_input"])
                } else {
                    Vec::new()
                },
                ms: meta["duration_ms"].as_u64(),
                ..Default::default()
            }));
        }
    }
}

struct Turn<'a> {
    req: &'a Request,
    api: &'a Api,
    path: String,
    thread: String,
    id: String,
    lang: Lang,
    tx: &'a Sender<Event>,
    wake: Option<&'a cpui::Waker>,
}
impl Turn<'_> {
    fn interrupt(&self) -> Result<(), String> {
        self.api.request(
            "POST",
            &format!("{}/turns/{}/interrupt", self.path, self.id),
            &json!({}),
            self.lang,
        )?;
        Ok(())
    }
    fn questions(&self, snap: &Value) -> Result<Vec<Form>, String> {
        let mut forms = vec![];
        for row in rows(&snap["pending_user_inputs"])
            .iter()
            .filter(|q| q["turn_id"] == self.id)
        {
            let form = Form::parse(row).ok_or_else(|| self.lang.t("ask_invalid").to_owned())?;
            forms.push(form);
        }
        Ok(forms)
    }
    fn update(&self, forms: Vec<Form>) {
        let show = !forms.is_empty();
        let _ = self.tx.send(Event::Questions(forms));
        if show && let Some(wake) = self.wake {
            wake.wake();
        }
    }
    fn watch(
        &self,
        stop: &AtomicBool,
        input: &Receiver<Reply>,
        snapshot: Option<&mut crate::rewind::files::Capture>,
    ) -> Result<Value, String> {
        let l = self.lang;
        let mut calls = Calls::default();
        let mut out = Output {
            snapshot,
            ..Default::default()
        };
        let mut children = None;
        let observe = |item: &Value, watch: &mut Option<crate::agents::children::whale::Watch>| {
            if !stop.load(Ordering::Acquire) && crate::agents::children::whale::observed(item) {
                if let Some(current) = watch {
                    current.refresh();
                    return;
                }
                *watch = Some(crate::agents::children::whale::Watch::start(
                    self.api,
                    self.req,
                    &self.thread,
                    &self.id,
                    self.tx,
                    self.wake,
                ));
            }
        };
        let mut interrupted = false;
        let mut failures = 0;
        let mut canceled_at = None;
        'sync: loop {
            let snap = self.api.request("GET", &self.path, &Value::Null, l)?;
            let turn = rows(&snap["turns"])
                .iter()
                .find(|v| v["id"] == self.id)
                .ok_or_else(|| l.t("runtime_error").to_owned())?;
            for item in rows(&snap["items"])
                .iter()
                .filter(|i| i["turn_id"] == self.id)
            {
                out.item(self.tx, item, l);
                observe(item, &mut children);
            }
            if matches!(
                field(turn, "status"),
                "completed" | "interrupted" | "failed" | "canceled" | "cancelled"
            ) {
                self.update(vec![]);
                return Ok(turn.clone());
            }
            let mut pending = self.pending(&snap, &mut calls)?;
            self.update(pending.clone());
            let seq = snap["latest_seq"]
                .as_u64()
                .ok_or_else(|| l.t("runtime_error").to_owned())?;
            let events = self.api.events(&self.path, seq, self.id.clone());
            let started = std::time::Instant::now();
            loop {
                if stop.load(Ordering::Acquire) && !interrupted {
                    children.take();
                    self.interrupt()?;
                    interrupted = true;
                    canceled_at = Some(std::time::Instant::now());
                }
                if canceled_at.is_some_and(|t| t.elapsed() > Duration::from_secs(15)) {
                    return Err(l.t("interrupted").into());
                }
                if !interrupted && let Ok(reply) = input.try_recv() {
                    if let Reply::StopChild(ticket) = reply {
                        if !children.as_ref().is_some_and(|watch| watch.cancel(ticket)) {
                            let _ = self.tx.send(Event::ChildControl(
                                crate::agents::children::Change::Refused(ticket),
                            ));
                        }
                        continue;
                    }
                    if let Reply::Steer(text) = reply {
                        let ok = pending.is_empty()
                            && self
                                .api
                                .request(
                                    "POST",
                                    &format!("{}/turns/{}/steer", self.path, self.id),
                                    &json!({"prompt":text}),
                                    l,
                                )
                                .is_ok_and(|r| r["id"] == self.id);
                        let _ = self.tx.send(crate::studio::Signal::Steered(ok).event());
                        continue;
                    }
                    let Some(pos) = pending.iter().position(|q| q.id == reply.id()) else {
                        continue;
                    };
                    match reply {
                        Reply::Steer(_) | Reply::StopChild(_) => unreachable!(),
                        Reply::Answers { id, body } => {
                            let path = format!(
                                "user-input/{}/{}",
                                self.thread,
                                segment(&id).map_err(|_| l.t("ask_invalid"))?
                            );
                            if !self
                                .api
                                .request("POST", &path, &body, l)
                                .is_ok_and(|v| v["ok"] == true && v["delivered"] != false)
                            {
                                let _ = self.tx.send(Event::AnswerFailed(id));
                                continue 'sync;
                            }
                        }
                        Reply::Decision { id, approved, key } => {
                            self.decide(&mut calls, &id, approved, &key, stop)?
                        }
                    }
                    pending.remove(pos);
                    self.update(pending.clone());
                }
                let e = match events.recv_timeout(Duration::from_millis(60)) {
                    Ok(e) => e,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => {
                        if started.elapsed() < Duration::from_secs(1) {
                            failures += 1;
                            if failures > 3 {
                                return Err(l.t("runtime_error").into());
                            }
                            thread::sleep(Duration::from_millis(200));
                        } else {
                            failures = 0
                        }
                        continue 'sync;
                    }
                };
                if e["thread_id"] != self.thread || e["turn_id"] != self.id {
                    continue;
                }
                let p = &e["payload"];
                match field(&e, "kind") {
                    "item.delta" if visible(p) && visible(&p["metadata"]) => out.text(
                        self.tx,
                        field(&e, "item_id"),
                        field(p, "kind"),
                        field(p, "delta"),
                        true,
                    ),
                    "item.started" | "item.completed" | "item.failed" | "item.interrupted"
                    | "item.canceled" | "item.cancelled" => {
                        out.item(self.tx, &p["item"], l);
                        observe(&p["item"], &mut children);
                    }
                    "user_input.required"
                    | "user_input.answered"
                    | "user_input.canceled"
                    | "tool_call.requested"
                    | "tool_call.canceled"
                    | "tool_call.timeout"
                    | "tool_call.resolved"
                    | "approval.required" => {
                        let snap = self.api.request("GET", &self.path, &Value::Null, l)?;
                        pending = self.pending(&snap, &mut calls)?;
                        self.update(pending.clone());
                    }
                    "turn.completed" | "turn.interrupted" | "turn.failed" => continue 'sync,
                    _ => {}
                }
            }
        }
    }
}

pub(super) fn run(
    api: &Api,
    req: &Request,
    tx: &Sender<Event>,
    stop: &AtomicBool,
    input: &Receiver<Reply>,
    wake: Option<&cpui::Waker>,
    snapshot: Option<&mut crate::rewind::files::Capture>,
) -> Result<bool, String> {
    if stop.load(Ordering::Acquire) {
        return Ok(true);
    }
    let l = req.lang;
    let invalid = || l.t("runtime_error").to_owned();
    let cfg = settings(req);
    let raw = if let Some(id) = &req.session {
        let name = segment(id).map_err(|_| invalid())?;
        let r = api.request(
            "POST",
            &format!("sessions/{name}/resume-thread"),
            &json!({"mode":"agent"}),
            l,
        )?;
        field(&r, "thread_id").to_owned()
    } else {
        // Execution authority and tool grants belong to this turn only.
        let mut create = json!({"workspace":req.cwd,"mode":"agent","permission_posture":"ask","allow_shell":false,"trust_mode":false});
        for key in ["model", "model_provider"] {
            if !cfg[key].is_null() {
                create[key] = cfg[key].clone();
            }
        }
        let r = api.request("POST", "threads", &create, l)?;
        field(&r, "id").to_owned()
    };
    let thread = segment(&raw).map_err(|_| invalid())?;
    let path = format!("threads/{thread}");
    if req.temporary {
        crate::workspaces::register_thread(&req.cwd, &raw).map_err(|_| l.t("cleanup_pending"))?;
    }
    let mut body = cfg;
    body["prompt"] = json!(req.prompt);
    body["expected_workspace"] = json!(req.cwd);
    if stop.load(Ordering::Acquire) {
        return Ok(true);
    }
    // Never replay a prompt via exec after admission, including on network loss.
    let r = api.request("POST", &format!("{path}/turns"), &body, l)?;
    let id = segment(field(&r["turn"], "id")).map_err(|_| invalid())?;
    let live = Turn {
        req,
        api,
        path,
        thread,
        id,
        lang: l,
        tx,
        wake,
    };
    if api.can_steer {
        let _ = tx.send(crate::studio::Signal::Ready.event());
    }
    let turn = live.watch(stop, input, snapshot).inspect_err(|_| {
        let _ = live.interrupt();
    })?;
    if !matches!(
        field(&turn, "status"),
        "interrupted" | "canceled" | "cancelled"
    ) && let Ok(info) = api.request("GET", &format!("{}/context", live.path), &Value::Null, l)
    {
        let _ = tx.send(crate::studio::Signal::window(&info).event());
    }
    if turn["status"] == "completed"
        && let Ok(info) = api.request("GET", "apps/mcp/servers", &Value::Null, l)
        && let Some(servers) = info["servers"].as_array()
    {
        let _ = tx.send(crate::studio::Signal::servers(servers).event());
    }
    let usage = &turn["usage"];
    if let Some(cost) = usage["cost_usd"].as_f64() {
        let _ = tx.send(crate::studio::Signal::Cost(cost).event());
    }
    if let (Some(a), Some(b)) = (
        usage["input_tokens"].as_u64(),
        usage["output_tokens"].as_u64(),
    ) {
        let _ = tx.send(Event::Usage(a, b));
    }
    let stopped = matches!(
        field(&turn, "status"),
        "interrupted" | "canceled" | "cancelled"
    );
    if turn["status"] == "failed" {
        let err = turn["error"]["message"]
            .as_str()
            .or_else(|| turn["error"].as_str())
            .unwrap_or(l.t("run_error"));
        let _ = tx.send(Event::Error(err.into()));
    }
    let saved = api.request("PUT", "sessions", &json!({"thread_id":live.thread}), l)?;
    let session = field(&saved, "session_id");
    if session.is_empty() {
        return Err(l.t("no_session").into());
    }
    let _ = tx.send(Event::Session(session.into()));
    if stopped && let Some(home) = crate::history::home() {
        let count = crate::history::snapshot_count(&home, session);
        if count > 0 && crate::history::latest(&home, session, &req.prompt).is_some() {
            let _ = tx.send(Event::Interrupted(session.into(), count - 1));
        }
    }
    Ok(stopped)
}

#[derive(Default)]
struct Calls {
    proposals: HashMap<String, (Value, assistant::Plan)>,
    resolved: std::collections::HashSet<String>,
}
impl Turn<'_> {
    fn result(&self, call: &str, result: Result<Value, String>) -> Result<(), String> {
        let id = segment(call).map_err(|_| self.lang.t("ask_invalid"))?;
        let path = format!("{}/turns/{}/tool-calls/{id}/result", self.path, self.id);
        let success = result.is_ok();
        let text = match result {
            Ok(data) => data.to_string(),
            Err(message) => message,
        };
        let body = json!({"success":success,"content":[{"type":"input_text","text":text}]});
        self.api
            .request("POST", &path, &body, self.lang)
            .map(|_| ())
            .map_err(|_| self.lang.t("review_failed").to_owned())
    }
    fn pending(&self, snap: &Value, calls: &mut Calls) -> Result<Vec<Form>, String> {
        let l = self.lang;
        if rows(&snap["pending_approvals"])
            .iter()
            .any(|a| a["turn_id"] == self.id)
        {
            return Err(l.t("ask_approval").into());
        }
        let mut forms = self.questions(snap)?;
        let requests = rows(&snap["pending_dynamic_tool_calls"]);
        calls
            .proposals
            .retain(|_, (call, _)| requests.contains(call));
        for call in requests
            .iter()
            .filter(|v| v["thread_id"] == self.thread && v["turn_id"] == self.id)
        {
            let id = field(call, "call_id");
            segment(id).map_err(|_| l.t("ask_invalid"))?;
            if calls.resolved.contains(id) {
                continue;
            }
            let key = format!("review/{id}");
            if let Some(review) = calls.proposals.get(&key).and_then(|(_, p)| p.review()) {
                forms.push(Form::review(id, review));
            } else {
                let result = match assistant::plan(self.api, self.req, call) {
                    Ok(assistant::Plan::List(items)) => Ok(items),
                    Ok(plan) => {
                        let review = plan.review().ok_or_else(|| l.t("review_invalid"))?;
                        forms.push(Form::review(id, review));
                        calls.proposals.insert(key, (call.clone(), plan));
                        continue;
                    }
                    Err(e) => Err(
                        if [
                            "route_invalid",
                            "review_workspace",
                            "review_invalid",
                            "task_target_error",
                        ]
                        .iter()
                        .any(|k| e == l.t(k))
                        {
                            e
                        } else {
                            l.t("review_failed").into()
                        },
                    ),
                };
                calls.resolved.insert(id.to_owned());
                self.result(id, result)?;
            }
        }
        Ok(forms)
    }
    fn decide(
        &self,
        calls: &mut Calls,
        key: &str,
        approved: bool,
        secret: &str,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let Some((call, plan)) = calls.proposals.remove(key) else {
            return Ok(());
        };
        let id = field(&call, "call_id");
        if !calls.resolved.insert(id.to_owned()) {
            return Ok(());
        }
        let l = self.lang;
        let result = if approved {
            // Serialize confirmed changes across parallel chats. Revalidate
            // the pending call and the preview after acquiring the lock.
            static WRITES: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _guard = WRITES.lock().map_err(|_| l.t("review_failed"))?;
            let snap = self.api.request("GET", &self.path, &Value::Null, l)?;
            if !rows(&snap["pending_dynamic_tool_calls"]).contains(&call)
                || stop.load(Ordering::Acquire)
            {
                return Ok(());
            }
            if let Ok(current) = assistant::plan(self.api, self.req, &call)
                && current.review() == plan.review()
                && !stop.load(Ordering::Acquire)
            {
                let result = plan.execute(self.api, self.req, secret);
                if result.is_ok() {
                    let _ = self
                        .tx
                        .send(Event::Applied(matches!(plan, assistant::Plan::Model(..))));
                }
                result.map_err(|err| {
                    if err == l.t("route_pending") {
                        err
                    } else {
                        l.t("review_failed").into()
                    }
                })
            } else {
                Err(l.t("route_conflict").into())
            }
        } else {
            Err(l.t("review_declined").into())
        };
        self.result(id, result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completed_runtime_tools_can_prove_a_turn_without_exposing_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let mut capture = crate::rewind::files::begin(dir.path(), cwd.path()).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut out = Output {
            snapshot: Some(&mut capture),
            ..Default::default()
        };
        let done = json!({"id":"a","kind":"tool_call","status":"completed","detail":"success",
            "metadata":{"tool_name":"write","tool_input":{"path":"demo.txt","content":"local sample"}}});
        std::fs::write(cwd.path().join("demo.txt"), "local sample").unwrap();
        out.item(&tx, &done, Lang::En);
        out.item(&tx, &done, Lang::En);
        drop(out);
        let id = capture.finish().unwrap();
        let shown = crate::rewind::files::review(dir.path(), cwd.path(), id).unwrap();
        assert_eq!(shown[0].after.as_deref(), Some("local sample"));
        assert!(
            rx.try_iter().all(
                |event| !matches!(event,Event::Tool(ref t) if t.input.contains("local sample"))
            )
        );
    }
    #[test]
    fn runtime_receipt_strings_and_replayed_edits_prove_only_visible_files() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let file = cwd.path().join("fixture.txt");
        std::fs::write(&file, "before\n").unwrap();
        let mut capture = crate::rewind::files::begin(dir.path(), cwd.path()).unwrap();
        let (tx, _) = mpsc::channel();
        let mut out = Output {
            snapshot: Some(&mut capture),
            ..Default::default()
        };
        let raw =
            json!({"action":"edit","path":"fixture.txt","oldText":"before","newText":"after"})
                .to_string();
        let mut item = json!({"id":"call1","kind":"tool_call","status":"in_progress","detail":raw,
            "metadata":{"tool_name":"file","tool_input":raw}});
        out.item(&tx, &item, Lang::En);
        std::fs::write(&file, "after\n").unwrap();
        item["status"] = json!("completed");
        item["detail"] = json!("ok");
        out.item(&tx, &item, Lang::En);
        out.item(&tx, &item, Lang::En);
        std::fs::write(cwd.path().join("private.txt"), "excluded").unwrap();
        out.item(&tx,&json!({"id":"call2","kind":"tool_call","status":"completed","metadata":{
           "tool_name":"write","tool_input":json!({"path":"private.txt","content":"excluded"}).to_string(),
           "input_redacted":true
        }}),Lang::En);
        drop(out);
        let pair = crate::rewind::files::review(dir.path(), cwd.path(), capture.finish().unwrap())
            .unwrap();
        assert_eq!(pair.len(), 1);
        assert_eq!(pair[0].before.as_deref(), Some("before\n"));
        assert_eq!(pair[0].after.as_deref(), Some("after\n"));
    }
    #[test]
    fn compaction_tracks_live_items_across_snapshots_and_terminal_events() {
        let (tx, rx) = mpsc::channel();
        let mut out = Output::default();
        let mut item = |id: &str, status: &str| {
            out.item(&tx, &json!({"id":id, "kind":"context_compaction","status":status,"detail":"private summary"}), Lang::En);
        };
        for end in ["completed", "failed", "interrupted", "canceled"] {
            item("live", "in_progress");
            item("live", "in_progress");
            item("previous", "completed");
            item("live", end);
            item("live", end);
            assert_eq!(
                rx.try_iter().collect::<Vec<_>>(),
                [Event::Compacting(true), Event::Compacting(false)]
            );
        }
    }
    #[test]
    fn replay_reconciles_stream_without_exposing_answers() {
        let mut out = Output::default();
        let (tx, rx) = mpsc::channel();
        out.text(&tx, "m", "agent_message", "你", true);
        let item = json!({"id":"m","kind":"agent_message","detail":"你好"});
        out.item(&tx, &item, Lang::En);
        out.item(&tx, &item, Lang::En);
        out.item(&tx,&json!({"id":"z","kind":"agent_message","metadata":{"visibility":"internal"},"detail":"secret"}),Lang::En);
        out.item(&tx,&json!({"id":"t","kind":"tool_call","status":"completed","metadata":{"tool_name":"request_user_input"},"detail":"secret"}),Lang::En);
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0], Event::Text("你".into()));
        assert_eq!(events[1], Event::Text("好".into()));
        assert!(!format!("{events:?}").contains("secret"));
    }
    #[test]
    fn presentations_survive_completed_only_replays() {
        let mut out = Output::default();
        let (tx, rx) = mpsc::channel();
        for (id, hidden, failed) in [
            ("ok", false, false),
            ("private", true, false),
            ("error", false, true),
        ] {
            let item = json!({"id":id,"kind":"tool_call","status":"completed","metadata":{
                "tool_name":"present", "tool_input":{"files":[format!("{id}.md")]},
                "is_error":failed,"response_redacted":hidden}});
            for _ in 0..2 {
                out.item(&tx, &item, Lang::En);
            }
        }
        let mut activity = Activity::default();
        for event in rx.try_iter() {
            if let Event::Tool(tool) = event {
                activity.append(tool);
            }
        }
        let files: Vec<_> = crate::deliverables::files(&activity)
            .map(|(p, _)| p)
            .collect();
        assert_eq!(files, [std::path::Path::new("ok.md")]);
    }

    #[test]
    fn client_management_never_enables_shell_or_edits() {
        for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
            let r = Request {
                temporary: false,
                extra_dirs: vec![],
                lang: Lang::En,
                exe: "fixture".into(),
                cwd: ".".into(),
                model: "model".into(),
                mode,
                effort: Some(Effort::High),
                session: None,
                provider: "test".into(),
                prompt: "test".into(),
            };
            let v = settings(&r);
            assert_eq!(v["allow_shell"], mode == Mode::Yolo);
            assert_eq!(v["trust_mode"], mode == Mode::Yolo);
            assert_eq!(v["reasoning_effort"], "high");
            assert_eq!(v["model_provider"], "test");
            assert_eq!(rows(&v["dynamic_tools"]).len(), 4);
            let tools = rows(&v["allowed_tools"]);
            assert_eq!(tools.contains(&json!("present")), mode != Mode::Chat);
            if mode != Mode::Yolo {
                assert!(tools.contains(&json!("request_user_input")));
                assert_eq!(tools.contains(&json!("read")), mode != Mode::Chat);
                assert_eq!(tools.contains(&json!("write")), mode == Mode::Edit);
                assert!(!tools.contains(&json!("shell")));
            }
        }
    }
}
