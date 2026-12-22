use super::*;
use editor::{Editor, summary};

fn create(page: &str) -> &'static str {
    match page {
        SKILLS => "skill_install",
        MCP => "mcp_add",
        _ => "task_add",
    }
}
fn symbol(page: &str) -> I {
    match page {
        SKILLS => I::Sparkle,
        MCP => I::Server,
        _ => I::Clock,
    }
}
fn tools(ui: &mut Ui<'_>, l: Lang, page: &str, item: &V, busy: bool) -> Option<Action> {
    let mut picked = None;
    let active = if page == TASKS {
        item["status"] == "active"
    } else {
        item["enabled"] == true
    };
    let bundled = item["is_bundled"] == true || item["plugin_id"].is_string();
    let t = ui.theme();
    let status = if page == TASKS && active && item["scheduled_here"] == false {
        "task_elsewhere"
    } else if active {
        "manage_active"
    } else {
        "manage_inactive"
    };
    ui.row().w_fill().gap(9).children(|ui| {
        crate::studio::parts::badge(
            ui,
            if active { I::Check } else { I::Minus },
            if status == "manage_active" {
                crate::studio::parts::good(t)
            } else {
                t.muted_foreground
            },
            l.t(status),
        );
        ui.spacer();
        let mut button = |ui: &mut Ui<'_>, key, icon| {
            if ui
                .button(l.t(key))
                .ghost()
                .small()
                .icon(icon)
                .icon_only()
                .tooltip(l.t(key))
                .disabled(busy)
                .clicked()
            {
                picked = Some(action(key, item));
            }
        };
        match page {
            SKILLS => {
                button(ui, "skill_read", I::Eye);
                if !bundled {
                    button(ui, "skill_audit", I::Shield);
                    button(ui, "skill_update", I::Download);
                }
            }
            MCP => {
                if active {
                    button(ui, "mcp_check", I::Link);
                    button(ui, "mcp_tools", I::Wrench);
                }
                if val(item, "target").starts_with("http") {
                    button(ui, "mcp_login", I::FileKey);
                    if val(item, "auth").contains("oauth") {
                        button(ui, "mcp_logout", I::FileLock);
                    }
                }
            }
            _ => {
                button(ui, "task_edit", I::Edit);
                button(ui, "task_runs", I::History);
                if item["execution_ownership"]
                    .as_str()
                    .is_some_and(|v| v != "owned")
                {
                    button(ui, "task_adopt", I::Download);
                } else {
                    button(ui, "task_run", I::Play);
                }
            }
        }
        if page != SKILLS || !bundled {
            button(ui, "delete_now", I::Trash);
        }
        let mut on = active;
        if ui
            .switch(&mut on, "")
            .aria_label(val(item, "name"))
            .disabled(busy)
            .changed()
        {
            picked = Some(action(if on { "manage_on" } else { "manage_off" }, item));
        }
    });
    picked
}
fn skill_heading(ui: &mut Ui<'_>, item: &V, source: &str) {
    let t = ui.theme();
    ui.row().w_fill().gap(8).children(|ui| {
        let available = (ui.available_width() - 106.).max(60.);
        ui.column().max_w(available).children(|ui| {
            ui.text(val(item, "name"))
                .font_semibold()
                .text_size(15)
                .truncate();
        });
        ui.row()
            .px(8)
            .h(22)
            .bg(crate::chrome::panel_fill(t))
            .rounded(6)
            .children(|ui| {
                ui.text(source).muted().text_size(12).truncate();
            });
    });
}
fn skill_location(ui: &mut Ui<'_>, l: Lang, item: &V) -> bool {
    let path = Path::new(val(item, "path"));
    let Some(folder) = path.parent().filter(|p| p.is_absolute()) else {
        if let Some(plugin) = item["plugin_id"].as_str() {
            ui.text(format!("{} · {plugin}", l.t("skill_plugin")))
                .text_size(12)
                .muted()
                .w_fill()
                .truncate();
        } else {
            ui.text(l.t("skill_no_path")).text_size(12).muted();
        }
        return false;
    };
    let t = ui.theme();
    let r = ui
        .row()
        .w_fill()
        .gap(6)
        .rounded(4)
        .hover(|s| s.bg(t.muted))
        .children_with_response(|ui| {
            ui.icon(I::Folder).size(14).text_color(t.muted_foreground);
            ui.text(folder.display())
                .w_fill()
                .text_size(12)
                .muted()
                .truncate();
        })
        .1;
    ui.tooltip(
        &r,
        format!("{}\n{}", l.t("skill_open_dir"), folder.display()),
    );
    if hit(ui, r) {
        if !folder.is_dir() || crate::open_folder(folder).is_err() {
            ui.toast(l.t("missing_dir"));
        }
        return true;
    }
    false
}
fn card(ui: &mut Ui<'_>, l: Lang, page: &str, item: &V, busy: bool) -> Option<Action> {
    let t = ui.theme();
    let mut picked = None;
    if page == SKILLS
        && let Some(scope) = item["local_scope"].as_str()
    {
        let mut opened = false;
        let source = l.t(match scope {
            "skill_project" => "skill_project_preview",
            "skill_global" => "skill_global",
            _ => "skill_builtin",
        });
        let (_, response) = ui
            .row()
            .w_fill()
            .p(15)
            .gap(14)
            .rounded(10)
            .border(1, t.border)
            .bg(t.surface)
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                ui.row()
                    .size(36, 36)
                    .rounded(10)
                    .bg(chrome::selected(t))
                    .justify_center()
                    .children(|ui| {
                        ui.icon(if scope == "skill_project" {
                            I::Folder
                        } else if scope == "skill_builtin" {
                            I::Sparkle
                        } else {
                            I::Package
                        })
                        .size(19)
                        .text_color(t.ring);
                    });
                ui.column().w_fill().gap(6).children(|ui| {
                    skill_heading(ui, item, source);
                    ui.text(val(item, "description"))
                        .muted()
                        .w_fill()
                        .text_size(13)
                        .line_height(20)
                        .line_clamp(2);
                    opened = skill_location(ui, l, item);
                });
                if ui
                    .button(l.t("skill_read"))
                    .icon(I::ChevronRight)
                    .icon_only()
                    .ghost()
                    .tooltip(l.t("skill_read"))
                    .disabled(busy)
                    .clicked()
                {
                    picked = Some(action("skill_read", item));
                }
            });
        if !opened && !busy && hit(ui, response) {
            picked = Some(action("skill_read", item));
        }
        return picked;
    }
    ui.column()
        .w_fill()
        .px(16)
        .py(12)
        .gap(7)
        .border(1, t.border)
        .rounded(11)
        .bg(t.surface)
        .children(|ui| {
            ui.row().w_fill().gap(11).children(|ui| {
                ui.row()
                    .size(34, 34)
                    .rounded(9)
                    .justify_center()
                    .bg(chrome::selected(t))
                    .children(|ui| {
                        ui.icon(symbol(page)).size(18).text_color(t.ring);
                    });
                if page == SKILLS {
                    let source = l.t(if item["is_bundled"] == true {
                        "skill_builtin"
                    } else if item["plugin_id"].is_string() {
                        "skill_plugin"
                    } else if item["managed_scope"] == "project" {
                        "skill_project"
                    } else if item["managed_scope"] == "global" {
                        "skill_global"
                    } else {
                        "skill_custom"
                    });
                    skill_heading(ui, item, source);
                } else {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(val(item, "name"))
                            .font_semibold()
                            .text_size(15)
                            .w_fill()
                            .truncate();
                        let subtitle = match page {
                            MCP => format!(
                                "{}  ·  {}",
                                val(item, "target"),
                                match val(item, "auth") {
                                    "" => l.t("mcp_noauth"),
                                    s => s,
                                }
                            ),
                            _ => format!(
                                "{}   ·   {}",
                                summary(val(item, "rrule"), l),
                                l.t(delivery::existing(item))
                            ),
                        };
                        ui.text(subtitle).w_fill().muted().text_size(12).truncate();
                    });
                }
            });
            if page != MCP {
                ui.text(val(
                    item,
                    if page == SKILLS {
                        "description"
                    } else {
                        "prompt"
                    },
                ))
                .text_size(13)
                .line_height(20)
                .w_fill()
                .line_clamp(2);
            }
            if page == SKILLS {
                skill_location(ui, l, item);
            }
            if page == TASKS {
                let due = val(&item["_missed"]["owed"], "due_at");
                let next = if due.is_empty() {
                    val(item, "next_run_at")
                } else {
                    ""
                };
                let auth = if matches!(delivery::existing(item), delivery::CURRENT | delivery::KEEP)
                {
                    "task_inherit"
                } else {
                    policy::permission(item["auto_approve"] == true)
                };
                ui.text(format!(
                    "{} · {}     {} · {}",
                    l.t("task_permission"),
                    l.t(auth),
                    l.t("task_missed"),
                    l.t(policy::policy_label(policy::missed_policy(item)))
                ))
                .muted()
                .w_fill()
                .text_size(12);
                if !due.is_empty() {
                    ui.row()
                        .w_fill()
                        .gap(6)
                        .p(9)
                        .rounded(8)
                        .bg(t.muted)
                        .children(|ui| {
                            ui.text(format!("{}  {}", l.t("task_owed"), approvals::local(due)))
                                .text_size(13)
                                .w_fill();
                            for key in ["task_skip_slot", "task_catch_up"] {
                                if ui
                                    .button(l.t(key))
                                    .small()
                                    .outline()
                                    .disabled(busy)
                                    .clicked()
                                {
                                    picked = Some(action(key, item));
                                }
                            }
                        });
                }
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.icon(I::Folder).size(13).text_color(t.muted_foreground);
                    ui.text(
                        rows(&item["cwds"])
                            .iter()
                            .filter_map(V::as_str)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    )
                    .muted()
                    .text_size(12)
                    .w_fill()
                    .truncate();
                    if !next.is_empty() {
                        ui.text(format!("{}  {}", l.t("task_next"), approvals::local(next)))
                            .text_size(12)
                            .muted();
                    }
                });
            }
            picked = tools(ui, l, page, item, busy).or(picked.take());
        });
    picked
}
fn detail(
    ui: &mut Ui<'_>,
    l: Lang,
    verb: &'static str,
    data: &V,
    open: &mut Option<delivery::Target>,
    inbox: &approvals::Inbox,
    retry: &mut bool,
) {
    ui.scroll().fill().p(22).gap(12).children(|ui| match verb {
        "skill_read" => {
            ui.text(val(data, "name")).font_semibold().text_size(18);
            skill_location(ui, l, data);
            markdown_view::draw(ui, val(data, "body"), l);
        }
        "skill_audit" => {
            for row in rows(&data["skills"]) {
                ui.text(val(row, "name")).font_semibold();
                ui.text(val(row, "safe_display_path")).muted().w_fill();
                for (k, key) in [
                    ("scope", "skill_scope"),
                    ("integrity", "skill_integrity"),
                    ("trust", "skill_trust"),
                ] {
                    ui.text(format!("{}   {}", l.t(key), val(row, k))).w_fill();
                }
                for warning in rows(&row["warnings"]).iter().filter_map(V::as_str) {
                    ui.text(warning).w_fill();
                }
                line(ui);
            }
        }
        "task_runs" => {
            if rows(data).is_empty() {
                ui.text(l.t("task_none")).muted();
            }
            for run in rows(data) {
                let since = inbox.for_turn(run);
                let state = match val(run, "status") {
                    _ if since.is_some() => "task_waiting",
                    "completed" => "task_completed",
                    "failed" => "task_failed",
                    "running" => "task_running",
                    "queued" => "task_queued",
                    _ => "cancelled",
                };
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(l.t(state)).font_medium();
                    ui.spacer();
                    let at = val(run, "scheduled_for");
                    let local = chrono::DateTime::parse_from_rfc3339(at)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|_| at.to_owned());
                    ui.text(local).text_size(12).muted();
                });
                approvals::timing(ui, run, since, l);
                if matches!(
                    val(run, "status"),
                    "failed" | "cancelled" | "canceled" | "interrupted"
                ) {
                    ui.key(val(run, "id"), |ui| {
                        if ui
                            .button(l.t("task_retry"))
                            .small()
                            .outline()
                            .icon(I::Play)
                            .disabled(rows(data).iter().any(approvals::active))
                            .clicked()
                        {
                            *retry = true;
                        }
                    });
                }
                if let Some(target) = delivery::Target::from_run(run) {
                    ui.key(&target.run, |ui| {
                        let text = val(run, "_answer");
                        if !text.is_empty() {
                            markdown_view::draw(ui, text, l);
                        } else {
                            ui.text(l.t("task_result_missing"))
                                .text_size(12)
                                .muted()
                                .w_fill();
                        }
                        if ui
                            .button(l.t("task_follow"))
                            .icon(I::MessageCircle)
                            .small()
                            .clicked()
                        {
                            *open = Some(target.clone());
                        }
                    });
                } else if let Some(id) = run["task_id"].as_str() {
                    ui.text(id).muted().text_size(12).selectable();
                }
                line(ui);
            }
        }
        _ => {
            let list = if data.is_array() {
                rows(data)
            } else {
                rows(&data["tools"])
            };
            if list.is_empty() {
                ui.text(l.t("mcp_no_tools")).muted();
            }
            for row in list {
                ui.text(row.as_str().unwrap_or_else(|| val(row, "name")))
                    .font_medium()
                    .w_fill();
                ui.text(val(row, "description"))
                    .muted()
                    .w_fill()
                    .line_clamp(4);
                line(ui);
            }
        }
    });
}

impl Deck {
    pub(crate) fn native_schedule_page(
        &mut self,
        ui: &mut Ui<'_>,
        draft: Option<crate::agents::ScheduleDraft>,
    ) {
        if self.center.busy.is_some() {
            ui.toast(self.data.lang.t("wait"));
            return;
        }
        self.open_manage(ui, TASKS);
        self.center.edit = draft.map(Editor::from_draft);
    }
    pub fn open_manage(&mut self, ui: &mut Ui<'_>, key: &'static str) {
        if self.center.busy.is_some() {
            ui.toast(self.data.lang.t("wait"));
            return;
        }
        if key == TASKS {
            self.agents.scheduler.backend = crate::agents::Agent::CodeWhale;
            self.agents.scheduler.edit = None;
            self.agents.scheduler.confirm = None;
            self.agents.scheduler.copy = false;
        }
        self.hub.page = key;
        self.center.load(key, &self.data, ui.waker());
    }
    pub fn manage_view(&mut self, ui: &mut Ui<'_>) {
        let page = self.hub.page;
        let l = self.data.lang;
        let t = ui.theme();
        let temporary = self.workspaces.temporary(&self.data.cwd);
        let running = self.any_running() || self.schedules_busy();
        let start_root = if page == TASKS && self.center.runtime.is_none() {
            Some(self.runtime_root().to_owned())
        } else {
            None
        };
        let c = &mut self.center;
        if c.current != page || c.root != self.data.cwd || c.exe != self.data.exe {
            c.load(page, &self.data, ui.waker());
        }
        let offline = page == SKILLS && !c.ready();
        let connecting = page != MCP && c.runtime.as_ref().is_some_and(|r| r.api.is_none());
        let busy = c.busy.is_some() || connecting || c.checking.is_some();
        let ready = page != TASKS || c.ready();
        let mut remember = self.data.runtime_autostart;
        let initial = remember;
        let mut open = None;
        let mut pick = None;
        let mut back = false;
        let showing = c.detail.is_some() || c.edit.is_some();
        let mut next_agent = None;
        ui.row().h(56).w_fill().px(16).gap(10).children(|ui| {
            back = icon(
                ui,
                I::ArrowLeft,
                l.t(if showing { "manage_back" } else { "back" }),
            );
            let title = if let Some((verb, _)) = &c.detail {
                *verb
            } else if let Some(edit) = &c.edit {
                if edit.original.is_null() {
                    create(page)
                } else {
                    "task_edit"
                }
            } else {
                page
            };
            ui.text(l.t(title)).text_size(17).font_semibold();
            if page == TASKS && c.detail.is_none() {
                next_agent = Self::schedule_picker(
                    ui,
                    l,
                    &self.data.agents,
                    crate::agents::Agent::CodeWhale,
                    c.pending.is_some() || c.busy.is_some() && c.op != "load",
                );
            }
            if busy || c.opening.is_some() {
                ui.spinner().size(16);
            }
            ui.spacer();
            if let Some(task) = &c.run_task
                && c.detail.is_some()
            {
                ui.text(val(task, "name"))
                    .text_size(13)
                    .muted()
                    .w_fill()
                    .truncate();
            }
            if !showing && ready {
                if icon(ui, I::Refresh, l.t("refresh")) && !busy {
                    pick = Some(action("load", &V::Null));
                }
                if ui
                    .button(l.t(create(page)))
                    .primary()
                    .icon(I::Plus)
                    .disabled(busy)
                    .clicked()
                {
                    if offline {
                        pick = Some(action("skill_connect_install", &V::Null));
                    } else {
                        c.edit = Some(Editor::new(page, V::Null));
                    }
                }
            }
        });
        if let Some(agent) = next_agent {
            let draft = if let Some(edit) = &c.edit {
                let root = if temporary {
                    &self.workspaces.previous
                } else {
                    &c.root
                };
                let Some(draft) = edit.schedule_draft(root).filter(|d| {
                    d.folder.is_absolute()
                        && d.folder.is_dir()
                        && !self.workspaces.temporary(&d.folder)
                }) else {
                    ui.toast(l.t("schedule_transfer_limit"));
                    return;
                };
                Some(draft)
            } else {
                None
            };
            c.edit = None;
            self.local_schedule_page(agent, draft);
            ui.request_repaint();
            return;
        }
        line(ui);
        if !c.error.is_empty() {
            ui.row().px(22).py(8).w_fill().children(|ui| {
                ui.text(&c.error)
                    .w_fill()
                    .line_clamp(4)
                    .text_color(t.danger)
                    .selectable();
                if icon(ui, I::Close, l.t("close")) {
                    c.error.clear();
                }
            });
        }
        if back && !busy {
            c.edit = None;
            c.detail = None;
            c.error.clear();
            if c.run_task.take().is_some() {
                c.dispatch(action("load", &V::Null), ui.waker(), l);
            }
            if !showing {
                self.hub.page = "";
                return;
            }
        }
        if c.run_task.is_some() && busy && !showing {
            ui.column()
                .fill()
                .items_center()
                .justify_center()
                .children(|ui| {
                    ui.spinner().size(22);
                });
        } else if !ready {
            ui.column()
                .fill()
                .items_center()
                .justify_center()
                .gap(15)
                .children(|ui| {
                    ui.icon(symbol(page)).size(36).text_color(t.ring);
                    ui.text(l.t("runtime_title")).text_size(18).font_semibold();
                    ui.column().w(420).gap(12).children(|ui| {
                        ui.text(l.t("runtime_hint"))
                            .w_fill()
                            .line_height(22)
                            .muted();
                        if connecting {
                            ui.spinner().size(18);
                        } else if ui
                            .button(l.t("runtime_start"))
                            .primary()
                            .icon(I::Play)
                            .clicked()
                            && let Some(root) = &start_root
                        {
                            c.start(&self.data, root, ui.waker());
                        }
                    });
                });
        } else if let Some(edit) = &mut c.edit {
            let root = crate::workspaces::task_root(&c.root, page == TASKS && temporary);
            let project = c
                .runtime
                .as_ref()
                .is_none_or(|s| history::identity(&s.root) == history::identity(&c.root));
            edit.temporary = temporary;
            edit.current_session = self.selected.filter(|_| !temporary).and_then(|i| {
                let ch = &self.data.chats[i];
                if !ch.agent.native()
                    || edit
                        .folder
                        .as_ref()
                        .is_some_and(|dir| history::identity(dir) != history::identity(&ch.cwd))
                {
                    return None;
                }
                if edit.original["cwds"][0].as_str().is_some_and(|path| {
                    history::identity(Path::new(path)) != history::identity(&ch.cwd)
                }) {
                    return None;
                }
                ch.session.clone()
            });
            let (cancel, save) = edit.draw(ui, page, l, &root, busy, project);
            if cancel {
                c.edit = None;
                c.error.clear();
            }
            if save.is_some() {
                pick = save;
            }
        } else if let Some((verb, data)) = &c.detail {
            let mut retry = false;
            detail(ui, l, verb, data, &mut open, &c.inbox, &mut retry);
            if retry
                && !busy
                && let Some(task) = &c.run_task
            {
                let item = c
                    .items
                    .iter()
                    .find(|row| row["id"] == task["id"])
                    .unwrap_or(task);
                pick = Some(action("task_retry", item));
            }
        } else {
            ui.row().w_fill().px(20).pt(14).gap(8).children(|ui| {
                let global = matches!(page, TASKS | MCP);
                ui.icon(if global { I::Globe } else { I::Folder })
                    .size(14)
                    .text_color(t.muted_foreground);
                let label = if global {
                    l.t("manage_all").to_owned()
                } else {
                    c.root.display().to_string()
                };
                let info = ui
                    .text(&label)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .response();
                ui.tooltip(&info, &label);
                if connecting {
                    ui.text(l.t("runtime_connecting")).muted().text_size(12);
                } else if offline {
                    if ui
                        .button(l.t("skill_connect"))
                        .small()
                        .icon(I::Link)
                        .disabled(busy)
                        .clicked()
                    {
                        pick = Some(action("skill_connect", &V::Null));
                    }
                } else if page != MCP {
                    ui.checkbox(&mut remember, l.t("runtime_auto"));
                    if ui
                        .button(l.t("runtime_stop"))
                        .icon(I::Power)
                        .icon_only()
                        .ghost()
                        .disabled(busy || running)
                        .tooltip(l.t("runtime_stop"))
                        .clicked()
                    {
                        pick = Some(action("runtime_stop", &V::Null));
                    }
                }
            });
            ui.row().w_fill().px(20).py(14).gap(12).children(|ui| {
                ui.text_input(&mut c.query)
                    .icon(I::Search)
                    .placeholder(l.t(if page == SKILLS {
                        "skill_filter"
                    } else {
                        "filter"
                    }))
                    .clearable()
                    .w_fill();
                let n = c
                    .items
                    .iter()
                    .filter(|r| {
                        if page == TASKS {
                            r["status"] == "active"
                        } else {
                            r["enabled"] == true
                        }
                    })
                    .count();
                ui.text(if offline {
                    format!("{}  ·  {}", l.t("skill_local"), c.items.len())
                } else {
                    format!("{n} / {}  {}", c.items.len(), l.t("manage_active"))
                })
                .text_size(12)
                .muted();
            });
            if page == MCP || page == SKILLS {
                ui.row().px(20).pb(10).w_fill().children(|ui| {
                    let keys: &[&str] = if page == SKILLS {
                        &[
                            "desk_all",
                            "skill_builtin",
                            "skill_project",
                            "skill_global",
                            "skill_custom",
                        ]
                    } else {
                        &["desk_all", "desk_enabled", "desk_disabled"]
                    };
                    crate::studio::parts::tabs(ui, l, keys, &mut c.category);
                });
            }
            let q = c.query.trim().to_lowercase();
            ui.key((page, &q, c.category), |ui| {
                ui.scroll().fill().px(20).pb(18).gap(10).children(|ui| {
                    let mut found = false;
                    for item in &c.items {
                        if c.category != 0 && category(page, item) != c.category {
                            continue;
                        }
                        if !q.is_empty()
                            && !["name", "description", "target", "prompt", "path"]
                                .iter()
                                .any(|k| val(item, k).to_lowercase().contains(&q))
                            && !rows(&item["cwds"])
                                .iter()
                                .filter_map(V::as_str)
                                .any(|s| s.to_lowercase().contains(&q))
                        {
                            continue;
                        }
                        found = true;
                        ui.key((val(item, "name"), val(item, "id")), |ui| {
                            if let Some(op) = card(ui, l, page, item, busy) {
                                pick = Some(op);
                            }
                        });
                    }
                    if !found && busy {
                        ui.text(l.t("loading")).muted();
                    }
                    if !found && !busy {
                        ui.column()
                            .w_fill()
                            .pt(64)
                            .gap(12)
                            .items_center()
                            .children(|ui| {
                                ui.icon(symbol(page))
                                    .size(32)
                                    .text_color(t.muted_foreground);
                                ui.text(l.t(if !q.is_empty() || c.category != 0 {
                                    "manage_empty"
                                } else {
                                    match page {
                                        MCP => "mcp_empty",
                                        TASKS => "task_empty",
                                        _ => "skill_empty",
                                    }
                                }))
                                .font_medium();
                                if q.is_empty() {
                                    ui.text(l.t(match page {
                                        MCP => "mcp_note",
                                        TASKS => "task_note",
                                        _ if offline => "skill_local_empty",
                                        _ => "skill_note",
                                    }))
                                    .w_fill()
                                    .muted()
                                    .text_align(cpui::Align::Center);
                                }
                            });
                    }
                });
            });
        }
        if let Some(op) = pick {
            match op.verb {
                "task_edit" if op.data.is_null() => c.edit = Some(Editor::new(page, op.item)),
                "load" | "skill_read" | "skill_audit" | "task_runs" => {
                    c.dispatch(op, ui.waker(), l)
                }
                _ => {
                    c.pending = Some(op);
                    ui.open_dialog("manage-confirm");
                }
            }
        }
        if remember != initial {
            let root = c.runtime.as_ref().map(|s| s.root.clone());
            self.set_runtime_auto(remember, root);
        }
        if let Some(target) = open {
            self.open_scheduled(ui, target);
        }
    }

    pub fn manage_dialog(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if self.center.pending.is_none() {
            return;
        }
        let root = self.runtime_root().to_owned();
        let c = &mut self.center;
        if let Some(a) = &c.pending {
            let title = l.t(a.verb);
            let info = l.t(match a.verb {
                "runtime_stop" => "runtime_stop_hint",
                "delete_now" => match c.current {
                    SKILLS => "skill_remove_hint",
                    MCP => "mcp_remove_hint",
                    _ => "task_remove_hint",
                },
                "task_run" | "task_retry" => "task_run_hint",
                "task_catch_up" => "task_catch_hint",
                "task_skip_slot" => "task_skip_hint",
                "task_adopt" => "task_adopt_hint",
                _ if c.current == MCP => "mcp_note",
                _ if c.current == TASKS => "task_note",
                _ => "skill_note",
            });
            let connect = matches!(a.verb, "skill_connect" | "skill_connect_install");
            let name = val(&a.item, "name");
            let message = if connect {
                format!("{}\n{}", root.display(), l.t("skill_service_note"))
            } else if matches!(a.verb, "task_add" | "task_edit") {
                let route = delivery::label(&a.item);
                let mut label = l.t(route).to_owned();
                if route == delivery::CURRENT
                    && let Some(i) = self.selected
                {
                    label.push_str(&format!(" · {}", self.data.chats[i].title));
                }
                format!(
                    "{}\n{}\n{}\n{}",
                    val(&a.data, "name"),
                    label,
                    a.data["cwds"][0]
                        .as_str()
                        .or_else(|| a.item["cwds"][0].as_str())
                        .unwrap_or_default(),
                    info
                )
            } else {
                format!("{name}\n{info}")
            };
            let mut message = message;
            if matches!(a.verb, "task_catch_up" | "task_skip_slot") {
                message.push_str(&format!(
                    "\n{}",
                    approvals::local(val(&a.item["_missed"]["owed"], "due_at"))
                ));
            }
            if a.data["auto_approve"] == true
                || (a.item["auto_approve"] == true
                    && a.data["auto_approve"] != false
                    && matches!(
                        a.verb,
                        "task_edit" | "task_run" | "task_retry" | "task_catch_up"
                    ))
            {
                message.push_str(&format!("\n{}", l.t("task_auto_warning")));
            }
            if let Some(policy) = a.item["_new_policy"].as_str() {
                message.push_str(&format!(
                    "\n{} · {}",
                    l.t("task_missed"),
                    l.t(policy::policy_label(policy))
                ));
            }
            let alert = ui
                .alert_dialog("manage-confirm", title)
                .description(message)
                .confirm(l.t(if connect { "runtime_start" } else { "apply" }))
                .cancel(l.t("cancel"))
                .confirmed();
            if alert {
                let op = c.pending.take().unwrap();
                if op.verb == "task_retry" {
                    c.detail = None;
                }
                match op.verb {
                    "skill_connect" | "skill_connect_install" => {
                        if c.runtime.is_none() {
                            c.start(&self.data, &root, ui.waker());
                            c.install_after_connect =
                                c.runtime.is_some() && op.verb == "skill_connect_install";
                        }
                    }
                    "runtime_stop" => {
                        if c.feed.iter().any(|e| e.running) || c.inbox.busy() {
                            ui.toast(l.t("task_busy"));
                            return;
                        }
                        self.check_runtime(RuntimeChange::Stop, ui.waker());
                    }
                    _ => c.dispatch(op, ui.waker(), l),
                }
            } else if !ui.is_dialog_open("manage-confirm") {
                c.pending = None;
            }
        }
    }
}

fn category(page: &str, item: &V) -> usize {
    if page == MCP {
        return if item["enabled"] == true { 1 } else { 2 };
    }
    if item["is_bundled"] == true || item["local_scope"] == "skill_builtin" {
        1
    } else if item["local_scope"] == "skill_project" || item["managed_scope"] == "project" {
        2
    } else if item["local_scope"] == "skill_global" || item["managed_scope"] == "global" {
        3
    } else {
        4
    }
}
