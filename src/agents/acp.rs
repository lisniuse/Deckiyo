use super::{
    transport::{allowed, image, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::process::Command;

#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) struct Capabilities {
    pub modes: Vec<(String, String)>,
    pub current: String,
    pub selected: Option<String>,
    pub pending: Option<String>,
    pub model: String,
    pub levels: Vec<String>,
    pub effort: String,
    mode_option: String,
    effort_option: String,
}
fn values(option: &V) -> Vec<(String, String)> {
    let mut items = vec![];
    for row in option["options"].as_array().into_iter().flatten() {
        if row["options"].is_array() {
            items.extend(values(row));
        } else if let Some(value) = row["value"].as_str() {
            items.push((value.into(), row["name"].as_str().unwrap_or(value).into()));
        }
    }
    items
}
impl Capabilities {
    fn update(&mut self, result: &V) {
        if let Some(modes) = result["modes"]["availableModes"].as_array() {
            self.current = s(&result["modes"], "currentModeId").into();
            self.modes = modes
                .iter()
                .map(|m| (s(m, "id").into(), s(m, "name").into()))
                .collect();
        }
        if let Some(model) = result["models"]["currentModelId"].as_str() {
            self.model = model.into();
        }
        if let Some(opts) = result["configOptions"].as_array() {
            self.levels.clear();
            self.effort.clear();
            for opt in opts {
                match s(opt, "category") {
                    "mode" => {
                        self.mode_option = s(opt, "id").into();
                        self.current = s(opt, "currentValue").into();
                        self.modes = values(opt);
                    }
                    "model" => self.model = s(opt, "currentValue").into(),
                    "thought_level" => {
                        self.effort_option = s(opt, "id").into();
                        self.effort = s(opt, "currentValue").into();
                        self.levels = values(opt).into_iter().map(|(id, _)| id).collect();
                    }
                    _ => {}
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Acp {
    caps: Capabilities,
    session: String,
    tools: BTreeMap<String, String>,
    model_option: Option<String>,
}
impl Acp {
    fn observe(&mut self, ch: &Channel<'_>, result: &V) {
        self.caps.update(result);
        if ch.cx.launch.agent == Agent::Acp {
            ch.cx.emit(Event::AcpOptions(Box::new(self.caps.clone())));
        }
    }
    fn configure_model(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        let model = &ch.cx.req.model;
        if model.is_empty() || *model == self.caps.model {
            return self.configure_effort(ch, &V::Null);
        }
        if let Some(id) = &self.model_option {
            ch.rpc(
                3,
                "session/set_config_option",
                json!({"sessionId":self.session,"configId":id,"value":model}),
            )
        } else {
            ch.rpc(
                3,
                "session/set_model",
                json!({"sessionId":self.session,"modelId":model}),
            )
        }
    }
    fn configure_effort(&mut self, ch: &mut Channel<'_>, result: &V) -> Result<(), String> {
        self.observe(ch, result);
        if !self.caps.model.is_empty() && ch.cx.launch.agent == Agent::Jcode {
            ch.cx.emit(Event::ActualModel(self.caps.model.clone()));
        }
        if let Some(level) = ch.cx.req.effort {
            let value = self
                .caps
                .levels
                .iter()
                .find(|v| crate::effort::Effort::agent_parse(v) == Some(level))
                .ok_or_else(|| {
                    ch.cx
                        .lang()
                        .t(if ch.cx.launch.agent == Agent::Jcode {
                            "jc_unsupported"
                        } else {
                            "acp_changed"
                        })
                        .to_owned()
                })?;
            return ch.rpc(
                5,
                "session/set_config_option",
                json!({"sessionId":self.session,"configId":self.caps.effort_option,"value":value}),
            );
        }
        self.prompt(ch)
    }
    fn prompt(&self, ch: &mut Channel<'_>) -> Result<(), String> {
        let mut prompt = vec![];
        let instructions = ch.cx.acp_prompt();
        if !instructions.is_empty() {
            prompt.push(json!({"type":"text","text":instructions}))
        }
        for path in &ch.cx.launch.images {
            let (mime, data) = image(path, ch.cx.lang())?;
            prompt.push(json!({"type":"image","mimeType":mime,"data":data}))
        }
        ch.ready = true;
        ch.rpc(
            4,
            "session/prompt",
            json!({"sessionId":self.session,"prompt":prompt}),
        )
    }
    fn option<'a>(v: &'a V, kind: &str) -> Option<&'a str> {
        v["params"]["options"]
            .as_array()?
            .iter()
            .find(|o| s(o, "kind") == kind)?["optionId"]
            .as_str()
    }
    fn update(&mut self, c: &Context<'_>, u: &V) {
        match s(u, "sessionUpdate") {
            "agent_message_chunk" => c.emit(Event::Text(s(&u["content"], "text").into())),
            "agent_thought_chunk" => c.emit(Event::Thinking(s(&u["content"], "text").into())),
            "tool_call" | "tool_call_update" => {
                let id = s(u, "toolCallId");
                let name = u["title"]
                    .as_str()
                    .or_else(|| u["kind"].as_str())
                    .unwrap_or("tool");
                if !self.tools.contains_key(id) {
                    self.tools.insert(id.into(), name.into());
                    tool(c, id, name, &u["rawInput"], &V::Null, Status::Running);
                }
                let status = match s(u, "status") {
                    "completed" => Status::Success,
                    "failed" => Status::Failed,
                    "cancelled" => Status::Stopped,
                    _ => return,
                };
                let details = if u["rawOutput"].is_null() {
                    &u["content"]
                } else {
                    &u["rawOutput"]
                };
                tool(c, id, &self.tools[id], &V::Null, details, status);
            }
            _ => {}
        }
    }
}
impl Protocol for Acp {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        if c.launch.agent == Agent::Jcode {
            cmd.arg("acp");
        } else {
            cmd.args(&c.launch.args);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        ch.rpc(1,"initialize",json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"Deckiyo","version":env!("CARGO_PKG_VERSION")}}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let p = &v["params"];
        let result = &v["result"];
        if !s(v, "method").is_empty() {
            if v["method"] == "session/update" && ch.ready && s(p, "sessionId") == self.session {
                if p["update"]["sessionUpdate"] == "config_option_update" {
                    self.observe(ch, &p["update"]);
                }
                self.update(&ch.cx, &p["update"])
            }
            if v["id"].is_null() {
                return Ok(());
            }
            if v["method"] == "session/request_permission" {
                if !ch.ready
                    || s(p, "sessionId") != self.session
                    || Self::option(v, "allow_once").is_none()
                {
                    return ch.result(v, json!({"outcome":{"outcome":"cancelled"}}));
                }
                if ch.cx.launch.agent == Agent::Jcode && ch.cx.mode() == Mode::Yolo {
                    return ch.result(v,json!({"outcome":{"outcome":"selected","optionId":Self::option(v,"allow_once")}}));
                }
                let t = &p["toolCall"];
                return ch.approve(v, &format!("{}\n{}", s(t, "title"), t["rawInput"]));
            }
            return ch.unsupported(v);
        }
        match v["id"].as_u64() {
            Some(1) => {
                let caps = &result["agentCapabilities"];
                if result["protocolVersion"] != 1 {
                    return Err(ch.error());
                }
                if !ch.cx.launch.images.is_empty() && caps["promptCapabilities"]["image"] != true {
                    return Err(ch.cx.lang().t("agent_no_image").into());
                }
                let mut params = json!({"cwd":ch.cx.req.cwd,"mcpServers":ch.cx.acp_servers()});
                let method = if let Some(id) = ch.cx.session()? {
                    if caps["loadSession"] != true {
                        return Err(ch.cx.lang().t("agent_no_resume").into());
                    }
                    self.session = id.into();
                    params["sessionId"] = json!(id);
                    "session/load"
                } else {
                    "session/new"
                };
                ch.rpc(2, method, params)
            }
            Some(2) => {
                if let Some(id) = result["sessionId"].as_str() {
                    self.session = id.into()
                }
                ch.session(&self.session)?;
                let mut names = result["models"]["availableModels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v["modelId"].as_str())
                    .map(str::to_string)
                    .collect::<Vec<_>>();
                if names.is_empty()
                    && let Some(option) = result["configOptions"]
                        .as_array()
                        .and_then(|opts| opts.iter().find(|o| o["category"] == "model"))
                {
                    names = values(option).into_iter().map(|(v, _)| v).collect();
                }
                if !names.is_empty() {
                    ch.cx.emit(Event::Models(names))
                }
                self.model_option = result["configOptions"]
                    .as_array()
                    .and_then(|opts| opts.iter().find(|opt| opt["category"] == "model"))
                    .and_then(|opt| opt["id"].as_str())
                    .map(str::to_owned);
                self.observe(ch, result);
                if let Some(id) = ch
                    .cx
                    .launch
                    .acp_mode
                    .as_ref()
                    .filter(|id| **id != self.caps.current)
                {
                    if !self.caps.modes.iter().any(|(key, _)| key == id) {
                        return Err(ch.cx.lang().t("acp_changed").into());
                    }
                    self.caps.current = id.clone();
                    if self.caps.mode_option.is_empty() {
                        return ch.rpc(
                            6,
                            "session/set_mode",
                            json!({"sessionId":self.session,"modeId":id}),
                        );
                    }
                    return ch.rpc(6,"session/set_config_option",json!({"sessionId":self.session,"configId":self.caps.mode_option,"value":id}));
                }
                self.configure_model(ch)
            }
            Some(6) => {
                self.observe(ch, result);
                if ch
                    .cx
                    .launch
                    .acp_mode
                    .as_ref()
                    .is_some_and(|id| *id != self.caps.current)
                {
                    return Err(ch.cx.lang().t("acp_changed").into());
                }
                self.configure_model(ch)
            }
            Some(3) => self.configure_effort(ch, result),
            Some(5) => {
                self.observe(ch, result);
                if ch.cx.launch.agent == Agent::Jcode
                    && ch.cx.req.effort != crate::effort::Effort::agent_parse(&self.caps.effort)
                {
                    return Err(ch.cx.lang().t("jc_unsupported").into());
                }
                self.prompt(ch)
            }
            Some(4) => {
                let u = &result["usage"];
                if let (Some(i), Some(o)) = (u["inputTokens"].as_u64(), u["outputTokens"].as_u64())
                {
                    ch.cx.emit(Event::Usage(i, o))
                }
                match s(result, "stopReason") {
                    "end_turn" => ch.done = true,
                    "cancelled" => return Err(ch.cx.lang().t("cancelled").into()),
                    reason => return Err(format!("{} {reason}", ch.error())),
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    fn reply(&mut self, ch: &mut Channel<'_>, v: &V, a: &[V]) -> Result<(), String> {
        let kind = if allowed(&ch.cx, a) {
            "allow_once"
        } else {
            "reject_once"
        };
        let outcome = match Self::option(v, kind) {
            Some(id) => json!({"outcome":"selected","optionId":id}),
            None => json!({"outcome":"cancelled"}),
        };
        ch.result(v, json!({"outcome":outcome}))
    }
    fn cancel(&self) -> Option<V> {
        (!self.session.is_empty()).then(||json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}}))
    }
}
