//! Scheduling and conversation history are separate CodeWhale stores.
//! Bind jobs only after confirmation, and checkpoint completed threads
//! before handing the canonical saved-session ID to the chat view.
use super::*;
use crate::state::Chat;
use std::collections::HashMap;

pub(super) const FIXED: &str = "task_fixed";
pub(super) const CURRENT: &str = "task_current";
pub(super) const FRESH: &str = "task_fresh";
pub(super) const KEEP: &str = "task_keep_target";

pub(super) fn existing(row: &V) -> &'static str {
    if row.is_null() || row["_dedicated"] == true {
        FIXED
    } else if !val(row, "destination_thread_id").is_empty() {
        KEEP
    } else {
        FRESH
    }
}
pub(super) fn label(item: &V) -> &'static str {
    match val(item, "_delivery") {
        FIXED => FIXED,
        CURRENT => CURRENT,
        FRESH => FRESH,
        KEEP => KEEP,
        _ => existing(item),
    }
}
pub(super) fn marker(api: &Api, thread: &str) -> Option<PathBuf> {
    let suffix = thread.strip_prefix("thr_")?;
    if suffix.len() != 32 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(api.profile.as_ref()?.join("task-threads").join(thread))
}
pub(super) fn list(api: &Api, l: Lang) -> Result<V, String> {
    let mut list = api.request("GET", "automations", &V::Null, l)?;
    if let Some(rows) = list.as_array_mut() {
        for row in rows {
            policy::enrich(api, row, l);
            if marker(api, val(row, "destination_thread_id")).is_some_and(|p| p.is_file()) {
                row["_dedicated"] = true.into();
            }
        }
    }
    Ok(list)
}
fn thread_name(v: &V, l: Lang) -> Result<String, String> {
    let s = v.as_str().unwrap_or_default();
    if !s.starts_with("thr_") || segment(s).as_deref() != Ok(s) {
        return Err(l.t("task_target_error").into());
    }
    Ok(s.to_owned())
}
fn bind_current(api: &Api, item: &V, root: &Path, l: Lang) -> Result<String, String> {
    let fail = || l.t("task_target_error").to_owned();
    let thread = if let Some(session) = item["_session"].as_str() {
        let id = segment(session).map_err(|_| fail())?;
        let receipt = api.request(
            "POST",
            &format!("sessions/{id}/resume-thread"),
            &json!({}),
            l,
        )?;
        thread_name(&receipt["thread_id"], l)?
    } else {
        thread_name(&item["_thread"], l)?
    };
    let snap = api.request("GET", &format!("threads/{thread}"), &V::Null, l)?;
    let t = &snap["thread"];
    if t["archived"] == true
        || t["auto_approve"] == true
        || t["allow_shell"] == true
        || t["trust_mode"] == true
        || t["permission_posture"] == "full_access"
        || history::identity(Path::new(val(t, "workspace"))) != history::identity(root)
    {
        return Err(fail());
    }
    Ok(thread)
}
pub(super) fn save(api: &Api, a: &Action, l: Lang) -> Result<(), String> {
    let adding = a.verb == "task_add";
    let mut body = a.data.clone();
    let item = &a.item;
    let (method, path) = if adding {
        ("POST", "automations".into())
    } else {
        let id = segment(val(item, "id")).map_err(|_| l.t("runtime_error"))?;
        ("PATCH", format!("automations/{id}"))
    };
    let root = if adding {
        &body["cwds"][0]
    } else {
        &item["cwds"][0]
    };
    let root = root
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_else(|| api.root.clone());
    if adding {
        crate::workspaces::prepare_task_root(&root).map_err(|_| l.t("task_dir_error"))?;
    }
    let auto = body["auto_approve"]
        .as_bool()
        .unwrap_or(item["auto_approve"] == true);
    let fixed_change = if !adding
        && existing(item) == FIXED
        && label(item) == FIXED
        && body["auto_approve"].is_boolean()
    {
        Some(policy::exclusive(api, item, l)?)
    } else {
        None
    };
    match val(item, "_delivery") {
        FIXED if adding || existing(item) != FIXED => {
            if !root.is_dir() {
                return Err(l.t("task_dir_error").into());
            }
            let mut create = json!({"workspace":root,"mode":"agent","permission_posture":policy::posture(auto),
                "auto_approve":auto,"trust_mode":false,"allow_shell":false});
            for key in [
                "model",
                "model_provider",
                "model_provider_id",
                "mode",
                "disallowed_tools",
            ] {
                if !item[key].is_null() {
                    create[key] = item[key].clone();
                }
            }
            let created = api.request("POST", "threads", &create, l)?;
            let thread = thread_name(&created["id"], l)?;
            // Local classification only. The authoritative binding is the
            // destination on CodeWhale's automation, never this marker.
            if let Some(file) = marker(api, &thread) {
                std::fs::create_dir_all(file.parent().unwrap())
                    .and_then(|_| std::fs::File::create_new(file))
                    .map_err(|_| l.t("save_fail"))?;
            }
            body["destination_thread_id"] = thread.into();
        }
        CURRENT => body["destination_thread_id"] = bind_current(api, item, &root, l)?.into(),
        FRESH if !adding => body["destination_thread_id"] = "".into(),
        _ => {}
    }
    if !adding {
        for key in ["status", "name", "prompt", "rrule"] {
            if body[key] == item[key] {
                body.as_object_mut().unwrap().remove(key);
            }
        }
    }
    let dest = val(&body, "destination_thread_id");
    let saved = api.request(method, &path, &body, l)?;
    if body["destination_thread_id"].is_string() && val(&saved, "destination_thread_id") != dest {
        return Err(l.t("task_target_error").into());
    }
    if let Some(id) = fixed_change
        && let Err(e) = policy::update_thread(api, &id, &root, auto, l)
    {
        let rollback = json!({"expected_revision":saved["revision"],"auto_approve":item["auto_approve"]==true});
        let _ = api.request("PATCH", &path, &rollback, l);
        api.reload_tasks();
        return Err(format!("{} {e}", l.t("task_permission_error")));
    }
    policy::save_missed(api, item, &saved, l)
}

pub(super) fn messages(snap: &V) -> HashMap<&str, Vec<&str>> {
    let visible = |v: &V| {
        !matches!(val(v, "visibility"), "internal" | "private" | "hidden") && v["redacted"] != true
    };
    let mut result = HashMap::<&str, Vec<&str>>::new();
    for item in rows(&snap["items"]) {
        if item["kind"] == "agent_message"
            && visible(item)
            && visible(&item["metadata"])
            && let (Some(id), Some(text)) = (item["turn_id"].as_str(), item["detail"].as_str())
        {
            result.entry(id).or_default().push(text);
        }
    }
    result
}
pub(super) fn runs(api: &Api, id: &str, item: &V, l: Lang) -> Result<V, String> {
    let mut runs = api.request(
        "GET",
        &format!("automations/{id}/runs?limit=30"),
        &V::Null,
        l,
    )?;
    classify(api, item, &mut runs);
    for run in runs.as_array_mut().into_iter().flatten() {
        if run["status"] != "completed" {
            approvals::annotate(api, run, l);
        }
    }
    prime(&mut runs, l, |tid| {
        api.request("GET", &format!("threads/{tid}"), &V::Null, l)
            .ok()
    });
    Ok(runs)
}

// Read just the newest result. A fixed chat can supply all of its earlier
// turns from the same response. Other threads are fetched on disclosure.
fn prime(runs: &mut V, l: Lang, load: impl FnOnce(&str) -> Option<V>) {
    let Some(items) = runs.as_array_mut() else {
        return;
    };
    items.sort_by_key(|r| std::cmp::Reverse(run_history::timestamp(r)));
    let newest = items
        .first()
        .filter(|r| r["status"] == "completed")
        .and_then(|r| thread_name(&r["thread_id"], l).ok());
    let snap = newest
        .as_deref()
        .and_then(load)
        .filter(|s| s["thread"]["id"].as_str() == newest.as_deref());
    let answers = snap.as_ref().map(messages).unwrap_or_default();
    for run in items {
        if run["status"] != "completed" {
            continue;
        }
        if let Some(t) = run.as_object_mut() {
            t.remove("_answer");
            t.remove("_deferred");
        }
        if let Ok(tid) = thread_name(&run["thread_id"], l) {
            if Some(&tid) != newest.as_ref() {
                run["_deferred"] = true.into();
            } else if let Some(parts) = answers.get(val(run, "turn_id")) {
                run["_answer"] = parts.join("\n\n").into();
            }
        }
    }
}

pub(super) fn earlier_answer(api: &Api, target: &Target, l: Lang) -> Option<String> {
    let tid = thread_name(&json!(target.thread), l).ok()?;
    let snap = api
        .request("GET", &format!("threads/{tid}"), &V::Null, l)
        .ok()?;
    if snap["thread"]["id"] != tid {
        return None;
    }
    messages(&snap)
        .get(target.turn.as_str())
        .map(|parts| parts.join("\n\n"))
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Target {
    pub task: String,
    pub run: String,
    pub thread: String,
    turn: String,
    separate: bool,
}
impl Target {
    pub(crate) fn from_run(run: &V) -> Option<Self> {
        let thread = val(run, "thread_id");
        if thread.is_empty()
            || val(run, "turn_id").is_empty()
            || val(run, "id").is_empty()
            || run["status"] != "completed"
        {
            return None;
        }
        Some(Self {
            task: val(run, "automation_id").into(),
            run: val(run, "id").into(),
            thread: thread.into(),
            turn: val(run, "turn_id").into(),
            separate: run["_separate"] == true,
        })
    }
}
#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub id: String,
    pub name: String,
    pub latest: Option<Target>,
    pub recent: Option<(Option<i64>, &'static str)>,
    pub running: bool,
    pub paused: bool,
}
impl Entry {
    pub(super) fn new(task: &V, runs: &V) -> Self {
        let mut sorted = rows(runs).iter().collect::<Vec<_>>();
        sorted.sort_by_key(|run| std::cmp::Reverse(run_history::timestamp(run)));
        let last = sorted.iter().find_map(|r| Target::from_run(r));
        let recent = sorted
            .first()
            .map(|r| (run_history::timestamp(r), run_history::status(r)));
        Self {
            id: val(task, "id").into(),
            name: val(task, "name").into(),
            latest: last,
            recent,
            running: rows(runs).iter().any(approvals::active),
            paused: task["status"] == "paused",
        }
    }
}
pub(super) fn classify(api: &Api, task: &V, runs: &mut V) {
    classify_with(task, runs, |id| {
        marker(api, id).is_some_and(|p| p.is_file())
    });
}
fn classify_with(task: &V, runs: &mut V, dedicated: impl Fn(&str) -> bool) {
    let Some(records) = runs.as_array_mut() else {
        return;
    };
    records.retain(|r| {
        r.is_object() && (r["automation_id"].is_null() || r["automation_id"] == task["id"])
    });
    for r in records {
        // An old record may have no immutable dispatch. Never infer that a
        // normal chat belongs exclusively to this job from its current settings
        // or from the sidebar's abbreviated task record.
        let original = &r["dispatch"]["request"];
        let fresh = original.is_object() && val(original, "destination_thread_id").is_empty();
        r["_separate"] = json!(fresh || dedicated(val(r, "thread_id")));
        r["automation_id"] = task["id"].clone();
    }
}
pub(crate) struct Loaded {
    pub target: Target,
    pub chat: Chat,
    anchor: Option<(usize, String)>,
}

#[derive(PartialEq)]
struct Location {
    chat: Option<u64>,
    cwd: PathBuf,
    agent: crate::agents::Agent,
    page: &'static str,
    task: Option<(crate::agents::Agent, Option<String>)>,
}
impl Location {
    fn current(a: &Deck) -> Self {
        Self {
            chat: a
                .selected
                .and_then(|idx| a.data.chats.get(idx))
                .map(|c| c.live.id),
            cwd: a.data.cwd.clone(),
            agent: a.agent(),
            page: a.hub.page,
            task: (a.hub.page == TASKS).then(|| {
                (
                    a.agents.scheduler.backend,
                    a.center.run_task.as_ref().map(|t| val(t, "id").to_owned()),
                )
            }),
        }
    }
}
pub(super) struct Opening {
    location: Option<Location>,
    rx: Receiver<Result<Loaded, String>>,
}

fn anchor(snap: &V, chat: &Chat, turn: &str) -> Option<(usize, String)> {
    // Runtime and desktop timelines can diverge, e.g. after a withdrawal.
    // Jump only if the visible answer matches the requested provider turn.
    let expected = messages(snap).get(turn)?.join("\n\n");
    if expected.trim().is_empty() {
        return None;
    }
    let fingerprint = history::fingerprint(&expected);
    let turns = rows(&snap["turns"])
        .iter()
        .filter(|r| r["routing_settlement"] != true)
        .collect::<Vec<_>>();
    let idx = turns.iter().position(|t| t["id"] == turn)?;
    if turns.len() != chat.turns.len()
        || history::fingerprint(&chat.turns[idx].answer) != fingerprint
    {
        return None;
    }
    Some((idx, fingerprint))
}
pub(super) fn checkpoint(api: &Api, target: Target, l: Lang) -> Result<Loaded, String> {
    let fail = || l.t("task_open_error").to_owned();
    let tid = thread_name(&json!(target.thread), l)?;
    let snap = api.request("GET", &format!("threads/{tid}"), &V::Null, l)?;
    if snap["thread"]["id"] != tid
        || !rows(&snap["turns"])
            .iter()
            .any(|v| v["id"] == target.turn && v["status"] == "completed")
    {
        return Err(fail());
    }
    let saved = api.request("PUT", "sessions", &json!({"thread_id":tid}), l)?;
    let session = val(&saved, "session_id");
    let mut chat = history::load_session(session).ok_or_else(fail)?;
    timing::apply(&mut chat, timing::records(&snap));
    let anchor = anchor(&snap, &chat, &target.turn);
    Ok(Loaded {
        target,
        chat,
        anchor,
    })
}
impl Deck {
    pub(crate) fn task_history(&mut self, ui: &mut Ui<'_>, id: &str) {
        if self.center.busy.is_some() {
            ui.toast(self.data.lang.t("wait"));
            return;
        }
        self.agents.scheduler.backend = crate::agents::Agent::CodeWhale;
        self.hub.page = TASKS;
        let c = &mut self.center;
        let task = c
            .feed
            .iter()
            .find(|e| e.id == id)
            .map(|e| json!({"id":id,"name":e.name}))
            .unwrap_or_else(|| json!({"id":id}));
        if c.current != TASKS {
            c.items.clear();
        }
        c.error.clear();
        c.root = self.data.cwd.clone();
        c.exe = self.data.exe.clone();
        c.current = TASKS;
        c.edit = None;
        c.pending = None;
        c.detail = None;
        c.query.clear();
        c.dispatch(action("task_runs", &task), ui.waker(), self.data.lang);
    }
    pub(crate) fn open_scheduled(&mut self, ui: &mut Ui<'_>, target: Target) {
        self.center.opening = None;
        if let Some(id) = self.center.loaded_runs.get(&target.run)
            && let Some(i) = self
                .data
                .chats
                .iter()
                .position(|c| c.agent.native() && c.session.as_ref() == Some(id))
        {
            self.show_schedule(i, &target, true);
            self.save();
            return;
        }
        let Some(api) = self.center.runtime.as_ref().and_then(|s| s.api.clone()) else {
            ui.toast(self.data.lang.t("runtime_error"));
            return;
        };
        let wake = ui.waker();
        let l = self.data.lang;
        let (tx, rx) = mpsc::channel();
        self.center.opening = Some(Opening {
            location: Some(Location::current(self)),
            rx,
        });
        thread::spawn(move || {
            let _ = tx.send(checkpoint(&api, target, l));
            wake.wake();
        });
    }
    pub(super) fn finish_schedule_open(&mut self) {
        let Some(request) = &self.center.opening else {
            return;
        };
        let relevant = request
            .location
            .as_ref()
            .is_some_and(|place| place == &Location::current(self));
        let result = match request.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => {
                // The checkpoint can finish, but never take focus after a
                // navigation, even if the user subsequently visits this page again.
                if !relevant && let Some(pending) = &mut self.center.opening {
                    pending.location = None;
                }
                return;
            }
            Err(_) => Err(self.data.lang.t("task_open_error").into()),
        };
        self.center.opening = None;
        if !relevant {
            return;
        }
        match result {
            Ok(loaded) => self.accept_schedule(loaded, true),
            Err(e) => self.notice = e,
        }
    }
    pub(super) fn accept_schedule(&mut self, loaded: Loaded, open: bool) {
        self.finish_local_history();
        let Loaded {
            target,
            mut chat,
            anchor,
        } = loaded;
        let Some(sid) = chat.session.clone() else {
            return;
        };
        if self.workspaces.temporary(&chat.cwd) || self.data.hidden.contains(&sid) {
            if open {
                self.notice = self.data.lang.t("notification_missing").into();
            }
            return;
        }
        if target.separate {
            self.data.task_sessions.insert(sid.clone());
            if let Some(entry) = self.center.feed.iter().find(|e| e.id == target.task) {
                chat.title.clone_from(&entry.name);
            }
        }
        if let Some(title) = self.titles.get(&sid) {
            chat.title.clone_from(title);
        }
        history::remove_withdrawn(&mut chat, &self.data.withdrawn);
        if self.syncing.take().is_some() {
            self.refresh_pending = true;
        }
        let i = if let Some(i) = self
            .data
            .chats
            .iter()
            .position(|c| c.agent.native() && c.session.as_ref() == Some(&sid))
        {
            let old = &mut self.data.chats[i];
            if old.live.run.is_none() && chat.turns.len() >= old.turns.len() {
                chat.live = std::mem::take(&mut old.live);
                chat.live.revision = None;
                chat.live.needs_details = false;
                chat.external = old.external;
                chat.local_pin = old.local_pin;
                if !target.separate {
                    chat.title.clone_from(&old.title);
                }
                for (updated, prior) in chat.turns.iter_mut().zip(&mut old.turns) {
                    if updated.prompt == prior.prompt {
                        updated.attachments = std::mem::take(&mut prior.attachments);
                        if updated.answer == prior.answer {
                            updated.trace = std::mem::take(&mut prior.trace);
                            updated.checkpoint = prior.checkpoint.take();
                            updated.mode = prior.mode;
                            updated.imported = prior.imported;
                            updated.usage = prior.usage.or(updated.usage);
                            updated.completed_ms = prior.completed_ms.or(updated.completed_ms);
                            updated.duration_ms = prior.duration_ms.or(updated.duration_ms);
                            updated
                                .activity
                                .supplement(std::mem::take(&mut prior.activity), &updated.answer);
                        }
                    }
                }
                *old = chat;
            }
            i
        } else {
            self.data.chats.push(chat);
            self.data.chats.len() - 1
        };
        self.search.invalidate();
        if let Some(anchor) = anchor {
            self.center.run_anchors.insert(target.run.clone(), anchor);
        } else {
            self.center.run_anchors.remove(&target.run);
        }
        self.center.loaded_runs.insert(target.run.clone(), sid);
        self.show_schedule(i, &target, open);
        self.save();
    }
    fn show_schedule(&mut self, i: usize, target: &Target, open: bool) {
        let foreground = self.selected == Some(i)
            && self.hub.page.is_empty()
            && !self.desktop.hidden
            && self.notifications.focused;
        if open {
            if self.selected != Some(i) {
                self.switch(Some(i));
            }
            self.hub.page = "";
            self.focus = true;
        }
        if open || foreground {
            self.end = true;
            if self
                .center
                .feed
                .iter()
                .any(|e| e.latest.as_ref() == Some(target))
            {
                self.data
                    .schedule_read
                    .insert(target.task.clone(), target.run.clone());
            }
        }
        if open
            && let Some((idx, digest)) = self.center.run_anchors.get(&target.run)
            && self.data.chats[i]
                .turns
                .get(*idx)
                .is_some_and(|turn| history::fingerprint(&turn.answer) == *digest)
        {
            self.layout.jump = None;
            self.data.chats[i].live.jump = Some(*idx);
            self.end = false;
        }
        self.data.chats[i].live.unread = !(open || foreground);
    }
    pub(crate) fn mark_schedule_seen(&mut self, i: usize) {
        if !self.notifications.focused || self.desktop.hidden || !self.data.chats[i].agent.native()
        {
            return;
        }
        let Some(sid) = self.data.chats[i].session.as_ref() else {
            return;
        };
        let mut dirty = false;
        for row in &self.center.feed {
            if let Some(latest) = &row.latest
                && self.center.loaded_runs.get(&latest.run) == Some(sid)
                && self.data.schedule_read.get(&row.id) != Some(&latest.run)
            {
                self.data
                    .schedule_read
                    .insert(row.id.clone(), latest.run.clone());
                dirty = true;
            }
        }
        if dirty && self.file.is_some() {
            self.save_preferences();
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    #[test]
    fn a_legacy_run_cannot_claim_a_shared_chat_from_an_abbreviated_task() {
        let task = json!({"id":"weekly", "name":"News"});
        let mut records = json!([
            {"automation_id":"weekly","thread_id":"thr_shared"},
            {"thread_id":"thr_known"},
            {"thread_id":"thr_other","automation_id":"another"},
            {"thread_id":"thr_fixed","dispatch":{"request":{"destination_thread_id":"thr_fixed"}}},
            {"thread_id":"thr_new","dispatch":{"request":{"prompt":"summary"}}}
        ]);
        classify_with(&task, &mut records, |id| id == "thr_known");
        assert_eq!(rows(&records).len(), 4);
        assert!(
            rows(&records)
                .iter()
                .all(|r| r["automation_id"] == "weekly")
        );
        assert_eq!(records[0]["_separate"], false);
        assert_eq!(records[1]["_separate"], true);
        assert_eq!(records[2]["_separate"], false);
        assert_eq!(records[3]["_separate"], true);
        assert!(
            Target::from_run(&json!({"thread_id":"thr_shared","status":"completed"})).is_none()
        );
    }
    #[test]
    fn a_late_schedule_response_cannot_steal_focus_from_another_chat_or_task() {
        let mut a = Deck::new();
        a.data.cwd = "Atlas".into();
        a.data.chats = (0..2)
            .map(|i| {
                serde_json::from_value(json!({
                    "cwd":"Atlas","title":format!("Chat {i}"),"turns":[]
                }))
                .unwrap()
            })
            .collect();
        a.selected = Some(0);
        let begin = |a: &mut Deck| {
            let (tx, rx) = mpsc::channel();
            a.center.opening = Some(Opening {
                location: Some(Location::current(a)),
                rx,
            });
            tx
        };
        let pending = begin(&mut a);
        a.selected = Some(1);
        a.finish_schedule_open();
        a.selected = Some(0);
        pending.send(Err("stale chat".into())).unwrap();
        a.finish_schedule_open();
        assert!(a.center.opening.is_none());
        assert_ne!(a.notice, "stale chat");
        a.hub.page = TASKS;
        a.center.run_task = Some(json!({"id":"first"}));
        let pending = begin(&mut a);
        a.center.run_task = Some(json!({"id":"second"}));
        pending.send(Err("stale task".into())).unwrap();
        a.finish_schedule_open();
        assert_ne!(a.notice, "stale task");
        let pending = begin(&mut a);
        pending.send(Err("current task".into())).unwrap();
        a.finish_schedule_open();
        assert_eq!(a.notice, "current task");
    }
    #[test]
    fn initial_history_reads_one_thread_and_defers_unrelated_results() {
        let mut runs = json!([
            {"status":"completed","thread_id":"thr_other","turn_id":"old","started_at":"2026-10-18T01:00:00Z"},
            {"status":"completed","thread_id":"thr_same","turn_id":"first","started_at":"2026-10-19T01:00:00Z"},
            {"status":"completed","thread_id":"thr_same","turn_id":"second","started_at":"2026-10-20T01:00:00Z"}
        ]);
        prime(&mut runs, Lang::Zh, |tid| {
            assert_eq!(tid, "thr_same");
            Some(json!({"thread":{"id":"thr_same"},"items":[
                {"kind":"agent_message","turn_id":"first","detail":"A"},
                {"kind":"agent_message","turn_id":"second","detail":"B"},
                {"kind":"agent_message","turn_id":"second","detail":"hidden","redacted":true}
            ]}))
        });
        assert_eq!(runs[0]["_answer"], "B");
        assert_eq!(runs[1]["_answer"], "A");
        assert_eq!(runs[2]["_deferred"], true);
        assert!(runs[2]["_answer"].is_null());
    }

    #[test]
    fn order_uses_actual_run_time_and_jumps_only_to_verified_output() {
        let item = json!({"id":"routine","name":"Weekly digest"});
        let runs = json!([
            {"id":"first","status":"completed","thread_id":"thr_1","turn_id":"one","scheduled_for":"2026-11-22T01:00:00Z"},
            {"id":"retry","status":"completed","thread_id":"thr_1","turn_id":"two","scheduled_for":"2026-11-21T08:00:00Z","started_at":"2026-11-22T10:00:00Z"},
            {"id":"third","status":"failed","started_at":"2026-11-22T11:00:00Z"}
        ]);
        let row = Entry::new(&item, &runs);
        assert_eq!(row.latest.as_ref().unwrap().run, "retry");
        assert_eq!(row.recent.unwrap().1, "task_failed");
        let snap = json!({"turns":[{"id":"one"},{"id":"omitted","routing_settlement":true},{"id":"two"}],
            "items":[{"turn_id":"one","kind":"agent_message","detail":"Result A"},
            {"turn_id":"two","kind":"agent_message","detail":"Result B"}]});
        let mut c: Chat =
            serde_json::from_value(json!({"cwd":"Atlas","title":"Sample","turns":[]})).unwrap();
        c.turns = vec![
            state::Turn {
                answer: "Result A".into(),
                ..Default::default()
            },
            state::Turn {
                answer: "Result B".into(),
                ..Default::default()
            },
        ];
        assert_eq!(anchor(&snap, &c, "two").unwrap().0, 1);
        c.turns[1].answer.push('!');
        assert!(anchor(&snap, &c, "two").is_none());
        c.turns.remove(0);
        assert!(anchor(&snap, &c, "one").is_none());
    }
}
