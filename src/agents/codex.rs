use super::{
    transport::{allowed, choices, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::{collections::HashSet, process::Command};

#[derive(Default)]
pub(super) struct Codex {
    thread: String,
    turn: String,
    streamed: HashSet<String>,
}

impl Protocol for Codex {
    fn configure(&self, _: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        cmd.args(["app-server", "--listen", "stdio://"]);
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        ch.rpc(1,"initialize",json!({"clientInfo":{"name":"deckiyo","title":"Deckiyo","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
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
        match v["id"].as_u64() {
            Some(90) => {
                let names = res["data"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["model"].as_str().or_else(|| v["id"].as_str()))
                    .map(str::to_owned)
                    .collect::<Vec<_>>();
                if !names.is_empty() {
                    c.emit(Event::Models(names))
                }
                return Ok(());
            }
            Some(1) => {
                ch.send(json!({"jsonrpc":"2.0","method":"initialized"}))?;
                ch.rpc(90, "model/list", json!({"limit":100}))?;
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
                self.thread = s(&res["thread"], "id").into();
                ch.session(&self.thread)?;
                if c.req.model.is_empty() && !s(res, "model").is_empty() {
                    c.emit(Event::ActualModel(s(res, "model").into()));
                }
                let mut input = vec![];
                if !c.req.prompt.is_empty() {
                    input.push(json!({"type":"text","text":c.req.prompt,"text_elements":[]}))
                }
                for file in &c.launch.images {
                    input.push(json!({"type":"localImage","path":file}))
                }
                let mut params = json!({"threadId":self.thread,"input":input});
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
                return ch.rpc(3, "turn/start", params);
            }
            Some(3) => {
                self.turn = s(&res["turn"], "id").into();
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
            "thread/tokenUsage/updated" => {
                let usage = &p["tokenUsage"]["last"];
                if let (Some(a), Some(b)) = (
                    usage["inputTokens"].as_u64(),
                    usage["outputTokens"].as_u64(),
                ) {
                    c.emit(Event::Usage(a, b))
                }
            }
            "serverRequest/resolved" => ch.withdraw("id", &p["requestId"]),
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let id = s(item, "id");
                let start = method == "item/started";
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
                    return Err(p["turn"]["error"]["message"]
                        .as_str()
                        .unwrap_or(c.lang().t("interrupted"))
                        .into());
                }
                ch.done = true
            }
            "error" if p["willRetry"] != true => {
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
