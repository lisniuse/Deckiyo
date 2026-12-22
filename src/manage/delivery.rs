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
    let mut cache = HashMap::new();
    for run in runs.as_array_mut().into_iter().flatten() {
        if run["status"] != "completed" {
            approvals::annotate(api, run, l);
            continue;
        }
        let Ok(tid) = thread_name(&run["thread_id"], l) else {
            continue;
        };
        let answers = cache.entry(tid.clone()).or_insert_with(|| {
            let Ok(snap) = api.request("GET", &format!("threads/{tid}"), &V::Null, l) else {
                return HashMap::new();
            };
            messages(&snap)
                .into_iter()
                .map(|(id, parts)| (id.to_owned(), parts.join("\n\n")))
                .collect::<HashMap<_, _>>()
        });
        if let Some(answer) = answers.get(val(run, "turn_id")) {
            run["_answer"] = answer.clone().into();
        }
    }
    Ok(runs)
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
        if thread.is_empty() || run["status"] != "completed" {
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
    pub running: bool,
    pub paused: bool,
}
impl Entry {
    pub(super) fn new(task: &V, runs: &V) -> Self {
        let last = rows(runs).iter().find_map(Target::from_run);
        Self {
            id: val(task, "id").into(),
            name: val(task, "name").into(),
            latest: last,
            running: rows(runs).iter().any(approvals::active),
            paused: task["status"] == "paused",
        }
    }
}
pub(super) fn classify(api: &Api, task: &V, runs: &mut V) {
    for r in runs.as_array_mut().into_iter().flatten() {
        let id = val(r, "thread_id");
        let original = &r["dispatch"]["request"];
        let separate = if original.is_object() {
            val(original, "destination_thread_id").is_empty()
        } else {
            val(task, "destination_thread_id").is_empty()
        };
        r["_separate"] = json!(separate || marker(api, id).is_some_and(|p| p.is_file()));
        r["automation_id"] = task["id"].clone();
    }
}
pub(crate) struct Loaded {
    pub target: Target,
    pub chat: Chat,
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
    Ok(Loaded { target, chat })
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
                .position(|c| c.session.as_ref() == Some(id))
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
        self.center.opening = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(checkpoint(&api, target, l));
            wake.wake();
        });
    }
    pub(super) fn finish_schedule_open(&mut self) {
        let Some(rx) = &self.center.opening else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(self.data.lang.t("task_open_error").into()),
        };
        self.center.opening = None;
        match result {
            Ok(loaded) => self.accept_schedule(loaded, true),
            Err(e) => self.notice = e,
        }
    }
    pub(super) fn accept_schedule(&mut self, loaded: Loaded, open: bool) {
        self.finish_local_history();
        let Loaded { target, mut chat } = loaded;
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
            .position(|c| c.session.as_ref() == Some(&sid))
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
        self.data.chats[i].live.unread = !(open || foreground);
    }
    pub(crate) fn mark_schedule_seen(&mut self, i: usize) {
        if !self.notifications.focused || self.desktop.hidden {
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
