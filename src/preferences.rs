use super::*;
use crate::agents::Agent;
use cpui::{Place, Scrollbar};
mod instructions;
mod output;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    General,
    Appearance,
    Instructions,
    Models,
    Agents,
    Editors,
    Shortcuts,
    About,
}

impl Page {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Agents,
        Self::Editors,
        Self::Shortcuts,
        Self::About,
    ];
    fn label(self, l: Lang) -> &'static str {
        match self {
            Self::General => l.t("general"),
            Self::Appearance => l.t("appearance"),
            Self::Instructions => l.t("global_instructions"),
            Self::Models => l.t("routes"),
            Self::Agents => l.t("agents"),
            Self::Editors => l.t("editors"),
            Self::Shortcuts => l.t("shortcuts"),
            Self::About => l.t("prefs_about"),
        }
    }
    fn icon(self) -> I {
        match self {
            Self::General => I::Settings,
            Self::Appearance => I::Palette,
            Self::Instructions => I::FileText,
            Self::Models => I::Cube,
            Self::Agents => I::Cube,
            Self::Editors => I::Code,
            Self::Shortcuts => I::Keyboard,
            Self::About => I::Info,
        }
    }
}

#[derive(Default)]
pub struct Preferences {
    page: Page,
    pub(crate) backend: Agent,
    folded: bool,
    pub(crate) query: String,
    login: Option<Option<bool>>,
    editor: Option<EditorForm>,
    instructions: instructions::Form,
    output: Option<output::Form>,
    fonts: crate::fonts::Picker,
}

impl Preferences {
    pub(crate) fn reopen(&mut self) {
        let drafts = std::mem::take(&mut self.instructions);
        *self = Self::default();
        if drafts.dirty() {
            self.instructions = drafts;
        }
    }
}

fn tint(t: Theme, light: f32, dark: f32) -> Color {
    if t.is_dark() {
        t.background.mix(c(0xffffff), dark)
    } else {
        t.background.mix(c(0), light)
    }
}
pub(crate) fn group_fill(t: Theme) -> Color {
    tint(t, 0.03, 0.035)
}
fn nav_button(ui: &mut Ui<'_>, name: &str, selected: bool, draw: impl FnOnce(&mut Ui<'_>)) -> bool {
    let t = ui.theme();
    let bg = if selected {
        tint(t, 0.07, 0.12)
    } else {
        group_fill(t)
    };
    ui.row().w_fill().rounded(6).bg(bg).children(|ui| {
        let button = ui.button("").ghost().w_fill().aria_label(name).response();
        ui.row()
            .absolute()
            .inset(0)
            .px(8)
            .gap(8)
            .items_center()
            .children(draw);
        button.clicked()
    })
}

pub(crate) fn group(ui: &mut Ui<'_>, name: &str, body: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    let bg = group_fill(t);
    ui.column().w_fill().children(|ui| {
        ui.row().w_fill().h(30).items_center().children(|ui| {
            ui.text(name)
                .font_semibold()
                .text_size(14)
                .w_fill()
                .truncate();
        });
        ui.column()
            .w_fill()
            .px(14)
            .py(3)
            .rounded(10)
            .border(1, t.border)
            .bg(bg)
            .children(body);
    });
}

pub(crate) fn field(ui: &mut Ui<'_>, label: &str, help: &str, control: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .min_h(if help.is_empty() { 44 } else { 58 })
        .gap(14)
        .py(8)
        .items_center()
        .children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text(label).w_fill().font_medium();
                if !help.is_empty() {
                    ui.text(help).text_size(12).muted().line_height(18).w_fill();
                }
            });
            control(ui);
        });
}

fn matches(query: &str, keys: &[&'static str]) -> bool {
    query.is_empty()
        || keys.iter().any(|key| {
            [Lang::Zh, Lang::En]
                .iter()
                .any(|l| l.t(key).to_lowercase().contains(query))
        })
}

// Keep CPUI's native modal focus, dismissal and scrim. The inner panel has its
// own bounds because the built-in dialog body is limited to 512 logical pixels.
pub(crate) fn panel(
    ui: &mut Ui<'_>,
    id: &'static str,
    w: f32,
    h: f32,
    draw: impl FnOnce(&mut Ui<'_>),
) {
    let mut t = ui.theme();
    let mut shell = t;
    shell.surface = shell.surface.alpha(0.);
    shell.border = shell.border.alpha(0.);
    shell.shadow = shell.shadow.alpha(0.);
    shell.spacing = 0.;
    t.control_height = 28.;
    t.control_height_sm = 26.;
    t.radius = 6.;
    t.radius_lg = 10.;
    let open = ui.is_dialog_open(id);
    let fade = ui.animate(("panel-opacity", id), if open { 1. } else { 0. });
    ui.with_theme(shell, |ui| {
        ui.dialog(id).children(|ui| {
            ui.with_theme(t, |ui| {
                ui.overlay(Place::Center)
                    .size(w, h)
                    .rounded(12)
                    .overflow_hidden()
                    .shadow(36, 12, t.shadow)
                    .bg(t.background)
                    .border(1, t.border)
                    .opacity(fade)
                    .offset(0., (1. - fade) * 6.)
                    .children(draw);
            });
        });
    });
}

impl Deck {
    fn show_backend_preferences(&mut self, a: Agent) {
        self.prefs.query.clear();
        self.prefs.page = Page::Agents;
        self.prefs.folded = false;
        self.prefs.backend = a;
    }

    pub fn agent_settings(&mut self, ui: &mut Ui<'_>, a: Agent) {
        self.action(ui, "prefs");
        self.show_backend_preferences(a);
    }
    pub(crate) fn open_backend_models(&mut self, ui: &mut Ui<'_>) {
        let agent = self.agent();
        if agent.native() {
            self.open_routes(ui);
        } else {
            self.agent_settings(ui, agent);
            self.prefs.page = Page::Models;
        }
    }
    pub fn engine_settings(&mut self, ui: &mut Ui<'_>) {
        self.agent_settings(ui, Agent::CodeWhale);
    }
    pub fn preferences_dialog(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if let Some(file) = ui
            .file_dialog_result("editor-file")
            .and_then(|files| files.first())
            && let Some(form) = &mut self.prefs.editor
        {
            form.path = file.to_string_lossy().into_owned();
            if form.name.trim().is_empty() {
                form.name = file
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
            }
            form.error = None;
        }
        let (ww, wh) = ui.window_size();
        let (w, h) = ((ww - 64.).min(800.), (wh - 64.).min(560.));
        panel(ui, "prefs", w, h, |ui| {
            let t = ui.theme();
            ui.row().fill().items_stretch().children(|ui| {
                self.preferences_nav(ui, l, w);
                let page = self.prefs.page;
                let search = self.prefs.query.trim().to_lowercase();
                let detail = search.is_empty() && matches!(page, Page::Instructions | Page::Models);
                ui.column().fill().children(|ui| {
                    ui.row().w_fill().h(52).pl(20).pr(12).gap(5).children(|ui| {
                        if !detail || w >= 740. {
                            ui.text(l.t("settings")).muted();
                            ui.icon(I::ChevronRight)
                                .size(12)
                                .text_color(t.muted_foreground);
                        }
                        if !search.is_empty() {
                            ui.text(l.t("prefs_results")).font_semibold();
                        } else if matches!(page, Page::Agents | Page::Instructions | Page::Models) {
                            ui.text(l.t("agents")).muted();
                            ui.icon(I::ChevronRight)
                                .size(12)
                                .text_color(t.muted_foreground);
                            if detail {
                                if ui
                                    .button(self.prefs.backend.name())
                                    .small()
                                    .ghost()
                                    .clicked()
                                {
                                    self.show_backend_preferences(self.prefs.backend);
                                    ui.request_repaint();
                                }
                                ui.icon(I::ChevronRight)
                                    .size(12)
                                    .text_color(t.muted_foreground);
                                ui.text(page.label(l)).font_semibold().w_fill().truncate();
                            } else {
                                ui.text(self.prefs.backend.name()).font_semibold();
                            }
                        } else {
                            ui.text(page.label(l)).font_semibold();
                        }
                        if !detail {
                            ui.spacer();
                        }
                        if icon(ui, I::Close, l.t("close")) {
                            ui.close_dialog("prefs");
                        }
                    });
                    if detail {
                        let a = self.prefs.backend;
                        ui.key((page, a.short()), |ui| {
                            if page == Page::Models {
                                ui.scroll()
                                    .fill()
                                    .px(20)
                                    .pb(24)
                                    .gap(8)
                                    .scrollbar(Scrollbar::Scroll)
                                    .children(|ui| self.backend_model_settings(ui, a));
                            } else if a.native() {
                                self.instruction_preferences(ui, l);
                            } else {
                                self.external_instructions(ui, a);
                            }
                        });
                        return;
                    }
                    ui.key((page, self.prefs.backend.short(), &search), |ui| {
                        ui.scroll()
                            .fill()
                            .px(20)
                            .pb(24)
                            .gap(16)
                            .scrollbar(Scrollbar::Scroll)
                            .children(|ui| {
                                let mut found = false;
                                for p in Page::ALL {
                                    if !search.is_empty() || page == p {
                                        let query = if [Lang::Zh, Lang::En]
                                            .iter()
                                            .any(|l| p.label(*l).to_lowercase().contains(&search))
                                        {
                                            ""
                                        } else {
                                            &search
                                        };
                                        ui.key(p, |ui| {
                                            found |= self.preferences_page(ui, l, p, query);
                                        });
                                    }
                                }
                                if !found {
                                    ui.text(l.t("prefs_empty")).muted();
                                }
                            });
                    });
                });
            });
        });
    }

    fn preferences_nav(&mut self, ui: &mut Ui<'_>, l: Lang, w: f32) {
        let t = ui.theme();
        let bg = tint(t, 0.03, 0.035);
        ui.column()
            .w(if w < 740. { 184 } else { 200 })
            .h_fill()
            .bg(bg)
            .rounded_l(12)
            .px(8)
            .pt(12)
            .gap(8)
            .children(|ui| {
                ui.text_input(&mut self.prefs.query)
                    .icon(I::Search)
                    .placeholder(l.t("prefs_search"))
                    .aria_label(l.t("prefs_search"))
                    .clearable()
                    .h(28)
                    .w_fill();
                ui.scroll()
                    .fill()
                    .gap(3)
                    .scrollbar(Scrollbar::Scroll)
                    .children(|ui| {
                        for page in Page::ALL {
                            let expanded = !self.prefs.folded;
                            let backend_page = matches!(
                                self.prefs.page,
                                Page::Agents | Page::Instructions | Page::Models
                            );
                            let searching = !self.prefs.query.trim().is_empty();
                            let parent = page == Page::Agents;
                            let active = !searching
                                && if parent {
                                    backend_page && !expanded
                                } else {
                                    page == self.prefs.page
                                };
                            let label = page.label(l);
                            let clicked = ui.key(page, |ui| {
                                nav_button(ui, label, active, |ui| {
                                    ui.icon(page.icon()).size(16);
                                    ui.text(label)
                                        .text_size(if w < 740. { 13 } else { 14 })
                                        .w_fill()
                                        .truncate();
                                    if parent {
                                        ui.icon(if expanded {
                                            I::ChevronDown
                                        } else {
                                            I::ChevronRight
                                        })
                                        .size(14)
                                        .text_color(t.muted_foreground);
                                    }
                                })
                            });
                            if clicked {
                                if parent {
                                    if expanded && backend_page && !searching {
                                        self.prefs.folded = true;
                                    } else {
                                        self.show_backend_preferences(self.prefs.backend);
                                    }
                                } else {
                                    self.prefs.page = page;
                                    self.prefs.query.clear();
                                }
                                ui.request_repaint();
                            }
                            if parent && !self.prefs.folded {
                                for agent in Agent::ALL {
                                    let active =
                                        backend_page && agent == self.prefs.backend && !searching;
                                    let label = format!("{} · {}", l.t("settings"), agent.name());
                                    let clicked = ui.key(("prefs-backend", agent.short()), |ui| {
                                        ui.row().w_fill().pl(18).children(|ui| {
                                            nav_button(ui, &label, active, |ui| {
                                                ui.image(agent.icon(t.is_dark())).size(16, 16);
                                                ui.text(agent.name())
                                                    .text_size(13)
                                                    .w_fill()
                                                    .truncate();
                                                if self.data.agents.default == agent {
                                                    ui.icon(I::Check)
                                                        .size(14)
                                                        .text_color(t.ring)
                                                        .tooltip(l.t("backend_default"));
                                                }
                                            })
                                        })
                                    });
                                    if clicked {
                                        self.show_backend_preferences(agent);
                                        ui.request_repaint();
                                    }
                                }
                            }
                        }
                    });
            });
    }

    fn preferences_page(&mut self, ui: &mut Ui<'_>, l: Lang, page: Page, q: &str) -> bool {
        let mut found = false;
        match page {
            Page::General => {
                let lang = matches(
                    q,
                    &["prefs_interface", "language", "locale_en", "locale_zh"],
                );
                let appearance = matches(q, &["prefs_interface", "appearance"]);
                if lang || appearance {
                    found = true;
                    group(ui, l.t("prefs_interface"), |ui| {
                        if lang {
                            field(ui, l.t("language"), "", |ui| {
                                if ui
                                    .select(
                                        &mut self.data.lang,
                                        &[
                                            (Lang::Zh, l.t("locale_zh")),
                                            (Lang::En, l.t("locale_en")),
                                        ],
                                    )
                                    .w(190)
                                    .changed()
                                {
                                    ui.set_locale(self.data.lang.native());
                                    self.save_preferences();
                                }
                            });
                        }
                        if appearance {
                            if lang {
                                line(ui);
                            }
                            field(ui, l.t("appearance"), "", |ui| {
                                if ui
                                    .button(chrome::chosen(&self.data, self.data.dark).name(l))
                                    .icon(I::Palette)
                                    .icon_end(I::ChevronRight)
                                    .ghost()
                                    .clicked()
                                {
                                    self.prefs.page = Page::Appearance;
                                    self.prefs.query.clear();
                                    ui.request_repaint();
                                }
                            });
                        }
                    });
                }
                if matches(q, &["notify_title", "notify_banner", "notify_sound"]) {
                    found = true;
                    group(ui, l.t("notify_title"), |ui| {
                        for (key, desc, mut on) in [
                            (
                                "notify_banner",
                                "notify_banner_info",
                                self.data.completion_banner,
                            ),
                            (
                                "notify_sound",
                                "notify_sound_info",
                                self.data.completion_sound,
                            ),
                        ] {
                            if key == "notify_sound" {
                                line(ui);
                            }
                            field(ui, l.t(key), l.t(desc), |ui| {
                                if ui.switch(&mut on, "").aria_label(l.t(key)).changed() {
                                    let old =
                                        (self.data.completion_banner, self.data.completion_sound);
                                    if key == "notify_sound" {
                                        self.data.completion_sound = on;
                                    } else {
                                        self.data.completion_banner = on;
                                    }
                                    if !self.save_preferences() {
                                        (self.data.completion_banner, self.data.completion_sound) =
                                            old;
                                    }
                                }
                            });
                        }
                        line(ui);
                        field(ui, l.t("notify_test"), "", |ui| {
                            if ui
                                .button(l.t("notify_test_action"))
                                .icon(I::Bell)
                                .disabled(
                                    !self.data.completion_sound && !self.data.completion_banner,
                                )
                                .clicked()
                            {
                                self.notify_complete(notifications::Completion::test());
                            }
                        });
                    });
                }
                if matches(
                    q,
                    &[
                        "relay_suggest",
                        "relay_suggest_help",
                        "relay_allow_wait",
                        "relay_allow_help",
                    ],
                ) {
                    found = true;
                    group(ui, l.t("prefs_chats"), |ui| {
                        field(ui, l.t("relay_allow_wait"), l.t("relay_allow_help"), |ui| {
                            let mut enabled = self.data.allow_quota_wait;
                            if ui
                                .switch(&mut enabled, "")
                                .aria_label(l.t("relay_allow_wait"))
                                .changed()
                            {
                                self.set_quota_wait_enabled(enabled);
                            }
                        });
                        field(ui, l.t("relay_suggest"), l.t("relay_suggest_help"), |ui| {
                            let mut enabled = self.data.suggest_followup;
                            if ui
                                .switch(&mut enabled, "")
                                .aria_label(l.t("relay_suggest"))
                                .changed()
                            {
                                self.data.suggest_followup = enabled;
                                if !self.save_preferences() {
                                    self.data.suggest_followup = !enabled;
                                }
                            }
                        });
                    });
                }
                if matches(
                    q,
                    &[
                        "prefs_window",
                        "close_behavior",
                        "close_ask",
                        "close_tray",
                        "close_exit",
                        "start_login",
                    ],
                ) {
                    found = true;
                    group(ui, l.t("prefs_window"), |ui| {
                        field(ui, l.t("close_behavior"), "", |ui| {
                            use crate::tray::CloseAction::*;
                            let mut next = self.data.close_action;
                            if ui
                                .select(
                                    &mut next,
                                    &[
                                        (Ask, l.t("close_ask")),
                                        (Tray, l.t("close_tray")),
                                        (Exit, l.t("close_exit")),
                                    ],
                                )
                                .w(190)
                                .changed()
                            {
                                self.set_close_action(next);
                            }
                        });
                        line(ui);
                        field(ui, l.t("start_login"), "", |ui| {
                            let current = *self
                                .prefs
                                .login
                                .get_or_insert_with(|| startup::enabled().ok());
                            if let Some(mut enabled) = current {
                                if ui
                                    .switch(&mut enabled, "")
                                    .aria_label(l.t("start_login"))
                                    .disabled(self.file.is_none())
                                    .changed()
                                {
                                    if startup::set(enabled).is_err() {
                                        ui.toast(l.t("start_failed"));
                                    }
                                    self.prefs.login = Some(startup::enabled().ok());
                                }
                            } else {
                                ui.text(l.t("start_unknown")).muted().text_size(12);
                            }
                        });
                    });
                }
                if matches(q, &["prefs_storage", "prefs_dir", "privacy"])
                    || ".pilot-deck".contains(q)
                {
                    found = true;
                    group(ui, l.t("prefs_storage"), |ui| {
                        field(ui, l.t("prefs_dir"), l.t("privacy"), |ui| {
                            ui.text("~/.pilot-deck/")
                                .mono()
                                .muted()
                                .text_size(12)
                                .selectable();
                            if icon(ui, I::FolderOpen, l.t("open"))
                                && let Some(path) = &self.file
                                && open_folder(path).is_err()
                            {
                                ui.toast(l.t("file_open_error"));
                            }
                        });
                    });
                }
            }
            Page::Appearance => {
                if matches(
                    q,
                    &[
                        "prefs_window",
                        "title_style",
                        "title_integrated",
                        "title_native",
                    ],
                ) {
                    found = true;
                    group(ui, l.t("prefs_window"), |ui| self.title_style(ui));
                }
                if matches(q, &["prefs_themes", "theme", "light", "dark"])
                    || chrome::THEMES.iter().any(|p| {
                        p.id.contains(q)
                            || [Lang::Zh, Lang::En]
                                .iter()
                                .any(|&l| p.name(l).to_lowercase().contains(q))
                    })
                {
                    found = true;
                    ui.column().w_fill().gap(8).children(|ui| self.palette(ui));
                }
                if matches(
                    q,
                    &["fonts", "font_ui", "font_chat", "font_code", "font_size"],
                ) {
                    found = true;
                    group(ui, l.t("fonts"), |ui| {
                        if self.prefs.fonts.draw(ui, &mut self.data.fonts, l) {
                            ui.set_themes(
                                self.data.fonts.theme(&self.data, false),
                                self.data.fonts.theme(&self.data, true),
                            );
                            self.save_preferences();
                            ui.request_repaint();
                        }
                    });
                }
            }
            Page::Instructions | Page::Models => return false, // Rendered outside the page scroll area.
            Page::Agents => {
                if self.prefs.query.trim().is_empty() {
                    let agent = self.prefs.backend;
                    self.agents_panel(ui, agent);
                    if agent.native() {
                        self.codewhale_preferences(ui, l, "");
                    } else {
                        self.backend_chat_preferences(ui, l, agent, "");
                        self.backend_runtime_preferences(ui, agent);
                    }
                    return true;
                }
                let dark = ui.theme().is_dark();
                let name_match = Agent::ALL.iter().any(|a| a.name().eq_ignore_ascii_case(q));
                let shared = !name_match
                    && matches(
                        q,
                        &[
                            "agent_default",
                            "backend_default",
                            "binary",
                            "agent_path",
                            "agent_check",
                            "agent_default_model",
                            "default_permission",
                            "prefs_chats",
                            "prefs_executable",
                            "prefs_version",
                            "check_version",
                            "output_group",
                            "runtime_section",
                            "global_instructions",
                            "providers",
                            "routes",
                            "model",
                        ],
                    );
                let external = !name_match
                    && matches(
                        q,
                        &[
                            "agent_enable",
                            "backend_timeout",
                            "backend_instructions_help",
                            "backend_processes",
                            "multi_instructions",
                            "multi_delivery",
                            "agent_help",
                        ],
                    );
                let mut agents = Vec::new();
                if !q.is_empty() && !name_match {
                    found |= self.codewhale_preferences(ui, l, q);
                }
                for a in Agent::ALL {
                    if name_match && !a.name().eq_ignore_ascii_case(q) {
                        continue;
                    }
                    if a.name().to_lowercase().contains(q)
                        || (a != Agent::Acp
                            && matches(q, &["cli_daily", "cli_auto_install", "cli_install"]))
                        || (a == Agent::Muse && matches(q, &["muse_ask", "muse_setup"]))
                        || shared
                        || (!a.native() && external)
                        || (a == Agent::Codex
                            && matches(q, &["backend_tool_tokens", "backend_stream_retries"]))
                        || (matches!(a, Agent::Claude | Agent::Jcode)
                            && matches(q, &["output_limit"]))
                        || (matches!(a, Agent::Claude | Agent::Codex | Agent::Jcode)
                            && matches(
                                q,
                                &[
                                    "backend_request_retries",
                                    "latest_stable",
                                    "release_page",
                                    "install_help",
                                    "mode_yolo",
                                ],
                            ))
                        || (matches!(a, Agent::Claude | Agent::Codex)
                            && matches(q, &["multi_provider_hint", "multi_key", "multi_url"]))
                        || (!a.native() && a != Agent::Acp && matches(q, &["multi_import"]))
                        || (a == Agent::Acp && matches(q, &["agent_args", "agent_managed_hint"]))
                        || (a.builtin_acp()
                            && matches(
                                q,
                                &[
                                    "install_help",
                                    "release_page",
                                    "mode_yolo",
                                    "agent_plan",
                                    "backend_acp_limits",
                                ],
                            ))
                        || (a == Agent::Jcode
                            && matches(
                                q,
                                &[
                                    "multi_jcode_provider",
                                    "multi_jcode_delivery",
                                    "backend_backoff",
                                ],
                            ))
                    {
                        agents.push(a);
                    }
                }
                if !agents.is_empty() {
                    found = true;
                    let columns = if ui.window_size().0 < 820. { 2 } else { 3 };
                    ui.column().w_fill().gap(5).children(|ui| {
                        for row in agents.chunks(columns) {
                            ui.row().w_fill().gap(6).children(|ui| {
                                for &a in row {
                                    if nav_button(ui, a.name(), false, |ui| {
                                        ui.image(a.icon(dark)).size(16, 16);
                                        ui.text(a.name()).text_size(13).w_fill().truncate();
                                    }) {
                                        self.show_backend_preferences(a);
                                        ui.request_repaint();
                                    }
                                }
                                for _ in row.len()..columns {
                                    ui.row().w_fill();
                                }
                            });
                        }
                    });
                }
            }
            Page::Editors => {
                if matches(
                    q,
                    &[
                        "editors",
                        "editor_path",
                        "editor_name",
                        "editor_add",
                        "editors_help",
                    ],
                ) || self
                    .data
                    .editors
                    .iter()
                    .any(|e| e.name.to_lowercase().contains(q))
                {
                    found = true;
                    self.editor_settings(ui, l);
                }
            }
            Page::Shortcuts => {
                use crate::conversation::SendKey;
                let cmd = if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl"
                };
                if matches(
                    q,
                    &[
                        "send_key",
                        "send",
                        "prefs_input",
                        "prefs_newline",
                        "input_steer",
                    ],
                ) {
                    found = true;
                    group(ui, l.t("prefs_input"), |ui| {
                        field(ui, l.t("send_key"), "", |ui| {
                            let items = [SendKey::Enter, SendKey::Command, SendKey::Shift]
                                .map(|s| (s, s.label(l)));
                            if ui.select(&mut self.data.send_key, &items).w(200).changed() {
                                self.save_preferences();
                            }
                        });
                        for (key, label) in [
                            ("prefs_newline", self.data.send_key.newline(l).to_owned()),
                            ("input_steer", self.data.send_key.steer(l)),
                        ] {
                            line(ui);
                            field(ui, l.t(key), "", |ui| {
                                ui.text(label).mono().text_size(12);
                            });
                        }
                    });
                }
                for (key, items) in [
                    (
                        "prefs_app",
                        vec![
                            ("new", format!("{cmd} + N")),
                            ("find", format!("{cmd} + K")),
                            ("workspace", format!("{cmd} + O")),
                            ("settings", format!("{cmd} + ,")),
                        ],
                    ),
                    (
                        "prefs_navigation",
                        vec![
                            ("desk_find", format!("{cmd} + F")),
                            ("reopen_chat", format!("{cmd} + Shift + T")),
                        ],
                    ),
                ] {
                    let visible = items
                        .into_iter()
                        .filter(|(name, combo)| {
                            matches(q, &[key, name]) || combo.to_lowercase().contains(q)
                        })
                        .collect::<Vec<_>>();
                    if !visible.is_empty() {
                        found = true;
                        group(ui, l.t(key), |ui| {
                            for (i, (name, combo)) in visible.iter().enumerate() {
                                if i != 0 {
                                    line(ui);
                                }
                                field(ui, l.t(name), "", |ui| {
                                    let t = ui.theme();
                                    ui.row()
                                        .px(8)
                                        .h(23)
                                        .bg(t.background)
                                        .rounded(5)
                                        .border(1, t.border)
                                        .children(|ui| {
                                            ui.text(combo).mono().text_size(12);
                                        });
                                });
                            }
                        });
                    }
                }
            }
            Page::About => {
                if matches(
                    q,
                    &[
                        "prefs_version",
                        "licenses",
                        "app_updates",
                        "check_version",
                        "app_auto_check",
                        "app_auto_install",
                        "app_releases",
                    ],
                ) || "deckiyo".contains(q)
                    || "pilotdeck".contains(q)
                {
                    found = true;
                    ui.column()
                        .w_fill()
                        .items_center()
                        .pt(20)
                        .gap(8)
                        .children(|ui| {
                            ui.image(&self.logo).size(64, 64);
                            ui.text("Deckiyo").font_bold().text_size(21);
                            ui.text(format!(
                                "v{}  ·  {}",
                                env!("CARGO_PKG_VERSION"),
                                env!("CARGO_PKG_LICENSE")
                            ))
                            .muted();
                        });
                    self.update_preferences(ui, l);
                    group(ui, l.t("prefs_app"), |ui| {
                        field(ui, l.t("licenses"), "", |ui| {
                            if ui
                                .button(l.t("prefs_open"))
                                .ghost()
                                .icon_end(I::ChevronRight)
                                .clicked()
                            {
                                ui.open_dialog("licenses");
                            }
                        });
                    });
                }
            }
        }
        found
    }

    fn backend_chat_preferences(&mut self, ui: &mut Ui<'_>, l: Lang, a: Agent, q: &str) -> bool {
        let mut found = false;
        let permissions = matches(
            q,
            &[
                "prefs_chats",
                "default_permission",
                "mode_edit",
                "mode_yolo",
                "mode_read",
                "mode_chat",
            ],
        );
        let routes = matches(q, &["prefs_chats", "routes", "providers", "model"]);
        let instructions = instructions::search(q);
        if permissions || routes || instructions.is_some() {
            found = true;
            let title = if q.is_empty() {
                l.t("prefs_chats").to_string()
            } else {
                format!("{} · {}", a.name(), l.t("prefs_chats"))
            };
            group(ui, &title, |ui| {
                if permissions {
                    let help = match a {
                        Agent::CodeWhale => l.t("default_permission_help").to_string(),
                        Agent::Acp => l.t("agent_managed_hint").to_string(),
                        _ => l.t("backend_mode_help").replace("{agent}", a.name()),
                    };
                    field(ui, l.t("default_permission"), &help, |ui| {
                        if a == Agent::Acp {
                            ui.text(l.t("agent_managed")).text_size(13).muted();
                        } else if a.native() {
                            self.permission_picker(ui, permissions::Scope::Default);
                        } else {
                            self.backend_permission_picker(ui, a);
                        }
                    });
                }
                if routes {
                    if permissions {
                        line(ui);
                    }
                    if a.native() {
                        self.routes_link(ui, l);
                    } else {
                        field(
                            ui,
                            l.t("routes"),
                            &crate::short(&self.agent_profile_summary(a), 64),
                            |ui| {
                                if ui
                                    .button(l.t("manage"))
                                    .icon_end(I::ChevronRight)
                                    .ghost()
                                    .clicked()
                                {
                                    self.show_backend_preferences(a);
                                    self.prefs.page = Page::Models;
                                    ui.request_repaint();
                                }
                            },
                        );
                    }
                }
                if let Some(tab) = instructions {
                    if permissions || routes {
                        line(ui);
                    }
                    field(
                        ui,
                        l.t("global_instructions"),
                        l.t(if a.native() {
                            "instructions_agents"
                        } else {
                            "backend_instructions_scope"
                        }),
                        |ui| {
                            if ui
                                .button(l.t("prefs_open"))
                                .icon_end(I::ChevronRight)
                                .ghost()
                                .clicked()
                            {
                                self.show_backend_preferences(a);
                                self.prefs.page = Page::Instructions;
                                self.prefs.instructions.tab = tab;
                                ui.request_repaint();
                            }
                        },
                    );
                }
            });
        }
        found
    }

    fn codewhale_preferences(&mut self, ui: &mut Ui<'_>, l: Lang, q: &str) -> bool {
        let title = |key| {
            if q.is_empty() {
                l.t(key).to_owned()
            } else {
                format!("{} · {}", Agent::CodeWhale.name(), l.t(key))
            }
        };
        let mut found = self.backend_chat_preferences(ui, l, Agent::CodeWhale, q);
        if matches(
            q,
            &[
                "prefs_executable",
                "binary",
                "prefs_version",
                "check_version",
                "latest_stable",
                "download_cli",
                "install_help",
            ],
        ) {
            found = true;
            group(ui, &title("prefs_executable"), |ui| {
                self.release_controls(ui);
                line(ui);
                ui.column().w_fill().py(12).gap(8).children(|ui| {
                    let can_replace = self.can_replace_runtime();
                    ui.text(l.t("binary")).font_medium();
                    if !can_replace {
                        ui.text(l.t("binary_busy")).muted().text_size(12).w_fill();
                    }
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text_input(&mut self.edit_exe)
                            .w_fill()
                            .aria_label(l.t("binary"));
                        if ui.button(l.t("browse")).icon(I::FolderOpen).clicked() {
                            ui.show_file_dialog(
                                "binary",
                                FileDialog::open_file().title(l.t("binary")),
                            );
                        }
                        let path = PathBuf::from(self.edit_exe.trim().trim_matches('"'));
                        if ui
                            .button(l.t("save"))
                            .primary()
                            .disabled(!can_replace || path == self.data.exe)
                            .clicked()
                        {
                            if !path.is_absolute() || !path.is_file() {
                                ui.toast(l.t("missing_exe"));
                            } else {
                                self.check_runtime(
                                    crate::manage::RuntimeChange::Replace(path),
                                    ui.waker(),
                                );
                                ui.toast(l.t("task_checking"));
                            }
                        }
                    });
                });
            });
        }
        if matches(
            q,
            &[
                "output_group",
                "output_limit",
                "output_limit_help",
                "output_retry",
                "output_retries",
                "output_retry_help",
                "output_retries_help",
            ],
        ) || [
            "max_output_tokens",
            "reasoning_only",
            "on_output_limit",
            "max_reprompts",
        ]
        .iter()
        .any(|s| s.contains(q))
        {
            found = true;
            group(ui, &title("output_group"), |ui| self.output_controls(ui, l));
        }
        if matches(
            q,
            &[
                "runtime_section",
                "runtime_auto",
                "runtime_start",
                "runtime_retry",
                "runtime_start_help",
            ],
        ) {
            found = true;
            group(ui, &title("runtime_section"), |ui| {
                field(ui, l.t("runtime_auto"), l.t("runtime_start_help"), |ui| {
                    let mut on = self.data.runtime_autostart;
                    if ui
                        .switch(&mut on, "")
                        .aria_label(l.t("runtime_auto"))
                        .changed()
                    {
                        let root = self.data.runtime_workspace.clone();
                        self.set_runtime_auto(on, root);
                        if self.data.runtime_autostart {
                            self.start_runtime(ui.waker());
                        }
                    }
                });
                line(ui);
                let (status, path) = self.runtime_status();
                let root = path
                    .unwrap_or_else(|| self.runtime_root())
                    .display()
                    .to_string();
                ui.row().min_h(54).w_fill().gap(8).children(|ui| {
                    let t = ui.theme();
                    match status {
                        "runtime_connecting" => {
                            ui.spinner().size(13);
                        }
                        _ => {
                            ui.row().size(8, 8).rounded(4).bg(match status {
                                "runtime_failed" => t.danger,
                                "runtime_connected" => t.success,
                                _ => t.muted_foreground,
                            });
                        }
                    }
                    let info = ui
                        .column()
                        .w_fill()
                        .gap(2)
                        .children_with_response(|ui| {
                            ui.text(l.t(status)).font_medium();
                            ui.text(&root).muted().w_fill().text_size(12).truncate();
                        })
                        .1;
                    ui.tooltip(&info, &root);
                    if matches!(status, "runtime_failed" | "runtime_idle")
                        && ui
                            .button(l.t(if status == "runtime_failed" {
                                "runtime_retry"
                            } else {
                                "runtime_start"
                            }))
                            .icon(I::Play)
                            .clicked()
                    {
                        self.start_runtime(ui.waker());
                    }
                });
                if !self.workspaces.temporary(&self.data.cwd) && self.data.cwd.is_dir() {
                    let target = &self.data.cwd;
                    let planned = self.data.runtime_workspace.as_ref() == Some(target);
                    let mut on = planned;
                    let label = l.t("skill_root_next");
                    if ui.checkbox(&mut on, label).changed() {
                        self.set_runtime_auto(
                            self.data.runtime_autostart,
                            on.then(|| self.data.cwd.clone()),
                        );
                    }
                    if let Some(path) = &self.data.runtime_workspace {
                        ui.text(path.display())
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .selectable();
                    }
                }
            });
        }
        if matches(
            q,
            &["prefs_config", "prefs_config_help", "reasoning_effort"],
        ) {
            found = true;
            group(ui, &title("config"), |ui| {
                field(ui, l.t("prefs_config"), l.t("prefs_config_help"), |ui| {
                    if ui
                        .button(l.t("prefs_open"))
                        .ghost()
                        .icon_end(I::ChevronRight)
                        .clicked()
                    {
                        ui.close_dialog("prefs");
                        self.hub.show_config(&self.data.exe, &self.data.cwd);
                    }
                });
            });
        }
        found
    }

    fn routes_link(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let route = [self.routes.active.as_str(), self.routes.model.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
        let current = if route.is_empty() {
            l.t("prefs_provider_empty")
        } else {
            &route
        };
        field(ui, l.t("routes"), current, |ui| {
            if ui
                .button(l.t("manage"))
                .icon_end(I::ChevronRight)
                .ghost()
                .clicked()
            {
                ui.close_dialog("prefs");
                self.open_routes(ui);
            }
        });
    }
}

impl Deck {
    fn update_preferences(&mut self, ui: &mut Ui<'_>, l: Lang) {
        use crate::app_update::{self, Status::*};
        group(ui, l.t("app_updates"), |ui| {
            let mut check = false;
            let mut download = false;
            let status = &self.app_update.status;
            let current = app_update::current();
            let (text, help) = match status {
                Idle => (
                    format!("{}  v{current}", l.t("app_now")),
                    l.t("app_check_help"),
                ),
                Checking => (l.t("checking").to_owned(), ""),
                Checked(v, asset) => {
                    let help = match v.cmp_precedence(&current) {
                        std::cmp::Ordering::Equal => l.t("up_to_date"),
                        std::cmp::Ordering::Less => l.t("version_newer"),
                        _ if asset.is_none() => l.t("app_unsupported"),
                        _ => l.t("update_available"),
                    };
                    (format!("{}  v{v}", l.t("latest_stable")), help)
                }
                Downloading(v) => (format!("{}  v{v}", l.t("app_downloading")), ""),
                Installing(v) => (format!("{}  v{v}", l.t("app_installing")), ""),
                Installed(v) => (format!("Deckiyo  v{v}"), l.t("app_installed")),
                Failed(key) => (l.t("app_updates").to_string(), l.t(key)),
            };
            field(ui, &text, help, |ui| {
                if self.app_update.busy() {
                    ui.spinner().size(16);
                } else if matches!(status,Checked(v,Some(_)) if v.cmp_precedence(&current).is_gt())
                {
                    download = ui
                        .button(l.t("app_download"))
                        .primary()
                        .icon(I::Download)
                        .disabled(self.file.is_none())
                        .clicked();
                } else if !matches!(status, Installed(_)) {
                    check = ui
                        .button(l.t("check_version"))
                        .icon(I::Refresh)
                        .disabled(self.file.is_none())
                        .clicked();
                }
            });
            if check {
                self.app_update.check(ui.waker());
                ui.request_repaint();
            }
            if download && let Some(dir) = &self.file {
                self.app_update.download(dir, ui.waker());
                ui.request_repaint();
            }
            let mut auto = self.data.auto_check;
            let mut install = self.data.auto_install && auto;
            let disabled = self.file.is_none() || self.app_update.busy();
            line(ui);
            field(
                ui,
                l.t("app_auto_check"),
                l.t("app_check_frequency"),
                |ui| {
                    if ui
                        .switch(&mut auto, "")
                        .aria_label(l.t("app_auto_check"))
                        .disabled(disabled)
                        .changed()
                        && !auto
                    {
                        install = false;
                    }
                },
            );
            line(ui);
            field(
                ui,
                l.t("app_auto_install"),
                l.t(if auto {
                    "app_auto_help"
                } else {
                    "app_auto_off"
                }),
                |ui| {
                    ui.switch(&mut install, "")
                        .aria_label(l.t("app_auto_install"))
                        .disabled(!auto || disabled);
                },
            );
            let old = (self.data.auto_check, self.data.auto_install);
            if old != (auto, install) {
                (self.data.auto_check, self.data.auto_install) = (auto, install);
                if !self.save_preferences() {
                    (self.data.auto_check, self.data.auto_install) = old;
                } else if auto {
                    self.app_update.check(ui.waker());
                }
            }
            line(ui);
            ui.row().w_fill().py(4).children(|ui| {
                if ui
                    .button(l.t("app_releases"))
                    .ghost()
                    .icon_end(I::ExternalLink)
                    .clicked()
                {
                    crate::updates::browse(ui, app_update::RELEASES, l);
                }
            });
        });
    }
}

#[derive(Default)]
struct EditorForm {
    index: Option<usize>,
    name: String,
    path: String,
    error: Option<&'static str>,
}
impl Deck {
    fn replace_editors(&mut self, editors: Vec<folder_actions::Editor>) -> bool {
        let previous = std::mem::replace(&mut self.data.editors, editors);
        if self.save_preferences() {
            true
        } else {
            self.data.editors = previous;
            false
        }
    }
    fn editor_settings(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let t = ui.theme();
        let mut remove = None;
        let mut edit = None;
        let mut cancel = false;
        let mut save = false;
        ui.row().w_fill().gap(14).children(|ui| {
            ui.text(l.t("editors_help"))
                .muted()
                .text_size(13)
                .line_height(20)
                .w_fill();
            if self.prefs.editor.is_none()
                && ui
                    .button(l.t("editor_add"))
                    .primary()
                    .icon(I::Plus)
                    .clicked()
            {
                self.prefs.editor = Some(EditorForm::default());
            }
        });
        if let Some(form) = &mut self.prefs.editor {
            group(
                ui,
                l.t(if form.index.is_some() {
                    "editor_edit"
                } else {
                    "editor_add"
                }),
                |ui| {
                    ui.column().w_fill().py(10).gap(8).children(|ui| {
                        ui.text(l.t("editor_name")).font_medium();
                        let changed = ui
                            .text_input(&mut form.name)
                            .aria_label(l.t("editor_name"))
                            .placeholder(l.t("editor_name_hint"))
                            .w_fill()
                            .autofocus()
                            .changed();
                        ui.text(l.t("editor_path")).font_medium();
                        ui.row().gap(8).w_fill().children(|ui| {
                            let input = ui
                                .text_input(&mut form.path)
                                .aria_label(l.t("editor_path"))
                                .placeholder(l.t("editor_path_hint"))
                                .w_fill()
                                .response();
                            if changed || input.changed() {
                                form.error = None;
                            }
                            save = input.submitted();
                            if ui.button(l.t("browse")).icon(I::FolderOpen).clicked() {
                                ui.show_file_dialog(
                                    "editor-file",
                                    FileDialog::open_file().title(l.t("editor_path")),
                                );
                            }
                        });
                        if let Some(error) = form.error {
                            ui.text(l.t(error))
                                .text_color(t.danger)
                                .text_size(12)
                                .w_fill();
                        }
                        ui.row().w_fill().gap(8).pt(3).children(|ui| {
                            ui.spacer();
                            cancel = ui.button(l.t("cancel")).ghost().clicked();
                            save |= ui.button(l.t("save")).primary().clicked();
                        });
                    });
                },
            );
        }
        if self.data.editors.is_empty() && self.prefs.editor.is_none() {
            ui.column()
                .w_fill()
                .pt(54)
                .items_center()
                .gap(12)
                .children(|ui| {
                    ui.icon(I::Code).size(34).text_color(t.muted_foreground);
                    ui.text(l.t("editors_empty")).muted();
                });
        } else if !self.data.editors.is_empty() {
            group(ui, l.t("editor_menu"), |ui| {
                for (i, editor) in self.data.editors.iter().enumerate() {
                    if i != 0 {
                        line(ui);
                    }
                    ui.row().h(62).w_fill().gap(8).children(|ui| {
                        ui.row()
                            .size(32, 32)
                            .rounded(8)
                            .bg(chrome::selected(t))
                            .justify_center()
                            .children(|ui| {
                                ui.icon(I::Code).size(17).text_color(t.ring);
                            });
                        let details = ui
                            .column()
                            .w_fill()
                            .gap(4)
                            .children_with_response(|ui| {
                                ui.text(&editor.name).font_medium().w_fill().truncate();
                                ui.text(editor.executable.display())
                                    .text_size(12)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            })
                            .1;
                        ui.tooltip(&details, editor.executable.display());
                        if self.prefs.editor.is_none() {
                            if icon(ui, I::Edit, l.t("editor_edit")) {
                                edit = Some(i);
                            }
                            if icon(ui, I::Trash, l.t("editor_remove")) {
                                remove = Some(i);
                            }
                        }
                    });
                }
            });
        }
        if cancel {
            self.prefs.editor = None;
        } else if save && let Some(mut form) = self.prefs.editor.take() {
            let item = folder_actions::Editor {
                name: form.name.trim().to_string(),
                executable: PathBuf::from(form.path.trim().trim_matches('"')),
            };
            if let Err(error) = item.validate(&self.data.editors, form.index) {
                form.error = Some(error);
                self.prefs.editor = Some(form);
            } else {
                let mut editors = self.data.editors.clone();
                if let Some(i) = form.index {
                    editors[i] = item;
                } else {
                    editors.push(item);
                }
                if !self.replace_editors(editors) {
                    self.prefs.editor = Some(form);
                }
            }
        } else if let Some(i) = edit {
            let item = &self.data.editors[i];
            self.prefs.editor = Some(EditorForm {
                index: Some(i),
                name: item.name.clone(),
                path: item.executable.to_string_lossy().into_owned(),
                error: None,
            });
        } else if let Some(i) = remove {
            let mut editors = self.data.editors.clone();
            editors.remove(i);
            self.replace_editors(editors);
        }
    }
}

#[test]
fn configure_multiple_editors() {
    use crate::tests::{click_control, preview};
    let mut app = Deck::new();
    let temp = tempfile::tempdir().unwrap();
    app.file = Some(temp.path().into());
    app.data.lang = Lang::Zh;
    app.data.cwd = "Deckiyo".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = cpui::Context::new(t);
    let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    app.prefs.page = Page::Editors;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    for title in ["VS Code", "Zed"] {
        click_control(&mut ctx, &mut canvas, &mut app, "editor_add");
        let form = app.prefs.editor.as_mut().unwrap();
        form.name = title.into();
        form.path = std::env::current_exe().unwrap().display().to_string();
        click_control(&mut ctx, &mut canvas, &mut app, "save");
        assert!(app.prefs.editor.is_none());
    }
    let saved: state::Store =
        serde_json::from_slice(&std::fs::read(temp.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved.editors, app.data.editors);
    assert_eq!(saved.editors.len(), 2);
    click_control(&mut ctx, &mut canvas, &mut app, "editor_edit");
    app.prefs.editor.as_mut().unwrap().name = "New Name".into();
    click_control(&mut ctx, &mut canvas, &mut app, "save");
    assert_eq!(app.data.editors[0].name, "New Name");
    click_control(&mut ctx, &mut canvas, &mut app, "editor_remove");
    assert_eq!(app.data.editors.len(), 1);
    assert_eq!(app.data.editors[0].name, "Zed");
    app.data.editors = saved.editors;
    app.data.editors[0].executable = r"C:\Apps\Microsoft VS Code\Code.exe".into();
    app.data.editors[1].executable = r"C:\Apps\Zed\Zed.exe".into();
    ctx.input.pointer = None;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "editorszh");
    click_control(&mut ctx, &mut canvas, &mut app, "editor_add");
    let form = app.prefs.editor.as_mut().unwrap();
    form.name = "Cursor".into();
    form.path = r"C:\Apps\Cursor\Cursor.exe".into();
    ctx.input.pointer = None;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "addeditorzh");
}
