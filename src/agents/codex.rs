use super::{
    transport::{allowed, choices, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::{collections::HashSet, process::Command};

#[derive(Default)]
pub(super) struct Codex {
    children: children::Tracker,
    thread: String,
    turn: String,
    streamed: HashSet<String>,
    background: HashSet<String>,
}

impl Protocol for Codex {
    fn children(&mut self) -> Option<&mut children::Tracker> {
        Some(&mut self.children)
    }
    fn configure(&self, _: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        cmd.args(["app-server", "--listen", "stdio://"]);
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        ch.rpc(1,"initialize",json!({"clientInfo":{"name":"deckiyo","title":"Deckiyo","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}))
    }
    fn steer(&mut self, ch: &mut Channel<'_>, text: String) -> bool {
        !self.turn.is_empty() && ch.rpc(61,"turn/steer",json!({"threadId":self.thread,"expectedTurnId":self.turn,"input":[{"type":"text","text":text,"text_elements":[]}]})).is_ok()
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        self.children.codex(ch, v, &self.thread, &self.turn);
        let p = &v["params"];
        let c = &ch.cx;
        let method = s(v, "method");
        if !method.is_empty() && !v["id"].is_null() {
            return match method {
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    if c.mode() != Mode::Edit {
                        return ch.result(v, json!({"decision":"decline"}));
                    }
                    let detail = format!(
                        "{method}\n{}\n{}\n{}",
                        s(p, "command"),
                        s(p, "reason"),
                        s(p, "grantRoot")
                    );
                    ch.approve(v, detail.trim())
                }
                "item/permissions/requestApproval" => {
                    ch.result(v, json!({"permissions":{},"scope":"turn"}))
                }
                "item/tool/requestUserInput" => {
                    let mut qs = p["questions"].clone();
                    for q in qs.as_array_mut().ok_or_else(|| ch.error())? {
                        if q["isSecret"] == true {
                            return ch.unsupported(v);
                        }
                        q["allow_free_text"] =
                            json!(q["isOther"] == true || q["options"].is_null());
                        if q["options"].is_null() {
                            q["options"] = json!([])
                        }
                    }
                    ch.ask(v, qs)
                }
                "mcpServer/elicitation/request" => ch.result(v, json!({"action":"decline"})),
                _ => ch.unsupported(v),
            };
        }
        let res = &v["result"];
        use crate::studio::Signal;
        match v["id"].as_u64() {
            Some(61) => {
                c.emit(
                    Signal::Steered(!self.turn.is_empty() && res["turnId"] == self.turn).event(),
                );
                return Ok(());
            }
            Some(62) => {
                if let Some(rows) = res["data"].as_array() {
                    c.emit(Signal::servers(rows).event());
                }
                return Ok(());
            }
            Some(63) => {
                if !res["rateLimits"].is_null() {
                    c.emit(Signal::quota(&res["rateLimits"]).event());
                }
                return Ok(());
            }
            Some(1) => {
                ch.send(json!({"jsonrpc":"2.0","method":"initialized"}))?;
                let c = &ch.cx;
                let edit = c.mode() == Mode::Edit;
                let sandbox = match c.mode() {
                    Mode::Edit => "workspace-write",
                    Mode::Yolo => "danger-full-access",
                    _ => "read-only",
                };
                let mut params = json!({"cwd":c.req.cwd,"sandbox":sandbox,
                    "approvalPolicy":if edit{"on-request"}else{"never"},"approvalsReviewer":"user"});
                let guide = c.launch.profile.guidance();
                if !guide.is_empty() {
                    params["developerInstructions"] = json!(guide)
                }
                if c.req.temporary {
                    params["ephemeral"] = json!(true);
                }
                if !c.req.model.is_empty() {
                    params["model"] = json!(c.req.model)
                }
                if c.launch
                    .profile
                    .active()
                    .is_some_and(|p| !p.value.is_empty())
                {
                    params["modelProvider"] = json!("deckiyo_custom");
                }
                let method = if let Some(id) = c.session()? {
                    params["threadId"] = json!(id);
                    params["excludeTurns"] = json!(true);
                    "thread/resume"
                } else {
                    "thread/start"
                };
                return ch.rpc(2, method, params);
            }
            Some(2) => {
                if c.launch
                    .profile
                    .active()
                    .is_some_and(|p| !p.value.is_empty())
                    && res["modelProvider"]
                        .as_str()
                        .is_some_and(|p| p != "deckiyo_custom")
                {
                    return Err(c.lang().t("agent_provider_mismatch").into());
                }
                self.thread = s(&res["thread"], "id").into();
                ch.session(&self.thread)?;
                if (c.req.model.is_empty() || c.launch.profile.diagnostic)
                    && !s(res, "model").is_empty()
                {
                    c.emit(Event::ActualModel(s(res, "model").into()));
                }
                if c.launch.profile.compact {
                    if c.session()?.is_none() {
                        return Err(ch.error());
                    }
                    return ch.rpc(3, "thread/compact/start", json!({"threadId":self.thread}));
                }
                let mut input = vec![];
                if !c.req.prompt.is_empty() {
                    input.push(json!({"type":"text","text":c.req.prompt,"text_elements":[]}))
                }
                for file in &c.launch.images {
                    input.push(json!({"type":"localImage","path":file}))
                }
                let mut params = json!({"threadId":self.thread,"input":input});
                if !c.req.model.is_empty() {
                    params["model"] = json!(c.req.model);
                }
                if let Some(level) = c.req.effort {
                    let effort = match level.agent_flag() {
                        "max" => "xhigh",
                        other => other,
                    };
                    if matches!(
                        effort,
                        "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
                    ) {
                        params["effort"] = json!(effort)
                    }
                }
                if !c.launch.profile.diagnostic {
                    ch.rpc(62, "mcpServerStatus/list", json!({"limit":100}))?;
                    ch.rpc(63, "account/rateLimits/read", json!({}))?;
                }
                return ch.rpc(3, "turn/start", params);
            }
            Some(3) => {
                self.turn = s(&res["turn"], "id").into();
                c.emit(Signal::Ready.event());
                ch.ready = true;
                return Ok(());
            }
            _ => {}
        }
        if self.thread.is_empty() || p["threadId"].as_str().is_some_and(|id| id != self.thread) {
            return Ok(());
        }
        match method {
            "turn/started" => {
                self.turn = s(&p["turn"], "id").into();
                ch.ready = true
            }
            "item/agentMessage/delta" | "item/plan/delta" => {
                self.streamed.insert(s(p, "itemId").into());
                c.emit(Event::Text(s(p, "delta").into()))
            }
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                c.emit(Event::Thinking(s(p, "delta").into()))
            }
            "turn/plan/updated" => c.emit(Signal::plan(&p["plan"]).event()),
            "account/updated" => {
                c.emit(Signal::Quota(vec![], crate::studio::QuotaChange::clear()).event())
            }
            "account/rateLimits/updated" => c.emit(Signal::quota(&p["rateLimits"]).event()),
            "thread/tokenUsage/updated" => {
                c.emit(
                    Signal::Window(
                        p["tokenUsage"]["last"]["totalTokens"].as_u64(),
                        p["tokenUsage"]["modelContextWindow"].as_u64(),
                        false,
                    )
                    .event(),
                );
                let usage = &p["tokenUsage"]["last"];
                if let (Some(a), Some(b)) = (
                    usage["inputTokens"].as_u64(),
                    usage["outputTokens"].as_u64(),
                ) {
                    c.emit(Event::Usage(a, b))
                }
            }
            "item/commandExecution/terminalInteraction" => {
                let pid = s(p, "processId");
                if let Some(task) = crate::background::task(pid, "", Status::Running, "") {
                    self.background.insert(pid.into());
                    c.emit(Event::Tool(task));
                }
            }
            "serverRequest/resolved" => ch.withdraw("id", &p["requestId"]),
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let id = s(item, "id");
                let start = method == "item/started";
                if item["type"] == "collabAgentToolCall" {
                    for task in crate::background::codex_agents(item) {
                        c.emit(Event::Tool(task));
                    }
                }
                if item["type"] == "commandExecution" {
                    let pid = s(item, "processId");
                    if item["source"] == "unifiedExecInteraction" && !pid.is_empty() {
                        self.background.insert(pid.into());
                    }
                    if self.background.contains(pid) {
                        let state = match (start, item["exitCode"].as_i64(), s(item, "status")) {
                            (false, _, "failed") => Status::Failed,
                            (false, Some(0), _) => Status::Success,
                            (false, Some(_), _) => Status::Failed,
                            _ => Status::Running,
                        };
                        if state != Status::Running {
                            self.background.remove(pid);
                        }
                        if let Some(task) =
                            crate::background::task(pid, "", state, s(item, "aggregatedOutput"))
                        {
                            c.emit(Event::Tool(task));
                        }
                    }
                }
                match s(item, "type") {
                    "agentMessage" | "plan" => {
                        if !start && !self.streamed.remove(id) {
                            c.emit(Event::Text(s(item, "text").into()))
                        }
                    }
                    "contextCompaction" => c.emit(Event::Compacting(start)),
                    kind @ ("commandExecution"
                    | "fileChange"
                    | "mcpToolCall"
                    | "dynamicToolCall"
                    | "webSearch"
                    | "collabAgentToolCall"
                    | "imageGeneration"
                    | "imageView") => {
                        let status = if start {
                            Status::Running
                        } else {
                            match s(item, "status") {
                                "failed" => Status::Failed,
                                "declined" => Status::Denied,
                                _ => Status::Success,
                            }
                        };
                        let name = item["tool"].as_str().unwrap_or(kind);
                        let input = ["command", "changes", "arguments", "query", "path"]
                            .iter()
                            .find_map(|k| item.get(*k))
                            .unwrap_or(&V::Null);
                        let out = ["aggregatedOutput", "result", "error", "contentItems"]
                            .iter()
                            .find_map(|k| item.get(*k).filter(|v| !v.is_null()))
                            .unwrap_or(&V::Null);
                        tool(c, id, name, input, out, status)
                    }
                    _ => {}
                }
            }
            "turn/completed" => {
                if !self.turn.is_empty() && s(&p["turn"], "id") != self.turn {
                    return Ok(());
                }
                if s(&p["turn"], "status") != "completed" {
                    if let Some(f) = crate::studio::Failure::codex(&p["turn"]["error"]) {
                        c.emit(Signal::Failure(f).event());
                    }
                    return Err(p["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or(c.lang().t("interrupted"))
                        .into());
                }
                ch.done = true
            }
            "error" if p["willRetry"] != true => {
                if let Some(f) = crate::studio::Failure::codex(&p["error"]) {
                    c.emit(Signal::Failure(f).event());
                }
                return Err(p["error"]["message"]
                    .as_str()
                    .unwrap_or(c.lang().t("agent_protocol"))
                    .into());
            }
            _ => {}
        }
        Ok(())
    }
    fn reply(&mut self, ch: &mut Channel<'_>, v: &V, a: &[V]) -> Result<(), String> {
        if s(v, "method") == "item/tool/requestUserInput" {
            let mut answers = json!({});
            for q in v["params"]["questions"].as_array().into_iter().flatten() {
                let id = s(q, "id");
                answers[id] = json!({"answers":choices(a,id)})
            }
            ch.result(v, json!({"answers":answers}))
        } else {
            ch.result(
                v,
                json!({"decision":if allowed(&ch.cx,a){"accept"}else{"decline"}}),
            )
        }
    }
    fn cancel(&self) -> Option<V> {
        (!self.turn.is_empty()).then(||json!({"jsonrpc":"2.0","method":"turn/interrupt","id":4,"params":{"threadId":self.thread,"turnId":self.turn}}))
    }
}
