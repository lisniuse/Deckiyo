//! Task-specific controls over CodeWhale's own skill, MCP and automation stores.
mod approvals;
pub(crate) mod assistant;
pub(crate) mod delivery;
mod editor;
mod jobs;
mod local;
mod policy;
pub(crate) mod run_history;
pub(crate) mod runtime;
mod timing;
mod view;

use super::*;
use runtime::{Api, Event, Server, Watch};
use serde_json::{Value as V, json};
use std::{
    path::Path,
    sync::mpsc::{self, Receiver},
    thread,
};

const SKILLS: &str = "skills";
const MCP: &str = "mcp";
const TASKS: &str = "schedules";
pub fn page(key: &str) -> bool {
    matches!(key, SKILLS | MCP | TASKS)
}
fn val<'a>(row: &'a V, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}
fn rows(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(crate) fn segment(id: &str) -> Result<String, ()> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.starts_with('-')
        || id.contains(['/', '\\', '\0'])
    {
        return Err(());
    }
    Ok(id
        .bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"._-".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect())
}

#[derive(Default)]
pub struct Center {
    profile: Option<PathBuf>,
    timing: timing::Lookup,
    jobs: jobs::Panel,
    pub(crate) feed: Vec<delivery::Entry>,
    pub(crate) loaded_runs: std::collections::HashMap<String, String>,
    run_anchors: std::collections::HashMap<String, (usize, String)>,
    run_task: Option<V>,
    opening: Option<Receiver<Result<delivery::Loaded, String>>>,
    runtime: Option<Server>,
    watcher: Option<Watch>,
    inbox: approvals::Inbox,
    checking: Option<Receiver<(RuntimeChange, bool)>>,
    started: bool,
    failed: bool,
    install_after_connect: bool,
    #[cfg(test)]
    fixture: bool,
    current: &'static str,
    query: String,
    category: usize,
    items: Vec<V>,
    error: String,
    edit: Option<editor::Editor>,
    pending: Option<Action>,
    detail: Option<(&'static str, V)>,
    busy: Option<Receiver<Result<V, String>>>,
    op: &'static str,
    root: PathBuf,
    exe: PathBuf,
}
#[derive(Default)]
pub(crate) struct Action {
    verb: &'static str,
    item: V,
    data: V,
}
fn action(verb: &'static str, item: &V) -> Action {
    Action {
        verb,
        item: item.clone(),
        data: V::Null,
    }
}
fn mcp(exe: &Path, cwd: &Path, action: &Action, l: Lang) -> Result<V, String> {
    let fail = || l.t("mcp_error").to_owned();
    let execute = |args: &[&str]| -> Result<String, String> {
        let out = engine::codewhale_command(exe)
            .current_dir(cwd)
            .args(["--no-project-config", "mcp"])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|_| fail())?;
        if !out.status.success() {
            return Err(fail());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let list = || -> Result<V, String> {
        let mut list =
            serde_json::from_str::<Vec<V>>(&execute(&["list", "--json"])?).map_err(|_| fail())?;
        // Never show stdio arguments, URL credentials, query strings or paths containing tokens.
        for row in &mut list {
            let target = val(row, "target");
            let public = if let Some((scheme, rest)) = target
                .split_once("://")
                .filter(|(s, _)| matches!(*s, "http" | "https"))
            {
                let host = rest
                    .split(['/', '?', '#'])
                    .next()
                    .unwrap_or_default()
                    .rsplit('@')
                    .next()
                    .unwrap_or_default();
                format!("{scheme}://{host}")
            } else {
                "stdio".to_string()
            };
            row["target"] = public.into();
        }
        Ok(V::Array(list))
    };
    if action.verb == "load" {
        return list();
    }
    let name = val(&action.item, "name");
    segment(name).map_err(|_| fail())?;
    let existing = list()?;
    if action.verb == "mcp_add" {
        if rows(&existing)
            .iter()
            .any(|r| val(r, "name").eq_ignore_ascii_case(name))
        {
            return Err(l.t("manage_duplicate").into());
        }
        let data = &action.data;
        let mut args = vec!["add".to_owned(), name.to_owned()];
        let target = val(data, "target").trim();
        match val(data, "transport") {
            "stdio" => {
                args.push(format!("--command={target}"));
                for arg in val(data, "args").lines().filter(|s| !s.is_empty()) {
                    args.push(format!("--arg={arg}"));
                }
            }
            transport => {
                args.push(format!("--url={target}"));
                if transport == "sse" {
                    args.push("--transport=sse".into());
                }
                let key = val(data, "env").trim();
                if !key.is_empty() {
                    args.push(format!("--bearer-token-env-var={key}"));
                }
            }
        }
        execute(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    } else {
        if !rows(&existing).iter().any(|r| val(r, "name") == name) {
            return Err(fail());
        }
        let op = match action.verb {
            "manage_on" => "enable",
            "manage_off" => "disable",
            "delete_now" => "remove",
            "mcp_check" => {
                execute(&["connect", name])?;
                return Ok(V::Null);
            }
            "mcp_tools" => {
                return serde_json::from_str(&execute(&["tools", name, "--json"])?)
                    .map_err(|_| fail());
            }
            "mcp_login" => "login",
            "mcp_logout" => "logout",
            _ => return Err(fail()),
        };
        execute(&[op, name])?;
    }
    list()
}

fn manage(api: &Api, page: &str, a: &Action, l: Lang) -> Result<V, String> {
    let skill = page == SKILLS;
    let service = if skill { "skills" } else { "automations" };
    let request = |method, path: &str, body: V| api.request(method, path, &body, l);
    match a.verb {
        "load" => {}
        "skill_install" => {
            request("POST", "skills/install", a.data.clone())?;
        }
        "task_add" => {
            delivery::save(api, a, l)?;
        }
        op => {
            let id = segment(val(&a.item, if skill { "name" } else { "id" }))
                .map_err(|_| l.t("runtime_error"))?;
            let base = format!("{service}/{id}");
            let rev = a.item["revision"]
                .as_u64()
                .map(|n| format!("?expected_revision={n}"))
                .unwrap_or_default();
            match op {
                "manage_on" | "manage_off" if skill => {
                    request("POST", &base, json!({"enabled":op=="manage_on"}))?;
                }
                "skill_read" => return request("GET", &base, V::Null),
                "skill_audit" => return request("GET", &format!("{base}/audit"), V::Null),
                "skill_update" => {
                    let body = if let Some(scope) = a.item["managed_scope"].as_str() {
                        json!({"scope":scope})
                    } else {
                        json!({})
                    };
                    request("POST", &format!("{base}/update"), body)?;
                }
                "task_runs" => return delivery::runs(api, &id, &a.item, l),
                "task_catch_up" | "task_skip_slot" => policy::resolve(api, a, l)?,
                "task_retry" => {
                    let runs = request("GET", &format!("{base}/runs?limit=30"), V::Null)?;
                    if !runs.is_array() || rows(&runs).iter().any(approvals::active) {
                        return Err(l.t("task_busy").into());
                    }
                    request("POST", &format!("{base}/run{rev}"), json!({}))?;
                }
                "task_edit" => {
                    delivery::save(api, a, l)?;
                }
                "delete_now" => {
                    let path = match a.item["managed_scope"].as_str() {
                        Some("global") if skill => format!("{base}?scope=global"),
                        Some("project") if skill => format!("{base}?scope=project"),
                        _ => base,
                    };
                    request("DELETE", &path, V::Null)?;
                }
                "manage_on" | "manage_off" | "task_run" | "task_adopt" => {
                    let verb = match op {
                        "manage_on" => "resume",
                        "manage_off" => "pause",
                        "task_adopt" => "adopt",
                        _ => "run",
                    };
                    request("POST", &format!("{base}/{verb}{rev}"), json!({}))?;
                }
                _ => return Err(l.t("runtime_error").into()),
            }
        }
    }
    if skill {
        Ok(request("GET", service, V::Null)?["skills"].clone())
    } else {
        if a.verb != "load" {
            api.reload_tasks();
        }
        delivery::list(api, l)
    }
}

// The scheduler belongs to the service. Only project skills are tied
// to its startup workspace, never the availability of the connection.
fn managed(api: &Api, page: &str, a: &Action, cwd: &Path, l: Lang) -> Result<V, String> {
    if page != SKILLS {
        return manage(api, page, a, l);
    }
    let same = history::identity(cwd) == history::identity(&api.root);
    if a.item["local_scope"].is_string()
        || (!same && (a.data["scope"] == "project" || a.item["managed_scope"] == "project"))
    {
        return Err(l.t("review_workspace").into());
    }
    let data = manage(api, page, a, l)?;
    if !data.is_array() {
        return Ok(data);
    }
    Ok(local::inventory(
        data,
        cwd,
        &api.root,
        history::home().as_deref(),
    ))
}
impl Center {
    fn start(&mut self, s: &state::Store, root: &Path, wake: cpui::Waker) {
        self.started = true;
        self.failed = false;
        self.watcher = None;
        self.inbox = Default::default();
        self.feed.clear();
        self.jobs = Default::default();
        self.runtime = None;
        self.error.clear();
        match Server::start(
            &s.exe,
            root,
            wake,
            self.profile.clone(),
            s.max_output_tokens,
        ) {
            Ok(s) => self.runtime = Some(s),
            Err(_) => {
                self.failed = true;
                self.error = s.lang.t("runtime_error").into();
            }
        }
    }
    fn load(&mut self, page: &'static str, s: &state::Store, wake: cpui::Waker) {
        self.current = page;
        self.root = s.cwd.clone();
        self.exe = s.exe.clone();
        self.items.clear();
        self.install_after_connect = false;
        self.query.clear();
        self.category = 0;
        self.detail = None;
        self.pending = None;
        self.edit = None;
        self.run_task = None;
        self.error.clear();
        self.busy = None;
        if page == MCP || page == SKILLS || self.ready() {
            self.dispatch(action("load", &V::Null), wake, s.lang);
        }
    }
    fn ready(&self) -> bool {
        #[cfg(test)]
        if self.fixture {
            return true;
        }
        self.api().is_some()
    }
    fn api(&self) -> Option<&Api> {
        self.runtime
            .as_ref()
            .filter(|r| r.exe == self.exe)?
            .api
            .as_ref()
    }
    fn dispatch(&mut self, a: Action, wake: cpui::Waker, l: Lang) {
        let (tx, rx) = mpsc::channel();
        self.busy = Some(rx);
        self.error.clear();
        self.op = a.verb;
        self.run_task = (a.verb == "task_runs").then(|| a.item.clone());
        let (page, exe, root) = (self.current, self.exe.clone(), self.root.clone());
        let api = self.api().cloned();
        thread::spawn(move || {
            let result = if page == MCP {
                mcp(&exe, &root, &a, l)
            } else if page == SKILLS && a.verb == "skill_read" && a.item["local_scope"].is_string()
            {
                local::detail(&root, history::home().as_deref(), &a.item, l)
            } else if let Some(api) = api {
                managed(&api, page, &a, &root, l)
            } else if page == SKILLS && a.verb == "load" {
                Ok(local::catalog(&root, history::home().as_deref()))
            } else {
                Err(l.t("runtime_error").into())
            };
            let _ = tx.send(result);
            wake.wake();
        });
    }
    pub fn finish(&mut self, l: Lang) -> Option<&'static str> {
        let result = match self.busy.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err(l.t("runtime_error").into()),
        };
        self.busy = None;
        match result {
            Ok(data)
                if matches!(
                    self.op,
                    "skill_read" | "skill_audit" | "task_runs" | "mcp_tools"
                ) =>
            {
                self.detail = Some((self.op, data))
            }
            Ok(_) if self.op == "mcp_check" => return Some(l.t("mcp_ok")),
            Ok(data) => {
                self.items = rows(&data).to_vec();
                if self.op == "load"
                    && self.current == SKILLS
                    && self.ready()
                    && std::mem::take(&mut self.install_after_connect)
                {
                    self.edit = Some(editor::Editor::new(SKILLS, V::Null));
                } else if self.op != "load" {
                    self.edit = None;
                }
                if self.op != "load" {
                    return Some(l.t(
                        if matches!(self.op, "task_run" | "task_retry" | "task_catch_up") {
                            "task_started"
                        } else {
                            "saved"
                        },
                    ));
                }
            }
            Err(err) => self.error = err,
        }
        None
    }
}

impl Deck {
    pub(crate) fn chat_connection(&self) -> Option<runtime::Connection> {
        let server = self.center.runtime.as_ref()?;
        (server.exe == self.data.exe).then(|| server.connection.clone())
    }
    pub(crate) fn chat_api(&self) -> Option<Api> {
        let server = self.center.runtime.as_ref()?;
        (server.exe == self.data.exe)
            .then(|| server.api.clone())
            .flatten()
    }
    pub fn runtime_status(&self) -> (&'static str, Option<&Path>) {
        match &self.center.runtime {
            Some(r) if r.api.is_some() => ("runtime_connected", Some(&r.root)),
            Some(r) => ("runtime_connecting", Some(&r.root)),
            None if self.center.failed => ("runtime_failed", None),
            None => ("runtime_idle", None),
        }
    }
    pub fn runtime_root(&self) -> &Path {
        self.data
            .runtime_workspace
            .as_deref()
            .filter(|p| p.is_dir() && !self.workspaces.temporary(p))
            .or_else(|| {
                (!self.workspaces.temporary(&self.data.cwd) && self.data.cwd.is_dir())
                    .then_some(self.data.cwd.as_path())
            })
            .or_else(|| {
                self.workspaces
                    .previous
                    .is_dir()
                    .then_some(self.workspaces.previous.as_path())
            })
            .unwrap_or_else(|| self.file.as_deref().unwrap_or(&self.data.cwd))
    }
    pub fn start_runtime(&mut self, wake: cpui::Waker) {
        if self.desktop.exiting || self.center.runtime.is_some() {
            return;
        }
        self.center.profile = self.file.clone();
        let root = self.runtime_root().to_owned();
        self.center.start(&self.data, &root, wake);
        if self.center.failed {
            self.notice = self.data.lang.t("runtime_start_error").into();
        }
    }
    pub(crate) fn output_changed(&mut self) {
        if let Some(server) = self.center.runtime.as_mut() {
            server.output_pending = true;
        }
    }
    pub(crate) fn output_pending(&self) -> bool {
        self.center
            .runtime
            .as_ref()
            .is_some_and(|s| s.output_pending)
    }
    pub(crate) fn can_restart_for_output(&self) -> bool {
        self.output_pending() && self.chat_api().is_some() && self.can_replace_runtime()
    }
    pub(crate) fn schedules_busy(&self) -> bool {
        self.center.inbox.busy()
            || self.center.feed.iter().any(|task| task.running)
            || (self.center.busy.is_some()
                && matches!(self.center.op, "task_run" | "task_retry" | "task_catch_up"))
    }
    pub(crate) fn can_replace_runtime(&self) -> bool {
        !self.any_running()
            && self.center.busy.is_none()
            && self.center.opening.is_none()
            && !self.schedules_busy()
            && self.center.checking.is_none()
            && !self.desktop.exiting
    }
    pub(crate) fn restart_for_output(&mut self, wake: cpui::Waker) {
        if !self.can_restart_for_output() {
            return;
        }
        let root = self.center.runtime.as_ref().unwrap().root.clone();
        self.center.start(&self.data, &root, wake);
        if self.center.failed {
            self.notice = self.data.lang.t("runtime_start_error").into();
        }
    }
    pub fn set_runtime_auto(&mut self, on: bool, root: Option<PathBuf>) {
        let old = (
            self.data.runtime_autostart,
            self.data.runtime_workspace.take(),
        );
        self.data.runtime_autostart = on;
        self.data.runtime_workspace = root;
        if !self.save_preferences() {
            (self.data.runtime_autostart, self.data.runtime_workspace) = old;
        }
    }
    pub fn manage_tick(&mut self, wake: cpui::Waker) {
        if self.desktop.exiting {
            return;
        }
        if self.center.profile.is_none() {
            self.center.profile = self.file.clone();
        }
        self.finish_schedule_open();
        self.finish_runtime_check(wake.clone());
        self.restore_durations(&wake);
        // Only try once per launch. Switching chats, an explicit stop or a
        // failed startup must never repeatedly restart the scheduler.
        if !self.center.started && self.file.is_some() {
            self.center.started = true;
            if self.data.runtime_autostart
                && (self.data.agents.default.native() || self.data.exe.is_file())
            {
                self.start_runtime(wake.clone());
            }
        }
        let l = self.data.lang;
        let c = &mut self.center;
        c.inbox.finish(l);
        let event = c
            .runtime
            .as_ref()
            .and_then(|s| s.events.try_recv().ok())
            .or_else(|| c.watcher.as_ref()?.events.try_recv().ok());
        match event {
            Some(Event::Failed) => {
                c.watcher = None;
                c.inbox = Default::default();
                c.feed.clear();
                c.jobs = Default::default();
                c.runtime = None;
                c.failed = true;
                c.install_after_connect = false;
                if c.current == SKILLS {
                    c.items.clear();
                    c.edit = None;
                    c.pending = None;
                    c.dispatch(action("load", &V::Null), wake, l);
                }
                c.error = l.t("runtime_error").into();
                self.notice = l.t("runtime_start_error").into();
            }
            Some(Event::Ready(api)) => {
                c.timing = Default::default();
                self.workspaces.connected(api.clone());
                c.watcher = Some(Watch::new(api.clone(), wake.clone()));
                c.runtime.as_mut().unwrap().api = Some(api);
                if matches!(c.current, SKILLS | TASKS) && c.ready() {
                    c.dispatch(action("load", &V::Null), wake, l);
                }
            }
            Some(Event::Snapshot(list, feed, requests, done)) => {
                let changed = c.feed != feed || c.inbox.requests != requests;
                let notices = c.inbox.sync(requests);
                c.feed = feed;
                if c.current == TASKS && c.ready() && c.busy.is_none() {
                    c.items = rows(&list).to_vec();
                    if changed
                        && self.hub.page == TASKS
                        && c.detail.as_ref().is_some_and(|d| d.0 == "task_runs")
                        && let Some(item) = c.run_task.clone()
                    {
                        c.dispatch(action("task_runs", &item), wake, l);
                    }
                }
                for notice in notices {
                    self.notify_complete(notice);
                }
                for (notice, loaded) in done {
                    if let Some(loaded) = loaded {
                        self.accept_schedule(loaded, false);
                    }
                    self.notify_complete(notice);
                }
            }
            _ => {}
        }
    }
}

pub(crate) enum RuntimeChange {
    Restart,
    Stop,
    Replace(PathBuf),
    Quit,
}

impl Deck {
    pub(crate) fn check_runtime(&mut self, action: RuntimeChange, wake: cpui::Waker) {
        if self.center.checking.is_some() {
            return;
        }
        let api = self.chat_api();
        let started = self.center.runtime.is_some();
        let (tx, rx) = mpsc::channel();
        self.center.checking = Some(rx);
        thread::spawn(move || {
            let idle = api.map_or(!started, |api| api.scheduler_idle());
            let _ = tx.send((action, idle));
            wake.wake();
        });
    }
    fn finish_runtime_check(&mut self, wake: cpui::Waker) {
        let Some(rx) = self.center.checking.as_ref() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        self.center.checking = None;
        let l = self.data.lang;
        if let Some((RuntimeChange::Quit, idle)) = result {
            self.finish_quit_check(idle && !self.schedules_busy());
            return;
        }
        if !self.can_replace_runtime() || !matches!(result, Some((_, true))) {
            self.notice = l.t("task_busy").into();
            return;
        }
        match result {
            Some((RuntimeChange::Replace(path), _)) => {
                let old = std::mem::replace(&mut self.data.exe, path);
                if self.save_preferences() {
                    self.hub = Default::default();
                    if self.agent().native() {
                        self.mode_override = None;
                        self.data.model.clear();
                    }
                    self.center = Default::default();
                    self.probe();
                    if self.data.runtime_autostart {
                        self.start_runtime(wake);
                    }
                    self.notice = l.t("prefs_applied").into();
                } else {
                    self.data.exe = old;
                }
            }
            Some((RuntimeChange::Restart, _)) => self.restart_for_output(wake),
            Some((RuntimeChange::Stop, _)) => {
                let c = &mut self.center;
                c.watcher = None;
                c.runtime = None;
                c.inbox = Default::default();
                c.feed.clear();
                c.items.clear();
                if c.current == SKILLS {
                    c.dispatch(action("load", &V::Null), wake, l);
                }
                c.started = true;
                c.failed = false;
                self.set_runtime_auto(false, None);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
