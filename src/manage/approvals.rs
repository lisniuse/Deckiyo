//! Only single-use approvals linked to live scheduled turns belong in this inbox.
use super::*;
use std::collections::HashSet;

pub(super) fn active(run: &V) -> bool {
    matches!(
        val(run, "status"),
        "running" | "queued" | "pending" | "in_progress"
    )
}

pub(super) fn local(at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| at.to_owned())
}
fn duration(start: &str, end: &str, l: Lang) -> Option<String> {
    let start = chrono::DateTime::parse_from_rfc3339(start).ok()?;
    let end = if end.is_empty() {
        chrono::Utc::now().fixed_offset()
    } else {
        chrono::DateTime::parse_from_rfc3339(end).ok()?
    };
    let ms = (end - start).num_milliseconds().try_into().ok()?;
    Some(activity::duration_text(ms, l))
}

#[derive(Clone, PartialEq)]
pub(crate) struct Request {
    id: String,
    thread: String,
    turn: String,
    pub(super) task: String,
    name: String,
    tool: String,
    description: String,
    input: String,
    since: String,
    workspace: String,
}
impl Request {
    fn parse(task: &V, run: &V, req: &V, record: &V) -> Option<Self> {
        if !active(run) || req["turn_id"] != run["turn_id"] || val(req, "turn_id").is_empty() {
            return None;
        }
        let id = val(req, "id");
        let thread = val(run, "thread_id");
        if id.is_empty() || thread.is_empty() || val(req, "tool_name").is_empty() {
            return None;
        }
        let tool = val(req, "tool_name");
        let start = rows(&record["tool_calls"])
            .iter()
            .rev()
            .find(|t| {
                t["status"] == "running"
                    && t["name"] == tool
                    && (t["id"] == req["tool_call_id"] || req["tool_call_id"].is_null())
            })
            .and_then(|t| t["started_at"].as_str())
            .unwrap_or_else(|| val(run, "started_at"));
        let input = if req["input"].is_null() {
            String::new()
        } else {
            serde_json::to_string_pretty(&req["input"]).unwrap_or_default()
        };
        Some(Self {
            id: id.into(),
            thread: thread.into(),
            turn: val(run, "turn_id").into(),
            task: val(task, "id").into(),
            name: val(task, "name").into(),
            tool: tool.into(),
            description: req["summary"]
                .as_str()
                .unwrap_or_else(|| val(req, "description"))
                .into(),
            input,
            since: start.into(),
            workspace: task["cwds"][0].as_str().unwrap_or_default().into(),
        })
    }
    pub(super) fn decide(&self, api: &Api, allow: bool, l: Lang) -> Result<(), String> {
        let invalid = || l.t("task_expired").to_owned();
        let thread = segment(&self.thread).map_err(|_| invalid())?;
        let id = segment(&self.id).map_err(|_| invalid())?;
        let snap = api.request("GET", &format!("threads/{thread}"), &V::Null, l)?;
        if !rows(&snap["pending_approvals"])
            .iter()
            .any(|p| p["id"] == self.id && p["turn_id"] == self.turn && p["tool_name"] == self.tool)
        {
            return Err(invalid());
        }
        api.request(
            "POST",
            &format!("approvals/{id}"),
            &json!({"decision":if allow{"allow"}else{"deny"},"remember":false}),
            l,
        )?;
        Ok(())
    }
}

pub(super) fn collect(api: &Api, task: &V, runs: &V) -> Result<Vec<Request>, String> {
    let mut out = Vec::new();
    for run in rows(runs).iter().filter(|r| active(r)) {
        let mut linked = run.clone();
        if val(run, "thread_id").is_empty() || val(run, "turn_id").is_empty() {
            let Ok(id) = segment(val(run, "task_id")) else {
                continue;
            };
            let record = api.request("GET", &format!("tasks/{id}"), &V::Null, Lang::En)?;
            linked["turn_id"] = record["turn_id"].clone();
            linked["thread_id"] = record["thread_id"].clone();
        }
        let Ok(thread) = segment(val(&linked, "thread_id")) else {
            continue;
        };
        let snap = api.request("GET", &format!("threads/{thread}"), &V::Null, Lang::En)?;
        let pending = rows(&snap["pending_approvals"]);
        if pending.is_empty() {
            continue;
        }
        let record = segment(val(run, "task_id"))
            .ok()
            .and_then(|id| {
                api.request("GET", &format!("tasks/{id}"), &V::Null, Lang::En)
                    .ok()
            })
            .unwrap_or_default();
        out.extend(
            pending
                .iter()
                .filter_map(|req| Request::parse(task, &linked, req, &record)),
        );
    }
    Ok(out)
}

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) requests: Vec<Request>,
    announced: HashSet<String>,
    selection: String,
    pub(super) open: bool,
    pending: Option<Receiver<(String, Result<(), String>)>>,
    error: String,
}
impl Inbox {
    pub(super) fn sync(&mut self, requests: Vec<Request>) -> Vec<crate::notifications::Completion> {
        let mut notices = Vec::new();
        self.announced
            .retain(|id| requests.iter().any(|r| r.id == *id));
        for item in &requests {
            if self.announced.insert(item.id.clone()) {
                notices.push(crate::notifications::Completion::approval(&item.name));
                self.open = true;
            }
        }
        self.requests = requests;
        if self.requests.is_empty() {
            self.open = false;
            self.selection.clear();
            self.error.clear();
        }
        notices
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some() || !self.requests.is_empty()
    }
    pub(super) fn finish(&mut self, l: Lang) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((id, Ok(()))) => {
                    self.requests.retain(|r| r.id != id);
                    self.error.clear();
                }
                Ok((_, Err(e))) => {
                    self.error = e;
                    self.open = true;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => self.error = l.t("runtime_error").into(),
            }
            self.pending = None;
        }
    }
    pub(super) fn for_turn(&self, run: &V) -> Option<&str> {
        self.requests
            .iter()
            .find(|a| run["turn_id"] == a.turn && run["thread_id"] == a.thread)
            .map(|a| a.since.as_str())
    }
}
const DIALOG: &str = "scheduled-approval";
impl Deck {
    pub(crate) fn approval_count(&self) -> usize {
        self.center.inbox.requests.len()
    }
    pub(crate) fn show_task_requests(&mut self) {
        self.center.inbox.open = true;
    }
    pub(crate) fn task_alerts(&mut self, ui: &mut Ui<'_>) {
        let n = self.center.inbox.requests.len();
        if n == 0 {
            return;
        }
        let l = self.data.lang;
        if ui
            .button(format!("{} · {n}", l.t("task_waiting")))
            .small()
            .icon(I::Shield)
            .outline()
            .clicked()
        {
            self.show_task_requests();
        }
    }
    pub(crate) fn approval_dialog(&mut self, ui: &mut Ui<'_>, blocked: bool) {
        let l = self.data.lang;
        let api = self.chat_api();
        let inbox = &mut self.center.inbox;
        if inbox.requests.is_empty() {
            if ui.is_dialog_open(DIALOG) {
                ui.close_dialog(DIALOG);
            }
            return;
        }
        if inbox.open && !blocked && !self.desktop.hidden && self.notifications.focused {
            ui.open_dialog(DIALOG);
            inbox.open = false;
        }
        if !ui.is_dialog_open(DIALOG) {
            return;
        }
        let pos = inbox
            .requests
            .iter()
            .position(|r| r.id == inbox.selection)
            .unwrap_or(0);
        let r = &inbox.requests[pos];
        let mut choice = None;
        let busy = inbox.pending.is_some();
        let t = ui.theme();
        ui.dialog(DIALOG)
            .title(l.t("task_approval_title"))
            .children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(&r.name).font_semibold().w_fill().truncate();
                    if inbox.requests.len() > 1 {
                        ui.text(format!("{}/{}", pos + 1, inbox.requests.len()))
                            .muted();
                        if ui
                            .button(l.t("task_review_next"))
                            .small()
                            .outline()
                            .disabled(busy)
                            .clicked()
                        {
                            inbox.selection =
                                inbox.requests[(pos + 1) % inbox.requests.len()].id.clone();
                        }
                    }
                });
                ui.text(&r.workspace)
                    .muted()
                    .truncate()
                    .w_fill()
                    .text_size(12)
                    .tooltip(&r.workspace);
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.icon(I::Shield).size(16).text_color(t.warning);
                    ui.text(&r.tool).mono().w_fill().truncate();
                    if let Some(time) = duration(&r.since, "", l) {
                        ui.text(l.t("task_wait_estimate").replace("{time}", &time))
                            .muted()
                            .text_size(12);
                    }
                });
                ui.key(&r.id, |ui| {
                    ui.scroll()
                        .w_fill()
                        .h(142)
                        .p(10)
                        .gap(6)
                        .rounded(8)
                        .bg(t.muted)
                        .children(|ui| {
                            ui.text(&r.description).w_fill().selectable().text_size(13);
                            if !r.input.is_empty() {
                                ui.text(&r.input).mono().w_fill().selectable().text_size(12);
                            }
                        });
                });
                ui.text(l.t("task_once_note"))
                    .muted()
                    .text_size(12)
                    .w_fill();
                if !inbox.error.is_empty() {
                    ui.text(&inbox.error)
                        .text_color(t.danger)
                        .w_fill()
                        .line_clamp(2);
                }
                ui.row().w_fill().gap(8).children(|ui| {
                    if ui.button(l.t("task_later")).ghost().clicked() {
                        ui.close_dialog(DIALOG);
                    }
                    ui.spacer();
                    if busy {
                        ui.spinner().size(15);
                    }
                    if ui
                        .button(l.t("task_deny_once"))
                        .outline()
                        .disabled(busy)
                        .clicked()
                    {
                        choice = Some(false);
                    }
                    if ui
                        .button(l.t("task_allow_once"))
                        .primary()
                        .disabled(busy)
                        .clicked()
                    {
                        choice = Some(true);
                    }
                });
                ui.request_repaint_after(Duration::from_secs(1));
            });
        if let (Some(allow), Some(api)) = (choice, api) {
            let r = r.clone();
            let (tx, rx) = mpsc::channel();
            inbox.pending = Some(rx);
            inbox.error.clear();
            let wake = ui.waker();
            thread::spawn(move || {
                let result = r.decide(&api, allow, l);
                let _ = tx.send((r.id, result));
                api.reload_tasks();
                wake.wake();
            });
        }
    }
}

pub(super) fn annotate(api: &Api, run: &mut V, l: Lang) {
    if !val(run, "error").contains("Interrupted by process restart") {
        return;
    }
    let Ok(id) = segment(val(run, "task_id")) else {
        return;
    };
    let Ok(record) = api.request("GET", &format!("tasks/{id}"), &V::Null, l) else {
        return;
    };
    let waiting = rows(&record["timeline"])
        .iter()
        .rev()
        .find(|e| e["kind"] != "recovered")
        .is_some_and(|e| {
            e["kind"] == "status" && val(e, "summary").contains("waiting for tool approval")
        });
    if waiting && let Some(tool) = rows(&record["tool_calls"]).last() {
        run["_wait_since"] = tool["started_at"].clone();
        run["_wait_tool"] = tool["name"].clone();
    }
}

pub(super) fn timing(ui: &mut Ui<'_>, run: &V, since: Option<&str>, l: Lang) {
    let t = ui.theme();
    let end = val(run, "ended_at");
    let waiting = since.or_else(|| run["_wait_since"].as_str());
    let mut info = vec![];
    if (!end.is_empty() || active(run))
        && let Some(total) = duration(val(run, "started_at"), end, l)
    {
        info.push(l.t("turn_duration").replace("{time}", &total));
    }
    if (!end.is_empty() || active(run))
        && let Some(start) = waiting
        && let Some(wait) = duration(start, end, l)
    {
        info.push(l.t("task_wait_estimate").replace("{time}", &wait));
    }
    if !info.is_empty() {
        ui.text(info.join("    /    "))
            .text_size(12)
            .muted()
            .w_fill();
    }
    if active(run) {
        ui.request_repaint_after(Duration::from_secs(1));
    }
    if let Some(e) = run["error"].as_str() {
        let message = if let Some(name) = run["_wait_tool"].as_str() {
            l.t("task_approval_restart").replace("{tool}", name)
        } else if e.contains("Interrupted by process restart") {
            l.t("task_restart").into()
        } else {
            e.to_owned()
        };
        ui.text(message)
            .w_fill()
            .text_color(t.danger)
            .selectable()
            .tooltip(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_control, preview};
    #[test]
    fn only_live_linked_approvals_notify_once_and_guard_exit() {
        let task = json!({"name":"每日项目简报","id":"task-1","cwds":["Deckiyo"]});
        let run = json!({"thread_id":"thr_a","turn_id":"turn_a","status":"running"});
        let mut req = json!({"tool_name":"code_execution","id":"approval_1","turn_id":"turn_b","description":"生成项目简报","input":{"code":"print(42)"}});
        assert!(Request::parse(&task, &run, &req, &V::Null).is_none());
        req["turn_id"] = "turn_a".into();
        let mut done = run.clone();
        done["status"] = "failed".into();
        assert!(Request::parse(&task, &done, &req, &V::Null).is_none());
        let approval = Request::parse(&task, &run, &req, &V::Null).unwrap();
        let mut app = Deck::new();
        app.data.lang = Lang::Zh;
        app.data.cwd = "Deckiyo".into();
        app.version = "0.10.5".into();
        app.data.close_action = crate::tray::CloseAction::Exit;
        assert_eq!(app.center.inbox.sync(vec![approval.clone()]).len(), 1);
        assert!(app.center.inbox.sync(vec![approval]).is_empty());
        assert!(!app.can_replace_runtime());
        assert!(!app.request_window_close());
        assert!(!app.desktop.exiting);
        let mut skin = theme(false);
        skin.motion = 0.;
        let mut ctx = cpui::Context::new(skin);
        let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
        app.center.inbox.open = false;
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "quitguard");
        click_control(&mut ctx, &mut canvas, &mut app, "cancel");
        app.show_task_requests();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "approvalcard");
        click_control(&mut ctx, &mut canvas, &mut app, "task_later");
        assert!(app.schedules_busy());
        app.center.inbox.sync(vec![]);
        assert!(app.can_replace_runtime());
    }
    #[test]
    fn welcome_art() {
        for dark in [false, true] {
            let mut app = Deck::new();
            app.data.lang = Lang::Zh;
            app.data.cwd = "Deckiyo".into();
            app.data.dark = dark;
            app.version = "0.10.5".into();
            let mut skin = theme(dark);
            skin.motion = 0.;
            let mut ctx = cpui::Context::new(skin);
            let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, if dark { "decknight" } else { "deckday" });
        }
    }
}
