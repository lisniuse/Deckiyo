//! Only the live protocol reader may mint a stop ticket. Tool text, saved history
//! and process IDs never confer control of another task.
mod claude;
mod codex;
mod opencode;
pub(crate) mod usage;
pub(crate) mod whale;

use super::{Agent, Channel, Context, Event};
use crate::{
    activity::Status,
    questions::Reply,
    state::{Chat, Deck},
};
use serde_json::{Value as V, json};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
const MAX_CHILDREN: usize = 128;
const ACK: Duration = Duration::from_secs(12);
fn next() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, PartialEq)]
pub(crate) enum Change {
    Register {
        agent: Agent,
        session: Option<String>,
        key: String,
        ticket: u64,
    },
    Remove(u64),
    Refused(u64),
}
struct Grant {
    ticket: u64,
    agent: Agent,
    session: Option<String>,
    pending: bool,
}
#[derive(Default)]
pub(crate) struct Controls(BTreeMap<String, Grant>);
impl Controls {
    pub(crate) fn update(&mut self, change: Change) -> bool {
        match change {
            Change::Register {
                agent,
                session,
                key,
                ticket,
            } => {
                self.0.insert(
                    key,
                    Grant {
                        ticket,
                        agent,
                        session,
                        pending: false,
                    },
                );
            }
            Change::Remove(id) => self.0.retain(|_, g| g.ticket != id),
            Change::Refused(id) => {
                if let Some(grant) = self.0.values_mut().find(|g| g.ticket == id) {
                    grant.pending = false;
                    return true;
                }
            }
        }
        false
    }
}
fn grant(chat: &Chat, turn: usize, tool: usize) -> Option<&Grant> {
    let run = chat.live.run.as_ref()?;
    if run.job.stopping() || turn.checked_add(1) != Some(chat.turns.len()) {
        return None;
    }
    let t = chat.turns.get(turn)?;
    if t.imported || t.trace.inherited {
        return None;
    }
    let tool = t.activity.tools.get(tool)?;
    if tool.status != Status::Running {
        return None;
    }
    let grant = run.children.0.get(tool.background_id()?)?;
    (grant.agent == chat.agent && grant.session == chat.session).then_some(grant)
}

pub(crate) fn can_stop_child(chat: &Chat, turn: usize, tool: usize) -> bool {
    grant(chat, turn, tool).is_some_and(|g| !g.pending)
}
pub(crate) fn child_stop_pending(chat: &Chat, turn: usize, tool: usize) -> bool {
    grant(chat, turn, tool).is_some_and(|g| g.pending)
}

impl Deck {
    pub(crate) fn stop_child(&mut self, live: u64, turn: usize, tool: usize) {
        let Some(chat) = self.data.chats.iter_mut().find(|c| c.live.id == live) else {
            return;
        };
        let Some(ticket) = grant(chat, turn, tool)
            .filter(|g| !g.pending)
            .map(|g| g.ticket)
        else {
            return;
        };
        let Some(run) = chat.live.run.as_mut() else {
            return;
        };
        if run.job.replies.send(Reply::StopChild(ticket)).is_err() {
            self.notice = self.data.lang.t("child_stop_failed").into();
        } else if let Some(g) = run.children.0.values_mut().find(|g| g.ticket == ticket) {
            g.pending = true;
        }
    }
}

fn clean(id: &str) -> bool {
    !id.is_empty()
        && !matches!(id, "." | "..")
        && !id.starts_with('-')
        && id.len() <= 144
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

#[derive(Default)]
pub(super) struct Tracker {
    codex: codex::Children,
    claude: claude::Children,
    closing: BTreeMap<String, (u64, Instant)>,
    targets: BTreeMap<String, Target>,
}

enum TargetId {
    Codex { turn: String },
    Claude { call: String },
    OpenCode { root: String },
}
struct Target {
    ticket: u64,
    id: TargetId,
    requested: Option<Instant>,
}
impl Tracker {
    fn register(&mut self, c: &Context<'_>, owner: &str, key: String, id: TargetId) {
        if self.targets.len() >= MAX_CHILDREN || self.targets.contains_key(&key) {
            return;
        }
        let ticket = next();
        let agent = c.launch.agent;
        self.targets.insert(
            key.clone(),
            Target {
                ticket,
                id,
                requested: None,
            },
        );
        c.emit(Event::ChildControl(Change::Register {
            agent,
            session: Some(agent.key(owner)),
            key,
            ticket,
        }));
    }
    fn retire(&mut self, c: &Context<'_>, key: &str) {
        if let Some(t) = self.targets.remove(key) {
            c.emit(Event::ChildControl(Change::Remove(t.ticket)));
        }
    }
    fn refuse(&mut self, c: &Context<'_>, ticket: u64) {
        if let Some(t) = self.targets.values_mut().find(|t| t.ticket == ticket) {
            t.requested = None;
        }
        c.emit(Event::ChildControl(Change::Refused(ticket)));
    }
    pub(super) fn expire(&mut self, c: &Context<'_>) {
        self.codex.expire();
        self.claude.expire();
        self.closing.retain(|_, (_, start)| start.elapsed() < ACK);
        for t in self.targets.values_mut() {
            if t.requested.is_some_and(|start| start.elapsed() >= ACK) {
                t.requested = None;
                c.emit(Event::ChildControl(Change::Refused(t.ticket)));
            }
        }
    }
    pub(super) fn request(&mut self, ch: &mut Channel<'_>, ticket: u64) -> bool {
        let Some((key, t)) = self
            .targets
            .iter_mut()
            .find(|(_, t)| t.ticket == ticket && t.requested.is_none())
        else {
            return false;
        };
        let accepted = match &t.id {
            TargetId::Codex { turn } if ch.cx.launch.agent == Agent::Codex => {
                self.codex.verify(ch, key, turn, ticket)
            }
            TargetId::Claude { .. } if ch.cx.launch.agent == Agent::Claude => {
                self.claude.request(ch, key, ticket)
            }
            TargetId::OpenCode { root } if ch.cx.launch.agent == Agent::OpenCode => {
                opencode::close(ch, root, key, ticket, &mut self.closing)
            }
            _ => false,
        };
        if accepted {
            t.requested = Some(Instant::now());
        }
        accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        engine::Job,
        state::{RunningTurn, Turn},
    };
    #[test]
    fn ui_stops_only_the_registered_live_turn_and_ignores_duplicate_clicks() {
        let mut app = Deck::new();
        let mut c: Chat = serde_json::from_value(json!({
            "title":"Mock","agent":"codex","session":Agent::Codex.key("root"),
            "cwd":"demo","turns":[]
        }))
        .unwrap();
        let mut t = Turn::default();
        t.activity
            .tools
            .push(crate::background::task("agent:child", "Sample", Status::Running, "").unwrap());
        c.turns = vec![t.clone(), t];
        let (mut job, events, stop) = Job::simulated();
        let (tx, rx) = std::sync::mpsc::channel();
        job.replies = tx;
        c.live.run = Some(RunningTurn::new(job, None));
        let live = c.live.id;
        app.data.chats.push(c);
        assert!(!can_stop_child(&app.data.chats[0], 1, 0));
        for (session, ticket) in [("other", 11), ("root", 12)] {
            events
                .send(Event::ChildControl(Change::Register {
                    key: "agent:child".into(),
                    agent: Agent::Codex,
                    session: Some(Agent::Codex.key(session)),
                    ticket,
                }))
                .unwrap();
            app.poll();
            assert_eq!(can_stop_child(&app.data.chats[0], 1, 0), session == "root");
        }
        app.stop_child(live + 1, 1, 0);
        app.stop_child(live, 0, 0);
        app.stop_child(live, 1, 999);
        assert!(rx.try_recv().is_err());
        app.stop_child(live, 1, 0);
        app.stop_child(live, 1, 0);
        assert!(matches!(rx.try_recv(), Ok(Reply::StopChild(12))));
        assert!(rx.try_recv().is_err());
        assert!(child_stop_pending(&app.data.chats[0], 1, 0));
        assert!(!stop.load(Ordering::Relaxed));
        events
            .send(Event::ChildControl(Change::Refused(12)))
            .unwrap();
        app.poll();
        assert!(can_stop_child(&app.data.chats[0], 1, 0));
        events
            .send(Event::ChildControl(Change::Remove(12)))
            .unwrap();
        app.poll();
        assert!(!can_stop_child(&app.data.chats[0], 1, 0));
        assert_eq!(
            app.data.chats[0].turns[1].activity.tools[0].status,
            Status::Running
        );
        assert!(!stop.load(Ordering::Relaxed));
    }
}
