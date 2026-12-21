//! Read-only import. Only messages explicitly marked as user or assistant become bubbles.
use super::transport::s;
use super::*;
use crate::activity::{Status, Tool, pretty};
use crate::state::{Chat, Live, Turn};
use serde_json::Value as V;
use std::{
    fs,
    io::{BufRead, BufReader},
    time::UNIX_EPOCH,
};

pub(crate) fn home(a: Agent) -> Option<PathBuf> {
    let (var, folder) = match a {
        Agent::Codex => ("CODEX_HOME", ".codex"),
        Agent::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        Agent::Jcode => ("JCODE_HOME", ".jcode"),
        _ => return None,
    };
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|h| h.join(folder)))
}
pub(crate) fn roots(settings: &Settings) -> Vec<(Agent, PathBuf)> {
    settings
        .import
        .iter()
        .filter(|a| !settings.disabled.contains(a))
        .filter_map(|&a| {
            Some((
                a,
                home(a)?.join(if a == Agent::Claude {
                    "projects"
                } else {
                    "sessions"
                }),
            ))
        })
        .collect()
}
pub(crate) fn visit(
    root: &Path,
    agent: Agent,
    depth: usize,
    f: &mut impl FnMut(&str, &Path, &fs::Metadata),
) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && depth > 0 && entry.file_name() != "subagents" {
            visit(&path, agent, depth - 1, f);
            continue;
        }
        if !meta.is_file()
            || meta.len() == 0
            || path.extension().and_then(|p| p.to_str())
                != Some(if agent == Agent::Jcode {
                    "json"
                } else {
                    "jsonl"
                })
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|n| n.to_str()) else {
            continue;
        };
        let id = match agent {
            Agent::Codex if stem.starts_with("rollout-") => {
                stem.get(stem.len().saturating_sub(36)..).unwrap_or("")
            }
            Agent::Jcode if stem.starts_with("session_") => stem,
            Agent::Claude if stem.len() == 36 => stem,
            _ => continue,
        };
        if !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            f(id, &path, &meta)
        }
    }
}
fn text(content: &V) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| {
            matches!(
                b["type"].as_str(),
                Some("text" | "Text" | "input_text" | "output_text")
            )
        })
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
#[derive(Default)]
struct Transcript {
    cwd: PathBuf,
    title: String,
    model: String,
    turns: Vec<Turn>,
    details: bool,
    seen: std::collections::HashSet<String>,
}
impl Transcript {
    fn add(&mut self, role: &str, body: String) {
        if body.trim().is_empty() {
            return;
        }
        match role {
            "user" => {
                self.seen.clear();
                self.turns.push(Turn {
                    prompt: if body.starts_with("<deckiyo-instructions>") {
                        body.split_once("</deckiyo-instructions>\n\n")
                            .map_or_else(|| body.clone(), |(_, text)| text.to_owned())
                    } else {
                        body
                    },
                    model: self.model.clone(),
                    imported: true,
                    ..Default::default()
                })
            }
            "assistant" => {
                if let Some(turn) = self.turns.last_mut() {
                    if !turn.answer.is_empty() {
                        turn.activity.text(&mut turn.answer, "\n\n");
                    }
                    turn.activity.text(&mut turn.answer, &body);
                }
            }
            _ => {}
        }
    }
    fn message(&mut self, msg: &V) {
        if let Some(m) = msg["model"].as_str().filter(|s| !s.starts_with('<')) {
            self.model = m.into();
            if let Some(t) = self.turns.last_mut() {
                t.model = self.model.clone()
            }
        }
        let role = s(msg, "role");
        let Some(blocks) = msg["content"].as_array() else {
            self.add(role, text(&msg["content"]));
            return;
        };
        if role == "user" && !blocks.iter().any(|b| b["type"] == "tool_result") {
            self.add("user", text(&msg["content"]));
        }
        for b in blocks {
            if b["redacted"] == true
                || matches!(s(b, "visibility"), "internal" | "hidden" | "private")
            {
                continue;
            }
            match s(b, "type") {
                "text" | "Text" | "output_text" if role == "assistant" => {
                    self.add(role, s(b, "text").into())
                }
                "tool_use" | "server_tool_use" if role == "assistant" => {
                    self.call(s(b, "id"), s(b, "name"), &b["input"])
                }
                "tool_result" => self.result(
                    s(b, "tool_use_id"),
                    &b["content"],
                    if b["is_error"] == true {
                        Status::Failed
                    } else {
                        Status::Success
                    },
                    None,
                ),
                _ => {}
            }
        }
    }
    fn call(&mut self, id: &str, name: &str, input: &V) {
        let Some(t) = self.turns.last_mut() else {
            return;
        };
        if name.is_empty() || (!id.is_empty() && !self.seen.insert(id.to_owned())) {
            return;
        }
        t.tools.push(name.into());
        if self.details {
            let mut tool = Tool::start(id.into(), name.into(), input.clone());
            // An imported tool call is never an authorization to load a file.
            tool.image = None;
            tool.presented.clear();
            tool.input = crate::short(&tool.input, 16000);
            t.activity.append(tool);
        }
    }
    fn result(&mut self, id: &str, output: &V, status: Status, ms: Option<u64>) {
        if !self.details || id.is_empty() || !self.seen.contains(id) {
            return;
        }
        let Some(t) = self.turns.last_mut() else {
            return;
        };
        let Some(tool) = t.activity.tools.iter_mut().rev().find(|x| x.id == id) else {
            return;
        };
        if tool.status == Status::Running || status != Status::Success {
            tool.status = status;
        }
        tool.ms = ms.or(tool.ms);
        if tool.output.is_empty() && !output.is_null() {
            let body = if output.is_array() {
                text(output)
            } else {
                String::new()
            };
            let value = if body.is_empty() {
                output.clone()
            } else {
                V::String(body)
            };
            tool.output = crate::short(&pretty(value), 16000);
        }
    }
    fn codex_tool(&mut self, item: &V) {
        let kind = s(item, "type");
        let name = match kind {
            "CommandExecution" | "commandExecution" | "exec_command_end" => "exec_command",
            "FileChange" | "fileChange" | "patch_apply_end" => "apply_patch",
            "McpToolCall" | "DynamicToolCall" | "mcpToolCall" | "dynamicToolCall" => {
                s(item, "tool")
            }
            "WebSearch" | "webSearch" => "web_search",
            "ImageView" | "imageView" => "view_image",
            "ImageGeneration" | "imageGeneration" => "image_generation",
            "CollabAgentToolCall" | "collabAgentToolCall" => "agent",
            _ => return,
        };
        let id = item["call_id"].as_str().unwrap_or(s(item, "id"));
        let field = |names: &[&str]| {
            names
                .iter()
                .find_map(|k| item.get(*k).filter(|v| !v.is_null()))
                .unwrap_or(&V::Null)
        };
        self.call(
            id,
            name,
            field(&["command", "arguments", "changes", "query", "path", "prompt"]),
        );
        let status = match s(item, "status") {
            "declined" | "denied" => Status::Denied,
            "cancelled" | "interrupted" => Status::Stopped,
            "failed" => Status::Failed,
            _ if item["success"] == false
                || item["result"]["isError"] == true
                || !item["error"].is_null()
                || field(&["exit_code", "exitCode"])
                    .as_i64()
                    .is_some_and(|v| v != 0) =>
            {
                Status::Failed
            }
            _ => Status::Success,
        };
        let ms = field(&["duration_ms", "durationMs"]).as_u64().or_else(|| {
            item["duration"]["secs"].as_u64().map(|sec| {
                sec.saturating_mul(1000).saturating_add(
                    item["duration"]["nanos"].as_u64().unwrap_or_default() / 1_000_000,
                )
            })
        });
        self.result(
            id,
            field(&[
                "aggregated_output",
                "aggregatedOutput",
                "error",
                "result",
                "contentItems",
                "stdout",
            ]),
            status,
            ms,
        );
    }
    fn line(&mut self, a: Agent, id: &str, row: &V) -> Option<()> {
        let kind = row["type"].as_str().unwrap_or_default();
        if a == Agent::Claude {
            if row["isSidechain"] == true
                || row["isMeta"] == true
                || row["isCompactSummary"] == true
            {
                return Some(());
            }
            if let Some(t) = row["customTitle"].as_str() {
                self.title = t.into()
            }
            if matches!(kind, "user" | "assistant") && row["sessionId"] == id {
                if let Some(d) = row["cwd"].as_str() {
                    self.cwd = d.into()
                }
                self.message(&row["message"]);
            }
            return Some(());
        }
        let p = &row["payload"];
        match kind {
            "session_meta" => {
                if p["id"] != id || !p["source"]["subagent"].is_null() {
                    return None;
                }
                self.cwd = p["cwd"].as_str()?.into();
            }
            "turn_context" => {
                if let Some(m) = p["model"].as_str() {
                    self.model = m.into()
                }
            }
            "response_item" => match s(p, "type") {
                "function_call" | "custom_tool_call" => self.call(
                    s(p, "call_id"),
                    s(p, "name"),
                    p.get("arguments").unwrap_or(&p["input"]),
                ),
                "function_call_output" | "custom_tool_call_output" => self.result(
                    s(p, "call_id"),
                    &p["output"],
                    if p["success"] == false {
                        Status::Failed
                    } else {
                        Status::Success
                    },
                    None,
                ),
                _ => {}
            },
            "event_msg" => match p["type"].as_str().unwrap_or_default() {
                "exec_command_end" | "patch_apply_end" => self.codex_tool(p),
                "item_completed" => {
                    let item = &p["item"];
                    match item["type"].as_str().unwrap_or_default() {
                        "UserMessage" => self.add("user", text(&item["content"])),
                        "AgentMessage" => self.add("assistant", text(&item["content"])),
                        _ => self.codex_tool(item),
                    }
                }
                "user_message" => {
                    self.add("user", p["message"].as_str().unwrap_or_default().into())
                }
                "agent_message" => self.add(
                    "assistant",
                    p["message"].as_str().unwrap_or_default().into(),
                ),
                "thread_rolled_back" => {
                    if let Some(n) = p["num_turns"].as_u64() {
                        self.turns
                            .truncate(self.turns.len().saturating_sub(n as usize))
                    }
                }
                _ => {}
            },
            _ => {}
        }
        Some(())
    }
}
pub(crate) fn parse(
    a: Agent,
    id: &str,
    path: &Path,
    meta: &fs::Metadata,
    details: bool,
) -> Option<Chat> {
    let mut t = Transcript {
        details,
        ..Default::default()
    };
    let reader = BufReader::new(fs::File::open(path).ok()?);
    if a == Agent::Jcode {
        if meta.len() > 128 * 1024 * 1024 {
            return None;
        }
        let snap: V = serde_json::from_reader(reader).ok()?;
        if snap["id"] != id || !snap["parent_id"].is_null() {
            return None;
        }
        t.cwd = snap["working_dir"].as_str()?.into();
        t.title = snap["title"].as_str().unwrap_or_default().into();
        t.model = snap["model"].as_str().unwrap_or_default().into();
        for msg in snap["messages"].as_array()? {
            if msg["display_role"]
                .as_str()
                .is_none_or(|r| matches!(r, "user" | "assistant"))
            {
                t.message(msg)
            }
        }
    } else {
        for line in reader.split(b'\n') {
            let line = line.ok()?;
            if line.is_empty() || line.len() > 16 * 1024 * 1024 {
                continue;
            }
            if let Ok(row) = serde_json::from_slice(&line) {
                t.line(a, id, &row)?
            }
        }
    }
    if !t.cwd.is_absolute() || t.turns.is_empty() {
        return None;
    }
    for turn in &mut t.turns {
        if details {
            turn.activity.finish(false)
        } else {
            turn.activity = Default::default();
        }
    }
    let title = if t.title.trim().is_empty() {
        t.turns[0].prompt.lines().next().unwrap_or("…")
    } else {
        &t.title
    };
    Some(Chat {
        agent: a,
        live: Live::default(),
        title: crate::short(title, 55),
        cwd: t.cwd,
        session: Some(a.key(id)),
        turns: t.turns,
        stamp: meta
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis() as u64,
        local_pin: false,
        provider: String::new(),
        external: true,
    })
}

// Keep only timing/status and answer offsets when a native transcript can
// supply details. ACP has no portable history file, so retain a bounded,
// redacted excerpt there. Never serialize private reasoning or UI state.
#[derive(Serialize, Deserialize)]
pub(crate) struct SavedCall {
    offset: usize,
    status: Status,
    ms: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    input: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    output: String,
}
impl Turn {
    pub(crate) fn save_calls(&mut self, agent: Agent) {
        use crate::activity::Stream;
        let mut offset = 0;
        let mut available = if agent == Agent::Acp { 32_768 } else { 0 };
        let mut excerpt = |text: &str| {
            if available == 0 {
                return String::new();
            }
            let clean = pretty(V::String(text.to_string()));
            let out = crate::short(&clean, available.min(8_000));
            available = available.saturating_sub(out.len());
            out
        };
        self.tools.clear();
        self.calls.clear();
        for part in &self.activity.parts {
            match part.stream {
                Stream::Text => offset = part.range.end,
                Stream::Thought => {}
                Stream::Tools => {
                    for tool in &self.activity.tools[part.range.clone()] {
                        self.tools.push(tool.name.clone());
                        self.calls.push(SavedCall {
                            offset,
                            status: tool.status,
                            ms: tool.ms,
                            input: excerpt(&tool.input),
                            output: excerpt(&tool.output),
                        });
                    }
                }
            }
        }
    }
    pub(crate) fn restore_calls(&mut self) {
        if self.calls.is_empty() || self.calls.len() != self.tools.len() {
            return;
        }
        let mut answer = String::new();
        let mut activity = crate::activity::Activity::default();
        for (call, name) in self.calls.iter().zip(&self.tools) {
            let Some(text) = self.answer.get(answer.len()..call.offset) else {
                return;
            };
            activity.text(&mut answer, text);
            activity.append(Tool {
                name: name.clone(),
                status: call.status,
                ms: call.ms,
                input: call.input.clone(),
                output: call.output.clone(),
                presented: if name == "present" {
                    self.delivered.clone()
                } else {
                    vec![]
                },
                ..Default::default()
            });
        }
        let rest = &self.answer[answer.len()..];
        activity.text(&mut answer, rest);
        self.activity = activity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn acp_keeps_call_order_without_private_fields() {
        let mut t = Turn::default();
        t.activity.text(&mut t.answer, "先查");
        t.activity.think("private reasoning");
        t.activity.append(Tool::start(
            "1".into(),
            "lookup".into(),
            json!({"api_key":"private key","file":"demo"}),
        ));
        t.activity.append(Tool {
            id: "1".into(),
            status: Status::Failed,
            output: "not found".into(),
            ..Default::default()
        });
        t.activity.text(&mut t.answer, "结束");
        t.save_calls(Agent::Acp);
        let data = serde_json::to_string(&t).unwrap();
        assert!(!data.contains("private"));
        let mut restored: Turn = serde_json::from_str(&data).unwrap();
        restored.restore_calls();
        assert_eq!(restored.activity.parts.len(), 3);
        assert_eq!(restored.activity.tools[0].status, Status::Failed);
        assert_eq!(restored.activity.tools[0].output, "not found");
    }
    #[test]
    fn transcript_matches_late_results_and_keeps_error_status() {
        let mut t = Transcript {
            details: true,
            ..Default::default()
        };
        t.add("user", "demo".into());
        t.call("a", "exec_command", &json!({"cmd":"test"}));
        t.call("b", "read", &V::Null);
        t.codex_tool(
            &json!({"type":"CommandExecution","id":"a","status":"failed","aggregatedOutput":"bad"}),
        );
        t.result("a", &json!("output"), Status::Success, None);
        t.result("b", &json!("ok"), Status::Success, None);
        assert_eq!(t.turns[0].activity.tools.len(), 2);
        assert_eq!(t.turns[0].activity.tools[0].output, "bad");
        assert_eq!(t.turns[0].activity.tools[0].status, Status::Failed);
    }
}
