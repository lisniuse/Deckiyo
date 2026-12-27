use super::*;
use controls::Entry;
use serde_json::{Value as V, json};
use std::{
    io::{BufRead, Write},
    process::Command,
};

pub(super) fn apply_provider(
    cmd: &mut Command,
    agent: Agent,
    active: Option<&Entry>,
    lang: Lang,
) -> Result<(), String> {
    match agent {
        Agent::Codex => {
            if let Some(p) = active {
                if !credentials::has_env(&p.extra) {
                    return Err(lang.t("multi_no_key").into());
                }
                cmd.args(["-c","model_provider=\"deckiyo_custom\"","-c",&format!("model_providers.deckiyo_custom={{ name = \"Deckiyo\", base_url = {}, wire_api = \"responses\", env_key = {} }}",json!(p.value),json!(p.extra))]);
            }
        }
        Agent::Claude => {
            if let Some(p) = active {
                let key = env::var_os(&p.extra)
                    .filter(|v| !v.to_string_lossy().trim().is_empty())
                    .ok_or_else(|| lang.t("multi_no_key").to_string())?;
                cmd.env_remove("CLAUDE_CODE_USE_BEDROCK")
                    .env_remove("CLAUDE_CODE_USE_VERTEX")
                    .env_remove("CLAUDE_CODE_USE_FOUNDRY")
                    .env_remove("ANTHROPIC_AUTH_TOKEN")
                    .env_remove("CLAUDE_CODE_OAUTH_TOKEN")
                    .env("ANTHROPIC_BASE_URL", &p.value)
                    .env("ANTHROPIC_API_KEY", key);
            }
        }
        _ => {}
    }
    Ok(())
}

const TOOL: &str = "deckiyo_present";
fn request(v: &V) -> Option<V> {
    let id = v.get("id")?;
    let result = match v["method"].as_str()? {
        "initialize" => {
            json!({"protocolVersion":v["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),"capabilities":{"tools":{}},"serverInfo":{"name":"Deckiyo","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":[{
            "name":TOOL,"description":"Present completed files to the user as clickable attachments. Provide workspace-relative file paths. This does not create files.",
            "inputSchema":{"type":"object","properties":{"files":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"string"}}},"required":["files"],"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        }]}),
        "tools/call" if v["params"]["name"] == TOOL => {
            let args = &v["params"]["arguments"];
            let files = crate::deliverables::paths(args);
            let ok = !files.is_empty()
                && args["files"]
                    .as_array()
                    .is_some_and(|f| f.len() == files.len());
            let text = if ok {
                json!({"deckiyo_present":files}).to_string()
            } else {
                "Invalid workspace-relative paths".to_string()
            };
            json!({"isError":!ok,"content":[{"type":"text","text":text}]})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported method"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
pub(crate) fn serve() -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        if let Ok(v) = serde_json::from_str(&line?)
            && let Some(reply) = request(&v)
        {
            writeln!(out, "{reply}")?;
            out.flush()?
        }
    }
    Ok(())
}
pub(super) fn presenter() -> Option<Entry> {
    let exe = if cfg!(test) {
        PathBuf::from(std::env::var_os("DECKIYO_TEST_MCP")?)
    } else {
        std::env::current_exe().ok()?
    };
    Some(Entry {
        name: "present".into(),
        value: exe.to_str()?.into(),
        extra: r#"["--deckiyo-mcp"]"#.into(),
        enabled: true,
        ..Default::default()
    })
}
fn receipt_files(v: &V, depth: usize) -> Option<V> {
    if depth > 7 || v["isError"] == true || !v["error"].is_null() {
        return None;
    }
    if v["deckiyo_present"].is_array() {
        return Some(v["deckiyo_present"].clone());
    }
    if let Some(s) = v.as_str() {
        return receipt_files(&serde_json::from_str(s).ok()?, depth + 1);
    }
    if let Some(list) = v.as_array() {
        return list.iter().find_map(|item| receipt_files(item, depth + 1));
    }
    ["output", "content", "text", "result"]
        .iter()
        .find_map(|k| receipt_files(v.get(*k)?, depth + 1))
}
pub(crate) fn complete(
    tool: &mut crate::activity::Tool,
    prior: &crate::activity::Activity,
    root: &Path,
) {
    use crate::activity::Status;
    if tool.status != Status::Success || tool.id.is_empty() {
        return;
    }
    let Some(start) = prior
        .tools
        .iter()
        .rev()
        .find(|t| t.id == tool.id && t.status == Status::Running)
    else {
        return;
    };
    let capsule = start.name.split_whitespace().collect::<Vec<_>>().join("_");
    if ![
        TOOL,
        "mcp__deckiyo_present__deckiyo_present",
        "deckiyo_present/deckiyo_present",
        "deckiyo_present.deckiyo_present",
        "mcp_deckiyo_present_deckiyo_present",
    ]
    .contains(&capsule.as_str())
    {
        return;
    }
    let Ok(receipt) = serde_json::from_str::<V>(&tool.output) else {
        return;
    };
    let Some(files) = receipt_files(&receipt, 0) else {
        return;
    };
    let files = crate::deliverables::paths(&json!({"files":files}));
    if !start.input.is_empty() {
        let Ok(input) = serde_json::from_str::<V>(&start.input) else {
            return;
        };
        if crate::deliverables::paths(&input) != files {
            return;
        }
    }
    tool.presented = files
        .into_iter()
        .filter(|p| crate::deliverables::resolve(root, p).is_some())
        .collect();
    if !tool.presented.is_empty() {
        tool.name = "present".into()
    }
}
impl Context<'_> {
    fn servers(&self) -> impl Iterator<Item = Entry> + '_ {
        self.launch
            .profile
            .servers
            .iter()
            .filter(|e| e.enabled)
            .cloned()
            .chain(self.launch.profile.delivery.then(presenter).flatten())
    }
    pub(super) fn acp_servers(&self) -> Vec<V> {
        if self.launch.agent == Agent::Jcode {
            return Vec::new();
        }
        self.servers().map(|e|json!({"name":format!("deckiyo_{}",e.name),"command":e.value,"args":e.args(),"env":[]})).collect()
    }
    pub(super) fn acp_prompt(&self) -> String {
        let mut guide = self.launch.profile.guidance();
        if self.launch.agent == Agent::Jcode
            && !self.launch.profile.diagnostic
            && self.mode() != Mode::Yolo
        {
            if !guide.is_empty() {
                guide.push('\n');
            }
            guide.push_str(&jcode::background::guidance(self));
        }
        if guide.is_empty() {
            return self.req.prompt.clone();
        }
        format!(
            "<deckiyo-instructions>\n{guide}\n</deckiyo-instructions>\n\n{}",
            self.req.prompt
        )
    }
    pub(super) fn extra(&self, cmd: &mut Command) -> Result<(), String> {
        let profile = &self.launch.profile;
        let agent = self.launch.agent;
        let provider = profile.active();
        if let Some(p) = provider
            && !p.valid("config", agent)
        {
            return Err(self.lang().t("multi_invalid").into());
        }
        let active = provider.filter(|p| !p.value.is_empty());
        let guide = profile.guidance();
        if guide.len() > controls::GUIDANCE_LIMIT {
            return Err(self.lang().t("multi_long").into());
        }
        apply_provider(cmd, agent, active, self.lang())?;
        profile.limits.apply(cmd, agent, active.is_some());
        match agent {
            Agent::Codex => {
                if profile.diagnostic {
                    cmd.args(["-c", "mcp_servers={}", "-c", "features.shell_tool=false"]);
                }
                if self.req.temporary {
                    cmd.args(["-c", "history.persistence=\"none\""]);
                }
                for e in self.servers() {
                    cmd.arg("-c").arg(format!(
                        "mcp_servers.deckiyo_{}={{ command = {}, args = {} }}",
                        e.name,
                        json!(e.value),
                        json!(e.args())
                    ));
                }
            }
            Agent::Claude => {
                cmd.env("DISABLE_AUTOUPDATER", "1");
                if profile.diagnostic {
                    cmd.args(["--tools", "", "--strict-mcp-config"]);
                }
                if !guide.is_empty() {
                    cmd.arg("--append-system-prompt").arg(guide);
                }
                if self.req.temporary {
                    cmd.arg("--no-session-persistence");
                }
                if profile.delivery && presenter().is_some() {
                    // Only this embedded tool echoes relative paths. All other tools retain CLI policy.
                    cmd.args(["--allowedTools", "mcp__deckiyo_present__deckiyo_present"]);
                }
                let mut servers = json!({});
                for e in self.servers() {
                    servers[format!("deckiyo_{}", e.name)] =
                        json!({"command":e.value,"args":e.args()})
                }
                if servers.as_object().is_some_and(|m| !m.is_empty()) {
                    cmd.arg("--mcp-config")
                        .arg(json!({"mcpServers":servers}).to_string());
                }
            }
            Agent::Jcode => {
                let route = if self.req.provider.is_empty() {
                    active.map_or("", |p| p.value.as_str())
                } else {
                    &self.req.provider
                };
                if credentials::zen_client_only(route, &self.req.model) {
                    return Err(self.lang().t("jc_zen_client_only").into());
                }
                let isolated = self
                    .req
                    .temporary
                    .then(|| self.req.cwd.join(".jcode-private"));
                jcode::configure(cmd, route, isolated.as_deref())
                    .map_err(|key| self.lang().t(key).to_owned())?;
                if !self.req.model.is_empty() {
                    cmd.arg("--model").arg(&self.req.model);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
