#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod activity;
mod agents;
mod app_update;
mod attachments;
mod chrome;
mod code;
mod conversation;
mod deliverables;
mod effort;
mod engine;
mod folder_actions;
mod fonts;
mod history;
mod hub;
mod i18n;
mod images;
mod instance;
mod layout;
mod manage;
mod markdown_view;
mod notifications;
mod outline;
mod permissions;
mod preferences;
mod questions;
mod routes;
mod search;
mod startup;
mod state;
mod tray;
mod updates;
mod workspaces;
use cpui::{
    App, Appearance, Color, CursorIcon, FileDialog, IconName as I, Options, Response, Shortcut,
    Theme, Ui,
};
use engine::Mode;
use i18n::Lang;
use state::{Deck, name, short};
use std::{path::PathBuf, process::Command, time::Duration};
fn c(hex: u32) -> Color {
    Color::hex(hex)
}
#[cfg(test)]
fn theme(dark: bool) -> Theme {
    chrome::THEMES[if dark { 8 } else { 0 }].skin()
}
fn appearance(dark: bool) -> Appearance {
    if dark {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--deckiyo-mcp")) {
        return Ok(agents::bridge::serve()?);
    }

    let dir = std::env::home_dir()
        .ok_or_else(|| std::io::Error::other(Lang::default().t("missing_home")))?
        .join(".pilot-deck");
    let Some(instance) = instance::Instance::acquire(&dir)? else {
        return Ok(());
    };
    let mut app = Deck::load(dir);
    app.desktop.instance = Some(instance);
    app.native_bar = app.data.system_chrome;
    cpui::run(window_options(&app), app)?;
    Ok(())
}
fn window_options(app: &Deck) -> Options {
    app.layout.options(
        Options::new("Deckiyo")
            .fonts(app.data.fonts.set())
            .size(1180, 790)
            .min_size(740, 550)
            .centered()
            .decorations(cfg!(target_os = "macos") || app.native_bar)
            .integrated_title_bar(cfg!(target_os = "macos") && !app.native_bar)
            .themes(
                app.data.fonts.theme(&app.data, false),
                app.data.fonts.theme(&app.data, true),
            )
            .appearance(appearance(app.data.dark))
            .locale(app.data.lang.native())
            .icon(app.logo.clone()),
    )
}
fn icon(ui: &mut Ui<'_>, i: I, text: &str) -> bool {
    ui.button(text)
        .ghost()
        .icon(i)
        .icon_only()
        .tooltip(text)
        .clicked()
}
fn hit(ui: &mut Ui<'_>, r: Response) -> bool {
    if r.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    r.clicked()
}
fn line(ui: &mut Ui<'_>) {
    let col = ui.theme().border;
    ui.row().h(1).w_fill().bg(col);
}
fn open_folder(d: &std::path::Path) -> std::io::Result<()> {
    let cmd = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(cmd).arg(d).spawn().map(|_| ())
}
impl Deck {
    fn settings(&mut self, ui: &mut Ui<'_>) {
        self.prefs.reopen();
        self.agents.editor = None;
        self.edit_exe = self.data.exe.to_string_lossy().into_owned();

        ui.open_dialog("prefs");
    }
    fn action(&mut self, ui: &mut Ui<'_>, act: &'static str) {
        // Navigation is independent of the jobs. Guard disruptive changes
        // at their controls, so even a background chat leaves settings usable.
        match act {
            "new" if self.workspaces.managed(&self.data.cwd) => {
                self.fresh_workspace(self.workspaces.temporary(&self.data.cwd))
            }
            "new" => self.switch(None),
            key @ ("skills" | "mcp" | "schedules" | "config") if !self.agent().native() => {
                self.backend_page(key)
            }
            key if manage::page(key) => self.open_manage(ui, key),
            "config" => self.hub.show_config(&self.data.exe, &self.data.cwd),
            "find" => {
                self.search = Default::default();
                ui.open_dialog("find");
            }

            "prefs" => self.settings(ui),
            "workspace" => ui.show_file_dialog(
                "workspace",
                FileDialog::open_folder()
                    .title(self.data.lang.t("workspace"))
                    .directory(&self.data.cwd),
            ),
            _ => {}
        }
    }
    fn sidebar(&mut self, ui: &mut Ui<'_>, width: f32) {
        let l = self.data.lang;
        let t = ui.theme();
        let bg = t.background;
        ui.column()
            .w(width)
            .h_fill()
            .rounded(10)
            .px(12)
            .pt(13)
            .pb(14)
            .bg(bg)
            .children(|ui| {
                for (key, i, keycap) in [
                    ("new", I::Plus, ""),
                    ("find", I::Search, "K"),
                    ("skills", I::Sparkle, ""),
                    ("mcp", I::Server, ""),
                    ("schedules", I::Clock, ""),
                    ("config", I::Settings, ""),
                ] {
                    let main = key == "new";
                    let col = if main {
                        t.accent_foreground
                    } else {
                        t.foreground
                    };
                    let (_, r) = ui
                        .row()
                        .w_fill()
                        .h(if main { 39 } else { 35 })
                        .mb(if main { 10 } else { 2 })
                        .px(12)
                        .gap(11)
                        .rounded(10)
                        .bg(if main {
                            t.accent
                        } else if self.hub.page == key {
                            t.muted
                        } else {
                            bg
                        })
                        .hover(|s| s.bg(if main { t.accent_hover } else { t.muted }))
                        .children_with_response(|ui| {
                            ui.icon(i).size(18).text_color(col);
                            ui.text(l.t(key)).text_color(col).font_medium();
                            ui.spacer();
                            if main {
                                ui.icon(I::ChevronDown).size(16).text_color(col);
                            } else if !keycap.is_empty() {
                                let key = if cfg!(target_os = "macos") {
                                    "⌘"
                                } else {
                                    "Ctrl "
                                };
                                ui.text(format!("{key}{keycap}")).text_size(12).muted();
                            }
                        });
                    if main {
                        self.new_menu(ui, &r);
                    } else if hit(ui, r) {
                        self.action(ui, key);
                    }
                }
                ui.row().h(10);
                self.history_tree(ui);
                line(ui);
                ui.row().w_fill().pt(9).pr(8).gap(6).children(|ui| {
                    if icon(ui, I::Gear, l.t("settings")) {
                        self.action(ui, "prefs");
                    }
                    if !self.agent().native() {
                        if ui
                            .button(self.agent().name())
                            .ghost()
                            .small()
                            .icon_end(I::ChevronDown)
                            .w_fill()
                            .tooltip(l.t("agents"))
                            .clicked()
                        {
                            self.agent_settings(ui, self.agent())
                        }
                        return;
                    }
                    let status = ui
                        .row()
                        .w_fill()
                        .h(32)
                        .gap(7)
                        .children_with_response(|ui| {
                            ui.text("CodeWhale").font_medium().text_size(13);
                            if !self.version.is_empty() {
                                ui.text(format!("v{}", self.version))
                                    .text_size(12)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            } else {
                                ui.spacer();
                            }
                            ui.row()
                                .size(8, 8)
                                .rounded(4)
                                .bg(if self.probing.is_some() {
                                    t.warning
                                } else if self.version.is_empty() {
                                    t.danger
                                } else {
                                    t.success
                                });
                        })
                        .1;
                    ui.tooltip(
                        &status,
                        l.t(if self.probing.is_some() {
                            "checking"
                        } else if self.version.is_empty() {
                            "unavailable"
                        } else {
                            "ready"
                        }),
                    );
                    if hit(ui, status) {
                        self.engine_settings(ui);
                    }
                });
            });
    }
    fn header(&mut self, ui: &mut Ui<'_>, sidebar: bool) {
        let t = ui.theme();
        let l = self.data.lang;
        let inset = ui.title_bar_insets();
        // The native frame already supplies the title and drag region.
        let header = ui.row().w_fill();
        let header = if self.native_bar {
            header.h(34)
        } else {
            header.drag_window().h(40_f32.max(inset.height))
        };
        header
            .pl(6. + inset.left)
            .pr(6. + inset.right)
            .gap(2)
            .children(|ui| {
                if ui.window_size().0 < 875. {
                    let nav = ui
                        .button(l.t("toggle"))
                        .icon(I::Menu)
                        .icon_only()
                        .ghost()
                        .response();
                    ui.dropdown_menu(&nav).children(|ui| {
                        for (key, i) in [
                            ("find", I::Search),
                            ("skills", I::Sparkle),
                            ("mcp", I::Server),
                            ("schedules", I::Clock),
                            ("config", I::Settings),
                        ] {
                            if ui.menu_item(l.t(key)).icon(i).clicked() {
                                self.action(ui, key);
                            }
                        }
                    });
                } else if icon(
                    ui,
                    if sidebar {
                        I::Sidebar
                    } else {
                        I::SidebarCollapsed
                    },
                    l.t("toggle"),
                ) {
                    self.collapsed = !self.collapsed;
                }
                if !self.native_bar {
                    ui.row().gap(8).px(6).children(|ui| {
                        ui.image(&self.logo).size(23, 23);
                        ui.text("Deckiyo")
                            .font_bold()
                            .text_size(16)
                            .letter_spacing(-0.35);
                    });
                }
                if !sidebar {
                    let r = ui
                        .button(l.t("new"))
                        .ghost()
                        .icon(I::Plus)
                        .icon_only()
                        .tooltip(l.t("new"))
                        .response();
                    self.new_menu(ui, &r);
                }
                ui.column().w(1).h(17).bg(t.border_strong);
                let cwd = &self.data.cwd;
                let resp = ui
                    .row()
                    .gap(9)
                    .px(9)
                    .h(29)
                    .bg(t.background)
                    .rounded(7)
                    .hover(|s| s.bg(t.muted))
                    .children_with_response(|ui| {
                        ui.icon(if self.workspaces.temporary(cwd) {
                            I::Timer
                        } else {
                            I::FolderOpen
                        })
                        .size(18)
                        .text_color(t.muted_foreground);
                        ui.text(short(&self.workspaces.label(cwd, l), 22))
                            .font_semibold();
                        ui.icon(I::ChevronDown)
                            .size(14)
                            .text_color(t.muted_foreground);
                    })
                    .1;
                ui.tooltip(
                    &resp,
                    format!(
                        "{}\n{}",
                        l.t(if self.workspaces.temporary(cwd) {
                            "temporary_note"
                        } else {
                            "new_workspace"
                        }),
                        cwd.display()
                    ),
                );
                if hit(ui, resp) {
                    self.action(ui, "workspace");
                }
                if let Some(i) = self.selected
                    && self.hub.page.is_empty()
                {
                    ui.icon(I::ChevronRight)
                        .size(14)
                        .text_color(t.muted_foreground);
                    ui.text(&self.data.chats[i].title)
                        .truncate()
                        .w_fill()
                        .muted();
                    if self.data.chats[i].agent.native()
                        && let Some(id) = &self.data.chats[i].session
                        && self.current_run().is_none()
                        && icon(ui, I::Receipt, l.t("session_receipts"))
                    {
                        self.hub.receipt(ui, &self.data, id);
                    }
                    if ui
                        .button(l.t("hidden_chat"))
                        .icon(I::Trash)
                        .icon_only()
                        .ghost()
                        .disabled(self.current_run().is_some())
                        .tooltip(l.t("hidden_chat"))
                        .clicked()
                    {
                        self.begin_history_action(ui, history::HistoryAction::Delete(i));
                    }
                } else {
                    ui.spacer();
                }
                self.task_alerts(ui);
                self.jobs_button(ui);
                let open = folder_actions::workspace_button(ui, l);
                ui.dropdown_menu(&open)
                    .align(cpui::Align::End)
                    .children(|ui| {
                        folder_actions::menu(ui, l, &self.data.cwd, &self.data.editors);
                    });
                if icon(
                    ui,
                    if self.data.dark { I::Sun } else { I::Moon },
                    l.t("theme"),
                ) {
                    self.data.dark = !self.data.dark;
                    ui.set_appearance(appearance(self.data.dark));
                    self.save_preferences();
                }
                if !sidebar && icon(ui, I::Gear, l.t("settings")) {
                    self.action(ui, "prefs");
                }
                self.controls(ui);
            });
    }
    fn welcome(&mut self, ui: &mut Ui<'_>, w: f32, h: f32) {
        let l = self.data.lang;
        let compact = h < 680.;
        ui.column()
            .fill()
            .items_center()
            .justify_center()
            .pb(if compact { 36 } else { 92 })
            .children(|ui| {
                let size = if h < 610. {
                    190
                } else if compact {
                    254
                } else {
                    370
                };
                ui.image(&self.welcome_art).size(size, size as f32 / 2.625);
                ui.row()
                    .pt(if compact { 5 } else { 12 })
                    .pb(if compact { 18 } else { 30 })
                    .children(|ui| {
                        ui.text(l.t("welcome"))
                            .font_bold()
                            .text_size(if compact { 25 } else { 30 })
                            .letter_spacing(-0.6);
                    });
                self.composer(ui, w, compact);
                if self.agent().native() {
                    self.install_hint(ui, w)
                }
            });
    }
    fn dialogs(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        self.preferences_dialog(ui);
        ui.dialog("licenses").title(l.t("licenses")).children(|ui| {
            ui.scroll().w_fill().h(310).gap(10).children(|ui| {
                ui.text(include_str!("../NOTICE")).w_fill().selectable();
                ui.text(include_str!("../licenses/WINC-NOTICE"))
                    .w_fill()
                    .selectable();
                ui.text(include_str!("../licenses/CPUI-NOTICE"))
                    .w_fill()
                    .selectable();
                ui.text(include_str!("../licenses/WINC-LICENSE"))
                    .w_fill()
                    .selectable()
                    .text_size(12);
                ui.text(include_str!("../licenses/CPUI-LICENSE"))
                    .w_fill()
                    .selectable()
                    .text_size(12);
            });
            if ui.button(l.t("close")).clicked() {
                ui.close_dialog("licenses");
            }
        });
        self.attachment_preview(ui);
        self.images.dialog(ui, self.data.lang);
        self.directory_dialog(ui);
        self.search_dialog(ui);
        self.permission_dialogs(ui);
        self.history_dialogs(ui);
    }
}
impl App for Deck {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.banner(ui) {
            return;
        }
        self.track_window(ui);
        if !ui.dropped_files().is_empty() {
            self.dropped_projects(ui);
        }
        self.poll();
        self.restore_layout(ui);
        self.updates.poll(ui);
        self.hub.poll(ui);
        if let Some(msg) = self.center.finish(self.data.lang) {
            ui.toast(msg);
        }
        self.poll_routes(ui);
        if let Some(key) = self.hub.changed.take() {
            if key == hub::SKILL_SCAN {
                self.output_changed();
            }
            ui.toast(
                self.data
                    .lang
                    .t(if key == hub::SKILL_SCAN && self.output_pending() {
                        "output_pending"
                    } else {
                        "saved"
                    }),
            );
            self.probe();
        }
        if self.desktop.exiting && !self.any_running() {
            ui.quit();
            return;
        }
        if self.local_history.is_some()
            || self.syncing.is_some()
            || self.details.is_some()
            || self.probing.is_some()
            || self.any_running()
        {
            ui.request_repaint_after(Duration::from_millis(45));
        }
        if !self.notice.is_empty() {
            ui.toast(std::mem::take(&mut self.notice));
        }
        if let Some(p) = ui
            .file_dialog_result("workspace")
            .and_then(|v| v.first())
            .cloned()
        {
            self.change_workspace(p);
        }
        if let Some(p) = ui
            .file_dialog_result("new-directory")
            .and_then(|v| v.first())
            .cloned()
        {
            self.start_at(p);
        }
        if let Some(p) = ui.file_dialog_result("binary").and_then(|v| v.first()) {
            self.edit_exe = p.to_string_lossy().into_owned();
        }
        if let Some(paths) = ui.file_dialog_result("reference") {
            self.attach_paths(paths.to_vec());
        }
        let modal = [
            "scheduled-approval",
            "close-pilotdeck",
            "rename-chat",
            "attachment-preview",
            images::DIALOG,
            "directory",
            "find",
            "prefs",
            "delete",
            "edit",
            "yolo",
            "default-edit",
            "default-yolo",
        ]
        .iter()
        .any(|s| ui.is_dialog_open(*s));
        if !modal
            && ![
                "route-save",
                "route-clear",
                "apply-native",
                "engine-report",
                "manage-confirm",
                "licenses",
            ]
            .iter()
            .any(|k| ui.is_dialog_open(*k))
        {
            for (ch, key) in [
                ('n', "new"),
                ('k', "find"),
                ('o', "workspace"),
                (',', "prefs"),
            ] {
                if ui.shortcut_pressed(Shortcut::command(ch)) {
                    self.action(ui, key);
                }
            }
        }
        let (width, h) = ui.window_size();
        let show = !self.collapsed && width >= 875.;
        let side = self.sidebar_size(width);
        let slide = ui.animate_with(
            "sidebar-slide",
            if show { 1. } else { 0. },
            cpui::Motion::new(0.21).cubic_bezier(0.2, 0., 0., 1.),
        );
        let rail = if slide < 0.04 {
            0.
        } else {
            (side + 6.) * slide
        };
        let w = (width - rail - 84.).min(738.);
        let bg = ui.theme().background;
        ui.column()
            .fill()
            .px(6)
            .pt(4)
            .pb(6)
            .gap(4)
            .bg(chrome::frame(&self.data))
            .children(|ui| {
                self.header(ui, show);
                ui.row().fill().children(|ui| {
                    ui.column()
                        .w(rail)
                        .h_fill()
                        .overflow_hidden()
                        .translate(rail - side - 6., 0)
                        .children(|ui| {
                            if rail > 0.1 {
                                self.sidebar(ui, side);
                            }
                        });
                    ui.column()
                        .fill()
                        .rounded(10)
                        .bg(bg)
                        .items_center()
                        .children(|ui| {
                            if !self.agent().native()
                                && matches!(
                                    self.hub.page,
                                    "skills" | "mcp" | "schedules" | "config"
                                )
                            {
                                self.multi_view(ui)
                            } else if manage::page(self.hub.page) {
                                self.manage_view(ui);
                            } else if self.hub.page == "routes" {
                                self.route_view(ui);
                            } else if !self.hub.page.is_empty() {
                                if self.output_pending() {
                                    let l = self.data.lang;
                                    let idle = self.can_restart_for_output();
                                    ui.row().w_fill().px(16).py(8).gap(10).children(|ui| {
                                        ui.text(l.t(if idle {
                                            "output_restart_help"
                                        } else {
                                            "output_busy"
                                        }))
                                        .muted()
                                        .text_size(12)
                                        .w_fill();
                                        if ui
                                            .button(l.t("output_restart"))
                                            .small()
                                            .icon(I::Refresh)
                                            .disabled(!idle)
                                            .clicked()
                                        {
                                            self.check_runtime(
                                                manage::RuntimeChange::Restart,
                                                ui.waker(),
                                            );
                                        }
                                    });
                                }
                                self.hub.view(ui, &self.data, &self.models);
                            } else if self.selected.is_none() {
                                self.welcome(ui, w, h);
                            } else {
                                self.mark_schedule_seen(self.selected.unwrap());
                                let chat = &mut self.data.chats[self.selected.unwrap()];
                                chat.live.unread = false;
                                let id = chat.live.id;
                                ui.key(("conversation", id), |ui| self.conversation(ui, w, h));
                            }
                        });
                    if show && slide >= 0.999 {
                        self.sidebar_handle(ui, width, side);
                    }
                });
            });
        self.approval_dialog(
            ui,
            modal
                || [
                    "manage-confirm",
                    "route-save",
                    "route-discard",
                    "add-provider-models",
                    "apply-native",
                    "engine-report",
                    "licenses",
                ]
                .iter()
                .any(|id| ui.is_dialog_open(*id)),
        );
        self.manage_dialog(ui);
        self.route_dialogs(ui);
        self.hub.dialogs(ui, &self.data);
        self.dialogs(ui);
        self.close_dialog(ui);
    }
    fn update(&mut self, app: &mut cpui::AppControl<'_>) {
        self.desktop_update(app);
        self.tick_local_tasks(app.waker());
    }
    fn close_requested(&mut self, window: cpui::Window) -> bool {
        window != cpui::Window::MAIN || self.request_window_close()
    }
}
#[cfg(test)]
mod tests;
