//! Read-only import. Only messages explicitly marked as user or assistant become bubbles.
use super::transport::s;
use super::*;
use crate::activity::{Status, Tool, pretty};
use crate::history::Revision;
use crate::state::{Chat, Live, Turn};
use serde_json::Value as V;
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    time::UNIX_EPOCH,
};

pub(crate) fn home(a: Agent) -> Option<PathBuf> {
    let (var, folder) = match a {
        Agent::Codex => ("CODEX_HOME", ".codex"),
        Agent::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
        Agent::Jcode => ("JCODE_HOME", ".jcode"),
        Agent::Pi => ("PI_CODING_AGENT_DIR", ".pi/agent"),
        _ => return None,
    };
    env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|h| h.join(folder)))
}
fn root(a: Agent) -> Option<PathBuf> {
    if a == Agent::Muse {
        return env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::home_dir().map(|h| h.join(".local/share")))
            .map(|p| p.join("muse/sessions"))
            .filter(|p| p.is_dir());
    }
    if a == Agent::Pi {
        let base = home(a)?;
        let path = env::var_os("PI_CODING_AGENT_SESSION_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                native::read(&base.join("settings.json"))?["sessionDir"]
                    .as_str()
                    .map(PathBuf::from)
            });
        if let Some(path) = path {
            if let Ok(rest) = path.strip_prefix("~") {
                return Some(env::home_dir()?.join(rest));
            }
            if path.is_absolute() {
                return Some(path);
            }
        }
    }
    Some(home(a)?.join(if a == Agent::Claude {
        "projects"
    } else {
        "sessions"
    }))
}

pub(crate) fn roots(settings: &Settings) -> Vec<(Agent, PathBuf)> {
    settings
        .import
        .iter()
        .filter(|a| !settings.disabled.contains(a))
        .filter_map(|&a| Some((a, root(a)?)))
        .collect()
}
// A paginated Codex thread can have several physical rollout files. A
// revert creates a new UUIDv7 segment suffixed to the original thread ID.
// The older files remain on disk and supply only a bounded inherited prefix.
type Segment = (String, PathBuf, fs::Metadata);
#[derive(Default)]
pub(crate) struct Rollouts(BTreeMap<String, Option<Segment>>);

impl Rollouts {
    fn scan(root: &Path, depth: usize) -> Self {
        let mut index = Self::default();
        walk(root, Agent::Codex, depth, &mut |key, path, meta| {
            let stem = path.file_stem().and_then(|p| p.to_str()).unwrap_or("");
            let thread = stem
                .rsplit_once('_')
                .and_then(|(name, version)| {
                    let id = name.get(name.len().checked_sub(36)?..)?;
                    (version == key && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-'))
                        .then_some(id)
                })
                .unwrap_or(key);
            index
                .0
                .entry(key.to_owned())
                .and_modify(|slot| *slot = None)
                .or_insert_with(|| Some((thread.into(), path.into(), meta.clone())));
        });
        index
    }

    fn heads(&self, mut visit: impl FnMut(&str, &Path, &fs::Metadata)) {
        let mut heads = BTreeMap::new();
        for (key, row) in &self.0 {
            let Some((thread, path, meta)) = row else {
                continue;
            };
            // BTreeMap order is generation order for UUIDv7 segment IDs.
            // A versioned head always supersedes an unsuffixed legacy file.
            if key != thread || !heads.contains_key(thread) {
                heads.insert(thread, (path, meta));
            }
        }
        for (thread, (path, meta)) in heads {
            visit(thread, path, meta);
        }
    }
}

pub(crate) fn visit_indexed(
    root: &Path,
    agent: Agent,
    depth: usize,
    f: &mut impl FnMut(&str, &Path, &fs::Metadata, Option<&Rollouts>),
) {
    if agent == Agent::Codex {
        let index = Rollouts::scan(root, depth);
        index.heads(|id, path, meta| f(id, path, meta, Some(&index)));
    } else {
        walk(root, agent, depth, &mut |id, path, meta| {
            f(id, path, meta, None)
        });
    }
}

pub(crate) fn visit(
    root: &Path,
    agent: Agent,
    depth: usize,
    f: &mut impl FnMut(&str, &Path, &fs::Metadata),
) {
    visit_indexed(root, agent, depth, &mut |id, path, meta, _| {
        f(id, path, meta)
    });
}

fn walk(root: &Path, agent: Agent, depth: usize, f: &mut impl FnMut(&str, &Path, &fs::Metadata)) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
        }
        if meta.is_dir() && depth > 0 && entry.file_name() != "subagents" {
            walk(&path, agent, depth - 1, f);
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
            Agent::Muse if stem == "session" => path
                .parent()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                .filter(|s| s.len() == 36)
                .unwrap_or(""),
            Agent::Claude if stem.len() == 36 => stem,
            Agent::Pi => stem
                .split_once('_')
                .map(|(_, id)| id)
                .filter(|id| pi::valid_id(id))
                .unwrap_or(""),
            _ => continue,
        };
        if !id.is_empty()
            && (agent == Agent::Pi
                || id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            f(id, &path, &meta)
        }
    }
}
fn visible(b: &V) -> bool {
    b["redacted"] != true && !matches!(s(b, "visibility"), "internal" | "hidden" | "private")
}

// A native log is not a trusted file picker. Keep the turn and image count,
// without copying base64 or turning paths supplied by an agent into links.
fn user_content(content: &V) -> String {
    let images = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| {
            visible(b)
                && matches!(
                    s(b, "type"),
                    "image"
                        | "Image"
                        | "image_url"
                        | "input_image"
                        | "local_image"
                        | "localImage"
                        | "LocalImage"
                )
        })
        .count();
    crate::history::image_prompt(text(content), images)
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
            visible(b)
                && matches!(
                    b["type"].as_str(),
                    Some("text" | "Text" | "input_text" | "output_text")
                )
        })
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
// Jcode persists auto-pokes as user-role text, without a display_role.
// Match only its complete reminder envelope. Do not suppress
// arbitrary XML, quoted examples, mixed content or prompts in other CLIs.
fn jcode_continuation(msg: &V) -> Option<String> {
    if msg["role"] != "user" || !msg["display_role"].is_null() {
        return None;
    }
    let raw = match &msg["content"] {
        V::String(body) => body.as_str(),
        V::Array(blocks) => match blocks.as_slice() {
            [b] if matches!(s(b, "type"), "text" | "Text") => b["text"].as_str()?,
            _ => return None,
        },
        _ => return None,
    };
    let mut lines = raw.trim().lines();
    if lines.next()?.trim() != "<system-reminder>"
        || lines.next()?.trim() != "Automated continuation from Jcode, not a message from the user."
        || lines.next_back()?.trim() != "</system-reminder>"
    {
        return None;
    }
    let body = lines.next()?.trim();
    if body.is_empty()
        || body.contains("</system-reminder>")
        || lines.any(|l| l.contains("</system-reminder>"))
    {
        return None;
    }
    Some(crate::history::fingerprint(raw))
}

mod muse;

#[derive(Default)]
struct Transcript {
    cwd: PathBuf,
    title: String,
    model: String,
    turns: Vec<Turn>,
    details: bool,
    seen: std::collections::HashSet<String>,
}
// Pi appends abandoned branches to the same log. Walk only the selected ancestry.
fn pi_branch<'a>(rows: &'a [V], leaf: &str) -> Option<Vec<&'a V>> {
    let mut index = std::collections::HashMap::new();
    for row in rows {
        let id = row["id"].as_str()?;
        if id.is_empty() || index.insert(id, row).is_some() {
            return None;
        }
    }
    let mut branch = Vec::new();
    let mut id = leaf;
    loop {
        let row = index.remove(id)?;
        branch.push(row);
        if row["parentId"].is_null() {
            break;
        }
        id = row["parentId"].as_str()?;
    }
    branch.reverse();
    Some(branch)
}
pub(super) fn pi_cut(data: &V, expected: &[(String, String)], keep: usize) -> Option<String> {
    let mut t = Transcript::default();
    let mut cut = None;
    for row in pi_branch(data["entries"].as_array()?, data["leafId"].as_str()?)? {
        let n = t.turns.len();
        t.pi_entry(row);
        if n == keep && t.turns.len() > n {
            cut = Some(s(row, "id").to_owned())
        }
    }
    if t.turns.len() != expected.len()
        || !t
            .turns
            .iter()
            .zip(expected)
            .all(|(turn, (prompt, answer))| {
                turn.prompt == *prompt && turn.answer.trim() == answer.trim()
            })
    {
        return None;
    }
    cut
}
impl Transcript {
    fn pi_entry(&mut self, row: &V) {
        if !visible(row) {
            return;
        }
        match s(row, "type") {
            "session_info" => self.title = s(row, "name").into(),
            "model_change" => self.model = format!("{}/{}", s(row, "provider"), s(row, "modelId")),
            "message" => {
                let m = &row["message"];
                if !visible(m) {
                    return;
                }
                let content = &m["content"];
                match s(m, "role") {
                    "user" => self.add("user", user_content(content)),
                    "assistant" => {
                        if let Some(t) = self.turns.last_mut() {
                            if !s(m, "model").is_empty() {
                                self.model = format!("{}/{}", s(m, "provider"), s(m, "model"));
                                t.model = self.model.clone();
                            }
                            if m["stopReason"] == "error" {
                                t.error = crate::short(s(m, "errorMessage"), 700);
                            }
                            if let (Some(input), Some(output)) =
                                (m["usage"]["input"].as_u64(), m["usage"]["output"].as_u64())
                            {
                                let (a, b) = t.usage.unwrap_or_default();
                                t.usage = Some((a.saturating_add(input), b.saturating_add(output)));
                            }
                        }
                        for b in content
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|b| visible(b))
                        {
                            match s(b, "type") {
                                "text" => self.add("assistant", s(b, "text").to_owned()),
                                "toolCall" => self.call(s(b, "id"), s(b, "name"), &b["arguments"]),
                                "thinking" if self.details => {
                                    if let Some(t) = self.turns.last_mut() {
                                        t.activity.think(s(b, "thinking"))
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "toolResult" => self.result(
                        s(m, "toolCallId"),
                        &V::String(text(content)),
                        if m["isError"] == true {
                            Status::Failed
                        } else {
                            Status::Success
                        },
                        m["durationMs"].as_u64(),
                    ),
                    _ => {}
                }
            }
            _ => {}
        }
    }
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
    fn jcode_message(&mut self, msg: &V) {
        if msg["display_role"]
            .as_str()
            .is_some_and(|r| !matches!(r, "user" | "assistant"))
        {
            return;
        }
        if let Some(digest) = jcode_continuation(msg) {
            if let Some(turn) = self.turns.last_mut() {
                turn.runtime_splits.push(digest);
                if self.details
                    && let Some(notice) =
                        crate::background::task("runtime:todo", "", Status::Success, "")
                {
                    turn.activity.append(notice);
                }
            }
            return;
        }
        self.message(msg);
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
            self.add("user", user_content(&msg["content"]));
        }
        for b in blocks {
            if !visible(b) {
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
        if matches!(kind, "CollabAgentToolCall" | "collabAgentToolCall")
            && self.details
            && let Some(turn) = self.turns.last_mut()
        {
            for task in crate::background::codex_agents(item) {
                turn.activity.append(task);
            }
        }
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
            if kind == "system"
                && self.details
                && row["sessionId"] == id
                && let Some(task) = crate::background::claude(row)
                && let Some(turn) = self.turns.last_mut()
            {
                turn.activity.append(task);
            }
            if let Some(t) = row["customTitle"].as_str() {
                self.title = t.into()
            }
            if matches!(kind, "user" | "assistant") && row["sessionId"] == id {
                if let Some(d) = row["cwd"].as_str() {
                    self.cwd = d.into()
                }
                self.message(&row["message"]);
                if self.details
                    && let Some((id, usage)) = children::usage::claude_result(row)
                    && let Some(t) = self.turns.last_mut()
                    && let Some(tool) = t.activity.tools.iter_mut().find(|tool| {
                        tool.id == id && matches!(tool.name.as_str(), "Agent" | "Task")
                    })
                {
                    tool.child_usage = Some(Box::new(usage));
                }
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
                        "UserMessage" => self.add("user", user_content(&item["content"])),
                        "AgentMessage" => self.add("assistant", text(&item["content"])),
                        _ => self.codex_tool(item),
                    }
                }
                "user_message" => {
                    let images = ["images", "local_images", "localImages"]
                        .iter()
                        .filter_map(|key| p[*key].as_array())
                        .map(Vec::len)
                        .sum();
                    self.add(
                        "user",
                        crate::history::image_prompt(s(p, "message").into(), images),
                    )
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
    parse_indexed(a, id, path, meta, details, None)
}

pub(crate) fn parse_indexed(
    a: Agent,
    id: &str,
    path: &Path,
    meta: &fs::Metadata,
    details: bool,
    index: Option<&Rollouts>,
) -> Option<Chat> {
    read_transcript(a, id, path, meta, details, index).map(|(chat, _)| chat)
}

// Follow only UUID references already indexed under the same sessions tree.
// Each edge restricts both bytes and ordinals. Never follow a path from JSON.
fn codex_rows(
    head: &Path,
    id: &str,
    catalog: Option<&Rollouts>,
    mut visit: impl FnMut(&str, &V) -> Option<()>,
) -> Option<()> {
    let mut deferred = None;
    let mut segments = vec![];
    let mut path = head.to_owned();
    let mut thread = id.to_owned();
    let mut limits = None;
    let mut seen = std::collections::HashSet::new();
    loop {
        if !seen.insert(path.clone()) || seen.len() > 64 {
            return None;
        }
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let (bytes, ordinal) = limits.unwrap_or((meta.len(), u64::MAX));
        if bytes == 0 || bytes > meta.len() {
            return None;
        }
        let mut reader = BufReader::new(fs::File::open(&path).ok()?.take(bytes));
        let mut first = Vec::new();
        reader
            .by_ref()
            .take(8 * 1024 * 1024)
            .read_until(b'\n', &mut first)
            .ok()?;
        let row: V = serde_json::from_slice(&first).ok()?;
        let p = &row["payload"];
        if row["type"] != "session_meta" || p["id"] != thread || !p["source"]["subagent"].is_null()
        {
            return None;
        }
        let base = &p["history_base"];
        let next = if base.is_null() {
            None
        } else {
            let key = base["thread_id"].as_str()?;
            let end = base["end_ordinal_exclusive"].as_u64()?.min(ordinal);
            let byte_end = base["end_byte_offset"].as_u64()?;
            let index = catalog.unwrap_or_else(|| {
                deferred.get_or_insert_with(|| {
                    let root = head
                        .ancestors()
                        .find(|p| p.file_name().is_some_and(|s| s == "sessions"))
                        .or_else(|| head.parent())
                        .unwrap_or(head);
                    Rollouts::scan(root, 4)
                })
            });
            let (source, file, _) = index.0.get(key)?.as_ref()?;
            if source != &thread && p["forked_from_id"].as_str() != Some(source.as_str()) {
                return None;
            }
            Some((source.clone(), file.clone(), (byte_end, end)))
        };
        segments.push((thread, row, reader, ordinal));
        let Some((source, file, cutoff)) = next else {
            break;
        };
        thread = source;
        path = file;
        limits = Some(cutoff);
    }
    for (source, row, reader, ordinal) in segments.into_iter().rev() {
        visit(&source, &row)?;
        for line in reader.split(b'\n') {
            let line = line.ok()?;
            if line.is_empty() || line.len() > 32 * 1024 * 1024 {
                continue;
            }
            if let Ok(event) = serde_json::from_slice::<V>(&line) {
                if ordinal != u64::MAX && event["ordinal"].as_u64()? >= ordinal {
                    break;
                }
                visit(&source, &event)?;
            }
        }
    }
    Some(())
}

fn pi_cwd(header: &V, id: &str) -> Option<PathBuf> {
    if header["type"] != "session" || header["id"] != id {
        return None;
    }
    let cwd = PathBuf::from(header["cwd"].as_str()?);
    cwd.is_absolute().then_some(cwd)
}

// Read just the header before checking the revision cache. Filenames and
// directory names are not a reversible encoding of the original workspace.
pub(crate) fn index_key(agent: Agent, id: &str, path: &Path) -> Option<String> {
    if agent != Agent::Pi {
        return Some(agent.key(id));
    }
    let mut header = Vec::new();
    BufReader::new(fs::File::open(path).ok()?)
        .take(64 * 1024)
        .read_until(b'\n', &mut header)
        .ok()?;
    let cwd = pi_cwd(&serde_json::from_slice(&header).ok()?, id)?;
    Some(agent.session_key(&cwd, id))
}

fn read_transcript(
    a: Agent,
    id: &str,
    path: &Path,
    meta: &fs::Metadata,
    details: bool,
    index: Option<&Rollouts>,
) -> Option<(Chat, Option<u64>)> {
    let mut latest_input = None;
    let mut note_input = |row: &V| {
        latest_input = row["timestamp"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .and_then(|t| u64::try_from(t.timestamp_millis()).ok());
    };
    let mut t = Transcript {
        details,
        ..Default::default()
    };
    if a == Agent::Muse {
        latest_input = muse::read(&mut t, path, meta, id)?;
    } else if a == Agent::Pi {
        if meta.len() > 128 * 1024 * 1024 {
            return None;
        }
        let mut rows = BufReader::new(fs::File::open(path).ok()?).split(b'\n');
        let header: V = serde_json::from_slice(&rows.next()?.ok()?).ok()?;
        t.cwd = pi_cwd(&header, id)?;
        let mut entries = vec![];
        for bytes in rows {
            let bytes = bytes.ok()?;
            if bytes.is_empty() {
                continue;
            }
            let row: V = serde_json::from_slice(&bytes).ok()?;
            entries.push(row);
        }
        let leaf = entries.last()?["id"].as_str()?;
        for row in pi_branch(&entries, leaf)? {
            let before = t.turns.len();
            t.pi_entry(row);
            if t.turns.len() > before {
                note_input(row);
            }
        }
    } else if a == Agent::Jcode {
        let reader = BufReader::new(fs::File::open(path).ok()?);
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
            let before = t.turns.len();
            t.jcode_message(msg);
            if t.turns.len() > before {
                note_input(msg);
            }
        }
    } else {
        let mut visit = |source: &str, row: &V| {
            let before = t.turns.len();
            t.line(a, source, row)?;
            if t.turns.len() > before {
                note_input(row);
            } else if t.turns.len() < before {
                note_input(&V::Null);
            }
            Some(())
        };
        if a == Agent::Codex {
            codex_rows(path, id, index, &mut visit)?;
        } else {
            let reader = BufReader::new(fs::File::open(path).ok()?);
            for line in reader.split(b'\n') {
                let line = line.ok()?;
                if line.is_empty() || line.len() > 32 * 1024 * 1024 {
                    continue;
                }
                if let Ok(row) = serde_json::from_slice(&line) {
                    visit(id, &row)?;
                }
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
    let chat = Chat {
        agent: a,
        live: Live::default(),
        title: crate::short(title, 55),
        session: Some(a.session_key(&t.cwd, id)),
        cwd: t.cwd,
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
    };
    Some((chat, latest_input))
}

// No directory scan at send time. Most imported chats already have a trusted
// transcript path and a revision from the history cache.
pub(crate) struct RecallHint {
    path: Option<PathBuf>,
    revision: Option<Revision>,
    expected: usize,
}

pub(crate) fn recall_hint(
    chat: &Chat,
    withdrawn: &BTreeMap<String, BTreeMap<usize, String>>,
) -> Option<RecallHint> {
    if !matches!(
        chat.agent,
        Agent::Claude | Agent::Codex | Agent::Jcode | Agent::Pi
    ) {
        return None;
    }
    let hidden = withdrawn
        .get(chat.session.as_ref()?)
        .map_or(0, BTreeMap::len);
    Some(RecallHint {
        path: chat.live.transcript.clone(),
        revision: chat.live.revision,
        expected: chat.turns.len() + hidden,
    })
}

pub(crate) struct Checkpoint {
    started: u64,
    expected: usize,
    before: Option<(PathBuf, Revision)>,
}

impl RecallHint {
    pub(crate) fn checkpoint(self, req: &Request, agent: Agent) -> Checkpoint {
        if req.temporary {
            return Checkpoint {
                started: 0,
                expected: 0,
                before: None,
            };
        }
        let session = req
            .session
            .as_deref()
            .and_then(|key| agent.raw_in(&req.cwd, key));
        self.before_send(agent, session, &req.cwd)
    }

    fn before_send(self, agent: Agent, id: Option<&str>, cwd: &Path) -> Checkpoint {
        let mut expected = self.expected;
        let path = self.path.or_else(|| {
            // Jcode also has a direct lookup for desktop sessions not yet indexed.
            let name = id?;
            if agent != Agent::Jcode
                || !name.starts_with("session_")
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
            {
                return None;
            }
            Some(root(agent)?.join(format!("{name}.json")))
        });
        let before = path.and_then(|path| {
            let meta = fs::symlink_metadata(&path).ok()?;
            let current = Revision::from(&meta)?;
            if Some(current) != self.revision {
                // A CLI may have appended one or more turns since the last
                // import. Count them from this file only, on the job worker.
                let chat = parse(agent, id?, &path, &meta, false)?;
                if crate::history::identity(cwd) != crate::history::identity(&chat.cwd) {
                    return None;
                }
                expected = chat.turns.len();
            }
            Some((path, current))
        });
        Checkpoint {
            started: crate::history::now(),
            expected,
            before,
        }
    }
}

impl Checkpoint {
    fn confirms(&self, path: &Path, now: Revision, index: usize, timestamp: Option<u64>) -> bool {
        if let Some((source, old)) = &self.before {
            return path == source && now != *old && index == self.expected;
        }
        // A newly resumed desktop chat may not have an indexed file yet.
        // A timestamp on the user message is stronger than the file mtime:
        // a pending tool result can update an unrelated earlier request.
        timestamp.is_some_and(|ms| ms > self.started && ms <= crate::history::now())
    }
}

// Called on the worker after the backend has stopped. Only an existing
// session can have a prior turn to preserve. First-turn recalls hide the
// whole newly assigned ID in Deck::poll.
pub(crate) fn interrupted(
    req: &Request,
    launch: &Launch,
    checkpoint: Option<Checkpoint>,
) -> Option<(String, usize)> {
    let checkpoint = checkpoint?;
    if req.temporary {
        return None;
    }
    let agent = launch.agent;
    let session = req.session.as_ref()?;
    let id = agent.raw_in(&req.cwd, session)?;
    let root = root(agent)?;
    let prompt = crate::history::image_prompt(req.prompt.clone(), launch.images.len());
    let index = interrupted_at(&root, agent, id, &req.cwd, &prompt, &checkpoint)?;
    Some((session.clone(), index))
}

fn interrupted_at(
    root: &Path,
    agent: Agent,
    id: &str,
    cwd: &Path,
    prompt: &str,
    checkpoint: &Checkpoint,
) -> Option<usize> {
    let mut paths = vec![];
    let mut last_read = None;
    for delay in [0, 55, 115] {
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if paths.is_empty() {
            visit(root, agent, 4, &mut |candidate, path, _| {
                if candidate == id
                    && (agent != Agent::Pi
                        || index_key(agent, id, path) == Some(agent.session_key(cwd, id)))
                {
                    paths.push(path.to_owned());
                }
            });
        }
        // Never pick between two transcripts that claim the same ID.
        let path = match paths.as_slice() {
            [] => continue,
            [path] => path,
            _ => return None,
        };
        let Ok(meta) = fs::symlink_metadata(path) else {
            continue;
        };
        if !meta.is_file() {
            return None;
        }
        let revision = Revision::from(&meta)?;
        if last_read == Some(revision)
            || checkpoint
                .before
                .as_ref()
                .is_some_and(|(_, old)| *old == revision)
        {
            continue;
        }
        last_read = Some(revision);
        let Some((chat, timestamp)) = read_transcript(agent, id, path, &meta, false, None) else {
            continue;
        };
        let index = chat.turns.len().checked_sub(1)?;
        if checkpoint.confirms(path, revision, index, timestamp)
            && crate::history::identity(&chat.cwd) == crate::history::identity(cwd)
            && chat.turns[index].prompt.trim() == prompt.trim()
        {
            return Some(index);
        }
    }
    None
}

// Ordinary calls can be hydrated from the native transcript. Background
// notices and ACP have no portable log, so keep bounded, redacted excerpts.
// Never serialize private reasoning or UI state.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedCall {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    task_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    task_title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    child_usage: Option<Box<children::usage::Usage>>,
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
        let mut available = 32_768;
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
                Stream::Text | Stream::Notice => offset = part.range.end,
                Stream::Thought => {}
                Stream::Tools => {
                    for tool in &self.activity.tools[part.range.clone()] {
                        self.tools.push(tool.name.clone());
                        let task = tool.background_id().is_some();
                        self.calls.push(SavedCall {
                            task_id: if task || tool.child_usage.is_some() {
                                tool.id.clone()
                            } else {
                                String::new()
                            },
                            child_usage: tool.child_usage.clone(),
                            task_title: if task {
                                tool.target.clone()
                            } else {
                                String::new()
                            },
                            offset,
                            status: tool.status,
                            ms: tool.ms,
                            input: if agent.managed_acp() || agent == Agent::Pi {
                                excerpt(&tool.input)
                            } else {
                                String::new()
                            },
                            output: if task || agent.managed_acp() || agent == Agent::Pi {
                                excerpt(&tool.output)
                            } else {
                                String::new()
                            },
                        });
                    }
                }
            }
        }
    }
    pub(crate) fn restore_calls(&mut self, agent: Agent) {
        if agent.native() && !self.calls.iter().any(|c| c.child_usage.is_some()) {
            return;
        }
        let legacy = agent == Agent::Jcode && self.answer.contains("[Jcode: ");
        if self.calls.is_empty() && !legacy || self.calls.len() != self.tools.len() {
            return;
        }
        let mut answer = String::new();
        let mut activity = crate::activity::Activity::default();
        for (call, name) in self.calls.iter().zip(&self.tools) {
            let Some(text) = self.answer.get(answer.len()..call.offset) else {
                return;
            };
            if legacy {
                activity.jcode_history_text(&mut answer, text);
            } else {
                activity.text(&mut answer, text);
            }
            activity.append(Tool {
                id: call.task_id.clone(),
                target: call.task_title.clone(),
                name: name.clone(),
                status: call.status,
                ms: call.ms,
                child_usage: call.child_usage.clone(),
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
        if legacy {
            activity.jcode_history_text(&mut answer, rest);
            activity.finish(false);
        } else {
            activity.text(&mut answer, rest);
        }
        self.activity = activity;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn claude_history_matches_only_agent_calls_and_round_trips_typed_usage() {
        for name in ["Task", "Agent", "Read"] {
            let mut t = Transcript {
                details: true,
                ..Default::default()
            };
            for row in [
                json!({"type":"user","sessionId":"s","message":{"role":"user","content":"Review"}}),
                json!({"type":"assistant","sessionId":"s","message":{"role":"assistant","content":[
                    {"type":"tool_use","id":"tool-1","name":name,"input":{}}]}}),
                json!({"type":"user","sessionId":"s","message":{"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"tool-1","content":"test output"}]},
                    "toolUseResult":{"status":"completed","agentId":"agent-1","totalTokens":37,
                        "usage":{"input_tokens":8,"output_tokens":5,"cache_read_input_tokens":24},
                        "prompt":"unrelated raw metadata"}}),
            ] {
                t.line(Agent::Claude, "s", &row).unwrap();
            }
            let mut turn = t.turns.pop().unwrap();
            assert!(turn.usage.is_none());
            let expected = turn.activity.tools[0].child_usage.clone();
            assert_eq!(expected.is_some(), name != "Read");
            turn.save_calls(Agent::Claude);
            let mut value = serde_json::to_value(&turn).unwrap();
            assert!(!value.to_string().contains("unrelated raw metadata"));
            let mut restored: Turn = serde_json::from_value(value.clone()).unwrap();
            restored.restore_calls(Agent::Claude);
            assert_eq!(restored.activity.tools[0].child_usage, expected);
            value["calls"][0]
                .as_object_mut()
                .unwrap()
                .remove("child_usage");
            let mut old: Turn = serde_json::from_value(value).unwrap();
            old.restore_calls(Agent::Claude);
            assert!(old.activity.tools[0].child_usage.is_none());
        }
    }

    const POKE: &str = "<system-reminder>\nAutomated continuation from Jcode, not a message from the user.\nYou have 1 incomplete todo. Keep working on them.\nActionable todos:\n- \"Check docs\"\n</system-reminder>";

    #[test]
    fn jcode_poke_keeps_the_original_turn_across_summary_details_and_cache_repair() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session_example.json");
        let id = "session_example";
        let snap = json!({"id":id,"working_dir":dir.path(),"messages":[
            {"role":"user","content":[{"type":"text","text":"Inspect"}]},
            {"role":"assistant","content":"First reply"},
            {"role":"user","content":[{"type":"text","text":POKE}]},
            {"role":"assistant","content":[{"type":"tool_use","id":"r","name":"read","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"r","content":"sample"}]},
            {"role":"assistant","content":"Follow-up"},
            {"role":"user","content":"Next question"},
            {"role":"assistant","content":"Second reply"}
        ]});
        fs::write(&path, snap.to_string()).unwrap();
        let load =
            |details| parse(Agent::Jcode, id, &path, &path.metadata().unwrap(), details).unwrap();
        for full in [false, true] {
            let c = load(full);
            assert_eq!(c.turns.len(), 2);
            assert_eq!(c.turns[0].prompt, "Inspect");
            assert_eq!(c.turns[0].answer, "First reply\n\nFollow-up");
            assert_eq!(c.turns[1].prompt, "Next question");
            assert_eq!(
                c.turns[0].runtime_splits,
                [crate::history::fingerprint(POKE)]
            );
            if full {
                assert_eq!(
                    c.turns[0].activity.tools[0].background_id(),
                    Some("runtime:todo")
                );
                assert_eq!(c.turns[0].activity.tools[1].output, "sample");
            }
        }
        let mut app = Deck::new();
        let mut old = load(false);
        old.external = false;
        old.turns[0].answer = "First reply".into();
        old.turns[0].tools.clear();
        old.turns.insert(
            1,
            Turn {
                imported: true,
                prompt: POKE.into(),
                answer: "Follow-up".into(),
                tools: vec!["read".into()],
                ..Default::default()
            },
        );
        app.data.chats.push(old);
        app.merge_history(vec![load(false)]);
        assert_eq!(app.data.chats[0].turns.len(), 2);
        assert_eq!(
            app.data.chats[0].turns[0].answer,
            "First reply\n\nFollow-up"
        );
        assert_eq!(app.data.chats[0].turns[1].prompt, "Next question");
    }

    #[test]
    fn jcode_poke_does_not_filter_user_examples_or_other_agents() {
        let mut t = Transcript::default();
        let exact = json!({"role":"user","content":POKE});
        t.jcode_message(&exact);
        assert!(t.turns.is_empty());
        for message in [
            json!({"role":"user","content":"<system-reminder>\nHello\n</system-reminder>"}),
            json!({"role":"user","content":format!("Explain this: {POKE}")}),
            json!({"role":"user","content":format!("{POKE}\nMore user text")}),
            json!({"role":"user","content":[{"type":"text","text":POKE},{"type":"text","text":"Explain"}]}),
            json!({"role":"user","display_role":"user","content":POKE}),
        ] {
            t.jcode_message(&message);
        }
        t.message(&exact);
        assert_eq!(t.turns.len(), 6);
        t.jcode_message(&json!({"role":"user","content":POKE.replace('\n',"\r\n")}));
        assert_eq!(t.turns.len(), 6);
        t.jcode_message(&json!({"role":"assistant","content":POKE}));
        assert_eq!(t.turns[5].answer, POKE);
    }

    #[test]
    fn image_turns_keep_their_own_answers_without_importing_links_or_hidden_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("history.json");
        let id = "session_images";
        let messages = json!([
            {"role":"user","content":[
                {"type":"image","source":{"data":"never copy this"}},
                {"type":"text","text":"private","visibility":"hidden"},
                {"type":"image","redacted":true}
            ]},
            {"role":"assistant","content":"first"},
            {"role":"user","content":[
                {"type":"image_url","url":"file:///external.png"},
                {"type":"Image","path":"external.png"}
            ]},
            {"role":"assistant","content":"second"}
        ]);
        for agent in [Agent::Claude, Agent::Jcode, Agent::Codex] {
            let lines = match agent {
                Agent::Jcode => json!({"id":id,"working_dir":dir.path(),"messages":messages}).to_string(),
                Agent::Claude => messages.as_array().unwrap().iter().map(|msg|
                    json!({"sessionId":id,"cwd":dir.path(),"type":msg["role"],"message":msg}).to_string()
                ).collect::<Vec<_>>().join("\n"),
                Agent::Codex => [
                    json!({"type":"session_meta","payload":{"id":id,"cwd":dir.path()}}),
                    json!({"type":"event_msg","payload":{"type":"user_message","message":"","local_images":["external.png"]}}),
                    json!({"type":"event_msg","payload":{"type":"agent_message","message":"first"}}),
                    json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[
                        {"type":"localImage","path":"external.png"},{"type":"input_image","url":"private"}]}}}),
                    json!({"type":"event_msg","payload":{"type":"agent_message","message":"second"}})
                ].iter().map(V::to_string).collect::<Vec<_>>().join("\n"),
                _ => unreachable!(),
            };
            fs::write(&file, lines).unwrap();
            for details in [false, true] {
                let chat = parse(agent, id, &file, &file.metadata().unwrap(), details).unwrap();
                assert_eq!(chat.turns.len(), 2);
                assert_eq!(chat.turns[0].prompt, "🖼");
                assert_eq!(chat.turns[0].answer, "first");
                assert_eq!(chat.turns[1].prompt, "🖼 ×2");
                assert_eq!(chat.turns[1].answer, "second");
                assert!(chat.turns.iter().all(|t| t.attachments.is_empty()));
                assert!(
                    !serde_json::to_string(&chat)
                        .unwrap()
                        .contains("external.png")
                );
            }
        }
    }

    #[test]
    fn repeated_recall_filters_only_confirmed_native_occurrences() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path();
        let id = "session_recall";
        let agent = Agent::Jcode;
        let session = agent.key(id);
        let path = cwd.join(format!("{id}.json"));
        let write = |count: usize| {
            let mut messages = vec![];
            for index in 0..count {
                messages.push(json!({"role":"user","content":"repeat"}));
                messages.push(json!({"role":"assistant","content":format!("answer {index}")}));
            }
            fs::write(
                &path,
                json!({"id":id,"working_dir":cwd,"messages":messages}).to_string(),
            )
            .unwrap();
        };
        let mut withdrawn = BTreeMap::new();
        let turn = Turn {
            prompt: "repeat".into(),
            ..Default::default()
        };
        write(1);
        let mut chat = parse(agent, id, &path, &path.metadata().unwrap(), false).unwrap();
        chat.live.transcript = Some(path.clone());
        chat.live.revision = Revision::from(&path.metadata().unwrap());
        for count in [1, 2, 2, 3] {
            let checkpoint =
                recall_hint(&chat, &withdrawn)
                    .unwrap()
                    .before_send(agent, Some(id), cwd);
            write(count);
            if let Some(index) = interrupted_at(cwd, agent, id, cwd, "repeat", &checkpoint) {
                crate::history::record_withdrawn(
                    &mut withdrawn,
                    session.clone(),
                    index,
                    agent,
                    1,
                    &turn,
                );
            }
            assert_eq!(withdrawn.get(&session).map_or(0, BTreeMap::len), count - 1);
        }
        let checkpoint = recall_hint(&chat, &withdrawn)
            .unwrap()
            .before_send(agent, Some(id), cwd);
        write(4);
        for details in [false, true] {
            let mut chat = parse(agent, id, &path, &path.metadata().unwrap(), details).unwrap();
            crate::history::remove_withdrawn(&mut chat, &withdrawn);
            assert_eq!(chat.turns.len(), 2);
            assert_eq!(chat.turns[0].answer, "answer 0");
            assert_eq!(chat.turns[1].answer, "answer 3");
        }
        assert!(
            interrupted_at(cwd, agent, id, &cwd.join("other"), "repeat", &checkpoint).is_none()
        );
        assert!(interrupted_at(cwd, agent, id, cwd, "different", &checkpoint).is_none());
        let other = cwd.join("nested");
        fs::create_dir(&other).unwrap();
        fs::copy(&path, other.join(path.file_name().unwrap())).unwrap();
        assert!(interrupted_at(cwd, agent, id, cwd, "repeat", &checkpoint).is_none());
    }

    #[test]
    fn an_intervening_cli_turn_is_kept_even_when_the_recalled_prompt_is_identical() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path();
        let id = "abcd1234-ef12-3456-7890-000000012345";
        let path = cwd.join(format!("{id}.jsonl"));
        let agent = Agent::Claude;
        let write = |answers: &[&str]| {
            let mut lines = String::new();
            for &answer in answers {
                for (role, content) in [("user", "repeat"), ("assistant", answer)] {
                    lines.push_str(&json!({"sessionId":id,"cwd":cwd,"type":role,"message":{"role":role,"content":content}}).to_string());
                    lines.push('\n');
                }
            }
            fs::write(&path, lines).unwrap();
        };
        write(&["first"]);
        let mut local = parse(agent, id, &path, &path.metadata().unwrap(), false).unwrap();
        local.live.transcript = Some(path.clone());
        local.live.revision = Revision::from(&path.metadata().unwrap());
        local.external = false;
        let mut app = Deck::new();
        write(&["first", "from CLI"]);
        let checkpoint = recall_hint(&local, &app.data.withdrawn)
            .unwrap()
            .before_send(agent, Some(id), cwd);
        assert_eq!(checkpoint.expected, 2);
        assert_eq!(
            interrupted_at(cwd, agent, id, cwd, "repeat", &checkpoint),
            None
        );
        write(&["first", "from CLI", "recalled"]);
        let index = interrupted_at(cwd, agent, id, cwd, "repeat", &checkpoint).unwrap();
        assert_eq!(index, 2);
        crate::history::record_withdrawn(
            &mut app.data.withdrawn,
            agent.key(id),
            index,
            agent,
            local.turns.len(),
            &local.turns[0],
        );
        app.data.chats.push(local);
        write(&["first", "from CLI", "recalled", "sent again"]);
        let imported = parse(agent, id, &path, &path.metadata().unwrap(), false).unwrap();
        app.merge_history(vec![imported]);
        let answers = app.data.chats[0]
            .turns
            .iter()
            .map(|t| t.answer.as_str())
            .collect::<Vec<_>>();
        assert_eq!(answers, ["first", "from CLI", "sent again"]);
    }

    #[test]
    fn unindexed_session_requires_a_recent_user_event_not_just_a_file_change() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path();
        let id = "abcd1234-ef12-3456-7890-000000012345";
        let file = cwd.join(format!("rollout-{id}.jsonl"));
        let since = 1_600_000_000_000_u64;
        let checkpoint = Checkpoint {
            started: since,
            expected: 1,
            before: None,
        };
        let stamp = |n: u64| {
            chrono::DateTime::from_timestamp_millis(n as i64)
                .unwrap()
                .to_rfc3339()
        };
        for (input_time, expected) in [
            (stamp(since - 1), None),
            ("".to_string(), None),
            (stamp(since + 1), Some(2)),
        ] {
            let rows = [
                json!({"type":"session_meta","payload":{"id":id,"cwd":cwd}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"first"}}),
                json!({"type":"event_msg","payload":{"type":"user_message","message":"second"}}),
                json!({"type":"event_msg","timestamp":input_time,"payload":{"type":"user_message","message":"third"}}),
                json!({"type":"event_msg","timestamp":stamp(since+2),"payload":{"type":"agent_message","message":"answer"}}),
            ];
            fs::write(
                &file,
                rows.iter().map(V::to_string).collect::<Vec<_>>().join("\n"),
            )
            .unwrap();
            assert_eq!(
                interrupted_at(cwd, Agent::Codex, id, cwd, "third", &checkpoint),
                expected
            );
        }
    }

    #[test]
    fn paginated_codex_rollouts_restore_only_the_live_prefix_across_repeated_reverts_and_forks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("sessions");
        let other = root.join("2026/12/22");
        fs::create_dir_all(&other).unwrap();
        let id = "01a29bea-edcc-7340-b5ef-d65397b57763";
        let fork = "01a29bea-f1e2-7083-8631-c9cfb1d47e24";
        let seg1 = "01a29bea-f05a-7731-9412-70acb8338a37";
        let seg2 = "01a29bea-f20b-7593-a26b-2b4052404305";
        let row = |n: u64, text: &str| {
            format!(
                "{}\n",
                json!({"ordinal":n,"type":"event_msg","payload":{"type":"user_message","message":text}})
            )
        };
        let header = |thread: &str, from: Option<&str>, base: V| {
            format!(
                "{}\n",
                json!({
                    "type":"session_meta","payload":{"cwd":temp.path(),"id":thread,"forked_from_id":from,"history_base":base}
                })
            )
        };
        let base = |key: &str, end: u64, bytes: usize| json!({"thread_id":key,"end_ordinal_exclusive":end,"end_byte_offset":bytes});
        let original = header(id, None, V::Null) + &row(2, "one");
        fs::write(
            root.join(format!("rollout-{id}.jsonl")),
            original.clone() + &row(7, "discarded"),
        )
        .unwrap();
        let first = header(id, None, base(id, 5, original.len())) + &row(6, "new");
        fs::write(
            other.join(format!("rollout-{id}_{seg1}.jsonl")),
            first.clone() + &row(9, "discarded again"),
        )
        .unwrap();
        let last = other.join(format!("rollout-{id}_{seg2}.jsonl"));
        fs::write(
            &last,
            header(id, None, base(seg1, 8, first.len())) + &row(9, "newest"),
        )
        .unwrap();
        fs::write(
            other.join(format!("rollout-{fork}.jsonl")),
            header(fork, Some(id), base(seg1, 8, first.len())) + &row(10, "branch"),
        )
        .unwrap();
        let mut seen = 0;
        visit_indexed(&root, Agent::Codex, 4, &mut |key, path, meta, index| {
            seen += 1;
            let last_prompt = if key == id {
                "newest"
            } else {
                assert_eq!(key, fork);
                "branch"
            };
            for details in [false, true] {
                let chat = parse_indexed(
                    Agent::Codex,
                    key,
                    path,
                    meta,
                    details,
                    if details { None } else { index },
                )
                .unwrap();
                let prompts = chat
                    .turns
                    .iter()
                    .map(|turn| turn.prompt.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(prompts, ["one", "new", last_prompt]);
            }
        });
        assert_eq!(seen, 2);
        // Reject cycles and external filenames masquerading as segment IDs.
        for bad in [seg2, "../../private"] {
            fs::write(&last, header(id, None, base(bad, 4, 20))).unwrap();
            assert!(parse(Agent::Codex, id, &last, &last.metadata().unwrap(), false).is_none());
        }
    }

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
        restored.restore_calls(Agent::Acp);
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
