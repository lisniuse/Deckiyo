//! Read CodeWhale snapshots. Tool details stay in memory and are never serialized.
mod cache;
pub(crate) mod workers;
use super::state::{Chat, Deck, Turn, short};
use crate::activity::{Activity, Status, Tool, pretty};
use crate::agents::Agent;
pub(crate) use cache::{Details, Revision, Scan};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::UNIX_EPOCH,
};
#[derive(Deserialize)]
struct Snapshot {
    metadata: Metadata,
    messages: Vec<Message>,
    #[serde(default)]
    journal: Option<Journal>,
    #[serde(default)]
    leaf_id: Option<String>,
}
// Use only message entries on the active branch. Snapshots without journal
// timestamps must not borrow the modification time of the whole session.
#[derive(Deserialize)]
struct Journal {
    #[serde(default)]
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    id: String,
    parent_id: Option<String>,
    message: Option<MessageRole>,
    created_at: Option<String>,
}
#[derive(Deserialize)]
struct MessageRole {
    role: String,
}
impl Snapshot {
    fn message_times(&self) -> Option<Vec<Option<i64>>> {
        let entries = &self.journal.as_ref()?.entries;
        let mut by_id = entries
            .iter()
            .map(|e| (e.id.as_str(), e))
            .collect::<HashMap<_, _>>();
        let mut cursor = Some(self.leaf_id.as_deref()?);
        let mut messages = self.messages.iter().rev();
        let mut times = Vec::new();
        while let Some(id) = cursor {
            let e = by_id.remove(id)?;
            cursor = e.parent_id.as_deref();
            let Some(role) = &e.message else { continue };
            if role.role != messages.next()?.role {
                return None;
            }
            let time = e
                .created_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.timestamp_millis());
            times.push(time);
        }
        if messages.next().is_some() {
            return None;
        }
        times.reverse();
        Some(times)
    }
}
#[derive(Deserialize)]
struct Metadata {
    id: String,
    workspace: PathBuf,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    model: String,
    #[serde(default)]
    model_provider_id: String,
    #[serde(default)]
    spawn_depth: u32,
    parent_session_id: Option<String>,
    forked_from_message_count: Option<usize>,
    #[serde(default)]
    archived: bool,
}
#[derive(Deserialize)]
struct Message {
    role: String,
    #[serde(default)]
    content: Vec<Part>,
}
#[derive(Default, Deserialize)]
struct Part {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    tool_use_id: Option<String>,
    #[serde(default)]
    execution_id: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    input: serde_json::Value,
    #[serde(default)]
    content: serde_json::Value,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    visibility: Option<String>,
    #[serde(default)]
    redacted: bool,
}
// CodeWhale serializes engine notices with the wire role "user". Only
// trust a separate turn metadata block, never the shape of the prompt JSON.
fn runtime_owned(parts: &[Part]) -> bool {
    fn metadata(part: &Part) -> Option<&str> {
        if part.kind != "text" {
            return None;
        }
        let (body, tail) = part
            .text
            .as_deref()?
            .trim()
            .strip_prefix("<turn_meta>")?
            .split_once("</turn_meta>")?;
        tail.is_empty().then_some(body)
    }
    let [first, .., last] = parts else {
        return false;
    };
    // Current snapshots put metadata last, older ones put it first.
    if last.kind != "text" {
        return false;
    }
    let Some(body) = metadata(last).or_else(|| metadata(first)) else {
        return false;
    };
    let mut provenance = false;
    let mut legacy = false;
    for line in body.lines().map(str::trim) {
        if let Some(source) = line.strip_prefix("Input provenance: ") {
            if source.ends_with(" (non-authoritative)") {
                return true;
            }
            provenance = true;
        }
        legacy |= line == "Input authority: non_authoritative";
    }
    provenance && legacy
}

// Scheduled prompts also carry runtime provenance. Hide only a confirmed
// toolbox envelope, leaving the task and any other prompt blocks intact.
fn toolbox_notice(text: &str) -> bool {
    if !text.trim_start().starts_with('{') || !text.contains("current_deferred_toolbox") {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(text).is_ok_and(|data| {
        data["type"] == "current_deferred_toolbox"
            && data["active_deferred_tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().all(serde_json::Value::is_string))
    })
}

fn visible(text: &str) -> bool {
    let t = text.trim_start();
    !t.is_empty()
        && ![
            "<turn_meta>",
            "<codewhale:",
            "<system-reminder>",
            "<environment_context>",
            "<permissions instructions>",
            "<runtime_context>",
        ]
        .iter()
        .any(|tag| t.starts_with(tag))
}
fn session_id(id: &str) -> bool {
    if let Some(suffix) = id.strip_prefix("thr_") {
        return suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit());
    }
    id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}
pub(crate) fn load_session(id: &str) -> Option<Chat> {
    if !session_id(id) {
        return None;
    }
    parse(&home()?.join("sessions").join(format!("{id}.json")))
}
fn parse(path: &Path) -> Option<Chat> {
    let stat = fs::symlink_metadata(path).ok()?;
    if !stat.is_file() {
        return None;
    }
    let snap: Snapshot = decode(path, &stat)?;
    let times = snap.message_times().unwrap_or_default();
    assemble(
        path,
        &stat,
        snap.metadata,
        snap.messages.into_iter(),
        &times,
    )
}
fn decode<T: serde::de::DeserializeOwned>(path: &Path, stat: &fs::Metadata) -> Option<T> {
    if !stat.is_file() {
        return None;
    }
    if stat.len() <= 16 * 1024 * 1024 {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    } else {
        serde_json::from_reader(std::io::BufReader::new(fs::File::open(path).ok()?)).ok()
    }
}
fn assemble(
    path: &Path,
    stat: &fs::Metadata,
    m: Metadata,
    messages: impl Iterator<Item = Message>,
    times: &[Option<i64>],
) -> Option<Chat> {
    if m.archived
        // Runtime undo saves a fork at depth + 1. Require both explicit
        // lineage fields to distinguish it from an ordinary subagent.
        || (m.spawn_depth > 0 && !(m.forked_from_message_count.is_some()
            && m.parent_session_id.as_deref().is_some_and(|parent|session_id(parent)&&parent!=m.id)))
        || !session_id(&m.id)
        || path.file_stem()?.to_str()? != m.id
        || !m.workspace.is_absolute()
    {
        return None;
    }
    let mut turns: Vec<Turn> = Vec::new();
    for (index, mut msg) in messages.enumerate() {
        let runtime = msg.role == "user" && runtime_owned(&msg.content);
        msg.content.retain(|b| {
            !b.redacted
                && !matches!(
                    b.visibility.as_deref(),
                    Some("internal" | "hidden" | "private")
                )
        });
        if !matches!(msg.role.as_str(), "assistant" | "user") {
            continue;
        }
        let has_image = msg.content.iter().any(|b| b.kind == "image_url");
        let show = |t: &str| {
            visible(t) && !(has_image && (t.starts_with("<image path=") || t == "</image>"))
        };
        if msg.role == "user" {
            let mut split = None;
            let mut text = msg
                .content
                .iter()
                .filter(|b| b.kind == "text")
                .filter_map(|b| b.text.as_deref())
                .filter(|t| show(t))
                .filter(|t| {
                    if runtime && toolbox_notice(t) {
                        split = Some(fingerprint(t));
                        return false;
                    }
                    true
                })
                .collect::<Vec<_>>()
                .join("\n");
            if text.is_empty()
                && has_image
                && !runtime
                && !msg.content.iter().any(|b| b.kind == "tool_result")
            {
                text = image_prompt(
                    text,
                    msg.content.iter().filter(|b| b.kind == "image_url").count(),
                );
            }
            if let Some(turn) = turns.last_mut() {
                for b in msg.content.into_iter().filter(|b| b.kind == "tool_result") {
                    let Some(id) = b
                        .execution_id
                        .into_iter()
                        .chain(b.tool_use_id)
                        .filter(|id| !id.is_empty())
                        .find(|id| turn.activity.tools.iter().any(|t| &t.id == id))
                    else {
                        continue;
                    };
                    turn.activity.append_native(Tool {
                        output: if turn
                            .activity
                            .tools
                            .iter()
                            .any(|t| t.id == id && t.name == "request_user_input")
                        {
                            String::new()
                        } else {
                            pretty(b.content)
                        },
                        id,
                        ms: b.duration_ms,
                        status: if b.is_error {
                            Status::Failed
                        } else {
                            Status::Success
                        },
                        ..Default::default()
                    });
                }
            }
            if text.is_empty() {
                if let (Some(digest), Some(turn)) = (split, turns.last_mut()) {
                    turn.runtime_splits.push(digest);
                }
            } else {
                turns.push(Turn {
                    prompt: text,
                    model: m.model.clone(),
                    imported: true,
                    ..Default::default()
                });
            }
        } else if let Some(turn) = turns.last_mut() {
            let mut first = true;
            for b in msg.content {
                match b.kind.as_str() {
                    "text" => {
                        if let Some(text) = b.text.filter(|s| show(s)) {
                            if !turn.answer.is_empty() {
                                turn.activity
                                    .text(&mut turn.answer, if first { "\n\n" } else { "\n" });
                            }
                            first = false;
                            turn.activity.text(&mut turn.answer, &text);
                            turn.completed_ms = times.get(index).copied().flatten();
                        }
                    }
                    "tool_use" => {
                        if let Some(name) = b.name {
                            turn.tools.push(name.clone());
                            turn.activity.append(Tool::start(
                                b.execution_id.or(b.id).unwrap_or_default(),
                                name,
                                b.input,
                            ));
                        }
                    }
                    "thinking" => {
                        if let Some(thought) = b.thinking.filter(|s| visible(s)) {
                            if !turn.activity.thinking.is_empty() {
                                turn.activity.think("\n\n");
                            }
                            turn.activity.think(&thought);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    for turn in &mut turns {
        turn.activity.finish(false);
    }
    let first = turns.first()?;
    let title = m
        .title
        .filter(|s| visible(s) && s != "(unnamed)")
        .unwrap_or_else(|| {
            short(
                crate::attachments::display(&first.prompt)
                    .lines()
                    .next()
                    .unwrap_or_default(),
                70,
            )
        });
    let stamp = stat
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    Some(Chat {
        local_pin: false,
        live: Default::default(),
        title,
        cwd: m.workspace,
        session: Some(m.id),
        turns,
        provider: m.model_provider_id,
        stamp,
        agent: Default::default(),
        external: true,
    })
}
pub fn home() -> Option<PathBuf> {
    std::env::var_os("CODEWHALE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".codewhale")))
}
pub fn latest(root: &Path, id: &str, prompt: &str) -> Option<Activity> {
    if !session_id(id) {
        return None;
    }
    let turn = parse(&root.join("sessions").join(format!("{id}.json")))?
        .turns
        .pop()?;
    (turn.prompt.trim() == prompt.trim()).then_some(turn.activity)
}
// The stream reports its session ID at completion, but CodeWhale can
// already have persisted a prompt before a cancelled request got that far.
pub fn snapshot_count(home: &Path, id: &str) -> usize {
    if !session_id(id) {
        return 0;
    }
    let path = home.join("sessions").join(format!("{id}.json"));
    fs::symlink_metadata(&path)
        .ok()
        .and_then(|m| cache::brief(&path, &m))
        .map_or(0, |c| c.turns.len())
}
pub fn interrupted(
    home: &Path,
    cwd: &Path,
    resumed: Option<&str>,
    before: usize,
    start: u64,
    prompt: &str,
) -> Option<(String, usize)> {
    let mut found = None;
    let dir = home.join("sessions");
    for file in fs::read_dir(dir).ok()?.flatten() {
        let path = file.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json")
            || resumed.is_some_and(|id| path.file_stem().and_then(|s| s.to_str()) != Some(id))
        {
            continue;
        }
        let Some(stamp) = file
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        else {
            continue;
        };
        if stamp.as_millis() < u128::from(start) {
            continue;
        }
        let Some(chat) = parse(&path) else {
            continue;
        };
        if identity(&chat.cwd) != identity(cwd)
            || chat.turns.len() != before + 1
            || chat.turns[before].prompt.trim() != prompt.trim()
        {
            continue;
        }
        // Never guess between concurrent identical launches.
        if found.is_some() {
            return None;
        }
        found = Some((chat.session?, before));
    }
    found
}
pub fn fingerprint(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.trim().as_bytes()))
}
#[cfg(test)]
pub fn scan(dir: &Path) -> Vec<Chat> {
    let mut chats = Vec::new();
    if let Ok(files) = fs::read_dir(dir) {
        for f in files.flatten() {
            let path = f.path();
            if path.extension().and_then(|p| p.to_str()) == Some("json")
                && let Some(chat) = parse(&path)
            {
                chats.push(chat);
            }
        }
    }
    chats
}
pub fn now() -> u64 {
    UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64
}
pub(crate) fn image_prompt(mut body: String, images: usize) -> String {
    if images > 0 {
        if body.trim().is_empty() {
            body.clear();
        } else if !body.ends_with('\n') {
            body.push('\n');
        }
        body.push('🖼');
        if images > 1 {
            body.push_str(&format!(" ×{images}"));
        }
    }
    body
}

// Reconstruct only the suffix generated by the file picker. A user who
// typed "[Attached image: ...]" literally must keep that exact text.
pub(crate) fn log_prompt(agent: Agent, turn: &Turn) -> std::borrow::Cow<'_, str> {
    if turn.attachments.is_empty() {
        return (&turn.prompt).into();
    }
    let draft = crate::attachments::user_text(turn);
    let mut body = draft.to_owned();
    let mut images = 0;
    for part in turn.prompt[draft.len()..].trim_start_matches('\n').lines() {
        if part.starts_with("[Attached image: ") && part.ends_with(']') {
            images += 1;
        } else {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(part);
        }
    }
    if agent.native() && !body.trim().is_empty() {
        return body.into();
    }
    image_prompt(body, images).into()
}

fn same_prompt(agent: Agent, local: &Turn, imported: &Turn) -> bool {
    local.prompt == imported.prompt
        || (!local.attachments.is_empty() && log_prompt(agent, local) == imported.prompt)
}

type Withdrawn = std::collections::BTreeMap<String, std::collections::BTreeMap<usize, String>>;

pub(crate) fn record_withdrawn(
    withdrawn: &mut Withdrawn,
    id: String,
    index: usize,
    agent: Agent,
    turn_index: usize,
    turn: &Turn,
) {
    if !agent.native() {
        let prior = withdrawn.get(&id);
        // The CLI can stop before writing the new prompt. In particular,
        // the previous line might contain the very same question.
        let hidden = prior.map_or(0, |marks| marks.range(..index).count());
        // A verified native index may be ahead when a CLI appended turns
        // since our last refresh. It must never point at an older local turn.
        if index < turn_index + hidden || prior.is_some_and(|marks| marks.contains_key(&index)) {
            return;
        }
    }
    let prompt = if agent.native() {
        std::borrow::Cow::Borrowed(turn.prompt.as_str())
    } else {
        log_prompt(agent, turn)
    };
    withdrawn
        .entry(id)
        .or_default()
        .insert(index, fingerprint(&prompt));
}

pub(crate) fn remove_withdrawn(chat: &mut Chat, withdrawn: &Withdrawn) {
    if let Some(marks) = chat.session.as_ref().and_then(|s| withdrawn.get(s)) {
        for (&index, digest) in marks.iter().rev() {
            if chat
                .turns
                .get(index)
                .is_some_and(|t| fingerprint(&t.prompt) == *digest)
            {
                chat.turns.remove(index);
            }
        }
    }
}
// Older local caches may have more turns than the corrected snapshot and
// would otherwise win the merge forever. Rejoin only imported fragments
// confirmed by the engine metadata and by the complete assistant answer.
fn repair_cached_splits(cached: &mut Vec<Turn>, native: &[Turn]) {
    for (i, turn) in native.iter().enumerate() {
        if turn.runtime_splits.is_empty() {
            continue;
        }
        let Some(current) = cached.get(i) else { break };
        if current.prompt != turn.prompt || !current.error.is_empty() {
            continue;
        }
        // A real next prompt can itself be a pasted copy of the notice.
        let Some(next) = cached.get(i + 1) else { break };
        if native.get(i + 1).is_some_and(|t| t.prompt == next.prompt) {
            continue;
        }
        let mut answer = current.answer.clone();
        let mut count = 0;
        for (part, digest) in cached[i + 1..].iter().zip(&turn.runtime_splits) {
            if !part.imported
                || !part.attachments.is_empty()
                || !part.error.is_empty()
                || fingerprint(&part.prompt) != *digest
            {
                break;
            }
            if !answer.is_empty() && !part.answer.is_empty() {
                answer.push_str("\n\n");
            }
            answer.push_str(&part.answer);
            count += 1;
        }
        if count == 0 || answer != turn.answer {
            continue;
        }
        let (head, tail) = cached.split_at_mut(i + 1);
        let target = &mut head[i];
        target.answer = answer;
        target.activity = turn.activity.clone();
        for part in &mut tail[..count] {
            target.tools.append(&mut part.tools);
            target.completed_ms = part.completed_ms.or(target.completed_ms);
        }
        cached.drain(i + 1..=i + count);
    }
}

impl Deck {
    pub fn scheduled_chat(&self, id: &str) -> Option<Chat> {
        if !session_id(id) || self.data.hidden.iter().any(|k| k == id) {
            return None;
        }
        let chat = parse(&home()?.join("sessions").join(format!("{id}.json")))?;
        (!self.workspaces.temporary(&chat.cwd)).then_some(chat)
    }
    pub fn sync_history(&mut self) {
        if self.any_running() {
            self.refresh_pending = true;
            return;
        }
        if self.syncing.is_some() {
            return;
        }
        let Some(home) = home() else {
            return;
        };
        self.start_scan(home.join("sessions"));
    }
    #[cfg(test)]
    pub fn merge_history(&mut self, native: Vec<Chat>) {
        self.merge_scan(native, &Default::default())
    }
    fn merge_scan(&mut self, mut native: Vec<Chat>, retained: &std::collections::HashSet<String>) {
        if self.any_running() {
            self.refresh_pending = true;
            return;
        }
        self.search.invalidate();
        native.retain_mut(|chat| {
            crate::agents::pi::scope_legacy(chat);
            if self.workspaces.temporary(&chat.cwd) {
                return false;
            }
            remove_withdrawn(chat, &self.data.withdrawn);
            !chat.turns.is_empty()
                || chat.agent.builtin_acp() && chat.external && chat.live.needs_details
        });
        let id = self
            .selected
            .and_then(|i| self.data.chats[i].session.clone());
        let active_agent = self.agent();
        let current = self
            .selected
            .filter(|_| id.is_none())
            .map(|i| self.data.chats[i].live.id);
        // Carry unsubmitted follow-ups and unread indicators across a native
        // refresh, even when the newer snapshot replaces the whole chat.
        let mut live = HashMap::new();
        for chat in &mut self.data.chats {
            if let Some(id) = &chat.session {
                live.insert(id.clone(), std::mem::take(&mut chat.live));
            }
        }
        let mut positions = HashMap::new();
        let mut merged = Vec::<Chat>::new();
        for chat in self
            .data
            .chats
            .drain(..)
            .filter(|x| !x.external || x.session.as_ref().is_some_and(|s| retained.contains(s)))
            .chain(native)
        {
            if let Some(sid) = &chat.session {
                if self.data.hidden.contains(sid) {
                    continue;
                }
                if let Some(&idx) = positions.get(sid) {
                    let old: &mut Chat = &mut merged[idx];
                    repair_cached_splits(&mut old.turns, &chat.turns);
                    // Desktop transcripts retain attachments, receipts and the original prompt.
                    let newer = (chat.agent.native() || old.external) && chat.stamp > old.stamp
                        || chat.turns.len() > old.turns.len();
                    if newer && chat.turns.len() >= old.turns.len() {
                        let mut updated = chat;
                        for (a, b) in updated.turns.iter_mut().zip(&mut old.turns) {
                            if !same_prompt(old.agent, b, a) {
                                continue;
                            }
                            if !b.attachments.is_empty() {
                                a.prompt = std::mem::take(&mut b.prompt);
                                a.attachments = std::mem::take(&mut b.attachments);
                            }
                            if a.answer == b.answer {
                                a.trace = std::mem::take(&mut b.trace);
                                a.checkpoint = b.checkpoint.take();
                                a.rewind_id = b.rewind_id.take();
                                a.continuation = b.continuation.take();
                                a.delivered = std::mem::take(&mut b.delivered);
                                a.completed_ms = b.completed_ms.or(a.completed_ms);
                                a.duration_ms = b.duration_ms.or(a.duration_ms);
                                if a.tools.is_empty() {
                                    a.tools = std::mem::take(&mut b.tools);
                                }
                                if a.error.is_empty() {
                                    a.error = std::mem::take(&mut b.error);
                                }
                                a.usage = b.usage;
                                a.mode = b.mode;
                                a.calls = std::mem::take(&mut b.calls);
                                a.imported = b.imported;
                                std::mem::swap(&mut a.activity, &mut b.activity);
                                a.activity
                                    .supplement(std::mem::take(&mut b.activity), &a.answer);
                            }
                        }
                        updated.external = old.external;
                        updated.local_pin = old.local_pin;
                        if !old.agent.native() && !old.external {
                            updated.cwd = std::mem::take(&mut old.cwd);
                            updated.title = std::mem::take(&mut old.title);
                            updated.provider = std::mem::take(&mut old.provider);
                        }
                        *old = updated;
                    } else {
                        old.live.transcript = chat.live.transcript;
                        old.live.revision = chat.live.revision;
                        old.live.needs_details = chat.live.needs_details;
                        if old.provider.is_empty() {
                            old.provider = chat.provider;
                        }
                        for (a, b) in old.turns.iter_mut().zip(chat.turns) {
                            if same_prompt(old.agent, a, &b) {
                                if a.answer == b.answer && a.error.is_empty() {
                                    a.completed_ms = a.completed_ms.or(b.completed_ms);
                                    a.duration_ms = a.duration_ms.or(b.duration_ms);
                                }
                                if a.tools.is_empty() {
                                    a.tools = b.tools;
                                }
                                a.activity.supplement(b.activity, &a.answer);
                            }
                        }
                    }
                    continue;
                }
                positions.insert(sid.clone(), merged.len());
            }
            merged.push(chat);
        }
        for chat in &mut merged {
            if let Some(mut state) = chat.session.as_ref().and_then(|s| live.remove(s)) {
                if chat.live.revision.is_some() {
                    state.transcript = chat.live.transcript.take();
                    state.revision = chat.live.revision;
                    state.needs_details = chat.live.needs_details;
                } else if !chat.session.as_ref().is_some_and(|s| retained.contains(s)) {
                    state.revision = None;
                    state.needs_details = false;
                }
                chat.live = state;
            }
            if let Some(title) = chat.session.as_ref().and_then(|id| self.titles.get(id)) {
                chat.title.clone_from(title);
            }
        }
        merged.sort_by_key(|c| std::cmp::Reverse(c.stamp));
        self.selected = merged.iter().position(|chat| match &id {
            Some(id) => chat.session.as_ref() == Some(id),
            None => current == Some(chat.live.id) && chat.session.is_none(),
        });
        if (id.is_some() || current.is_some()) && self.selected.is_none() {
            self.agents.draft = Some(active_agent);
            self.data.model.clear();
            self.mode_override = None;
            self.effort = None;
        }
        self.data.chats = merged;
    }
}
#[test]
fn import_filters_and_merges() {
    let root = std::env::temp_dir().join(format!("pilot-history-{}-{}", std::process::id(), now()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("12345678-aaaa.json");
    let v = serde_json::json!({"metadata":{"workspace":root,"id":"12345678-aaaa","model":"m","model_provider_id":"p"},
        "messages":[{"role":"user","content":[{"type":"text","text":"hello"},{"type":"text","text":"<turn_meta>hidden"}]},
        {"role":"user","content":[{"type":"text","text":"<codewhale:runtime_event internal>"}]},
        {"role":"assistant","content":[{"type":"tool_use","id":"read-1","name":"read","input":{"path":"demo"}},
          {"type":"thinking","thinking":"hidden","visibility":"internal"},
          {"type":"thinking","thinking":"checking"},
          {"type":"text","text":"hidden","redacted":true}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"read-1","content":"demo data"},
          {"type":"tool_result","tool_use_id":"read-1","content":"hidden","visibility":"hidden"}]},
        {"role":"assistant","content":[{"type":"text","text":"answer"}]}]});
    fs::write(&path, v.to_string()).unwrap();
    let mut app = Deck::new();
    app.merge_history(scan(&root));
    app.switch(Some(0));
    app.merge_history(scan(&root));
    assert_eq!(app.data.chats.len(), 1);
    assert_eq!(app.selected, Some(0));
    let turns = &app.data.chats[0].turns;
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].prompt, "hello");
    assert_eq!(turns[0].answer, "answer");
    assert_eq!(turns[0].tools, ["read"]);
    assert_eq!(turns[0].activity.thinking, "checking");
    use crate::activity::Stream::*;
    assert_eq!(
        turns[0]
            .activity
            .parts
            .iter()
            .map(|p| p.stream)
            .collect::<Vec<_>>(),
        [Tools, Thought, Text]
    );
    assert_eq!(turns[0].activity.tools[0].output, "demo data");
    assert_eq!(turns[0].activity.tools[0].status, Status::Success);
    assert_eq!(app.data.cwd, root);
    fs::remove_file(path).unwrap();
    fs::remove_dir(root).unwrap();
}

use crate::{I, hit, state::name};
use cpui::Ui;

pub(crate) fn identity(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if cfg!(windows) {
        raw.trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    } else {
        raw.to_string()
    }
}
pub(crate) struct Group {
    path: PathBuf,
    key: String,
    pub label: String,
    pub indices: Vec<usize>,
}
// Keep the original chat indices so actions on a filtered folder never
// reach a sibling conversation belonging to a different backend.
pub(crate) fn groups(chats: &[Chat], projects: &[PathBuf], agent: Agent) -> Vec<Group> {
    let mut by_path: HashMap<String, usize> = HashMap::new();
    let mut counts = HashMap::<String, usize>::new();
    let mut list = vec![];
    for (idx, path) in projects.iter().map(|p| (None, p)).chain(
        chats
            .iter()
            .enumerate()
            .filter(|(_, c)| c.agent == agent)
            .map(|(i, c)| (Some(i), &c.cwd)),
    ) {
        let key = identity(path);
        let i = *by_path.entry(key.clone()).or_insert_with(|| {
            let label = name(path);
            *counts.entry(label.to_lowercase()).or_default() += 1;
            list.push(Group {
                path: path.clone(),
                key,
                label,
                indices: vec![],
            });
            list.len() - 1
        });
        if let Some(i_chat) = idx {
            list[i].indices.push(i_chat);
        }
    }
    for g in &mut list {
        if counts[&g.label.to_lowercase()] > 1
            && let Some(parent) = g.path.parent()
        {
            g.label = format!("{}  ·  {}", g.label, name(parent));
        }
    }
    list
}

#[derive(Default)]
struct TreeEvent {
    worker: Option<(u64, usize, usize)>,
    fold: Option<(usize, bool, usize, bool)>,
    all: bool,
    split: Option<(usize, bool)>,
    close: bool,
    pick: Option<usize>,
    handoff: Option<u64>,
    action: Option<HistoryAction>,
    pin_chat: Option<usize>,
    pin_folder: Option<String>,
    start_in: Option<PathBuf>,
    refresh: bool,
    dirty: bool,
}
fn toggle(set: &mut std::collections::BTreeSet<String>, key: &str) {
    if !set.remove(key) {
        set.insert(key.to_owned());
    }
}
fn pin_item(ui: &mut Ui<'_>, l: crate::Lang, pinned: bool) -> bool {
    ui.menu_item(l.t(if pinned { "unpin" } else { "pin" }))
        .icon(I::Pin)
        .clicked()
}
impl Deck {
    fn pinned(&self, i: usize) -> bool {
        let ch = &self.data.chats[i];
        ch.local_pin
            || ch
                .session
                .as_ref()
                .is_some_and(|id| self.data.pinned_sessions.contains(id))
    }
    pub(crate) fn toggle_pin(&mut self, i: usize) {
        let chat = &mut self.data.chats[i];
        if let Some(id) = &chat.session
            && !self.workspaces.temporary(&chat.cwd)
        {
            toggle(&mut self.data.pinned_sessions, id);
        } else {
            chat.local_pin = !chat.local_pin;
        }
        if self.pinned(i) {
            self.data.closed_sections.remove("pinned");
        }
    }
    fn section(&mut self, ui: &mut Ui<'_>, key: &'static str, event: &mut TreeEvent) {
        let l = self.data.lang;
        let t = ui.theme();
        let open = !self.data.closed_sections.contains(key);
        ui.row().w_fill().h(34).gap(4).children(|ui| {
            let r = ui
                .row()
                .w_fill()
                .h(30)
                .px(7)
                .gap(7)
                .rounded(7)
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    ui.text(l.t(key))
                        .text_size(t.font_size_sm)
                        .font_semibold()
                        .muted();
                    ui.icon(if open {
                        I::ChevronDown
                    } else {
                        I::ChevronRight
                    })
                    .size(13)
                    .text_color(t.muted_foreground);
                })
                .1;
            if hit(ui, r) {
                toggle(&mut self.data.closed_sections, key);
                event.dirty = true;
            }
            if key == "recent" {
                let count = self
                    .data
                    .chats
                    .iter()
                    .filter(|c| c.agent == self.agent() && c.live.run.is_some())
                    .count();
                if count > 0 {
                    ui.text(l.t("running_chats").replace("{n}", &count.to_string()))
                        .text_size(11)
                        .text_color(t.ring);
                }
                if self.local_history.is_some() || self.syncing.is_some() || self.refresh_pending {
                    ui.spinner().size(14);
                } else if ui
                    .button(l.t("refresh"))
                    .icon(I::Refresh)
                    .icon_only()
                    .small()
                    .ghost()
                    .tooltip(l.t("refresh"))
                    .clicked()
                {
                    event.refresh = true;
                }
            }
        });
    }
    fn chat_row(&self, ui: &mut Ui<'_>, i: usize, event: &mut TreeEvent, project: bool) {
        let chat = &self.data.chats[i];
        let l = self.data.lang;
        let t = ui.theme();
        let pinned = self.pinned(i);
        let busy = chat.live.run.is_some();
        let selected = self.hub.page.is_empty() && self.selected == Some(i);
        let auto = project
            || self.workspaces.managed(&chat.cwd)
            || self.data.closed_folders.contains(&identity(&chat.cwd))
            || self.data.closed_sections.contains("projects");
        let workers = workers::Workers::for_chat(chat, project, auto);
        let quota = self.quota_waiting(chat);
        ui.key(chat.live.id, |ui| {
            let hovered = ui.local_mut("quick-pin", || false, |v| *v);
            let mut clicked = false;
            let resp = ui
                .row()
                .w_fill()
                .h(32)
                .gap(7)
                .px(8)
                .rounded(7)
                .bg(if selected {
                    crate::chrome::selected(t)
                } else {
                    t.background
                })
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    if let Some(at) = quota {
                        let label = workers::remaining(at, l);
                        ui.icon(I::Clock)
                            .size(13)
                            .text_color(t.warning)
                            .tooltip(l.t("worker_quota"));
                        ui.text(&label).text_size(11).text_color(t.warning);
                        ui.request_repaint_after(std::time::Duration::from_secs(1));
                    } else if let Some(q) = chat
                        .live
                        .run
                        .as_ref()
                        .filter(|r| !r.job.stopping())
                        .and_then(|r| r.questions.iter().find(|q| !q.sending))
                    {
                        ui.icon(if q.approval() {
                            I::ShieldCheck
                        } else {
                            I::MessageCircle
                        })
                        .size(15)
                        .text_color(t.warning)
                        .tooltip(q.status(l));
                    } else if crate::studio::inbox::waiting(chat) {
                        ui.icon(I::Clock)
                            .size(14)
                            .text_color(t.warning)
                            .tooltip(l.t("desk_paused"));
                    } else if busy {
                        ui.spinner().size(12);
                    } else if crate::studio::inbox::failed(chat) {
                        ui.icon(I::Error).size(14).text_color(t.danger);
                    } else if !selected && chat.live.unread {
                        ui.row().size(7, 7).rounded(4).bg(t.ring);
                    } else if !selected
                        && (!chat.live.draft.is_empty() || !chat.live.files.is_empty())
                    {
                        ui.icon(I::Edit).size(12).text_color(t.muted_foreground);
                    }
                    ui.image(chat.agent.icon(t.is_dark()))
                        .size(16, 16)
                        .alt(chat.agent.name());
                    ui.text(&chat.title)
                        .text_size(t.font_size - 1.)
                        .text_color(if selected { t.ring } else { t.foreground })
                        .w_fill()
                        .truncate();
                    if let Some(tasks) = &workers {
                        tasks.button(ui, i, project, l, event);
                    }
                    if hovered {
                        clicked = ui
                            .button(l.t(if pinned { "unpin" } else { "pin" }))
                            .icon(I::Pin)
                            .icon_only()
                            .small()
                            .ghost()
                            .tooltip(l.t(if pinned { "unpin" } else { "pin" }))
                            .clicked();
                    } else if self.workspaces.temporary(&chat.cwd) {
                        ui.icon(I::Timer).size(14).text_color(t.muted_foreground);
                    } else if pinned {
                        ui.icon(I::Pin).size(13).text_color(t.muted_foreground);
                    }
                })
                .1;
            if resp.hovered() != hovered {
                ui.local_mut("quick-pin", || false, |v| *v = resp.hovered());
                ui.request_repaint();
            }
            if event
                .fold
                .is_some_and(|(idx, where_, _, _)| i == idx && where_ == project)
            {
                return;
            }
            if clicked {
                event.pin_chat = Some(i);
                return;
            }
            let status = if quota.is_some() {
                Some(l.t("worker_quota"))
            } else if let Some(run) = &chat.live.run {
                Some(if run.recalling {
                    l.t("recall_pending")
                } else if !run.questions.is_empty() {
                    run.questions[0].status(l)
                } else {
                    l.t("working")
                })
            } else if crate::studio::inbox::failed(chat) {
                Some(l.t("desk_failure"))
            } else if chat.live.unread {
                Some(l.t("chat_unread"))
            } else if !chat.live.draft.is_empty() || !chat.live.files.is_empty() {
                Some(l.t("chat_draft"))
            } else {
                None
            };
            let mut tip = format!("{}\n{}", chat.title, chat.cwd.display());
            if self.workspaces.temporary(&chat.cwd) {
                tip.push('\n');
                tip.push_str(l.t("temporary_note"));
            }
            if let Some(s) = status {
                tip.push('\n');
                tip.push_str(s);
            }
            ui.tooltip(&resp, tip);
            ui.context_menu(&resp).children(|ui| {
                if pin_item(ui, l, pinned) {
                    event.pin_chat = Some(i);
                }
                for (stacked, key) in [(false, "pane_right"), (true, "pane_below")] {
                    if ui.menu_item(l.t(key)).icon(I::SplitView).clicked() {
                        event.split = Some((i, stacked));
                    }
                }
                if selected && ui.menu_item(l.t("pane_close")).icon(I::Close).clicked() {
                    event.close = true;
                }
                if ui
                    .menu_item(l.t("relay_title"))
                    .icon(I::ArrowRight)
                    .disabled(busy || chat.turns.is_empty())
                    .clicked()
                {
                    event.handoff = Some(chat.live.id);
                }
                if ui
                    .menu_item(l.t("rename_chat"))
                    .icon(I::Edit)
                    .disabled(busy)
                    .clicked()
                {
                    event.action = Some(HistoryAction::Rename {
                        index: i,
                        title: chat.title.clone(),
                        focus: true,
                    });
                }
                ui.menu_separator();
                if ui
                    .menu_item(l.t("delete_now"))
                    .icon(I::Trash)
                    .danger()
                    .disabled(busy)
                    .clicked()
                {
                    event.action = Some(HistoryAction::Delete(i));
                }
            });
            if hit(ui, resp) && !selected {
                event.pick = Some(i);
            }
            if let Some(tasks) = &workers {
                tasks.rows(ui, chat, l, event);
            }
        });
    }
    fn folder_row(&mut self, ui: &mut Ui<'_>, group: &Group, event: &mut TreeEvent) {
        let l = self.data.lang;
        let t = ui.theme();
        let open = !self.data.closed_folders.contains(&group.key);
        let busy = group
            .indices
            .iter()
            .any(|&i| self.data.chats[i].live.run.is_some());
        let pinned = self.data.pinned_folders.contains(&group.key);
        let hover_key = ("quick-new", &group.key, pinned);
        let hovered = ui.local_mut(hover_key, || false, |v| *v);
        let mut create = false;
        let mut wanted: Vec<_> = group
            .indices
            .iter()
            .copied()
            .filter(|&i| {
                let c = &self.data.chats[i];
                self.quota_waiting(c).is_none() && crate::studio::inbox::attention(c)
            })
            .collect();
        wanted.sort_by_key(|&i| {
            (
                !crate::studio::inbox::waiting(&self.data.chats[i]),
                self.selected == Some(i),
            )
        });
        let mut jump = false;
        let folder = ui
            .row()
            .h(33)
            .px(6)
            .gap(6)
            .rounded(7)
            .w_fill()
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                ui.icon(if group.indices.is_empty() {
                    I::Plus
                } else if open {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                })
                .size(13)
                .text_color(t.muted_foreground);
                ui.icon(if open { I::FolderOpen } else { I::Folder })
                    .size(16)
                    .text_color(t.muted_foreground);
                ui.text(&group.label)
                    .w_fill()
                    .font_medium()
                    .text_size(t.font_size - 1.)
                    .truncate();
                if !wanted.is_empty() {
                    let title = l
                        .t("worker_needed")
                        .replace("{n}", &wanted.len().to_string());
                    let mut badge = t;
                    badge.foreground = t.warning;
                    badge.control_height_sm = 22.;
                    jump = ui.with_theme(badge, |ui| {
                        ui.button(wanted.len().to_string())
                            .aria_label(&title)
                            .small()
                            .ghost()
                            .icon(I::Bell)
                            .tooltip(&title)
                            .clicked()
                    });
                } else if !open && busy {
                    ui.spinner().size(12);
                } else if !open
                    && group
                        .indices
                        .iter()
                        .any(|&i| self.data.chats[i].live.unread)
                {
                    ui.row().size(7, 7).rounded(4).bg(t.ring);
                }
                if hovered {
                    create = ui
                        .button(l.t("new"))
                        .icon(I::Plus)
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(l.t("new"))
                        .clicked();
                } else {
                    ui.text(group.indices.len()).text_size(11).muted();
                }
            })
            .1;
        if folder.hovered() != hovered {
            ui.local_mut(hover_key, || false, |v| *v = folder.hovered());
            ui.request_repaint();
        }
        if jump {
            event.pick = wanted.first().copied();
            return;
        }
        if create {
            event.start_in = Some(group.path.clone());
            return;
        }
        ui.tooltip(&folder, group.path.display());
        ui.context_menu(&folder).children(|ui| {
            if pin_item(ui, l, pinned) {
                event.pin_folder = Some(group.key.clone());
            }
            if ui.menu_item(l.t("new")).icon(I::Plus).clicked() {
                event.start_in = Some(group.path.clone());
            }
            ui.menu_separator();
            crate::folder_actions::menu(ui, l, &group.path, &self.data.editors);
            ui.menu_separator();
            if ui
                .menu_item(l.t("delete_now"))
                .icon(I::Trash)
                .danger()
                .disabled(busy)
                .clicked()
            {
                event.action = Some(HistoryAction::Folder {
                    path: group.path.clone(),
                    indices: group.indices.clone(),
                });
            }
        });
        if hit(ui, folder) {
            if group.indices.is_empty() {
                event.start_in = Some(group.path.clone());
            } else {
                toggle(&mut self.data.closed_folders, &group.key);
                event.dirty = true;
            }
        }
    }
    pub(crate) fn timeline(&self) -> Vec<usize> {
        let agent = self.agent();
        let mut rows = self
            .data
            .chats
            .iter()
            .enumerate()
            .filter_map(|(i, c)| (c.agent == agent).then_some(i))
            .collect::<Vec<_>>();
        rows.sort_by_key(|&i| std::cmp::Reverse(self.data.chats[i].stamp));
        rows
    }
    pub fn dropped_projects(&mut self, ui: &mut Ui<'_>) {
        let mut count = 0;
        for path in ui.dropped_files() {
            if !path.is_absolute() || !path.is_dir() || self.workspaces.managed(path) {
                continue;
            }
            let key = identity(path);
            let section = if self.data.pinned_folders.contains(&key) {
                "pinned"
            } else {
                "projects"
            };
            self.data.closed_sections.remove(section);
            self.data.closed_folders.remove(&key);
            self.data.projects.retain(|p| identity(p) != key);
            self.data.projects.insert(0, path.clone());
            count += 1;
        }
        if count > 0 {
            self.collapsed = false;
            self.save_preferences();
            ui.toast(self.data.lang.t("folder_dropped"));
            ui.request_repaint();
        }
    }
    pub fn history_tree(&mut self, ui: &mut Ui<'_>) {
        let mut event = TreeEvent::default();
        let agent = self.agent();
        let routines = self.schedule_rows(agent);
        let mut local_task = None;
        let mut folders = groups(&self.data.chats, &self.data.projects, agent);
        let separate = |i: usize| {
            self.archived_run(&self.data.chats[i], &routines)
                || self.data.chats[i]
                    .session
                    .as_ref()
                    .is_some_and(|id| self.data.task_sessions.contains(id))
        };
        folders.retain_mut(|g| {
            if self.workspaces.managed(&g.path) {
                return false;
            }
            g.indices.retain(|i| !separate(*i));
            !g.indices.is_empty()
                || self
                    .data
                    .projects
                    .iter()
                    .any(|path| identity(path) == g.key)
        });
        let rows = self
            .timeline()
            .into_iter()
            .filter(|i| !separate(*i) || self.pinned(*i))
            .collect::<Vec<_>>();
        let mut open_task = None;
        let mut show_runs = None;
        // A single scroll surface keeps section headers, folder children and
        // recent chats aligned without mounting a widget for every session.
        enum Row {
            Header(&'static str),
            Folder(usize),
            Child(usize, f32),
            Chat(usize),
            Task(usize),
            Routine(usize),
            Empty,
        }
        let mut tree = Vec::new();
        for key in ["pinned", "projects", "schedule_chats", "recent"] {
            if key == "schedule_chats"
                && routines.is_empty()
                && (!agent.native() || self.center.feed.is_empty())
            {
                continue;
            }
            tree.push(Row::Header(key));
            if self.data.closed_sections.contains(key) {
                continue;
            }
            if key == "schedule_chats" {
                if agent.native() {
                    tree.extend((0..self.center.feed.len()).map(Row::Task));
                } else {
                    tree.extend(routines.iter().copied().map(Row::Routine));
                }
                continue;
            }
            if key != "projects" {
                tree.extend(
                    rows.iter()
                        .copied()
                        .filter(|&i| self.pinned(i) == (key == "pinned"))
                        .map(Row::Chat),
                );
            }
            if key == "recent" {
                if rows.is_empty() {
                    tree.push(Row::Empty);
                }
                continue;
            }
            for (index, g) in folders.iter().enumerate() {
                if self.data.pinned_folders.contains(&g.key) != (key == "pinned") {
                    continue;
                }
                tree.push(Row::Folder(index));
                let open = !self.data.closed_folders.contains(&g.key);
                let shown = ui.animate(("folder-open", &g.key), if open { 1. } else { 0. });
                if shown > 0.001 {
                    tree.extend(g.indices.iter().map(|&i| Row::Child(i, shown)));
                }
            }
        }
        let sidebar_area = ui
            .list(tree.len())
            .estimated_row_height(33)
            .fill()
            .show(|ui, index| {
                let t = ui.theme();
                let l = self.data.lang;
                match tree[index] {
                    Row::Header(key) => ui.key(key, |ui| {
                        ui.column()
                            .w_fill()
                            .pb(1)
                            .children(|ui| self.section(ui, key, &mut event))
                    }),
                    Row::Folder(i) => {
                        let g = &folders[i];
                        ui.key(&g.key, |ui| {
                            ui.column()
                                .w_fill()
                                .pb(1)
                                .children(|ui| self.folder_row(ui, g, &mut event))
                        });
                    }
                    Row::Child(i, shown) => {
                        ui.row()
                            .w_fill()
                            .when(shown < 0.999, |v| v.h(32. * shown))
                            .overflow_hidden()
                            .items_start()
                            .pl(18)
                            .gap(8)
                            .children(|ui| {
                                ui.column().w(1).h_fill().bg(t.border);
                                ui.column()
                                    .w_fill()
                                    .opacity(shown)
                                    .children(|ui| self.chat_row(ui, i, &mut event, true));
                            });
                    }
                    Row::Chat(i) => {
                        ui.column()
                            .w_fill()
                            .pb(1)
                            .children(|ui| self.chat_row(ui, i, &mut event, false));
                    }
                    Row::Empty => {
                        ui.row().px(8).h(32).children(|ui| {
                            ui.text(l.t("no_history")).text_size(13).muted();
                        });
                    }
                    Row::Routine(i) => {
                        if let Some(history) = self.routine_row(ui, i) {
                            local_task = Some((i, history));
                        }
                    }
                    Row::Task(i) => {
                        let task = &self.center.feed[i];
                        ui.key(&task.id, |ui| {
                            let unread = task.latest.as_ref().is_some_and(|link| {
                                self.data.schedule_read.get(&task.id) != Some(&link.run)
                            });
                            ui.row().w_fill().gap(3).children(|ui| {
                                let r = ui
                                    .row()
                                    .h(32)
                                    .w_fill()
                                    .px(7)
                                    .gap(7)
                                    .rounded(7)
                                    .hover(|s| s.bg(t.muted))
                                    .children_with_response(|ui| {
                                        if task.running {
                                            ui.spinner().size(13);
                                        } else if matches!(
                                            task.recent,
                                            Some((_, "task_failed" | "runs_interrupted"))
                                        ) {
                                            ui.icon(I::Error).size(14).text_color(t.danger);
                                        } else {
                                            ui.icon(I::Clock).size(14).text_color(if task.paused {
                                                t.muted_foreground
                                            } else {
                                                t.ring
                                            });
                                        }
                                        ui.text(&task.name).w_fill().truncate().text_size(13);
                                        if unread {
                                            ui.row().size(7, 7).rounded(4).bg(t.ring);
                                        }
                                    })
                                    .1;
                                let caption = task.recent.map_or_else(
                                    || task.name.clone(),
                                    |(time, status)| {
                                        format!(
                                            "{}\n{} · {}",
                                            task.name,
                                            l.t(status),
                                            crate::manage::run_history::label(l, time)
                                        )
                                    },
                                );
                                ui.tooltip(&r, &caption);
                                if hit(ui, r) {
                                    if let Some(target) = &task.latest
                                        && task
                                            .recent
                                            .is_some_and(|(_, status)| status == "task_completed")
                                    {
                                        open_task = Some(target.clone());
                                    } else {
                                        show_runs = Some(task.id.clone());
                                    }
                                }
                                if ui
                                    .button(l.t("task_runs"))
                                    .icon(I::History)
                                    .ghost()
                                    .icon_only()
                                    .small()
                                    .tooltip(l.t("task_runs"))
                                    .clicked()
                                {
                                    show_runs = Some(task.id.clone());
                                }
                            });
                        });
                    }
                }
            });
        if self.layout.sidebar_pending {
            if self.local_history.is_none() && self.syncing.is_none() {
                if let Some(anchor) = self.layout.sidebar {
                    anchor.apply(ui, &sidebar_area, tree.len());
                }
                self.layout.sidebar_pending = false;
            }
        } else if let Some(anchor) = crate::layout::Anchor::read(ui, &sidebar_area) {
            self.layout.sidebar = Some(anchor);
        }
        if let Some((i, history)) = local_task {
            self.visit_routine(i, history);
        }
        if let Some(target) = open_task {
            self.open_scheduled(ui, target);
        }
        if let Some(id) = show_runs {
            self.task_history(ui, &id);
        }
        if let Some(dir) = event.start_in {
            self.start_at(dir);
        }
        if let Some(i) = event.pin_chat {
            self.toggle_pin(i);
            event.dirty = true;
        }
        if let Some(key) = event.pin_folder {
            toggle(&mut self.data.pinned_folders, &key);
            if self.data.pinned_folders.contains(&key) {
                self.data.closed_sections.remove("pinned");
            }
            event.dirty = true;
        }
        if event.dirty {
            if event.pin_chat.is_some() {
                self.save();
            } else if self.file.is_some() {
                self.save_preferences();
            }
            ui.request_repaint();
        }
        if event.refresh {
            self.sync_history();
        }
        if let Some((i, project, turn, open)) = event.fold {
            self.data.chats[i].live.worker_fold[usize::from(project)] = Some((turn, open));
            ui.request_repaint();
        } else if let Some(key) = event.worker {
            self.open_worker(ui, key);
        } else if event.all {
            self.open_desk(ui, crate::studio::Page::Inbox);
        } else if let Some((i, stacked)) = event.split {
            self.split_with(i, stacked);
        } else if event.close {
            self.close_current();
        } else if let Some(id) = event.handoff {
            self.open_handoff(ui, id, false);
        } else if let Some(action) = event.action {
            self.begin_history_action(ui, action);
        } else if let Some(i) = event.pick {
            self.switch(Some(i));
        }
    }
    pub fn open_group(&mut self, i: usize) {
        self.data
            .closed_folders
            .remove(&identity(&self.data.chats[i].cwd));
    }
}
#[test]
fn group_paths_not_basenames() {
    let root = std::env::temp_dir();
    let list = vec!["a/project", "b/project", "a/project"]
        .into_iter()
        .map(|s| Chat {
            local_pin: false,
            live: Default::default(),
            cwd: root.join(s),
            session: None,
            agent: Default::default(),
            external: false,
            title: String::new(),
            provider: String::new(),
            turns: vec![],
            stamp: 1,
        })
        .collect::<Vec<_>>();
    let g = groups(&list, &[], Agent::CodeWhale);
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].indices, [0, 2]);
    assert_ne!(g[0].label, g[1].label);
}

// While the modal is open, poll defers history refresh so these row indices
// always point to the same records the user saw when the menu was opened.
pub enum HistoryAction {
    Rename {
        index: usize,
        title: String,
        focus: bool,
    },
    Delete(usize),
    Folder {
        path: PathBuf,
        indices: Vec<usize>,
    },
}

impl Deck {
    pub fn begin_history_action(&mut self, ui: &mut Ui<'_>, action: HistoryAction) {
        let busy = |i: usize| self.data.chats.get(i).is_none_or(|c| c.live.run.is_some());
        if match &action {
            HistoryAction::Rename { index, .. } | HistoryAction::Delete(index) => busy(*index),
            HistoryAction::Folder { indices, .. } => indices.iter().any(|&i| busy(i)),
        } {
            return;
        }
        ui.open_dialog(if matches!(action, HistoryAction::Rename { .. }) {
            "rename-chat"
        } else {
            "delete"
        });
        self.history_action = Some(action);
    }
    fn rename_chat(&mut self, index: usize, title: &str) {
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        let Some(chat) = self.data.chats.get_mut(index) else {
            return;
        };
        chat.title = title.to_owned();
        if let Some(sid) = &chat.session
            && !self.workspaces.temporary(&chat.cwd)
        {
            self.titles.insert(sid.clone(), chat.title.clone());
        }
        self.save();
    }
    fn remove_recent(&mut self, indices: &[usize]) {
        if indices.is_empty()
            || indices
                .iter()
                .any(|&i| self.data.chats.get(i).is_none_or(|c| c.live.run.is_some()))
        {
            return;
        }
        let removed = indices
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let active = self.selected.is_some_and(|i| removed.contains(&i));
        let agent = self.agent();
        let mut row = 0;
        self.data.chats.retain(|chat| {
            let keep = !removed.contains(&row);
            if !keep {
                for link in chat.turns.iter().flat_map(|t| &t.attachments) {
                    link.forget(&self.uploads);
                }
            }
            row += 1;
            if !keep
                && let Some(sid) = &chat.session
                && !self.workspaces.temporary(&chat.cwd)
            {
                self.data.pinned_sessions.remove(sid);
                self.data.session_efforts.remove(sid);
                self.data.agents.session_models.remove(sid);
                self.data.agents.session_providers.remove(sid);
                self.data.agents.session_origins.remove(sid);
                self.data.quota_waits.remove(sid);
                self.titles.remove(sid);
                self.data.withdrawn.remove(sid);
                if !self.data.hidden.contains(sid) {
                    self.data.hidden.push(sid.clone());
                }
            }
            keep
        });
        self.search.invalidate();
        self.data.pinned_folders.retain(|key| {
            self.data.chats.iter().any(|ch| identity(&ch.cwd) == *key)
                || self.data.projects.iter().any(|p| identity(p) == *key)
        });
        if active {
            if self.workspaces.managed(&self.data.cwd) {
                self.data.cwd = self.workspaces.previous.clone();
            }
            self.selected = None;
            self.agents.draft = Some(agent);
            self.draft.clear();
            self.files.clear();
            self.switch(None);
        } else if let Some(i) = self.selected {
            self.selected = Some(i - removed.range(..i).count());
        }
        self.save();
    }
    pub fn history_dialogs(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let Some(mut action) = self.history_action.take() else {
            return;
        };
        match &mut action {
            HistoryAction::Rename {
                index,
                title,
                focus,
            } => {
                let mut apply = false;
                ui.dialog("rename-chat")
                    .title(l.t("rename_chat"))
                    .children(|ui| {
                        let field = ui
                            .text_input(title)
                            .w_fill()
                            .aria_label(l.t("chat_title"))
                            .response();
                        if std::mem::take(focus) {
                            ui.focus(&field);
                            ui.select_text(&field, 0..title.len());
                        }
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.spacer();
                            if ui.button(l.t("cancel")).ghost().clicked() {
                                ui.close_dialog("rename-chat");
                            }
                            let valid = !title.trim().is_empty();
                            let ok = ui.button(l.t("save")).primary().disabled(!valid).clicked();
                            apply = valid && (field.submitted() || ok);
                        });
                    });
                if apply {
                    self.rename_chat(*index, title);
                    ui.close_dialog("rename-chat");
                }
                if ui.is_dialog_open("rename-chat") {
                    self.history_action = Some(action);
                }
            }
            target => {
                let (heading, body, indices) = match target {
                    HistoryAction::Delete(i) => {
                        let Some(chat) = self.data.chats.get(*i) else {
                            return;
                        };
                        (
                            l.t("delete"),
                            format!("{}\n\n{}", short(&chat.title, 90), l.t("confirm_delete")),
                            vec![*i],
                        )
                    }
                    HistoryAction::Folder { path, indices } => {
                        let detail = l
                            .t("remove_folder_note")
                            .replace("{count}", &indices.len().to_string());
                        (
                            l.t("remove_folder"),
                            format!("{}\n\n{detail}", path.display()),
                            indices.clone(),
                        )
                    }
                    _ => unreachable!(),
                };
                if ui
                    .alert_dialog("delete", heading)
                    .description(body)
                    .cancel(l.t("cancel"))
                    .confirm(l.t("delete_now"))
                    .danger()
                    .confirmed()
                {
                    if let HistoryAction::Folder { path, .. } = target {
                        let key = identity(path);
                        self.data.projects.retain(|p| identity(p) != key);
                        let shared = self
                            .data
                            .chats
                            .iter()
                            .any(|ch| ch.agent != self.agent() && identity(&ch.cwd) == key);
                        if !shared {
                            self.data.pinned_folders.remove(&key);
                            self.data.closed_folders.remove(&key);
                        }
                    }
                    if indices.is_empty() {
                        self.save();
                    } else {
                        self.remove_recent(&indices);
                    }
                } else if ui.is_dialog_open("delete") {
                    self.history_action = Some(action);
                }
            }
        }
    }
}

#[test]
fn timestamps_follow_active_branch() {
    let data = serde_json::json!({
        "metadata":{"workspace":"demo","id":"test"},
        "messages":[{"role":"user"},{"role":"assistant"},{"role":"user"},{"role":"assistant"}],
        "journal":{"entries":[
           {"id":"a","message":{"role":"user"}},
           {"id":"b","parent_id":"a","message":{"role":"assistant"},"created_at":"2026-01-01T00:00:00Z"},
           {"id":"other","parent_id":"a","message":{"role":"assistant"},"created_at":"2026-01-02T00:00:00Z"},
           {"id":"meta","parent_id":"b","kind":"system"},
           {"id":"c","parent_id":"meta","message":{"role":"user"}},
           {"id":"d","parent_id":"c","message":{"role":"assistant"},"created_at":"2026-01-01T08:01:00+08:00"}
        ]},"leaf_id":"d"
    });
    let mut snap: Snapshot = serde_json::from_value(data).unwrap();
    let times = snap.message_times().unwrap();
    assert_eq!(times[3].unwrap() - times[1].unwrap(), 60_000);
    snap.leaf_id = Some("other".into());
    assert!(snap.message_times().is_none());
    snap.leaf_id = Some("d".into());
    snap.journal.as_mut().unwrap().entries[0].parent_id = Some("b".into());
    assert!(snap.message_times().is_none());
}

#[test]
fn history_preserves_order_inside_messages_and_across_tool_results() {
    use crate::activity::Stream::*;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("1234abcd.json");
    let snap = serde_json::json!({"metadata":{"workspace":dir.path(),"id":"1234abcd"},
        "messages":[{"role":"user","content":[{"type":"text","text":"test"}]},
        {"role":"assistant","content":[{"type":"text","text":"开始"},
          {"type":"thinking","thinking":"检查"},
          {"type":"tool_use","id":"a","name":"read"},
          {"type":"thinking","thinking":"internal","visibility":"private"},
          {"type":"tool_use","id":"b","name":"read"},
          {"type":"text","text":"下一步"}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"b","content":"second"},
          {"type":"tool_result","tool_use_id":"a","content":"first"}]},
        {"role":"assistant","content":[{"type":"thinking","thinking":"验证"},
          {"type":"tool_use","id":"c","name":"read"},{"type":"text","text":"**完成**"}]}]});
    fs::write(&path, snap.to_string()).unwrap();
    let mut turn = parse(&path).unwrap().turns.remove(0);
    assert_eq!(turn.answer, "开始\n下一步\n\n**完成**");
    assert_eq!(turn.activity.thinking, "检查\n\n验证");
    let mut resumed = Activity::default();
    resumed.supplement(turn.activity.clone(), &turn.answer);
    assert_eq!(
        resumed.parts.iter().map(|p| p.stream).collect::<Vec<_>>(),
        [Text, Thought, Tools, Text, Thought, Tools, Text]
    );
    assert_eq!(resumed.tools[0].output, "first");
    resumed.parts[2].open = true;
    for call in &mut turn.activity.tools {
        call.id.insert_str(0, "native-");
    }
    resumed.supplement(turn.activity, &turn.answer);
    assert!(resumed.parts[2].open && !resumed.parts[5].open);
    assert_eq!(resumed.tools.len(), 3);
}

#[test]
fn active_backend_isolates_pins_folders_recent_and_folder_removal() {
    let mut app = Deck::new();
    let project = std::env::current_dir().unwrap();
    for (i, agent) in [
        Agent::CodeWhale,
        Agent::Claude,
        Agent::Codex,
        Agent::Claude,
        Agent::Jcode,
        Agent::Acp,
    ]
    .into_iter()
    .enumerate()
    {
        let mut row:Chat=serde_json::from_value(serde_json::json!({
            "agent":agent, "cwd":project, "title":format!("session {i}"),"turns":[], "stamp":i as u64,
            "session":agent.key(&format!("session-{i}"))
        })).unwrap();
        if i == 2 {
            row.cwd = project.join("other").join(project.file_name().unwrap());
        }
        app.data.chats.push(row);
        app.toggle_pin(i);
    }
    app.switch(Some(1));
    assert_eq!(app.timeline(), [3, 1]);
    let visible = groups(&app.data.chats, &[], app.agent());
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].indices, [1, 3]);
    assert!(!visible[0].label.contains('·'));
    app.start_at(project.clone());
    assert_eq!(app.agent(), Agent::Claude);
    app.switch(Some(3));
    app.remove_recent(&visible[0].indices);
    assert_eq!(app.agent(), Agent::Claude);
    assert!(app.timeline().is_empty());
    assert_eq!(app.data.chats.len(), 4);
    assert_eq!(app.data.pinned_sessions.len(), 4);
    for agent in [Agent::CodeWhale, Agent::Codex, Agent::Jcode, Agent::Acp] {
        app.select_agent(agent);
        let list = app.timeline();
        assert_eq!(list.len(), 1);
        assert_eq!(app.data.chats[list[0]].agent, agent);
    }
}

#[test]
fn nested_history_requires_an_explicit_fork() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("abcdef12.json");
    let mut doc = serde_json::json!({
        "metadata":{"id":"abcdef12","workspace":dir.path(),"spawn_depth":2,"parent_session_id":"abcdef13"},
        "messages":[{"role":"user","content":[{"type":"text","text":"retained"}]}]});
    let accepts = |doc: &serde_json::Value| {
        fs::write(&path, doc.to_string()).unwrap();
        assert_eq!(
            parse(&path).is_some(),
            cache::brief(&path, &fs::metadata(&path).unwrap()).is_some()
        );
        parse(&path).is_some()
    };
    assert!(!accepts(&doc));
    doc["metadata"]["forked_from_message_count"] = 2.into();
    assert!(accepts(&doc));
    doc["metadata"]["parent_session_id"] = "abcdef12".into();
    assert!(!accepts(&doc));
}
