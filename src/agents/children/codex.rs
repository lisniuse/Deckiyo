//! Confirm the parent and current child turn through the same app-server connection.
use super::*;
use crate::agents::transport::s;

#[derive(Default)]
pub(super) struct Children {
    candidates: BTreeMap<String, String>,
    pending: BTreeMap<String, Query>,
}

struct Query {
    child: String,
    root_turn: String,
    stage: Stage,
    sent: Instant,
}
enum Stage {
    // Read only metadata, then only one turn without its items.
    Owner(Option<u64>),
    Turn(Option<u64>),
    Interrupt(u64),
    Check(u64),
}

fn belongs(thread: &V, child: &str, root: &str) -> bool {
    let direct = thread["parentThreadId"].as_str();
    let source = thread["source"]["subAgent"]["thread_spawn"]["parent_thread_id"].as_str();
    thread["id"] == child
        && child != root
        && direct.or(source) == Some(root)
        && source.is_none_or(|id| id == root)
}

fn state(turn: &V) -> Option<Status> {
    match s(turn, "status") {
        "completed" => Some(Status::Success),
        "failed" => Some(Status::Failed),
        "interrupted" => Some(Status::Stopped),
        _ => None,
    }
}

impl Children {
    fn ask(&mut self, ch: &mut Channel<'_>, child: &str, stage: Stage, turn: Option<&str>) -> bool {
        let Some(parent) = self.candidates.get(child) else {
            return false;
        };
        if self.pending.values().any(|p| p.child == child) {
            return false;
        }
        let id = format!("deckiyo-child-{}", next());
        let (method, params) = match stage {
            Stage::Owner(_) => (
                "thread/read",
                json!({"threadId":child,"includeTurns":false}),
            ),
            Stage::Turn(_) | Stage::Check(_) => (
                "thread/turns/list",
                json!({"threadId":child,"itemsView":"notLoaded","limit":1,"sortDirection":"desc"}),
            ),
            Stage::Interrupt(_) => {
                let Some(turn) = turn.filter(|id| clean(id) && *id != parent) else {
                    return false;
                };
                ("turn/interrupt", json!({"threadId":child,"turnId":turn}))
            }
        };
        if ch
            .send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .is_err()
        {
            return false;
        }
        self.pending.insert(
            id,
            Query {
                child: child.into(),
                root_turn: parent.clone(),
                stage,
                sent: Instant::now(),
            },
        );
        true
    }
    pub(super) fn verify(
        &mut self,
        ch: &mut Channel<'_>,
        key: &str,
        turn: &str,
        ticket: u64,
    ) -> bool {
        let Some(child) = key.strip_prefix("agent:") else {
            return false;
        };
        clean(turn) && self.ask(ch, child, Stage::Owner(Some(ticket)), None)
    }
    pub(super) fn expire(&mut self) {
        self.pending.retain(|_, q| q.sent.elapsed() < ACK);
    }
}

impl Tracker {
    fn end_child(&mut self, c: &Context<'_>, id: &str, status: Option<Status>) {
        self.codex.pending.retain(|_, q| q.child != id);
        self.codex.candidates.remove(id);
        let key = format!("agent:{id}");
        self.retire(c, &key);
        if let Some(status) = status
            && let Some(event) = crate::background::task(&key, "", status, "")
        {
            c.emit(Event::Tool(event));
        }
    }

    fn read_child(&mut self, ch: &mut Channel<'_>, v: &V, q: Query, root: &str, active: &str) {
        let child = &q.child;
        let key = format!("agent:{child}");
        let ticket = match q.stage {
            Stage::Owner(t) | Stage::Turn(t) => t,
            Stage::Check(t) | Stage::Interrupt(t) => Some(t),
        };
        if ticket.is_some_and(|t| {
            !self
                .targets
                .get(&key)
                .is_some_and(|r| r.ticket == t && r.requested.is_some())
        }) {
            return;
        }
        if !v["error"].is_null()
            || v["result"].is_null()
            || q.root_turn != active
            || self
                .codex
                .candidates
                .get(child)
                .is_none_or(|id| id != active)
            || root == child
        {
            if let Some(t) = ticket {
                self.refuse(&ch.cx, t);
            }
            if q.root_turn != active || root == child {
                self.end_child(&ch.cx, child, None);
            }
            return;
        }
        let result = &v["result"];
        let sent = match q.stage {
            Stage::Owner(t) => {
                let thread = &result["thread"];
                if !belongs(thread, child, root) || thread["status"]["type"] != "active" {
                    if let Some(t) = ticket {
                        self.refuse(&ch.cx, t);
                    }
                    // An unrelated thread can never become a stop target.
                    if !belongs(thread, child, root) {
                        self.end_child(&ch.cx, child, None);
                    } else {
                        self.retire(&ch.cx, &key);
                    }
                    return;
                }
                self.codex.ask(ch, child, Stage::Turn(t), None)
            }
            Stage::Interrupt(t) => {
                // Acknowledgement is not proof that the task stopped.
                self.codex.ask(ch, child, Stage::Check(t), None)
            }
            Stage::Turn(_) | Stage::Check(_) => {
                let turn = &result["data"][0];
                let id = s(turn, "id");
                if !clean(id)
                    || id == active
                    || turn["rootTurnId"].as_str().is_some_and(|t| t != active)
                {
                    if let Some(t) = ticket {
                        self.refuse(&ch.cx, t);
                    }
                    self.end_child(&ch.cx, child, None);
                    return;
                }
                if let Some(t) = ticket {
                    let Some(Target {
                        id: TargetId::Codex { turn: expected },
                        ..
                    }) = self.targets.get(&key)
                    else {
                        return;
                    };
                    if expected != id {
                        self.refuse(&ch.cx, t);
                        self.end_child(&ch.cx, child, None);
                        return;
                    }
                }
                if let Some(status) = state(turn) {
                    self.end_child(&ch.cx, child, Some(status));
                    return;
                }
                match q.stage {
                    Stage::Turn(Some(t)) if turn["status"] == "inProgress" => {
                        self.codex.ask(ch, child, Stage::Interrupt(t), Some(id))
                    }
                    Stage::Turn(None) if turn["status"] == "inProgress" => {
                        self.register(&ch.cx, root, key, TargetId::Codex { turn: id.into() });
                        true
                    }
                    Stage::Check(_) if turn["status"] == "inProgress" => true,
                    _ => false,
                }
            }
        };
        if !sent && let Some(t) = ticket {
            self.refuse(&ch.cx, t);
        }
    }

    pub(in crate::agents) fn codex(
        &mut self,
        ch: &mut Channel<'_>,
        v: &V,
        root: &str,
        active: &str,
    ) {
        if v["method"].is_null()
            && let Some(key) = v["id"].as_str()
            && let Some(q) = self.codex.pending.remove(key)
        {
            self.read_child(ch, v, q, root, active);
            return;
        }
        if root.is_empty() || active.is_empty() || !v["id"].is_null() {
            return;
        }
        let p = &v["params"];
        let method = s(v, "method");
        let id = s(p, "threadId");
        if id == root && method == "item/completed" && p["turnId"] == active {
            let item = &p["item"];
            if item["type"] != "collabAgentToolCall" || item["senderThreadId"] != root {
                return;
            }
            if let Some(states) = item["agentsStates"].as_object() {
                for (child, row) in states {
                    if self.codex.candidates.contains_key(child)
                        && !matches!(s(row, "status"), "running" | "pendingInit")
                    {
                        self.end_child(&ch.cx, child, None);
                    }
                }
            }
            if item["tool"] != "spawnAgent" || item["status"] != "completed" {
                return;
            }
            for child in item["receiverThreadIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str)
            {
                if !clean(child)
                    || child == root
                    || self.codex.candidates.contains_key(child)
                    || self.codex.candidates.len() >= MAX_CHILDREN
                {
                    continue;
                }
                if let Some(st) = item["agentsStates"][child]["status"].as_str()
                    && !matches!(st, "running" | "pendingInit")
                {
                    continue;
                }
                self.codex.candidates.insert(child.into(), active.into());
                self.codex.ask(ch, child, Stage::Owner(None), None);
            }
            return;
        }
        if id == root || self.codex.candidates.get(id).is_none_or(|p| p != active) {
            return;
        }
        let key = format!("agent:{id}");
        match method {
            "thread/tokenUsage/updated" => {
                if let Some(Target {
                    id: TargetId::Codex { turn },
                    ..
                }) = self.targets.get(&key)
                    && p["turnId"] == turn.as_str()
                    && let Some(snapshot) = usage::codex(&p["tokenUsage"])
                    && let Some(mut task) = crate::background::task(&key, "", Status::Running, "")
                {
                    task.child_usage = Some(Box::new(snapshot));
                    ch.cx.emit(Event::Tool(task));
                }
            }
            "turn/started" => {
                if let Some(Target {
                    id: TargetId::Codex { turn },
                    ..
                }) = self.targets.get(&key)
                {
                    if p["turn"]["id"] != turn.as_str() {
                        self.end_child(&ch.cx, id, None);
                    }
                } else {
                    self.codex.ask(ch, id, Stage::Owner(None), None);
                }
            }
            "turn/completed" => {
                if let Some(Target {
                    id: TargetId::Codex { turn },
                    ..
                }) = self.targets.get(&key)
                    && p["turn"]["id"] == turn.as_str()
                {
                    self.end_child(&ch.cx, id, state(&p["turn"]));
                } else if !self.targets.contains_key(&key) {
                    self.end_child(&ch.cx, id, None);
                }
            }
            "thread/closed" | "thread/deleted" => self.end_child(&ch.cx, id, None),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflicting_parentage_and_root_identity_are_rejected() {
        let valid = json!({"id":"child","parentThreadId":"root"});
        let nested = json!({"id":"child","source":{"subAgent":{"thread_spawn":{"parent_thread_id":"root"}}}});
        let conflict = json!({"id":"child","parentThreadId":"root","source":{"subAgent":{"thread_spawn":{"parent_thread_id":"other"}}}});
        assert!(belongs(&valid, "child", "root"));
        assert!(belongs(&nested, "child", "root"));
        assert!(!belongs(&valid, "root", "root"));
        assert!(!belongs(&conflict, "child", "root"));
        assert!(!belongs(
            &json!({"id":"child","forkedFromId":"root"}),
            "child",
            "root"
        ));
    }
}
