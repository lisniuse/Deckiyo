use super::*;
use crate::activity::{Status, duration_text};
use std::collections::BTreeSet;
#[derive(Default)]
pub(super) struct Filters {
    filter: usize,
    search: String,
    folders: BTreeSet<PathBuf>,
    chats: BTreeSet<u64>,
    completed: BTreeSet<u64>,
    more: usize,
    notices: usize,
    pub(super) confirm: Option<(u64, usize, usize, String)>,
}
fn toggle<T: Ord>(set: &mut BTreeSet<T>, key: T) {
    if !set.remove(&key) {
        set.insert(key);
    }
}
pub(crate) fn waiting(c: &Chat) -> bool {
    c.live
        .run
        .as_ref()
        .is_some_and(|r| !r.job.stopping() && r.questions.iter().any(|q| !q.sending))
        || c.live.flow.failed.is_some()
        || c.live.flow.paused && !c.live.flow.queue.is_empty()
}
pub(crate) fn failed(c: &Chat) -> bool {
    c.live.run.is_none()
        && c.turns.last().is_some_and(|t| {
            !t.error.is_empty() && !t.trace.dismissed && !crate::conversation::cancelled(t)
        })
}
pub(crate) fn attention(c: &Chat) -> bool {
    waiting(c) || failed(c)
}
pub(crate) fn task(tool: &Tool) -> bool {
    tool.background_id()
        .is_some_and(|id| !id.starts_with("runtime:"))
        || ["task", "agent", "spawn_agent", "spawnagent", "delegate"]
            .iter()
            .any(|name| tool.name.eq_ignore_ascii_case(name))
}
pub(crate) fn child_model(tool: &Tool) -> Option<String> {
    let data: V = serde_json::from_str(&tool.input).ok()?;
    data.get("model")
        .and_then(V::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| crate::short(s, 64))
}
pub(crate) fn name(tool: &Tool, l: Lang) -> String {
    if task(tool)
        && !tool.input.is_empty()
        && let Ok(obj) = serde_json::from_str::<V>(&tool.input)
    {
        for key in ["description", "title", "task", "prompt", "message", "name"] {
            if let Some(title) = obj[key]
                .as_str()
                .and_then(|s| s.lines().next())
                .filter(|s| !s.is_empty())
            {
                return crate::short(title, 100);
            }
        }
    }
    match tool.background_id() {
        Some("runtime:wait" | "runtime:todo") => tool.background_title(l),
        _ if !tool.target.is_empty() => tool.target.clone(),
        Some(id) if id.starts_with("agent:") => {
            format!("{} {}", l.t("bg_agent"), id.trim_start_matches("agent:"))
        }
        Some(id) => id.to_owned(),
        None => tool.name.clone(),
    }
}
type Task = (usize, usize);
struct Group<'a> {
    chat: &'a Chat,
    rows: Vec<Task>,
    done: Vec<Task>,
}
impl Group<'_> {
    fn priority(&self) -> u8 {
        self.rows.first().map_or(3, |&(i, j)| {
            match self.chat.turns[i].activity.tools[j].status {
                Status::Running => 0,
                Status::Failed | Status::Denied => 1,
                _ => 2,
            }
        })
    }
    fn count(&self) -> usize {
        self.rows.len() + self.done.len()
    }
}
fn groups<'a>(chats: &'a [Chat], f: &Filters, l: Lang) -> BTreeMap<&'a Path, Vec<Group<'a>>> {
    let mut groups = BTreeMap::<&Path, Vec<Group<'a>>>::new();
    let q = f.search.trim().to_lowercase();
    for c in chats {
        let all = q.is_empty()
            || c.title.to_lowercase().contains(&q)
            || c.cwd.to_string_lossy().to_lowercase().contains(&q)
            || c.agent.name().to_lowercase().contains(&q);
        let mut g = Group {
            chat: c,
            rows: vec![],
            done: vec![],
        };
        for (i, t) in c
            .turns
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, t)| !t.trace.inherited)
        {
            for (j, tool) in t
                .activity
                .tools
                .iter()
                .enumerate()
                .filter(|(_, tool)| task(tool))
            {
                let include = match f.filter {
                    1 => tool.status == Status::Running,
                    2 => matches!(tool.status, Status::Denied | Status::Failed),
                    3 => tool.status == Status::Success,
                    _ => true,
                };
                if !include
                    || !all
                        && !name(tool, l).to_lowercase().contains(&q)
                        && !tool.id.to_lowercase().contains(&q)
                {
                    continue;
                }
                if tool.status == Status::Success && f.filter == 0 && q.is_empty() {
                    g.done.push((i, j))
                } else {
                    g.rows.push((i, j))
                }
            }
        }
        if g.count() == 0 {
            continue;
        }
        g.rows
            .sort_by_key(|&(i, j)| match c.turns[i].activity.tools[j].status {
                Status::Running => 0,
                Status::Denied | Status::Failed => 1,
                _ => 2,
            });
        groups.entry(&c.cwd).or_default().push(g);
    }
    for items in groups.values_mut() {
        items.sort_by_key(Group::priority);
    }
    groups
}
fn fold(
    ui: &mut Ui<'_>,
    label: &str,
    open: bool,
    count: usize,
    body: impl FnOnce(&mut Ui<'_>),
) -> bool {
    view::list_row(ui, label, false, |ui| {
        let t = ui.theme();
        ui.icon(if open {
            I::ChevronDown
        } else {
            I::ChevronRight
        })
        .size(14)
        .text_color(t.muted_foreground);
        body(ui);
        ui.text(count.to_string()).muted().text_size(12);
    })
}
fn task_row(ui: &mut Ui<'_>, c: &Chat, idx: Task, l: Lang) -> bool {
    let call = &c.turns[idx.0].activity.tools[idx.1];
    let name = name(call, l);
    let label = format!(
        "{} · {name} · {}",
        c.title,
        l.t(parts::status_key(call.status))
    );
    ui.key((c.live.id, idx), |ui| {
        view::list_row(ui, &label, false, |ui| {
            let tint = ui.theme().muted_foreground;
            ui.icon(
                if call
                    .background_id()
                    .is_some_and(|id| !id.starts_with("agent:"))
                {
                    I::Terminal
                } else {
                    I::SplitView
                },
            )
            .size(14)
            .text_color(tint);
            ui.text(name).w_fill().text_size(13).truncate();
            if let Some(elapsed) = call.elapsed(l) {
                ui.text(elapsed).muted().text_size(12);
            }
            parts::status(ui, call.status, l);
        })
    })
}
fn roster(
    ui: &mut Ui<'_>,
    chats: &[Chat],
    f: &mut Filters,
    l: Lang,
) -> Option<(u64, usize, usize)> {
    let mut selected = None;
    let prev = f.filter;
    let old = f.search.clone();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text_input(&mut f.search)
            .icon(I::Search)
            .placeholder(l.t("desk_search_tasks"))
            .clearable()
            .w_fill()
            .response();
        parts::tabs(
            ui,
            l,
            &["desk_all", "desk_running", "desk_failed", "desk_done"],
            &mut f.filter,
        );
    });
    if old != f.search || prev != f.filter {
        f.more = 0;
        f.folders.clear();
        f.chats.clear();
    }
    let grouped = groups(chats, f, l);
    let count = grouped.values().flatten().map(Group::count).sum();
    parts::heading(ui, l.t("desk_tasks"), count);
    if count == 0 {
        parts::empty(
            ui,
            I::Cube,
            l.t(if f.filter != 0 || !f.search.trim().is_empty() {
                "desk_no_match"
            } else {
                "desk_empty_tasks"
            }),
        );
    }
    let mut budget = 60 + f.more;
    let mut more = false;
    let mut folders = grouped.into_iter().collect::<Vec<_>>();
    folders.sort_by_key(|(_, items)| items[0].priority());
    for (path, items) in folders {
        if budget == 0 {
            more = true;
            break;
        }
        budget -= 1;
        let open = !f.folders.contains(path);
        let t = ui.theme();
        parts::card(ui, |ui| {
            let folder = state::name(path);
            if fold(
                ui,
                &path.to_string_lossy(),
                open,
                items.iter().map(Group::count).sum(),
                |ui| {
                    ui.icon(if open { I::FolderOpen } else { I::Folder })
                        .size(16)
                        .text_color(t.ring);
                    ui.text(folder).font_semibold().text_size(14).truncate();
                    ui.text(path.parent().unwrap_or(path).to_string_lossy())
                        .w_fill()
                        .truncate()
                        .muted()
                        .text_size(12);
                },
            ) {
                toggle(&mut f.folders, path.to_owned())
            }
            if !open {
                return;
            }
            for g in items {
                if budget == 0 {
                    more = true;
                    break;
                }
                budget -= 1;
                let c = g.chat;
                let id = c.live.id;
                ui.key(("tasks", id), |ui| {
                    let expanded = !f.chats.contains(&id);
                    line(ui);
                    if fold(ui, &c.title, expanded, g.count(), |ui| {
                        ui.image(c.agent.icon(t.is_dark()))
                            .size(16, 16)
                            .alt(c.agent.name());
                        ui.text(&c.title)
                            .font_medium()
                            .text_size(14)
                            .w_fill()
                            .truncate();
                        if !expanded && !g.rows.is_empty() {
                            parts::status(
                                ui,
                                c.turns[g.rows[0].0].activity.tools[g.rows[0].1].status,
                                l,
                            );
                        }
                    }) {
                        toggle(&mut f.chats, id)
                    }
                    if !expanded {
                        return;
                    }
                    ui.column().w_fill().pl(24).gap(3).children(|ui| {
                        for (completed, rows) in [(false, &g.rows), (true, &g.done)] {
                            if rows.is_empty() {
                                continue;
                            }
                            if budget == 0 {
                                more = true;
                                break;
                            }
                            if completed {
                                let show = f.completed.contains(&id);
                                if fold(ui, l.t("desk_completed"), show, rows.len(), |ui| {
                                    ui.text(l.t("desk_completed"))
                                        .muted()
                                        .text_size(13)
                                        .w_fill();
                                }) {
                                    toggle(&mut f.completed, id)
                                }
                                if !show {
                                    continue;
                                }
                            }
                            for &idx in rows {
                                if budget == 0 {
                                    more = true;
                                    break;
                                }
                                budget -= 1;
                                if task_row(ui, c, idx, l) {
                                    selected = Some((id, idx.0, idx.1))
                                }
                            }
                        }
                    });
                });
            }
        });
    }
    if more && ui.button(l.t("desk_more")).outline().clicked() {
        f.more += 60;
    }
    selected
}

impl Deck {
    pub(crate) fn open_worker(&mut self, ui: &mut Ui<'_>, key: (u64, usize, usize)) {
        self.open_desk(ui, Page::Inbox);
        self.studio.selected_task = Some(key);
    }
    fn task_detail(&mut self, ui: &mut Ui<'_>, (id, idx, j): (u64, usize, usize)) {
        let l = self.data.lang;
        if ui
            .button(l.t("desk_return"))
            .icon(I::ArrowLeft)
            .ghost()
            .clicked()
        {
            self.studio.selected_task = None;
            self.studio.inbox.confirm = None;
            return;
        }
        let Some((c, t, call)) = self
            .data
            .chats
            .iter()
            .find(|c| c.live.id == id)
            .and_then(|c| {
                let t = c.turns.get(idx)?;
                Some((c, t, t.activity.tools.get(j)?))
            })
        else {
            parts::empty(ui, I::Info, l.t("desk_gone"));
            return;
        };
        let mut jump = false;
        let mut stop = false;
        let guard = (id, idx, j, call.id.clone());
        let mut armed = self.studio.inbox.confirm.as_ref() == Some(&guard)
            && crate::agents::children::can_stop_child(c, idx, j);
        parts::card(ui, |ui| {
            ui.row().w_fill().gap(9).items_center().children(|ui| {
                ui.image(c.agent.icon(ui.theme().is_dark())).size(18, 18);
                ui.text(&c.title).w_fill().truncate().muted();
                if let Some(elapsed) = call.elapsed(l) {
                    ui.text(elapsed).text_size(12).muted();
                }
                parts::status(ui, call.status, l);
            });
            ui.text(name(call, l))
                .font_semibold()
                .text_size(16)
                .w_fill()
                .selectable();
            if let Some(model) = child_model(call) {
                ui.text(format!("{}  ·  {model}", l.t("model")))
                    .w_fill()
                    .muted()
                    .text_size(13);
            } else if !t.model.is_empty() {
                ui.text(format!("{}  ·  {}", l.t("worker_parent_model"), t.model))
                    .w_fill()
                    .muted()
                    .text_size(13);
            }
            if let Some(usage) = call.child_usage.as_deref() {
                ui.text(usage.label(l))
                    .w_fill()
                    .font_medium()
                    .text_size(13)
                    .selectable();
                if let Some(detail) = usage.breakdown(l) {
                    ui.text(detail).w_fill().muted().text_size(12).selectable();
                }
            }
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                jump = ui
                    .button(l.t("desk_jump"))
                    .icon(I::ExternalLink)
                    .outline()
                    .small()
                    .clicked();
                ui.spacer();
                if crate::agents::children::child_stop_pending(c, idx, j) {
                    ui.spinner().size(14);
                    ui.text(l.t("child_stop_wait")).muted().text_size(12);
                } else if !armed
                    && crate::agents::children::can_stop_child(c, idx, j)
                    && ui
                        .button(l.t("child_stop"))
                        .icon(I::Stop)
                        .small()
                        .outline()
                        .clicked()
                {
                    armed = true
                }
            });
            if armed {
                let warning = ui.theme().warning;
                ui.text(l.t("child_stop_ask"))
                    .w_fill()
                    .text_size(13)
                    .text_color(warning);
                ui.row().w_fill().gap(7).justify_end().children(|ui| {
                    if ui.button(l.t("cancel")).ghost().small().clicked() {
                        armed = false;
                    }
                    stop = ui.button(l.t("child_stop_yes")).danger().small().clicked();
                });
            }
        });
        if !call.input.is_empty() {
            let formatted = serde_json::from_str::<V>(&call.input)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok());
            parts::card(ui, |ui| {
                ui.text(l.t("desk_args")).font_medium();
                ui.text(formatted.as_deref().unwrap_or(&call.input))
                    .text_size(13)
                    .w_fill()
                    .selectable();
            });
        }
        if let Some(lines) = t.trace.children.get(&call.id) {
            parts::heading(ui, l.t("desk_steps"), lines.len());
            for (step, text) in lines.iter().enumerate() {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.text((step + 1).to_string()).muted().text_size(12);
                    ui.text(text).text_size(13).w_fill().selectable();
                });
            }
        }
        if !call.output.is_empty() {
            parts::card(ui, |ui| {
                ui.text(
                    l.t(if matches!(call.status, Status::Failed | Status::Denied) {
                        "error_details"
                    } else if call.status == Status::Running {
                        "worker_progress"
                    } else {
                        "desk_result"
                    }),
                )
                .font_medium();
                ui.text(&call.output).w_fill().selectable().text_size(13);
            });
        }
        self.studio.inbox.confirm = (armed && !stop && !jump).then_some(guard);
        if stop {
            self.stop_child(id, idx, j);
        }
        if jump {
            self.visit_chat(id, Some(idx));
            ui.close_dialog(ID);
        }
    }

    pub(super) fn inbox(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if let Some(key) = self.studio.selected_task {
            self.task_detail(ui, key);
            return;
        }
        let approvals = self.approval_count();
        let mut notices = vec![];
        let mut active = vec![];
        let mut counts = [0, approvals, 0, 0];
        for c in &self.data.chats {
            if self.quota_waiting(c).is_some() {
                active.push(c);
                continue;
            }
            if waiting(c) {
                counts[1] += 1;
            } else if c.live.run.is_some() {
                counts[0] += 1;
            }
            if failed(c) {
                counts[2] += 1;
            }
            if c.live.unread && !attention(c) {
                counts[3] += 1;
            }
            if attention(c) {
                notices.push(c)
            } else if c.live.run.is_some() || c.live.unread || !c.live.flow.queue.is_empty() {
                active.push(c)
            }
            for call in c
                .turns
                .iter()
                .filter(|t| !t.trace.inherited)
                .flat_map(|t| &t.activity.tools)
                .filter(|t| task(t))
            {
                match call.status {
                    Status::Running => counts[0] += 1,
                    Status::Failed | Status::Denied => counts[2] += 1,
                    _ => {}
                }
            }
        }
        let colors = ui.theme();
        ui.row().w_fill().gap(9).children(|ui| {
            for (n, (kind, key, tint)) in counts.into_iter().zip([
                (I::Play, "desk_active", colors.ring),
                (I::Clock, "desk_waiting", colors.warning),
                (I::Error, "desk_failed", colors.danger),
                (I::MessageSquare, "inbox_unread", colors.ring),
            ]) {
                ui.row()
                    .w_fill()
                    .rounded(10)
                    .gap(6)
                    .px(8)
                    .py(12)
                    .items_center()
                    .border(1, colors.border)
                    .bg(crate::chrome::panel_fill(colors))
                    .children(|ui| {
                        ui.icon(kind).size(16).text_color(tint);
                        ui.text(l.t(key)).text_size(13).w_fill().truncate();
                        ui.text(n.to_string())
                            .font_semibold()
                            .text_size(20)
                            .text_color(if n == 0 {
                                colors.muted_foreground
                            } else {
                                tint
                            });
                    });
            }
        });
        let mut go = None;
        let mut dismiss = None;
        let mut resume = false;
        let mut queue = false;
        if !notices.is_empty() || approvals > 0 {
            parts::heading(ui, l.t("desk_needs"), notices.len() + approvals);
        }
        if approvals > 0
            && ui
                .button(format!("{}  ·  {approvals}", l.t("task_waiting")))
                .icon(I::Shield)
                .outline()
                .clicked()
        {
            self.show_task_requests();
            ui.close_dialog(ID);
            return;
        }
        notices.sort_by_key(|c| !waiting(c));
        let max = 4 + self.studio.inbox.notices;
        for c in notices.iter().take(max) {
            let id = c.live.id;
            let pending = c.live.run.as_ref().is_some_and(|r| !r.questions.is_empty());
            ui.key(("notice", id, c.turns.len()), |ui| {
                parts::card(ui, |ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.image(c.agent.icon(colors.is_dark()))
                            .size(17, 17)
                            .alt(c.agent.name());
                        ui.text(&c.title).font_semibold().truncate().w_fill();
                        if waiting(c) {
                            parts::badge(
                                ui,
                                I::Clock,
                                colors.warning,
                                l.t(if pending {
                                    "desk_attention"
                                } else {
                                    "desk_paused"
                                }),
                            );
                        } else {
                            parts::status(ui, Status::Failed, l);
                        }
                    });
                    let duration = c
                        .turns
                        .last()
                        .and_then(|t| t.duration_ms)
                        .map(|ms| format!("  ·  {}", duration_text(ms, l)))
                        .unwrap_or_default();
                    ui.text(format!(
                        "{}  ·  {}{duration}",
                        c.agent.name(),
                        state::name(&c.cwd)
                    ))
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate();
                    if failed(c)
                        && let Some(t) = c.turns.last()
                    {
                        crate::conversation::turn_error(ui, t, c.agent, l);
                    }
                    if let Some(q) = c.live.run.as_ref().and_then(|r| r.questions.first()) {
                        ui.text(q.status(l)).w_fill().text_size(13);
                    }
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        if waiting(c)
                            && ui
                                .button(l.t(if pending { "desk_open" } else { "desk_queue" }))
                                .primary()
                                .small()
                                .clicked()
                        {
                            go = Some(id);
                            queue = !pending;
                        }
                        if failed(c) {
                            if ui
                                .button(l.t("desk_retry_draft"))
                                .small()
                                .icon(I::Play)
                                .primary()
                                .clicked()
                            {
                                go = Some(id);
                                resume = true;
                            }
                            if ui
                                .button(l.t("desk_mark_resolved"))
                                .icon(I::Check)
                                .small()
                                .ghost()
                                .clicked()
                            {
                                dismiss = Some(id);
                            }
                        }
                        ui.spacer();
                        if icon(ui, I::ExternalLink, l.t("desk_jump")) {
                            go = Some(id)
                        }
                    });
                })
            });
        }
        if notices.len() > max
            && ui
                .button(format!("{} · {}", l.t("desk_more"), notices.len() - max))
                .outline()
                .clicked()
        {
            self.studio.inbox.notices += 8;
        }
        if !active.is_empty() {
            parts::heading(ui, l.t("desk_recent"), active.len());
            ui.column().w_fill().gap(2).children(|ui| {
                for c in active {
                    if view::list_row(ui, &c.title, false, |ui| {
                        ui.image(c.agent.icon(colors.is_dark())).size(16, 16);
                        ui.text(&c.title).w_fill().truncate();
                        if let Some(at) = self.quota_waiting(c) {
                            parts::badge(
                                ui,
                                I::Clock,
                                colors.warning,
                                &format!(
                                    "{} · {}",
                                    l.t("worker_quota"),
                                    crate::history::workers::remaining(at, l)
                                ),
                            );
                            ui.request_repaint_after(Duration::from_secs(1));
                        } else if let Some(r) = &c.live.run {
                            ui.text(duration_text(r.started.elapsed().as_millis() as u64, l))
                                .muted()
                                .text_size(12);
                            parts::status(ui, Status::Running, l);
                            ui.request_repaint_after(Duration::from_secs(1));
                        } else if !c.live.flow.queue.is_empty() {
                            parts::badge(ui, I::Clock, colors.ring, l.t("desk_queue"));
                        } else {
                            parts::badge(ui, I::MessageSquare, colors.ring, l.t("chat_unread"));
                        }
                    }) {
                        go = Some(c.live.id)
                    }
                }
            });
        }
        if let Some(id) = dismiss
            && let Some(c) = self.data.chats.iter_mut().find(|c| c.live.id == id)
            && let Some(t) = c.turns.last_mut()
        {
            t.trace.dismissed = true;
            c.live.unread = false;
            self.save();
        }
        self.studio.selected_task = roster(ui, &self.data.chats, &mut self.studio.inbox, l);
        if let Some(id) = go {
            self.visit_chat(id, None);
            if resume && let Some(idx) = self.current().and_then(|c| c.turns.len().checked_sub(1)) {
                self.resume_draft(idx);
            }
            if queue {
                self.open_desk(ui, Page::Queue)
            } else {
                ui.close_dialog(ID);
            }
        }
    }
}

#[test]
fn matches_beyond_the_first_page_without_repeating_inherited_turns() {
    let base = tempfile::tempdir().unwrap();
    let mut a = super::tests::sample(base.path());
    let c = &mut a.data.chats[0];
    for i in 0..120 {
        c.turns[0].activity.tools.push(
            crate::background::task(
                &format!("item-{i}"),
                &format!("Job {i}"),
                Status::Success,
                "",
            )
            .unwrap(),
        );
    }
    let mut copied = c.turns[0].clone();
    copied.trace.inherited = true;
    c.turns.push(copied);
    let mut f = Filters::default();
    let result = groups(&a.data.chats, &f, Lang::En);
    assert_eq!(result.values().next().unwrap()[0].done.len(), 121);
    f.search = "JOB 119".into();
    let result = groups(&a.data.chats, &f, Lang::En);
    assert_eq!(result.values().next().unwrap()[0].rows, vec![(0, 120)]);
    f.filter = 2;
    assert!(groups(&a.data.chats, &f, Lang::Zh).is_empty());
}
