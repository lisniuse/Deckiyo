//! Track direct CodeWhale Runtime delegations. CLI text and worker IDs by
//! themselves are never valid cancellation targets.
use super::*;
use crate::{
    engine::Request,
    manage::{runtime::Api, segment},
};
use std::sync::{
    Arc,
    atomic::AtomicBool,
    mpsc::{self, Sender},
};

enum Command {
    Refresh,
    Stop(u64),
}
pub(crate) struct Watch {
    commands: Sender<Command>,
    closed: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
    }
}

pub(crate) fn observed(item: &V) -> bool {
    item["kind"] == "tool_call"
        && matches!(
            item["metadata"]["tool_name"].as_str(),
            Some("agent" | "spawn_agent" | "subagent" | "workflow" | "agent_spawn")
        )
}

impl Watch {
    pub(crate) fn start(
        api: &Api,
        req: &Request,
        owner: &str,
        turn: &str,
        out: &Sender<Event>,
        wake: Option<&cpui::Waker>,
    ) -> Self {
        let (commands, rx) = mpsc::channel();
        let closed = Arc::new(AtomicBool::new(false));
        let quit = closed.clone();
        let mut runs = Runs {
            owner: owner.into(),
            turn: turn.into(),
            session: req.session.clone(),
            output: out.clone(),
            active: Default::default(),
            settled: Default::default(),
        };
        let api = api.clone();
        let wake = wake.cloned();
        let lang = req.lang;
        std::thread::spawn(move || {
            let mut failures = 0;
            let mut next = Instant::now();
            // A tool start can precede ledger registration. Probe briefly,
            // then stay asleep until another agent event if nothing is active.
            let mut probes = 3_u8;
            while !quit.load(Ordering::Acquire) {
                let changed = if probes > 0 && Instant::now() >= next {
                    let result = api.request("GET", "agent-runs", &V::Null, lang);
                    if quit.load(Ordering::Acquire) {
                        return;
                    }
                    next = Instant::now() + Duration::from_secs(3);
                    if let Some(list) = result.as_ref().ok().and_then(|v| v["runs"].as_array()) {
                        failures = 0;
                        let changed = runs.sync(list);
                        probes = if runs.active.is_empty() {
                            probes - 1
                        } else {
                            3
                        };
                        changed
                    } else {
                        failures += 1;
                        if failures >= 3 {
                            if runs.sync(&[])
                                && let Some(w) = &wake
                            {
                                w.wake();
                            }
                            return;
                        }
                        false
                    }
                } else {
                    let command = if probes == 0 {
                        rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    } else {
                        rx.recv_timeout(next.saturating_duration_since(Instant::now()))
                    };
                    match command {
                        Ok(Command::Refresh) => {
                            if probes == 0 {
                                next = Instant::now();
                            }
                            probes = 3;
                            false
                        }
                        Ok(Command::Stop(ticket)) => {
                            runs.cancel(ticket, &quit, |method, path| {
                                api.request(method, path, &json!({}), lang).ok()
                            });
                            true
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                };
                if changed && let Some(w) = &wake {
                    w.wake();
                }
            }
        });
        Self { commands, closed }
    }
    pub(crate) fn refresh(&self) {
        let _ = self.commands.send(Command::Refresh);
    }
    pub(crate) fn cancel(&self, id: u64) -> bool {
        self.commands.send(Command::Stop(id)).is_ok()
    }
}

#[derive(PartialEq, Eq)]
struct Origin {
    worker: String,
    run: String,
    created: u64,
    generation: Option<u64>,
}
struct Child {
    origin: Origin,
    ticket: u64,
    pending: Option<Instant>,
    usage: Option<usage::Usage>,
}
struct Runs {
    owner: String,
    turn: String,
    session: Option<String>,
    output: Sender<Event>,
    active: BTreeMap<String, Child>,
    settled: BTreeMap<String, (Origin, usage::Usage)>,
}
fn status(row: &V) -> Option<Status> {
    match row["status"].as_str()? {
        "starting" | "running" | "waiting_for_user" | "model_wait" | "running_tool" => {
            Some(Status::Running)
        }
        "completed" => Some(Status::Success),
        "failed" => Some(Status::Failed),
        "cancelled" | "interrupted" => Some(Status::Stopped),
        _ => None,
    }
}

impl Runs {
    fn origin(&self, row: &V) -> Option<Origin> {
        let spec = &row["spec"];
        let run = spec["run_id"].as_str()?;
        let worker = spec["worker_id"].as_str()?;
        if !clean(run)
            || !clean(worker)
            || !row["parent_run_id"].is_null()
            || !spec["parent_run_id"].is_null()
            || segment(row["owner_session_id"].as_str()?).ok()? != self.owner
            || segment(row["runtime_origin_turn_id"].as_str()?).ok()? != self.turn
            || row["runtime_thread_id"]
                .as_str()
                .is_some_and(|x| x == self.owner)
            || run == self.owner
            || worker == self.owner
            || segment(run).is_err()
        {
            return None;
        }
        let generation = &spec["launch_manifest"]["generation"];
        Some(Origin {
            worker: worker.into(),
            run: run.into(),
            created: row["created_at_ms"].as_u64()?,
            generation: if generation.is_null() {
                None
            } else {
                Some(generation.as_u64()?)
            },
        })
    }

    fn signal(&self, change: Change) {
        let _ = self.output.send(Event::ChildControl(change));
    }
    fn report(&self, row: &V, run: &str, state: Status) {
        let label = row["title"]
            .as_str()
            .or_else(|| row["spec"]["role"].as_str())
            .unwrap_or_default();
        let detail = row["result_summary"]
            .as_str()
            .or_else(|| row["latest_message"].as_str())
            .unwrap_or_default();
        if let Some(mut task) =
            crate::background::task(&format!("agent:{run}"), label, state, detail)
        {
            task.child_usage = usage::whale(row).map(Box::new);
            let _ = self.output.send(Event::Tool(task));
        }
    }
    fn retire(&mut self, run: &str, state: Status, row: &V) {
        if let Some(old) = self.active.remove(run) {
            if old.pending.is_some() && state == Status::Unknown {
                self.signal(Change::Refused(old.ticket));
            }
            self.signal(Change::Remove(old.ticket));
            if let Some(receipt) = usage::whale(row)
                && self.settled.len() < MAX_CHILDREN
            {
                self.settled.insert(run.into(), (old.origin, receipt));
            }
            self.report(row, run, state);
        }
    }

    fn sync(&mut self, rows: &[V]) -> bool {
        use std::collections::BTreeSet;
        let mut observed = BTreeSet::new();
        let mut changed = false;
        for row in rows {
            let Some(origin) = self.origin(row) else {
                continue;
            };
            let run = origin.run.clone();
            let Some(state) = status(row) else {
                continue;
            };
            if let Some(c) = self.active.get_mut(&run) {
                if c.origin != origin {
                    self.retire(&run, Status::Unknown, &V::Null);
                    changed = true;
                } else if state != Status::Running {
                    self.retire(&run, state, row);
                    changed = true;
                } else {
                    let overdue = c.pending.is_some_and(|t| t.elapsed() >= ACK);
                    let ticket = c.ticket;
                    if overdue {
                        c.pending = None;
                    }
                    let usage = usage::whale(row);
                    if usage.is_some() && usage != c.usage {
                        c.usage = usage;
                        self.report(row, &run, state);
                        changed = true;
                    }
                    if overdue {
                        self.signal(Change::Refused(ticket));
                        changed = true;
                    }
                    observed.insert(run);
                }
            } else if state != Status::Running {
                // Short tasks can finish between polls. A terminal receipt is
                // display-only, even when it is the first record we observe.
                if let Some(receipt) = usage::whale(row) {
                    let update = self
                        .settled
                        .get(&run)
                        .map_or(self.settled.len() < MAX_CHILDREN, |(old, before)| {
                            old == &origin && *before != receipt
                        });
                    if update {
                        self.report(row, &run, state);
                        self.settled.insert(run, (origin, receipt));
                        changed = true;
                    }
                }
            } else if self.active.len() < MAX_CHILDREN && !self.settled.contains_key(&run) {
                let ticket = next();
                self.report(row, &run, state);
                self.signal(Change::Register {
                    agent: Agent::CodeWhale,
                    session: self.session.clone(),
                    key: format!("agent:{run}"),
                    ticket,
                });
                self.active.insert(
                    run.clone(),
                    Child {
                        origin,
                        ticket,
                        pending: None,
                        usage: usage::whale(row),
                    },
                );
                observed.insert(run);
                changed = true;
            }
        }
        let gone = self
            .active
            .keys()
            .filter(|key| !observed.contains(*key))
            .cloned()
            .collect::<Vec<_>>();
        for id in gone {
            self.retire(&id, Status::Unknown, &V::Null);
            changed = true;
        }
        changed
    }

    fn cancel(
        &mut self,
        ticket: u64,
        closed: &AtomicBool,
        mut request: impl FnMut(&str, &str) -> Option<V>,
    ) {
        let Some((run, c)) = self
            .active
            .iter()
            .find(|(_, c)| c.ticket == ticket && c.pending.is_none())
        else {
            self.signal(Change::Refused(ticket));
            return;
        };
        let run = run.clone();
        let Ok(segment) = segment(&run) else {
            return;
        };
        let path = format!("agent-runs/{segment}");
        let current = request("GET", &path).unwrap_or(V::Null);
        if self.origin(&current).as_ref() != Some(&c.origin) {
            self.retire(&run, Status::Unknown, &V::Null);
            return;
        }
        if status(&current) != Some(Status::Running) {
            self.retire(&run, status(&current).unwrap_or(Status::Unknown), &current);
            return;
        }
        if closed.load(Ordering::Acquire) {
            return;
        }
        let receipt = request("POST", &format!("{path}/cancel")).unwrap_or(V::Null);
        if self.origin(&receipt).as_ref() != Some(&c.origin) {
            self.signal(Change::Refused(ticket));
        } else if status(&receipt) == Some(Status::Running) {
            // HTTP 202 keeps the row pending until a terminal receipt appears.
            self.active.get_mut(&run).unwrap().pending = Some(Instant::now());
        } else {
            self.retire(&run, status(&receipt).unwrap_or(Status::Unknown), &receipt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Runs, V) {
        let runs = Runs {
            owner: "thread".into(),
            turn: "turn".into(),
            session: None,
            active: Default::default(),
            settled: Default::default(),
            output: mpsc::channel().0,
        };
        let row = json!({
            "owner_session_id":"thread","runtime_origin_turn_id":"turn","created_at_ms":123,
            "spec":{"worker_id":"worker-123","run_id":"run-456","launch_manifest":{"generation":4}},
            "status":"running"
        });
        (runs, row)
    }
    #[test]
    fn only_exact_live_owner_and_turn_can_cancel_a_child() {
        let (mut runs, row) = fixture();
        for (key, other) in [
            ("owner_session_id", json!("different")),
            ("runtime_origin_turn_id", json!("different")),
            ("runtime_origin_turn_id", V::Null),
            ("status", json!("completed")),
            ("parent_run_id", json!("different")),
            ("runtime_thread_id", json!("thread")),
        ] {
            let mut invalid = row.clone();
            invalid[key] = other;
            assert!(!runs.sync(&[invalid]));
        }
        assert!(runs.sync(std::slice::from_ref(&row)));
        let ticket = runs.active["run-456"].ticket;
        let mut updated = row.clone();
        updated["spec"]["launch_manifest"]["generation"] = json!(5);
        runs.cancel(ticket, &AtomicBool::new(false), |method, path| {
            assert_eq!(method, "GET");
            assert_eq!(path, "agent-runs/run-456");
            Some(updated.clone())
        });
        assert!(runs.active.is_empty());
    }

    #[test]
    fn accepted_whale_request_stays_pending_until_a_verified_terminal_record() {
        let (mut runs, row) = fixture();
        let (tx, rx) = mpsc::channel();
        runs.output = tx;
        runs.sync(std::slice::from_ref(&row));
        let ticket = runs.active["run-456"].ticket;
        let mut calls = vec![];
        runs.cancel(ticket, &AtomicBool::new(false), |method, path| {
            calls.push(format!("{method} {path}"));
            Some(row.clone())
        });
        assert_eq!(
            calls,
            ["GET agent-runs/run-456", "POST agent-runs/run-456/cancel"]
        );
        assert!(runs.active["run-456"].pending.is_some());
        assert!(
            !rx.try_iter()
                .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
        );
        let mut done = row;
        done["status"] = json!("cancelled");
        runs.sync(&[done]);
        assert!(
            rx.try_iter()
                .any(|e| matches!(e,Event::Tool(t) if t.status==Status::Stopped))
        );
        assert!(runs.active.is_empty());
    }
    #[test]
    fn short_completed_runs_are_metered_without_creating_a_stop_grant() {
        let (mut runs, mut row) = fixture();
        let (tx, rx) = mpsc::channel();
        runs.output = tx;
        row["status"] = json!("completed");
        row["usage"] =
            json!({"status":"reported","input_tokens":17,"output_tokens":4,"total_tokens":21});
        let mut other = row.clone();
        other["runtime_origin_turn_id"] = json!("foreign-turn");
        assert!(!runs.sync(&[other]));
        assert!(runs.sync(std::slice::from_ref(&row)));
        assert!(!runs.sync(std::slice::from_ref(&row)));
        assert!(runs.active.is_empty());
        let mut turn = crate::state::Turn::default();
        let events = rx.try_iter().collect::<Vec<_>>();
        assert_eq!(events.len(), 1);
        for event in events {
            let Event::Tool(t) = event else {
                panic!("unexpected control")
            };
            turn.activity.append_native(t);
        }
        turn.save_calls(Agent::CodeWhale);
        let mut restored: crate::state::Turn =
            serde_json::from_value(serde_json::to_value(&turn).unwrap()).unwrap();
        restored.restore_calls(Agent::CodeWhale);
        let t = &restored.activity.tools[0];
        assert_eq!(t.background_id(), Some("agent:run-456"));
        assert!(
            t.child_usage
                .as_ref()
                .unwrap()
                .label(crate::Lang::En)
                .contains("21 tokens")
        );
        assert!(restored.usage.is_none());
    }
    #[test]
    fn repeated_worker_polls_update_only_changed_usage_and_retain_the_stop_ticket() {
        let (mut runs, mut row) = fixture();
        let (tx, rx) = mpsc::channel();
        runs.output = tx;
        assert!(runs.sync(std::slice::from_ref(&row)));
        let ticket = runs.active["run-456"].ticket;
        row["usage"] = json!({"status":"reported","total_tokens":54});
        assert!(runs.sync(std::slice::from_ref(&row)));
        assert!(!runs.sync(std::slice::from_ref(&row)));
        row["usage"]["total_tokens"] = json!(63);
        assert!(runs.sync(std::slice::from_ref(&row)));
        assert_eq!(runs.active["run-456"].ticket, ticket);
        row["status"] = json!("completed");
        assert!(runs.sync(std::slice::from_ref(&row)));
        assert!(!runs.sync(std::slice::from_ref(&row)));
        let mut activity = crate::activity::Activity::default();
        for e in rx.try_iter() {
            if let Event::Tool(t) = e {
                activity.append_native(t);
            }
        }
        assert_eq!(activity.tools.len(), 1);
        let t = &activity.tools[0];
        assert_eq!(t.status, Status::Success);
        assert!(
            t.child_usage
                .as_ref()
                .unwrap()
                .label(crate::Lang::En)
                .contains("63 tokens")
        );
        assert!(runs.active.is_empty());
    }
    #[test]
    fn released_parent_prevents_request_even_after_a_valid_read() {
        let (mut runs, row) = fixture();
        runs.sync(std::slice::from_ref(&row));
        let ticket = runs.active["run-456"].ticket;
        let closed = AtomicBool::new(false);
        runs.cancel(ticket, &closed, |method, _| {
            assert_eq!(method, "GET");
            closed.store(true, Ordering::Release);
            Some(row.clone())
        });
    }
}
