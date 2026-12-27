//! A rewind is pinned to one immutable transcript. Previewing is read-only.
//! A backend that may have already moved its head must never be retried.
pub(crate) mod claude;
mod codex;
mod dialog;
pub(crate) mod files;
mod jcode;
mod local;
pub(crate) mod opencode;
#[cfg(test)]
mod tests;
mod whale;

use crate::{
    Deck, Lang,
    agents::Agent,
    attachments, history,
    manage::runtime::Api,
    state::{self, Chat},
};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Unsupported,
    Mismatch,
    Cancelled,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Continuation {
    Claude(claude::Fork),
    Context,
}

// New CLI sessions receive only the retained text. Never manufacture an
// attachment, grant, or tool result from text in an imported transcript.
pub(crate) fn context(turns: &[state::Turn]) -> Option<String> {
    let mut remaining = 64 * 1024usize;
    let mut messages = vec![];
    for t in turns.iter().rev().filter(|t| t.error.is_empty()) {
        let prompt = attachments::user_text(t);
        if prompt.len().saturating_add(t.answer.len()) > remaining {
            return None;
        }
        let item = serde_json::json!({"user":prompt,"assistant":t.answer});
        let size = item.to_string().len() + 1;
        if size > remaining {
            return None;
        }
        remaining -= size;
        messages.push(item);
    }
    messages.reverse();
    Some(format!(
        "<previous-chat-history>{}</previous-chat-history>\n\n",
        serde_json::Value::Array(messages)
    ))
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
enum Scope {
    #[default]
    Conversation,
    Both,
    Files,
}
impl Scope {
    fn files(self) -> bool {
        self != Self::Conversation
    }
    fn chat(self) -> bool {
        self != Self::Files
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Target {
    agent: Agent,
    cwd: PathBuf,
    session: Option<String>,
    keep: usize,
    digest: String,
}
impl Target {
    fn digest(chat: &Chat) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(chat.stamp.to_le_bytes());
        for t in &chat.turns {
            for s in [&t.prompt, &t.answer, &t.error] {
                hash.update(s.len().to_le_bytes());
                hash.update(s.as_bytes());
            }
            hash.update(t.checkpoint.as_deref().unwrap_or_default().as_bytes());
        }
        format!("{:x}", hash.finalize())
    }
    fn matches(&self, chat: &Chat) -> bool {
        chat.agent == self.agent
            && chat.cwd == self.cwd
            && chat.session == self.session
            && chat.live.run.is_none()
            && self.keep < chat.turns.len()
            && Self::digest(chat) == self.digest
    }
}
struct Input {
    target: Target,
    lang: Lang,
    dir: PathBuf,
    exe: PathBuf,
    temporary: bool,
    masked: bool,
    expected: Vec<(String, String)>,
    checkpoints: Vec<String>,
    portable: bool,
}
enum Method {
    Fresh,
    Portable,
    Whale(Box<whale::Plan>),
    Codex,
    Claude(claude::Fork),
    Jcode,
    OpenCode,
    Pi,
}
struct Plan {
    input: Input,
    method: Method,
    paths: Vec<PathBuf>,
    unavailable: Option<String>,
}
impl Input {
    fn method(&self, api: Option<Api>, stop: &AtomicBool) -> Result<Method, String> {
        let t = &self.target;
        let l = self.lang;
        let fallback = || {
            if t.keep == 0 {
                Ok(Method::Fresh)
            } else if self.portable {
                Ok(Method::Portable)
            } else {
                Err(l.t("rewind_large").into())
            }
        };
        let Some(sid) = &t.session else {
            return fallback();
        };
        if self.temporary || self.masked {
            return fallback();
        }
        if t.agent.native() {
            let Some(api) = api else { return fallback() };
            let prompts = self
                .expected
                .iter()
                .map(|(a, _)| a.clone())
                .collect::<Vec<_>>();
            return match whale::prepare(&api, l, sid, &t.cwd, &prompts, t.keep) {
                Ok(p) => Ok(Method::Whale(Box::new(p))),
                Err(e) if e == l.t("cw_undo_unsupported") => fallback(),
                Err(e) => Err(e),
            };
        }
        if t.keep == 0 {
            return Ok(Method::Fresh);
        }
        let result = match t.agent {
            Agent::Codex => codex::verify(&self.exe, &t.cwd, sid, &self.expected, t.keep, stop)
                .map(|_| Method::Codex),
            Agent::Claude => {
                claude::prepare(&t.cwd, sid, &self.expected, t.keep).map(Method::Claude)
            }
            Agent::Pi => crate::agents::pi::branch(
                &self.exe,
                &t.cwd,
                sid,
                &self.expected,
                t.keep,
                false,
                stop,
            )
            .map(|_| Method::Pi),
            Agent::OpenCode => {
                opencode::verify(&self.exe, &t.cwd, sid, &self.expected, t.keep, stop)
                    .map(|_| Method::OpenCode)
            }
            Agent::Jcode => jcode::verify(
                &self.exe,
                &t.cwd,
                sid,
                &self.expected,
                t.keep,
                self.temporary,
                stop,
            )
            .map(|_| Method::Jcode),
            _ => return fallback(),
        };
        match result {
            Ok(m) => Ok(m),
            Err(Failure::Unsupported) => fallback(),
            Err(_) => Err(l.t("rewind_changed").into()),
        }
    }
    fn prepare(self, api: Option<Api>, stop: &AtomicBool) -> Result<Plan, String> {
        let method = self.method(api, stop)?;
        let (paths, unavailable) = match &method {
            Method::Whale(w) => (
                w.paths.iter().map(PathBuf::from).collect(),
                w.unavailable.clone(),
            ),
            _ if self.checkpoints.iter().all(|id| files::available(id)) => {
                match files::preview(&self.dir, &self.target.cwd, &self.checkpoints) {
                    Ok(p) => (p, None),
                    Err(e) => (vec![], Some(self.lang.t(e).into())),
                }
            }
            _ => (vec![], Some(self.lang.t("rewind_files_missing").into())),
        };
        Ok(Plan {
            input: self,
            method,
            paths,
            unavailable,
        })
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Change {
    session: Option<String>,
    continuation: Option<Continuation>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Journal {
    operation: String,
    target: Target,
    scope: Scope,
    preserve: bool,
    change: Option<Change>,
    paths: Vec<PathBuf>,
}
const JOURNAL: &str = "rewind-pending.json";
struct Problem {
    reason: String,
    uncertain: bool,
}
impl Plan {
    fn portable(&self, preserve: bool) -> bool {
        matches!(self.method, Method::Portable) || preserve && matches!(self.method, Method::Jcode)
    }
    fn execute(&self, scope: Scope, preserve: bool, stop: &AtomicBool) -> Result<Change, Problem> {
        let input = &self.input;
        let t = &input.target;
        let lang = input.lang;
        let fail = |key| Problem {
            reason: lang.t(key).into(),
            uncertain: key == "rewind_files_recovery",
        };
        if scope.files() && (self.paths.is_empty() || self.unavailable.is_some()) {
            return Err(fail("rewind_files_missing"));
        }
        if let Method::Whale(w) = &self.method {
            return whale::apply(w, scope.files())
                .map(|id| Change {
                    session: Some(id),
                    ..Default::default()
                })
                .map_err(|reason| Problem {
                    uncertain: reason == lang.t("cw_undo_check_files")
                        || reason == lang.t("cw_undo_check_branch"),
                    reason,
                });
        }
        if scope.chat() && self.portable(preserve) && !input.portable {
            return Err(fail("rewind_large"));
        }
        let edits = if scope.files() {
            Some(
                files::restore(&input.dir, &t.cwd, &input.checkpoints, &self.paths)
                    .map_err(fail)?,
            )
        } else {
            None
        };
        let id = t.session.as_deref().unwrap_or_default();
        let next = || -> Result<Change, Failure> {
            let mut change = Change::default();
            if !scope.chat() {
                return Ok(change);
            }
            match &self.method {
                Method::Pi => {
                    change.session = Some(crate::agents::pi::branch(
                        &input.exe,
                        &t.cwd,
                        id,
                        &input.expected,
                        t.keep,
                        true,
                        stop,
                    )?)
                }
                Method::OpenCode => {
                    change.session = Some(opencode::rewind(
                        &input.exe,
                        &t.cwd,
                        id,
                        &input.expected,
                        t.keep,
                        stop,
                    )?)
                }
                Method::Codex => {
                    change.session = Some(codex::rewind(
                        &input.exe,
                        &t.cwd,
                        id,
                        &input.expected,
                        t.keep,
                        stop,
                        preserve,
                    )?)
                }
                Method::Claude(f) => {
                    if &claude::prepare(&t.cwd, id, &input.expected, t.keep)? != f {
                        return Err(Failure::Mismatch);
                    }
                    change.continuation = Some(Continuation::Claude(f.clone()))
                }
                Method::Jcode if !preserve => {
                    jcode::rewind(
                        &input.exe,
                        &t.cwd,
                        id,
                        &input.expected,
                        t.keep,
                        input.temporary,
                        stop,
                    )?;
                    change.session = Some(id.to_owned());
                }
                Method::Jcode | Method::Portable => {
                    change.continuation = Some(Continuation::Context)
                }
                Method::Fresh => {}
                Method::Whale(_) => unreachable!(),
            }
            Ok(change)
        };
        match next() {
            Ok(change) => {
                if let Some(edits) = edits {
                    edits.commit()
                }
                Ok(change)
            }
            Err(e) => {
                if let Some(edits) = edits {
                    edits.rollback().map_err(fail)?;
                }
                Err(Problem {
                    reason: lang
                        .t(match e {
                            Failure::Uncertain => "rewind_uncertain",
                            Failure::Unsupported => "rewind_unavailable",
                            _ => "rewind_changed",
                        })
                        .into(),
                    uncertain: e == Failure::Uncertain,
                })
            }
        }
    }
    fn apply(&self, scope: Scope, preserve: bool, stop: &AtomicBool) -> Result<Journal, Problem> {
        let dir = &self.input.dir;
        let path = dir.join(JOURNAL);
        let l = self.input.lang;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| Problem {
            reason: l.t("rewind_journal").into(),
            uncertain: false,
        })?;
        let mut log = Journal {
            operation: format!("{:032x}", u128::from_le_bytes(nonce)),
            target: self.input.target.clone(),
            scope,
            preserve,
            change: None,
            paths: if scope.files() {
                self.paths.clone()
            } else {
                vec![]
            },
        };
        if !self.input.temporary
            && (path.try_exists().unwrap_or(true) || state::write(path.clone(), &log).is_err())
        {
            return Err(Problem {
                reason: l.t("rewind_journal").into(),
                uncertain: path.exists(),
            });
        }
        match self.execute(scope, preserve, stop) {
            Ok(change) => {
                log.change = Some(change);
                // The initial intent remains if the receipt cannot be persisted.
                // The UI can still finish the operation and save the new head.
                if !self.input.temporary {
                    let _ = state::write(path, &log);
                }
                Ok(log)
            }
            Err(e) => {
                if !e.uncertain && !self.input.temporary {
                    let _ = std::fs::remove_file(path);
                }
                Err(e)
            }
        }
    }
}
fn overlaps(a: &Path, b: &Path) -> bool {
    let a = a.canonicalize().unwrap_or_else(|_| a.to_owned());
    let b = b.canonicalize().unwrap_or_else(|_| b.to_owned());
    a.starts_with(&b) || b.starts_with(&a)
}
struct Review {
    live: u64,
    single_turn: bool,
    editing: bool,
    bound: bool,
    preserve: bool,
    scope: Scope,
    confirm: bool,
    plan: Option<Plan>,
    error: String,
    prompt: String,
    count: usize,
    workspace: PathBuf,
}
enum Reply {
    Prepared(Result<Box<Plan>, String>),
    Applied(Result<Box<Journal>, Problem>),
}
struct Pending {
    rx: Receiver<Reply>,
    stop: Arc<AtomicBool>,
    applying: bool,
}
#[derive(Default)]
pub(crate) struct Manager {
    pub(crate) stopped: Option<(u64, usize)>,
    review: Option<Review>,
    pending: Option<Pending>,
    unresolved: bool,
    show_recovery: bool,
}
impl Manager {
    pub(crate) fn applying(&self) -> bool {
        self.pending.as_ref().is_some_and(|j| j.applying)
    }
    pub(crate) fn busy(&self, path: &Path) -> bool {
        self.applying()
            && self
                .review
                .as_ref()
                .is_some_and(|r| overlaps(path, &r.workspace))
    }
}
impl Deck {
    fn rewind_worker(
        &mut self,
        applying: bool,
        work: impl FnOnce(&AtomicBool) -> Reply + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.rewind.pending = Some(Pending {
            rx,
            stop: stop.clone(),
            applying,
        });
        let wake = self.desktop.waker.clone();
        thread::spawn(move || {
            let _ = tx.send(work(&stop));
            if let Some(w) = wake {
                w.wake()
            }
        });
    }
    fn workspace_busy(&self, path: &Path) -> bool {
        self.data
            .chats
            .iter()
            .any(|c| c.live.run.is_some() && overlaps(&c.cwd, path))
    }
    fn rewind_bound(&self, c: &Chat) -> bool {
        c.session.as_deref().is_some_and(|id| {
            self.data.task_sessions.contains(id)
                || self.data.agents.routines.iter().any(|r| r.bound_to(id))
        })
    }
    pub(crate) fn begin_rewind(&mut self, idx: usize, editing: bool, ui: &mut crate::Ui<'_>) {
        self.open_rewind(idx, editing, false, ui);
    }
    pub(crate) fn restore_turn_files(&mut self, idx: usize, ui: &mut crate::Ui<'_>) {
        self.open_rewind(idx, false, true, ui);
    }
    fn open_rewind(
        &mut self,
        idx: usize,
        editing: bool,
        single_turn: bool,
        ui: &mut crate::Ui<'_>,
    ) {
        if self.rewind.unresolved {
            self.rewind.show_recovery = true;
            return;
        }
        if self.rewind.pending.is_some() || self.desktop.exiting {
            return;
        }
        let Some(c) = self.selected.and_then(|i| self.data.chats.get(i)) else {
            return;
        };
        let Some(turn) = c.turns.get(idx) else { return };
        if single_turn
            && (turn.trace.inherited
                || self.workspaces.temporary(&c.cwd)
                || !turn
                    .checkpoint
                    .as_deref()
                    .is_some_and(|id| id != files::NONE && files::available(id)))
        {
            self.notice = self.data.lang.t("rewind_files_missing").into();
            return;
        }
        let lang = self.data.lang;
        if !c.live.flow.queue.is_empty() || self.maintenance_busy(&c.cwd) {
            self.notice = lang.t("desk_drain").into();
            return;
        }
        if self.workspace_busy(&c.cwd) {
            self.notice = lang.t("rewind_files_busy").into();
            return;
        }
        let t = Target {
            agent: c.agent,
            cwd: c.cwd.clone(),
            session: c.session.clone(),
            keep: idx,
            digest: Target::digest(c),
        };
        let expected = c
            .turns
            .iter()
            .take(if single_turn { 0 } else { c.turns.len() })
            .map(|turn| {
                let prompt = if c.agent.native() {
                    turn.prompt.clone()
                } else {
                    history::log_prompt(c.agent, turn).into_owned()
                };
                (prompt, turn.answer.clone())
            })
            .collect();
        let input = Input {
            lang,
            dir: self.file.clone().unwrap_or_default(),
            exe: self.agent_path(c.agent).into(),
            temporary: self.workspaces.temporary(&c.cwd),
            // Interrupted replies may not have reached the native transcript.
            // Never guess a native index from a locally failed request.
            masked: c.turns.iter().any(|t| !t.error.is_empty())
                || c.session
                    .as_ref()
                    .is_some_and(|id| self.data.withdrawn.contains_key(id))
                || c.turns
                    .iter()
                    .any(|t| matches!(t.continuation, Some(Continuation::Context))),
            expected,
            checkpoints: c.turns[idx..if single_turn { idx + 1 } else { c.turns.len() }]
                .iter()
                .map(|t| t.checkpoint.clone().unwrap_or_default())
                .collect(),
            portable: !single_turn && context(&c.turns[..idx]).is_some(),
            target: t,
        };
        let bound = self.rewind_bound(c);
        let api = if c.agent.native() {
            self.chat_api()
        } else {
            None
        };
        self.rewind.review = Some(Review {
            live: c.live.id,
            single_turn,
            editing,
            bound,
            preserve: bound || editing,
            scope: if single_turn {
                Scope::Files
            } else {
                Scope::default()
            },
            confirm: false,
            plan: None,
            error: String::new(),
            prompt: state::short(&attachments::notification_text(turn), 80),
            count: if single_turn { 1 } else { c.turns.len() - idx },
            workspace: c.cwd.clone(),
        });
        self.rewind_worker(false, move |stop| {
            let plan = if single_turn {
                // A card restores only the displayed turn, without reconstructing
                // or modifying the provider session or any following turns.
                files::preview(&input.dir, &input.target.cwd, &input.checkpoints)
                    .map_err(|key| lang.t(key).to_owned())
                    .map(|paths| Plan {
                        input,
                        method: Method::Fresh,
                        paths,
                        unavailable: None,
                    })
            } else {
                input.prepare(api, stop)
            };
            Reply::Prepared(plan.map(Box::new))
        });
        ui.open_dialog(dialog::ID);
    }
    fn submit_rewind(&mut self) {
        let Some(r) = &self.rewind.review else { return };
        let Some(plan) = &r.plan else { return };
        let scope = r.scope;
        let preserve = scope.chat() && r.preserve;
        let l = self.data.lang;
        let Some(i) = self.selected else {
            self.notice = l.t("rewind_changed").into();
            self.rewind.review = None;
            return;
        };
        let c = &self.data.chats[i];
        if self.desktop.exiting
            || r.single_turn && (scope != Scope::Files || plan.input.checkpoints.len() != 1)
            || !c.live.flow.queue.is_empty()
            || self.maintenance_busy(&c.cwd)
            || self.workspace_busy(&c.cwd)
            || c.live.id != r.live
            || !plan.input.target.matches(c)
            || self.agent_path(c.agent) != plan.input.exe
            || (self.rewind_bound(c) && scope.chat() && !preserve)
            || scope.files() && !r.confirm
            || self.history_action.is_some()
        {
            self.notice = l.t("rewind_changed").into();
            self.rewind.review = None;
            return;
        }
        if !plan.input.temporary {
            self.data.chats[i].external = false;
            if !self.try_save() {
                self.notice = l.t("save_fail").into();
                self.rewind.review = None;
                return;
            }
        }
        self.syncing = None;
        self.details = None;
        self.refresh_pending = true;
        let plan = self.rewind.review.as_mut().unwrap().plan.take().unwrap();
        self.rewind_worker(true, move |stop| {
            Reply::Applied(plan.apply(scope, preserve, stop).map(Box::new))
        });
    }
    pub(crate) fn poll_rewind(&mut self) {
        let Some(pending) = &self.rewind.pending else {
            return;
        };
        let reply = match pending.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Reply::Applied(Err(Problem {
                reason: self.data.lang.t("rewind_uncertain").into(),
                uncertain: pending.applying,
            })),
            Ok(r) => r,
        };
        self.rewind.pending = None;
        let Some(r) = self.rewind.review.as_mut() else {
            return;
        };
        match reply {
            Reply::Prepared(Ok(p)) => r.plan = Some(*p),
            Reply::Prepared(Err(e)) => r.error = e,
            Reply::Applied(Err(e)) => {
                self.notice = e.reason;
                self.rewind.review = None;
                if e.uncertain {
                    self.rewind.unresolved = true;
                    self.rewind.show_recovery = true;
                }
            }
            Reply::Applied(Ok(log)) => {
                let live = r.live;
                self.rewind.review = None;
                if !self.finish_rewind(&log, Some(live)) {
                    self.require_review()
                }
            }
        }
    }
}
