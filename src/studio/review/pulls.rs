//! Pull requests are scoped to the current checkout and an explicit GitHub
//! identity. No hosted action is issued by opening the desk or by an agent.
use super::*;
mod api;
#[cfg(test)]
mod tests;
mod transport;
mod view;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "pr_read_error";
const CHANGED: &str = "pr_changed";
const MAX_NOTE: usize = 60_000;
const PAGE_SIZE: usize = 30;

fn valid_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with(['-', '.', '/'])
        && !s.ends_with(['.', '/'])
        && !s.contains(['~', '^', ':', '?', '*', '[', '\\', ' '])
        && !s.contains("..")
        && !s.contains("@{")
        && !s.contains(char::is_control)
        && s != "@"
        && s.split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock"))
}
fn safe_body(s: &str) -> bool {
    s.len() <= MAX_NOTE
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    repo: String,
    node: String,
    login: String,
    viewer: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Branch {
    name: String,
    sha: String,
}
#[derive(Clone, Debug)]
struct Session {
    who: Identity,
    local: Option<Branch>,
    default_branch: String,
    methods: Vec<Strategy>,
}
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
enum ListKind {
    #[default]
    Open,
    Merged,
    Closed,
}
impl ListKind {
    fn query(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Merged => "MERGED",
            Self::Closed => "CLOSED",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Open => "pr_open",
            Self::Merged => "pr_merged",
            Self::Closed => "pr_closed",
        }
    }
}
#[derive(Debug)]
struct Item {
    num: u64,
    title: String,
    branch: String,
    base: String,
    author: String,
    state: ListKind,
    draft: bool,
    added: usize,
    removed: usize,
    files: usize,
}
impl Item {
    fn label(&self) -> &'static str {
        if self.draft && self.state == ListKind::Open {
            "pr_draft"
        } else {
            self.state.label()
        }
    }
}
struct Listing {
    session: Session,
    kind: ListKind,
    rows: Vec<Item>,
    next: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    who: Identity,
    number: u64,
    node: String,
    head: Branch,
    base: Branch,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CheckState {
    Passed,
    Failed,
    Pending,
    Skipped,
    Unknown,
}
impl CheckState {
    fn label(self) -> &'static str {
        match self {
            Self::Passed => "pr_passed",
            Self::Failed => "pr_failed",
            Self::Pending => "pr_waiting",
            Self::Skipped => "pr_skipped",
            Self::Unknown => "pr_unknown",
        }
    }
}
struct Check {
    name: String,
    state: CheckState,
    run: Option<u64>,
}
struct Message {
    author: String,
    body: String,
    status: Option<&'static str>,
    date: String,
}
struct Detail {
    session: Session,
    target: Target,
    item: Item,
    body: String,
    messages: Vec<Message>,
    checks: Vec<Check>,
    checks_more: bool,
    checks_ok: bool,
    status: &'static str,
    merge_state: String,
    mergeable: bool,
    author: bool,
}
impl Detail {
    fn merge_block(&self) -> Option<&'static str> {
        if self.item.state != ListKind::Open || self.item.draft {
            return Some("pr_not_open");
        }
        if self.session.methods.is_empty() {
            return Some("pr_no_merge");
        }
        if !self.checks_ok
            || self.checks_more
            || self
                .checks
                .iter()
                .any(|c| !matches!(c.state, CheckState::Passed | CheckState::Skipped))
        {
            return Some("pr_checks_block");
        }
        if matches!(self.status, "pr_changes" | "pr_required") {
            return Some(self.status);
        }
        if !self.mergeable || self.merge_state != "CLEAN" {
            return Some("pr_merge_blocked");
        }
        None
    }
    fn can(&self, op: Op) -> bool {
        if self.item.state != ListKind::Open {
            return false;
        }
        match op {
            Op::Comment | Op::Review => true,
            Op::Approve | Op::RequestChanges => !self.author && !self.item.draft,
            Op::Merge(strategy) => {
                self.merge_block().is_none() && self.session.methods.contains(&strategy)
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Strategy {
    Merge,
    Squash,
    Rebase,
}
impl Strategy {
    fn wire(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Merge => "pr_strategy_merge",
            Self::Squash => "pr_strategy_squash",
            Self::Rebase => "pr_strategy_rebase",
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Op {
    #[default]
    Comment,
    Review,
    Approve,
    RequestChanges,
    Merge(Strategy),
}
impl Op {
    fn label(self) -> &'static str {
        match self {
            Self::Comment => "pr_comment",
            Self::Review => "pr_review",
            Self::Approve => "pr_approve",
            Self::RequestChanges => "pr_request",
            Self::Merge(strategy) => strategy.label(),
        }
    }
    fn review(self) -> bool {
        matches!(self, Self::Review | Self::Approve | Self::RequestChanges)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Creation {
    who: Identity,
    branch: Branch,
    base: String,
    title: String,
    body: String,
    draft: bool,
}
#[derive(Clone, Debug)]
struct Submission {
    target: Target,
    op: Op,
    text: String,
    notes: Vec<Annotation>,
}
#[derive(Debug, Clone)]
struct Annotation {
    path: String,
    side: &'static str,
    first: usize,
    last: usize,
    body: String,
}
impl Annotation {
    fn from_note(r: &Review, n: &Note) -> Result<Self> {
        let f = r.files.get(n.file).ok_or(CHANGED)?;
        let rows = f
            .lines
            .get(n.line..=n.end)
            .filter(|s| !s.is_empty())
            .ok_or(CHANGED)?;
        let (side, first, last) = if rows.iter().all(|r| r.new.is_some()) {
            ("RIGHT", rows[0].new, rows.last().unwrap().new)
        } else if rows.iter().all(|r| r.old.is_some()) {
            ("LEFT", rows[0].old, rows.last().unwrap().old)
        } else {
            return Err("pr_side");
        };
        let first = first.ok_or("pr_side")?;
        let last = last.ok_or("pr_side")?;
        if last.checked_sub(first) != Some(rows.len() - 1) || first == 0 {
            return Err("pr_side");
        }
        if n.comment.is_empty() || !safe_body(&n.comment) {
            return Err("pr_note_limit");
        }
        Ok(Self {
            path: f.path.clone(),
            side,
            first,
            last,
            body: n.comment.clone(),
        })
    }
}
#[derive(Debug, Clone)]
enum Write {
    Submit(Submission),
    Create(Creation, String),
}
impl Write {
    fn key(&self) -> &'static str {
        match self {
            Self::Submit(s) => s.op.label(),
            Self::Create(..) => "pr_create",
        }
    }
}
enum Task {
    List(ListKind, Option<(Identity, String)>),
    Open(Identity, u64),
    Files(Target, usize),
    Preview(Creation),
    Write(Write),
}
struct Receipt {
    number: u64,
    who: Identity,
    key: &'static str,
}
pub(crate) struct Event {
    cwd: PathBuf,
    update: Update,
}
enum Update {
    Listed(Listing, bool),
    Opened(Box<Detail>),
    Files(Target, usize, Vec<Diff>),
    Preview(Write),
    Done(Receipt),
}
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Overview,
    Files,
    Checks,
    Respond,
}
#[derive(Default)]
struct Draft {
    text: String,
    op: Op,
    review: Review,
    page: usize,
}
impl Draft {
    fn dirty(&self) -> bool {
        !self.text.is_empty() || !self.review.notes.is_empty() || !self.review.text.is_empty()
    }
    fn submission(&self, pull: &Detail) -> Result<Submission> {
        if !self.review.text.trim().is_empty() {
            return Err("pr_unsaved");
        }
        if !self.op.review() && !self.review.notes.is_empty() {
            return Err("pr_reviews_pending");
        }
        let submission = Submission {
            target: pull.target.clone(),
            op: self.op,
            text: self.text.trim().to_owned(),
            notes: self
                .review
                .notes
                .iter()
                .map(|n| Annotation::from_note(&self.review, n))
                .collect::<Result<_>>()?,
        };
        submission.validate(pull)?;
        Ok(submission)
    }
}
impl Submission {
    fn validate(&self, p: &Detail) -> Result<()> {
        if self.target != p.target || !p.can(self.op) {
            return Err(CHANGED);
        }
        if !safe_body(&self.text)
            || self.notes.len() > 50
            || self.text.len() + self.notes.iter().map(|n| n.body.len()).sum::<usize>() > MAX_NOTE
        {
            return Err("pr_note_limit");
        }
        if !self.op.review() && !self.notes.is_empty() {
            return Err("pr_reviews_pending");
        }
        if self.text.is_empty()
            && (matches!(self.op, Op::Comment | Op::RequestChanges)
                || self.op == Op::Review && self.notes.is_empty())
        {
            return Err("pr_body_required");
        }
        if matches!(self.op, Op::Merge(_)) && !self.text.is_empty() {
            return Err("pr_unsaved");
        }
        Ok(())
    }
}
#[derive(Default)]
pub(crate) struct State {
    cwd: PathBuf,
    list: Option<Listing>,
    search: String,
    pull: Option<Box<Detail>>,
    draft: Draft,
    create: Option<Creation>,
    tab: Tab,
    confirmation: Option<Write>,
    receipt: Option<Receipt>,
    discard: bool,
}
impl State {
    fn apply(&mut self, ev: Event) {
        self.cwd = ev.cwd;
        match ev.update {
            Update::Listed(list, true) => {
                if let Some(old) = &mut self.list
                    && old.kind == list.kind
                    && old.session.who == list.session.who
                {
                    let mut seen = old
                        .rows
                        .iter()
                        .map(|i| i.num)
                        .collect::<std::collections::HashSet<_>>();
                    old.rows
                        .extend(list.rows.into_iter().filter(|i| seen.insert(i.num)));
                    old.next = list.next;
                    old.session = list.session;
                }
            }
            Update::Listed(list, false) => {
                *self = Self {
                    cwd: self.cwd.clone(),
                    list: Some(list),
                    ..Self::default()
                };
            }
            Update::Opened(detail) => {
                if self
                    .pull
                    .as_ref()
                    .is_none_or(|old| old.target != detail.target)
                {
                    self.draft = Draft::default();
                    self.tab = Tab::Overview;
                }
                self.pull = Some(detail);
                self.receipt = None;
            }
            Update::Files(target, page, files) => {
                if self.pull.as_ref().is_some_and(|d| d.target == target)
                    && self.draft.page + 1 == page
                {
                    // Keep metadata and totals even for very large pull requests.
                    let mut space = (12 * 1024 * 1024usize)
                        .saturating_sub(self.draft.review.files.iter().map(|f| f.row_bytes).sum());
                    for mut f in files {
                        if f.row_bytes > space {
                            f.row_bytes = 0;
                            f.lines = vec![];
                            f.trimmed = true;
                        }
                        space -= f.row_bytes;
                        self.draft.review.files.push(f);
                    }
                    self.draft.page = page;
                    self.tab = Tab::Files;
                }
            }
            Update::Preview(write) => self.confirmation = Some(write),
            Update::Done(receipt) => {
                self.confirmation = None;
                self.draft = Draft::default();
                self.create = None;
                self.pull = None;
                self.receipt = Some(receipt);
                self.list = None;
            }
        }
    }
}

impl Deck {
    fn focus_pull_workspace(&mut self) {
        let cwd = &self.data.cwd;
        if self.studio.pulls.cwd == *cwd {
            return;
        }
        let mut old = std::mem::take(&mut self.studio.pulls);
        // Never carry a pending confirmation across a workspace switch. Keep
        // only unsent drafts and receipts, not every visited repository.
        old.confirmation = None;
        old.discard = false;
        if old.receipt.is_some() || old.draft.dirty() || old.create.is_some() {
            self.studio.pull_drafts.insert(old.cwd.clone(), old);
        }
        self.studio.pulls = self
            .studio
            .pull_drafts
            .remove(cwd)
            .unwrap_or_else(|| State {
                cwd: cwd.clone(),
                ..Default::default()
            });
    }
    pub(crate) fn accept_pull_event(&mut self, event: Event) {
        if event.cwd == self.data.cwd {
            self.focus_pull_workspace();
            self.studio.pulls.apply(event);
        } else if matches!(event.update, Update::Done(_)) {
            // An acknowledged write clears its old draft even when another
            // pane is active. Never display that receipt in the new project.
            if event.cwd == self.studio.pulls.cwd {
                self.studio.pulls.apply(event);
            } else {
                self.studio
                    .pull_drafts
                    .entry(event.cwd.clone())
                    .or_default()
                    .apply(event);
            }
        }
    }
    fn run_pull_task(&mut self, task: Task) {
        let writing = matches!(&task, Task::Write(_));
        self.background(writing, move |cwd, l| {
            api::run(&cwd, task)
                .map(|update| tools::Report::Pull(Box::new(Event { cwd, update })))
                .map_err(|key| l.t(key).into())
        });
    }
}
