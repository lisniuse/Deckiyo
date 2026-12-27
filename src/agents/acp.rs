use super::{
    transport::{allowed, image, s, tool},
    *,
};
use crate::activity::Status;
use serde_json::{Value as V, json};
use std::process::Command;

#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) struct Capabilities {
    // None until the server has answered initialize. Scheduled ACP turns
    // can use a fresh chat when the server cannot restore a previous one.
    pub load_session: Option<bool>,
    pub modes: Vec<(String, String)>,
    pub current: String,
    pub selected: Option<String>,
    pub pending: Option<String>,
    pub model: String,
    pub models: Vec<String>,
    pub levels: Vec<String>,
    pub reported_options: bool,
    pub effort: String,
    mode_option: String,
    model_option: Option<String>,
    effort_option: String,
}
fn listed(row: &V) -> bool {
    row["available"] != false
        && row["disabled"] != true
        && row["hidden"] != true
        && row["requiresAuthentication"] != true
}
fn values(option: &V) -> Vec<(String, String)> {
    let mut items = vec![];
    for row in option["options"].as_array().into_iter().flatten() {
        if !listed(row) {
            continue;
        }
        if row["options"].is_array() {
            items.extend(values(row));
        } else if let Some(value) = row["value"].as_str() {
            items.push((value.into(), row["name"].as_str().unwrap_or(value).into()));
        }
    }
    items
}
impl Capabilities {
    // "agy models" lists concrete variants. Some ACP sessions instead expose
    // one model selector and a separate thought_level for those variants.
    pub(super) fn resolve_model<'a>(
        &self,
        agent: Agent,
        model: &'a str,
    ) -> (&'a str, Option<crate::effort::Effort>) {
        if agent == Agent::Antigravity
            && !self.models.iter().any(|id| id == model)
            && let Some((family, suffix)) = model.rsplit_once(['-', ':'])
            && self.models.iter().any(|id| id == family)
            && let Some(level) = crate::effort::Effort::agent_parse(suffix)
        {
            return (family, Some(level));
        }
        (model, None)
    }

    pub(super) fn update(&mut self, result: &V) {
        if let Some(modes) = result["modes"]["availableModes"].as_array() {
            self.current = s(&result["modes"], "currentModeId").into();
            self.modes = modes
                .iter()
                .map(|m| (s(m, "id").into(), s(m, "name").into()))
                .collect();
        }
        if let Some(rows) = result["models"]["availableModels"].as_array() {
            self.models = rows
                .iter()
                .filter(|r| listed(r))
                .filter_map(|r| r["modelId"].as_str().map(str::to_owned))
                .collect();
        }
        if let Some(model) = result["models"]["currentModelId"].as_str() {
            self.model = model.into();
        }
        if let Some(opts) = result["configOptions"].as_array() {
            self.reported_options = true;
            self.levels.clear();
            self.effort.clear();
            for opt in opts {
                match s(opt, "category") {
                    "mode" => {
                        self.mode_option = s(opt, "id").into();
                        self.current = s(opt, "currentValue").into();
                        self.modes = values(opt);
                    }
                    "model" => {
                        self.model_option = opt["id"].as_str().map(str::to_owned);
                        self.model = s(opt, "currentValue").into();
                        if opt["options"].is_array() {
                            self.models = values(opt).into_iter().map(|(id, _)| id).collect();
                        }
                    }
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
    children: Option<Box<children::Tracker>>,
    caps: Capabilities,
    session: String,
    tools: BTreeMap<String, String>,
    requested_mode: Option<String>,
    requested_model: String,
    compacted: bool,
    requested_effort: Option<crate::effort::Effort>,
    background: jcode::background::Monitor,
}
impl Acp {
    fn observe(&mut self, ch: &Channel<'_>, result: &V) {
        self.caps.update(result);
        if ch.cx.launch.agent.managed_acp() {
            ch.cx.emit(Event::AcpOptions(Box::new(self.caps.clone())));
        } else if result["configOptions"].is_array() {
            // The connected Jcode session is authoritative for effort. Its
            // unfiltered model list must not replace the authenticated catalog.
            self.caps.models.clear();
            ch.cx.emit(Event::AcpOptions(Box::new(self.caps.clone())));
        }
    }
    fn configure_model(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        let (model, inferred) = self
            .caps
            .resolve_model(ch.cx.launch.agent, &ch.cx.req.model);
        self.requested_model = model.into();
        self.requested_effort = ch.cx.req.effort.or(inferred);
        if model.is_empty() || model == self.caps.model {
            return self.configure_effort(ch, &V::Null);
        }
        if let Some(id) = &self.caps.model_option {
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
        if !self.caps.model.is_empty()
            && (ch.cx.launch.agent == Agent::Jcode || ch.cx.launch.agent.builtin_acp())
        {
            ch.cx.emit(Event::ActualModel(self.caps.model.clone()));
        }
        if let Some(level) = self.requested_effort {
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
        if ch.cx.launch.agent.builtin_acp()
            && self.requested_mode.as_deref() != Some(&self.caps.current)
        {
            return Err(ch.cx.lang().t("acp_changed").into());
        }
        if ch.cx.launch.agent.builtin_acp()
            && !self.requested_model.is_empty()
            && self.caps.model != self.requested_model
        {
            return Err(ch.cx.lang().t("agent_model_mismatch").into());
        }
        if ch.cx.launch.profile.compact && ch.cx.launch.agent == Agent::Muse {
            if ch.cx.session()?.is_none() {
                return Err(ch.cx.lang().t("agent_invalid_session").into());
            }
            ch.ready = true;
            return ch.rpc(
                4,
                "session/prompt",
                json!({"sessionId":self.session,"prompt":[{"type":"text","text":"/compact"}]}),
            );
        }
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
        if c.launch.agent == Agent::Jcode && c.mode() != Mode::Yolo {
            self.background.observe(u);
        }
        if c.launch.agent.builtin_acp()
            && let Some(active) = builtin_acp::compaction(u)
        {
            if c.launch.profile.compact
                && c.launch.agent == Agent::Muse
                && matches!(s(u, "status"), "completed" | "failed")
            {
                self.compacted = u["status"] == "completed";
            }
            c.emit(Event::Compacting(active));
            return;
        }
        match s(u, "sessionUpdate") {
            "plan" => c.emit(crate::studio::Signal::plan(&u["entries"]).event()),
            "usage_update" => {
                c.emit(
                    crate::studio::Signal::Window(u["used"].as_u64(), u["size"].as_u64(), false)
                        .event(),
                );
                if let Some(cost) = u["cost"]["amount"]
                    .as_f64()
                    .filter(|_| u["cost"]["currency"] == "USD")
                {
                    c.emit(crate::studio::Signal::Cost(cost).event())
                }
            }
            "notice" => {
                let title = s(u, "title");
                let body = s(u, "description");
                if c.launch.agent == Agent::Jcode
                    && let Some(task) = crate::background::jcode(title, body)
                {
                    c.emit(Event::Tool(task))
                } else {
                    c.emit(Event::Text(format!("\n[{title}] {body}\n")))
                }
            }
            "agent_message_chunk" => {
                let text = s(&u["content"], "text");
                if c.launch.agent == Agent::Jcode
                    && let Some((task, len)) = crate::background::legacy(text.trim_start())
                    && text.trim_start()[len..].trim().is_empty()
                {
                    c.emit(Event::Tool(task))
                } else {
                    c.emit(Event::Text(text.into()))
                }
            }
            "agent_thought_chunk" => c.emit(Event::Thinking(s(&u["content"], "text").into())),
            "tool_call" | "tool_call_update" => {
                let id = s(u, "toolCallId");
                let name = u["name"]
                    .as_str()
                    .or_else(|| u["title"].as_str())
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
                let details =
                    if c.launch.agent == Agent::OpenCode && u["rawOutput"]["output"].is_string() {
                        &u["rawOutput"]["output"]
                    } else if u["rawOutput"].is_null() {
                        &u["content"]
                    } else {
                        &u["rawOutput"]
                    };
                tool(c, id, &self.tools[id], &u["rawInput"], details, status);
                if c.launch.agent == Agent::OpenCode
                    && let Some(task) = builtin_acp::shell(u)
                {
                    c.emit(Event::Tool(task));
                }
            }
            _ => {}
        }
    }
}
impl Protocol for Acp {
    fn children(&mut self) -> Option<&mut children::Tracker> {
        self.children.as_deref_mut()
    }
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        if c.launch.agent.builtin_acp() {
            builtin_acp::configure(cmd, c.launch.agent, c.mode());
            if c.req.temporary {
                // A diagnostic runs from an empty tempdir, outside the tree of
                // managed scratch folders. Muse disables the log entirely.
                let store = if c.launch.agent == Agent::Muse {
                    c.req.cwd.clone()
                } else {
                    crate::workspaces::Workspaces::private_store(&c.req.cwd)
                        .map_err(|_| c.lang().t("multi_temp_acp").to_owned())?
                };
                builtin_acp::isolate(cmd, c.launch.agent, &store);
            }
        } else if c.launch.agent == Agent::Jcode {
            cmd.arg("acp");
        } else {
            cmd.args(&c.launch.args);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        let caps = if ch.cx.launch.agent == Agent::Jcode {
            json!({"session":{"notices":{}}})
        } else if ch.cx.launch.agent.builtin_acp() {
            builtin_acp::client_capabilities(ch.cx.launch.agent)
        } else {
            json!({})
        };
        ch.rpc(1,"initialize",json!({"protocolVersion":1,"clientCapabilities":caps,"clientInfo":{"name":"Deckiyo","version":env!("CARGO_PKG_VERSION")}}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        let p = &v["params"];
        let result = &v["result"];
        if ch.ready
            && let Some(children) = &mut self.children
        {
            children.opencode(&ch.cx, &self.session, v);
        }
        if !s(v, "method").is_empty() {
            if ch.cx.launch.agent.builtin_acp()
                && ch.cx.launch.profile.diagnostic
                && !v["id"].is_null()
                && matches!(
                    s(v, "method"),
                    "session/request_permission" | "elicitation/create"
                )
            {
                return Err(ch.cx.lang().t("mb_test_action").into());
            }
            if ch.ready
                && ch.cx.launch.agent.builtin_acp()
                && p["_meta"]["isReplay"] != true
                && v["id"].is_null()
                && let Some((id, text, task)) =
                    builtin_acp::child_update(ch.cx.launch.agent, &self.session, v)
            {
                if let Some(task) = task {
                    ch.cx.emit(Event::Tool(task));
                }
                if !text.is_empty() {
                    ch.cx.emit(crate::studio::Signal::Child(id, text).event());
                }
                return Ok(());
            }
            if v["method"] == "session/update"
                && ch.ready
                && p["_meta"]["isReplay"] != true
                && s(p, "sessionId") == self.session
            {
                if p["update"]["sessionUpdate"] == "config_option_update" {
                    self.observe(ch, &p["update"]);
                }
                self.update(&ch.cx, &p["update"])
            }
            if v["id"].is_null() {
                return Ok(());
            }
            if ch.cx.launch.agent.builtin_acp()
                && (v["method"] == "elicitation/create" || builtin_acp::interaction(v))
            {
                if !ch.ready || (!p["sessionId"].is_null() && s(p, "sessionId") != self.session) {
                    return ch.unsupported(v);
                }
                return builtin_acp::ask(ch, v);
            }
            if v["method"] == "session/request_permission" {
                if !ch.ready
                    || s(p, "sessionId") != self.session
                    || Self::option(v, "allow_once").is_none()
                {
                    return ch.result(v, json!({"outcome":{"outcome":"cancelled"}}));
                }
                if (ch.cx.launch.agent == Agent::Jcode || ch.cx.launch.agent.builtin_acp())
                    && ch.cx.launch.agent != Agent::Muse
                    && ch.cx.mode() == Mode::Yolo
                {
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
                if ch.cx.launch.agent == Agent::OpenCode
                    && caps["sessionCapabilities"]["close"].is_object()
                {
                    self.children = Some(Box::default());
                }
                self.caps.load_session = Some(caps["loadSession"] == true);
                let mut params = json!({"cwd":ch.cx.req.cwd,"mcpServers":ch.cx.acp_servers()});
                let method = if let Some(id) = ch.cx.session()? {
                    if caps["loadSession"] != true {
                        // The advertised capabilities may have changed since the previous run.
                        self.observe(ch, &V::Null);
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
                self.observe(ch, result);
                self.requested_mode = builtin_acp::requested(&ch.cx, &self.caps)?;
                if let Some(id) = self
                    .requested_mode
                    .as_ref()
                    .filter(|id| ch.cx.launch.agent == Agent::Muse || **id != self.caps.current)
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
                if ch.cx.launch.agent == Agent::Muse {
                    let mut check = Capabilities::default();
                    check.update(result);
                    if self.requested_mode.as_deref() != Some(check.current.as_str()) {
                        return Err(ch.cx.lang().t("acp_changed").into());
                    }
                }
                self.observe(ch, result);
                if self
                    .requested_mode
                    .as_ref()
                    .is_some_and(|id| *id != self.caps.current)
                {
                    return Err(ch.cx.lang().t("acp_changed").into());
                }
                self.configure_model(ch)
            }
            Some(3) => {
                // Some ACP servers acknowledge set_model with {}. An explicit
                // conflicting model, however, must stop before session/prompt.
                let mut confirmed = Capabilities::default();
                confirmed.update(result);
                if !confirmed.model.is_empty() && confirmed.model != self.requested_model {
                    return Err(ch.cx.lang().t("agent_model_mismatch").into());
                }
                if ch.cx.launch.agent.builtin_acp() {
                    self.caps.levels.clear();
                    self.caps.effort.clear();
                }
                self.caps.model.clone_from(&self.requested_model);
                self.configure_effort(ch, result)
            }
            Some(5) => {
                self.observe(ch, result);
                if (ch.cx.launch.agent == Agent::Jcode || ch.cx.launch.agent.builtin_acp())
                    && self.requested_effort
                        != crate::effort::Effort::agent_parse(&self.caps.effort)
                {
                    return Err(ch
                        .cx
                        .lang()
                        .t(if ch.cx.launch.agent.builtin_acp() {
                            "acp_changed"
                        } else {
                            "jc_unsupported"
                        })
                        .into());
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
                    "end_turn" if ch.cx.launch.profile.compact && !self.compacted => {
                        return Err(ch.cx.lang().t("desk_unconfirmed").into());
                    }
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
        if ch.cx.launch.agent.builtin_acp()
            && (v["method"] == "elicitation/create" || builtin_acp::interaction(v))
        {
            return ch.result(v, builtin_acp::response(v, a));
        }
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
    fn recover_rpc_error(&mut self, c: &Context<'_>, id: u64, message: &str) -> bool {
        id == 4
            && c.launch.agent == Agent::Jcode
            && c.mode() != Mode::Yolo
            && self.background.handle(c, &self.session, message)
    }
    fn cancel(&self) -> Option<V> {
        (!self.session.is_empty()).then(||json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}}))
    }
}

#[test]
fn catalog_follows_the_connected_acp_session() {
    let mut caps = Capabilities::default();
    caps.update(&json!({"models":{"availableModels":[
        {"modelId":"visible"},{"modelId":"hidden","hidden":true},
        {"modelId":"offline","available":false},{"modelId":"login","requiresAuthentication":true}
    ]}}));
    assert_eq!(caps.models, ["visible"]);
    caps.update(&json!({"configOptions":[{"category":"model","options":[{"group":"group","options":[{"value":"new"},{"value":"inactive","disabled":true}]}]}]}));
    assert_eq!(caps.models, ["new"]);
    caps.update(&json!({"models":{"availableModels":[]}}));
    assert!(caps.models.is_empty());
}
