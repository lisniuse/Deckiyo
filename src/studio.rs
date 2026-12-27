//! Session controls shared by the native and external backends.
pub(crate) mod inbox;
mod monitor;
pub(crate) mod parts;
mod queue;
mod relay;
pub(crate) use relay::{Failure, QuotaChange, QuotaWait, RecoveryCard};
pub(crate) mod review;
mod team;
#[cfg(test)]
mod tests;
mod tools;
mod view;
use crate::activity::Tool;
use crate::{
    Deck, I, Lang, Ui,
    agents::{Agent, ProviderBinding},
    attachments::{Attachment, Sent},
    engine::Mode,
    history, icon, line,
    state::{self, Chat, Turn},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
const ID: &str = "studio";
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Trace {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) scheduled: Option<crate::manage::run_history::Occurrence>,
    dismissed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) jcode_bg_warning: String,
    pub(crate) inherited: bool,
    used: Option<u64>,
    limit: Option<u64>,
    estimated: bool,
    cost: Option<f64>,
    pub(crate) plan: Vec<(String, u8)>,
    servers: Vec<(String, String)>,
    quota: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    blocked: BTreeMap<String, Option<i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<Failure>,
    pub(crate) steers: Vec<String>,
    children: BTreeMap<String, Vec<String>>,
    parent: Option<Link>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) transfer: bool,
    tag: String,
    previous: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    compactions: Vec<(Option<u64>, Option<u64>)>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Link {
    agent: Agent,
    id: Option<String>,
    stamp: String,
    turn: usize,
    team: bool,
}
impl Trace {
    pub(crate) fn last_child_step(&self, id: &str) -> Option<&str> {
        self.children
            .get(id)
            .and_then(|steps| steps.last())
            .map(String::as_str)
    }
    pub(crate) fn child(&mut self, id: String, text: String) {
        if !text.is_empty() && (self.children.len() < 64 || self.children.contains_key(&id)) {
            let items = self.children.entry(id).or_default();
            if items.len() < 64 && items.last() != Some(&text) {
                items.push(text);
            }
        }
    }
    pub(crate) fn empty(&self) -> bool {
        self == &Self::default()
    }
    pub(crate) fn observe(&mut self, tool: &Tool) {
        if matches!(
            tool.name.to_ascii_lowercase().as_str(),
            "todowrite" | "todo_write" | "update_plan" | "write_todos" | "plan"
        ) && let Ok(v) = serde_json::from_str::<V>(&tool.input)
        {
            let items = v
                .get("todos")
                .or_else(|| v.get("plan"))
                .or_else(|| v.get("steps"))
                .unwrap_or(&v);
            if let Signal::Plan(list) = Signal::plan(items)
                && !list.is_empty()
            {
                self.plan = list;
            }
        }
    }
}
#[derive(Debug, PartialEq)]
pub(crate) enum Signal {
    Ready,
    JcodeBackgroundWarning(String),
    Steered(bool),
    Plan(Vec<(String, u8)>),
    Window(Option<u64>, Option<u64>, bool),
    Cost(f64),
    Servers(Vec<(String, String)>),
    Quota(Vec<String>, QuotaChange),
    Failure(Failure),
    Child(String, String),
}
impl Signal {
    pub(crate) fn event(self) -> crate::engine::Event {
        crate::engine::Event::Signal(Box::new(self))
    }
    pub(crate) fn plan(v: &V) -> Self {
        let items = v
            .as_array()
            .into_iter()
            .flatten()
            .take(100)
            .filter_map(|row| {
                let text = ["step", "content", "title", "description"]
                    .iter()
                    .find_map(|k| row[k].as_str())
                    .or_else(|| row.as_str())?;
                let status = match row["status"].as_str()? {
                    "completed" | "done" => 2,
                    "in_progress" | "inProgress" | "running" => 1,
                    _ => 0,
                };
                Some((state::short(text, 350), status))
            })
            .collect();
        Self::Plan(items)
    }
    pub(crate) fn window(info: &V) -> Self {
        Self::Window(
            info["input_tokens"].as_u64(),
            info["window_tokens"].as_u64(),
            true,
        )
    }
    pub(crate) fn servers(rows: &[V]) -> Self {
        Self::Servers(
            rows.iter()
                .take(100)
                .filter_map(|s| {
                    let name = s["name"].as_str()?;
                    let status = s["status"]
                        .as_str()
                        .or_else(|| s["state"].as_str())
                        .or_else(|| s["status"]["state"].as_str())
                        .unwrap_or(if s["enabled"] == false {
                            "disabled"
                        } else if s["connected"] == false {
                            "disconnected"
                        } else if s["connected"] == true {
                            "connected"
                        } else {
                            "unknown"
                        });
                    let tools = s["tools"]
                        .as_object()
                        .map(|m| {
                            m.keys()
                                .map(String::as_str)
                                .take(20)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    Some((
                        state::short(name, 100),
                        if tools.is_empty() {
                            state::short(status, 60)
                        } else {
                            state::short(&tools, 380)
                        },
                    ))
                })
                .collect(),
        )
    }
    pub(crate) fn quota(info: &V) -> Self {
        let mut rows = vec![];
        for item in [&info["primary"], &info["secondary"], info] {
            let pct = item["usedPercent"]
                .as_f64()
                .or_else(|| item["utilization"].as_f64().map(|n| n * 100.));
            let reset = item["resetsAt"]
                .as_i64()
                .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                });
            if pct.is_none() && reset.is_none() {
                continue;
            }
            let window = item["windowDurationMins"]
                .as_u64()
                .map(|n| format!("{n} min"))
                .unwrap_or_default();
            let pct = pct
                .map(|n| format!("{n:.1}%"))
                .unwrap_or_else(|| "—".into());
            rows.push(format!(
                "{}  {}   ↻ {}",
                window,
                pct,
                reset.as_deref().unwrap_or("—")
            ));
        }
        Self::Quota(rows, QuotaChange::read(info))
    }
}
#[derive(Default)]
pub(crate) struct Flow {
    pub(crate) queue: Vec<queue::Queued>,
    ready: bool,
    inject: Option<String>,
    armed: bool,
    paused: bool,
    failed: Option<String>,
    started: bool,
    queue_edit: Option<usize>,
    dragging: Option<usize>,
}
impl Flow {
    pub(crate) fn editing(&self) -> bool {
        self.queue_edit.is_some()
    }
    pub(crate) fn reset(&mut self) {
        self.ready = false;
        self.armed = false;
        self.started = true;
    }
    pub(crate) fn apply(&mut self, t: &mut Turn, signal: Signal, l: Lang, note: &mut String) {
        let x = &mut t.trace;
        match signal {
            Signal::Ready => self.ready = true,
            Signal::JcodeBackgroundWarning(warning) => x.jcode_bg_warning = warning,
            Signal::Steered(ok) => {
                if let Some(text) = self.inject.take() {
                    if ok {
                        x.steers.push(text)
                    } else {
                        self.failed = Some(text);
                        *note = l.t("desk_unconfirmed").into();
                    }
                }
            }
            Signal::Plan(p) => {
                if !p.is_empty() {
                    x.plan = p
                }
            }
            Signal::Window(a, b, estimated) => {
                x.used = a.or(x.used);
                x.limit = b.or(x.limit);
                x.estimated = estimated
            }
            Signal::Cost(n) => {
                if n.is_finite() && n >= 0. {
                    x.cost = Some(n)
                }
            }
            Signal::Servers(rows) => x.servers = rows,
            Signal::Failure(f) => x.failure = Some(f),
            Signal::Quota(rows, change) => {
                change.apply(x);
                if !rows.is_empty() {
                    x.quota = rows
                }
            }
            Signal::Child(id, text) => x.child(id, text),
        }
    }
    pub(crate) fn settle(&mut self, t: &mut Turn, stopped: bool, l: Lang, note: &mut String) {
        self.ready = false;
        if self.inject.is_some() {
            self.apply(t, Signal::Steered(false), l, note);
        }
        if !self.queue.is_empty() {
            self.paused |= stopped || !t.error.is_empty() || self.failed.is_some();
            self.armed = !self.paused;
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Page {
    #[default]
    Inbox,
    Queue,
    Find,
    Files,
    Context,
    Stats,
    Review,
    Pulls,
    Team,
    Tree,
}
impl Page {
    const PAGES: [(Self, &'static str); 10] = [
        (Self::Inbox, "desk_inbox"),
        (Self::Queue, "desk_queue"),
        (Self::Find, "desk_find"),
        (Self::Files, "desk_files"),
        (Self::Context, "desk_context"),
        (Self::Stats, "desk_stats"),
        (Self::Review, "desk_review"),
        (Self::Pulls, "desk_pulls"),
        (Self::Team, "desk_team"),
        (Self::Tree, "desk_tree"),
    ];
}
#[derive(Default)]
pub(crate) struct Studio {
    page: Page,
    query: String,
    steps: bool,
    selected_task: Option<(u64, usize, usize)>,
    dirty: Option<Instant>,
    saved: queue::Journal,
    drafts_ready: bool,
    worker: Option<tools::Worker>,
    note: String,
    paths: Vec<PathBuf>,
    reviews: review::Review,
    review_owner: Option<review::Owner>,
    review_drafts: BTreeMap<review::Owner, review::Review>,
    pulls: review::pulls::State,
    pull_drafts: BTreeMap<PathBuf, review::pulls::State>,
    pub(crate) cards: review::inline::Cards,
    team: team::Team,
    handoff: Option<relay::Handoff>,
    quota_confirm: Option<(u64, QuotaWait)>,
    quota_wake: Option<Instant>,
    stats: usize,
    inbox: inbox::Filters,
    settings: monitor::Metrics,
    selecting: Option<usize>,
}
impl Studio {
    pub(crate) fn working(&self) -> bool {
        self.worker.is_some()
    }
}
#[derive(Debug, PartialEq, Clone, Copy)]
enum Support {
    Native,
    Local,
    Unknown,
    No,
}
impl Support {
    fn label(self, l: Lang) -> &'static str {
        l.t(match self {
            Self::Native => "desk_native",
            Self::Local => "desk_local",
            Self::Unknown => "desk_unknown",
            Self::No => "desk_no",
        })
    }
}
struct Caps {
    inject: Support,
    compact: Support,
    usage: Support,
    mcp: Support,
    plan: Support,
    fork: Support,
}
impl Deck {
    fn current(&self) -> Option<&Chat> {
        self.selected.and_then(|i| self.data.chats.get(i))
    }
    fn caps(&self) -> Caps {
        use Agent::*;
        use Support::*;
        let a = self.agent();
        let runtime = a.native() && self.chat_api().is_some();
        let active = self.current().and_then(|c| c.turns.last());
        let can = |ok| if ok { Native } else { Unknown };
        let inject = if matches!(a, Codex | Pi)
            || self
                .chat_api()
                .is_some_and(|api| a.native() && api.can_steer)
        {
            Native
        } else {
            Local
        };
        let compact = if runtime || matches!(a, Codex | Pi | Muse) {
            Native
        } else {
            No
        };
        let plan =
            can(matches!(a, Codex | Claude) || active.is_some_and(|t| !t.trace.plan.is_empty()));
        let mcp = can(runtime || active.is_some_and(|t| !t.trace.servers.is_empty()));
        let usage = can(active.is_some_and(|t| t.trace.limit.is_some()));
        Caps {
            inject,
            compact,
            usage,
            mcp,
            plan,
            fork: Local,
        }
    }
    pub(crate) fn maintenance_busy(&self, path: &Path) -> bool {
        self.studio.worker.as_ref().is_some_and(|w| w.busy(path))
    }
    pub(crate) fn studio_finish(&mut self) {
        self.flush_drafts();
        self.studio.steps = false;
    }
    pub(crate) fn poll_studio(&mut self) {
        self.poll_desk_worker();
        if self
            .studio
            .dirty
            .is_some_and(|t| t.elapsed() > Duration::from_millis(650))
        {
            self.flush_drafts();
        }
    }
    pub(crate) fn open_desk(&mut self, ui: &mut Ui<'_>, page: Page) {
        self.studio.page = page;
        self.studio.query.clear();
        self.studio.note.clear();
        self.studio.selected_task = None;
        self.studio.inbox.confirm = None;
        if page != Page::Review {
            self.studio.selecting = None;
        }
        self.studio.settings.confirm = false;
        self.studio.team.confirm = None;
        ui.open_dialog(ID);
        if self.studio.worker.is_none() {
            match page {
                Page::Files => self.scan_files(),
                Page::Review => self.review_changes(),
                Page::Tree => self.list_trees(),
                _ => {}
            }
        }
    }
    pub(crate) fn append_draft(&mut self, text: &str) {
        if !self.draft.is_empty() {
            self.draft.push_str("\n\n");
        }
        self.draft.push_str(text);
        self.focus = true;
        self.drafts_changed();
    }
    fn visit_chat(&mut self, live: u64, turn: Option<usize>) {
        if let Some(i) = self.data.chats.iter().position(|c| c.live.id == live) {
            if self.selected != Some(i) {
                self.switch(Some(i))
            }
            self.hub.page = "";
            self.data.chats[i].live.jump = turn;
            self.focus = true;
        }
    }
}
