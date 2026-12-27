use super::*;
use crate::{
    I, Ui, line,
    preferences::{field, group},
};
use cpui::{Align, FileDialog, Side};

impl Agent {
    pub(crate) fn icon(self, dark: bool) -> &'static cpui::Bitmap {
        macro_rules! mark {
            ($name:literal) => {{
                static ICON: std::sync::OnceLock<cpui::Bitmap> = std::sync::OnceLock::new();
                ICON.get_or_init(|| {
                    cpui::Bitmap::from_png(include_bytes!(concat!(
                        "../../assets/agents/",
                        $name,
                        ".png"
                    )))
                    .expect("bundled agent icon")
                })
            }};
        }
        match (self, dark) {
            (Self::CodeWhale, false) => mark!("codewhale"),
            (Self::CodeWhale, true) => mark!("codewhale-dark"),
            (Self::Claude, _) => mark!("claude"),
            (Self::Codex, false) => mark!("codex"),
            (Self::Codex, true) => mark!("codex-dark"),
            (Self::Jcode, false) => mark!("jcode"),
            (Self::Jcode, true) => mark!("jcode-dark"),
            (Self::Antigravity, _) => mark!("antigravity"),
            (Self::OpenCode, _) => mark!("opencode"),
            (Self::Muse, _) => mark!("muse"),
            (Self::Pi, false) => mark!("pi"),
            (Self::Pi, true) => mark!("pi-dark"),
            (Self::Acp, false) => mark!("acp"),
            (Self::Acp, true) => mark!("acp-dark"),
        }
    }
    pub(crate) fn menu_item(
        self,
        ui: &mut Ui<'_>,
        label: &str,
        current: Agent,
        disabled: bool,
    ) -> bool {
        let icon = self.icon(ui.theme().is_dark());
        let item = ui.menu_item(label).icon(icon).disabled(disabled);
        if self == current {
            if item.checked(true).clicked() {
                ui.close_popover();
            }
            false
        } else {
            item.clicked()
        }
    }
}

#[derive(Default)]
pub struct Editor {
    path: String,
    model: String,
    args: String,
    releases: releases::Releases,
    discovery: picker::ModelList,
    limits: limits::Form,
    stop_confirm: Option<(u64, std::time::Instant)>,
    discard: bool,
}

enum Change<'a> {
    Default,
    Enabled(bool),
    Delivery(bool),
    Import(bool),
    Program(&'a Editor),
    Model(&'a str),
}

impl Editor {
    fn new(deck: &Deck, agent: Agent) -> Self {
        let settings = &deck.data.agents;
        Self {
            path: settings
                .paths
                .get(&agent)
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            model: settings.models.get(&agent).cloned().unwrap_or_default(),
            limits: settings
                .profiles
                .get(&agent)
                .map(|p| p.limits)
                .unwrap_or_default()
                .into(),
            args: serde_json::to_string(&settings.args).unwrap_or_default(),
            ..Default::default()
        }
    }

    fn program(&self, detected: &Path) -> PathBuf {
        if self.path.trim().is_empty() {
            detected.to_path_buf()
        } else {
            PathBuf::from(self.path.trim().trim_matches('"'))
        }
    }
}

impl Change<'_> {
    fn save(self, ui: &mut Ui<'_>, deck: &mut Deck, a: Agent) {
        let result = self.apply(deck, a);
        ui.toast(deck.data.lang.t(result.err().unwrap_or("agent_saved")));
        ui.request_repaint();
    }

    // Update just the setting being saved, keeping pending edits in other sections private.
    fn apply(self, deck: &mut Deck, a: Agent) -> Result<(), &'static str> {
        let previous_agent = deck.agent();
        let mut next = deck.data.agents.clone();
        match self {
            Self::Program(form) => {
                if deck.cli_installing(a) {
                    return Err("cli_installing");
                }
                let path = PathBuf::from(form.path.trim().trim_matches('"'));
                if path.as_os_str().is_empty() {
                    next.paths.remove(&a);
                } else if a.valid_path(&path) {
                    next.paths.insert(a, path);
                } else {
                    return Err("agent_bad_path");
                }
                if next.paths.get(&a) != deck.data.agents.paths.get(&a) {
                    next.cli_updates.remove(&a);
                }
                if a == Agent::Acp {
                    next.args = serde_json::from_str(&form.args).map_err(|_| "agent_bad_args")?;
                    if next.args.iter().any(|s| s.contains('\0')) {
                        return Err("agent_bad_args");
                    }
                }
            }
            Self::Model(model) => {
                let model = model.trim();
                if !model.is_empty() && !crate::routes::valid_model_id(model) {
                    return Err("agent_bad_model");
                }
                if model.is_empty() {
                    next.models.remove(&a);
                } else {
                    next.models.insert(a, model.into());
                }
            }
            Self::Import(on) => {
                if on {
                    next.import.insert(a);
                } else {
                    next.import.remove(&a);
                }
            }
            Self::Enabled(on) => {
                if on {
                    next.disabled.remove(&a);
                } else {
                    next.disabled.insert(a);
                    if next.default == a {
                        next.default = Agent::CodeWhale;
                    }
                }
            }
            Self::Delivery(on) => {
                let mut profile = deck.profile(a);
                profile.delivery = on;
                next.profiles.insert(a, profile);
            }
            Self::Default => {
                if !a.native() && !deck.agent_available(a) {
                    return Err("agent_unavailable");
                }
                next.default = a;
            }
        }
        let changed = next.default != deck.data.agents.default;
        let old_profile = deck.profile(a);
        let native_mcp = a == Agent::Jcode && matches!(self, Self::Delivery(_));
        if native_mcp && controls::write_jcode(&old_profile, &next.profiles[&a]).is_err() {
            return Err("multi_conflict");
        }
        let old = std::mem::replace(&mut deck.data.agents, next);
        if !deck.save_preferences() {
            if native_mcp {
                let _ = controls::write_jcode(&deck.data.agents.profiles[&a], &old_profile);
            }
            deck.data.agents = old;
            return Err("agent_save_error");
        }
        let saved = &deck.data.agents;
        if old.paths.get(&a) != saved.paths.get(&a)
            || old.args != saved.args
            || old.models.get(&a) != saved.models.get(&a)
            || old.disabled != saved.disabled
        {
            deck.agents.picker = Default::default();
            deck.reset_model_check(a);
        }
        if old.import != deck.data.agents.import || old.disabled != deck.data.agents.disabled {
            deck.syncing = None;
            deck.sync_history();
        }
        if changed && deck.selected.is_none() && deck.agents.draft.is_none() {
            deck.restore_backend_draft(previous_agent);
            deck.agents.draft_provider.clear();
            deck.data.model.clear();
            deck.mode_override = None;
            deck.effort = None
        }
        Ok(())
    }
}
pub(super) fn valid(p: &Path) -> bool {
    p.is_absolute()
        && p.is_file()
        && (!cfg!(windows)
            || p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
}

impl Deck {
    pub fn agent_available(&self, a: Agent) -> bool {
        !self.cli_installing(a)
            && a.valid_path(self.agent_path(a))
            && !self.data.agents.disabled.contains(&a)
    }
    pub fn agent_picker(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        let current = self.agent();
        let locked = self.selected.is_some();
        let dark = ui.theme().is_dark();
        let trigger = ui
            .button(current.name())
            .icon(current.icon(dark))
            .small()
            .ghost()
            .icon_end(I::ChevronDown)
            .tooltip(if locked {
                l.t("agent_bound")
            } else {
                l.t("agents")
            });
        let trigger = if w < 590. {
            trigger.icon_only().response()
        } else {
            trigger.response()
        };
        self.agent_menu(ui, &trigger, Side::Bottom);
    }

    pub(crate) fn sidebar_agent_picker(&mut self, ui: &mut Ui<'_>, width: f32) {
        let current = self.agent();
        let t = ui.theme();
        let l = self.data.lang;
        let label = format!("{} · {}", l.t("agents"), current.name());
        let status = if self.probing.is_some() {
            ("checking", t.warning)
        } else if self.version.is_empty() {
            ("unavailable", t.danger)
        } else {
            ("ready", t.success)
        };
        let tip = if current.native() {
            format!("{} {} · {}", current.name(), self.version, l.t(status.0))
        } else if self.selected.is_some() {
            l.t("agent_bound").to_owned()
        } else {
            label.clone()
        };
        let trigger = ui.row().w_fill().children(|ui| {
            let r = ui
                .button("")
                .w_fill()
                .ghost()
                .aria_label(&label)
                .tooltip(tip)
                .response();
            ui.row()
                .absolute()
                .inset(0)
                .px(7)
                .gap(7)
                .items_center()
                .children(|ui| {
                    ui.image(current.icon(t.is_dark())).size(17, 17);
                    if current.native()
                        && !self.version.is_empty()
                        && width >= 230. + 7. * self.version.chars().count() as f32
                    {
                        ui.text(current.name()).font_medium().text_size(13);
                        ui.text(format!("v{}", self.version))
                            .muted()
                            .text_size(12)
                            .w_fill()
                            .truncate();
                    } else {
                        ui.text(current.name())
                            .font_medium()
                            .text_size(13)
                            .w_fill()
                            .truncate();
                    }
                    if current.native() {
                        ui.row().size(7, 7).rounded(4).bg(status.1);
                    }
                    ui.icon(I::ChevronUpDown)
                        .size(15)
                        .text_color(t.muted_foreground);
                });
            r
        });
        self.agent_menu(ui, &trigger, Side::Top);
    }

    fn agent_menu(&mut self, ui: &mut Ui<'_>, trigger: &cpui::Response, side: Side) {
        let l = self.data.lang;
        let current = self.agent();
        ui.dropdown_menu(trigger)
            .side(side)
            .align(Align::Start)
            .children(|ui| {
                if self.selected.is_some() {
                    ui.menu_label(l.t("agent_fork"));
                }
                for a in Agent::ALL {
                    if self.data.agents.disabled.contains(&a)
                        || (a == Agent::Acp && !self.data.agents.paths.contains_key(&a))
                    {
                        continue;
                    }
                    let ready = a.valid_path(self.agent_path(a));
                    let name = if !ready {
                        format!("{}   ·  {}", a.name(), l.t("unavailable"))
                    } else {
                        a.name().into()
                    };
                    if a.menu_item(
                        ui,
                        &name,
                        current,
                        !a.features().temporary && self.workspaces.temporary(&self.data.cwd),
                    ) {
                        if ready {
                            self.select_agent(a);
                            self.hub.page = "";
                            ui.request_repaint();
                        } else {
                            self.agent_settings(ui, a)
                        }
                    }
                }
                ui.menu_separator();
                if current.native()
                    && ui
                        .menu_item(l.t("prefs_executable"))
                        .icon(I::Link)
                        .clicked()
                {
                    self.engine_settings(ui);
                }
                if ui.menu_item(l.t("agents")).icon(I::Gear).clicked() {
                    self.agent_settings(ui, current)
                }
            });
    }
    pub fn agent_permission(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        if let Some(i) = self.selected
            && !self.data.chats[i].live.acp.modes.is_empty()
        {
            let busy = self.current_run().is_some();
            let caps = &mut self.data.chats[i].live.acp;
            let current = caps.selected.as_ref().unwrap_or(&caps.current);
            let label = caps
                .modes
                .iter()
                .find(|(k, _)| k == current)
                .map_or(l.t("agent_managed"), |(_, name)| name.as_str());
            let trigger = ui
                .button(crate::short(label, if w < 600. { 8 } else { 18 }))
                .small()
                .ghost()
                .icon(I::ShieldCheck)
                .icon_end(I::ChevronDown)
                .tooltip(l.t("agent_managed_hint"))
                .disabled(busy);
            let trigger = if w < 456. {
                trigger.icon_only().response()
            } else {
                trigger.response()
            };
            let mut choice = None;
            ui.dropdown_menu(&trigger).children(|ui| {
                for (id, name) in &caps.modes {
                    if ui
                        .menu_item(name)
                        .icon(if current == id {
                            I::Check
                        } else {
                            I::ShieldCheck
                        })
                        .clicked()
                        && current != id
                    {
                        choice = Some(id.clone());
                    }
                }
            });
            if let Some(id) = choice {
                caps.pending = Some(id);
                ui.open_dialog("acp-mode");
            }
            if ui
                .alert_dialog("acp-mode", l.t("acp_mode_confirm"))
                .description(l.t("agent_managed_hint"))
                .cancel(l.t("cancel"))
                .confirm(l.t("apply"))
                .confirmed()
            {
                caps.selected = caps.pending.take();
            }
            return;
        }
        let trigger = ui
            .button(l.t("agent_managed"))
            .small()
            .ghost()
            .icon(I::ShieldCheck)
            .tooltip(l.t("agent_managed_hint"));
        let trigger = if w < 456. {
            trigger.icon_only().response()
        } else {
            trigger.response()
        };
        ui.popover(&trigger).side(Side::Top).w(252).children(|ui| {
            ui.text(l.t("agent_managed_hint")).w_fill().text_size(13);
        });
    }
    pub fn agents_panel(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let l = self.data.lang;
        let available = if a.native() {
            !self.version.is_empty() || valid(&self.data.exe)
        } else {
            a.valid_path(self.agent_path(a))
        };
        let theme = ui.theme();
        let mut enabled = !self.data.agents.disabled.contains(&a);
        ui.row()
            .w_fill()
            .px(14)
            .py(10)
            .gap(9)
            .rounded(9)
            .bg(crate::preferences::group_fill(theme))
            .items_center()
            .children(|ui| {
                ui.image(a.icon(theme.is_dark())).size(20, 20);
                ui.text(a.name()).font_semibold();
                ui.text(l.t(if available {
                    "agent_found"
                } else {
                    "agent_not_found"
                }))
                .text_size(12)
                .muted();
                ui.spacer();
                if self.data.agents.default == a {
                    ui.icon(I::Check).size(14).text_color(theme.ring);
                    ui.text(l.t("backend_default"))
                        .text_size(12)
                        .text_color(theme.ring);
                } else if ui
                    .button(l.t("agent_default"))
                    .small()
                    .outline()
                    .disabled(!available || !enabled)
                    .clicked()
                {
                    Change::Default.save(ui, self, a);
                }
                if !a.native()
                    && ui
                        .switch(&mut enabled, "")
                        .aria_label(l.t("agent_enable"))
                        .changed()
                {
                    Change::Enabled(enabled).save(ui, self, a);
                }
            });
    }

    fn editor_for(&mut self, a: Agent) -> Editor {
        self.agents
            .editors
            .remove(&a)
            .unwrap_or_else(|| Editor::new(self, a))
    }

    pub(super) fn test_models(&self, a: Agent) -> &[String] {
        if let Some(e) = self.agents.editors.get(&a)
            && !e.discovery.models().is_empty()
        {
            return e.discovery.models();
        }
        self.discovered_models(a, &self.data.cwd)
    }
    pub(crate) fn backend_model_settings(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let l = self.data.lang;
        let mut edit = self.editor_for(a);
        group(ui, l.t("backend_default_model"), |ui| {
            if a.builtin_acp() || a == Agent::Pi {
                edit.discovery.show(ui, self, a, &mut edit.model);
            }
            ui.row()
                .w_fill()
                .gap(8)
                .py(9)
                .items_center()
                .children(|ui| {
                    ui.text_input(&mut edit.model)
                        .placeholder(l.t("agent_default_model"))
                        .aria_label(l.t("model"))
                        .w_fill();
                    let current = self.data.agents.models.get(&a).map_or("", String::as_str);
                    if ui
                        .button(l.t("save"))
                        .primary()
                        .disabled(edit.model.trim() == current)
                        .clicked()
                    {
                        Change::Model(&edit.model).save(ui, self, a);
                    }
                });
        });
        self.agents.editors.insert(a, edit);
        self.backend_models(ui, a);
    }

    pub(crate) fn external_instructions(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let l = self.data.lang;
        let mut edit = self.editor_for(a);
        let current = self
            .data
            .agents
            .profiles
            .get(&a)
            .map_or("", |p| p.instructions.as_str());
        // The sidebar and settings edit the very same draft for this backend.
        let mut text = self
            .agents
            .configs
            .entry(a)
            .or_default()
            .instructions
            .take()
            .unwrap_or_else(|| current.into());
        let mut save = false;
        ui.column().fill().px(20).pb(16).gap(10).children(|ui| {
            ui.text(
                l.t("backend_instructions_help")
                    .replace("{agent}", a.name()),
            )
            .text_size(13)
            .muted()
            .w_fill();
            if ui
                .textarea(&mut text)
                .multiline(8)
                .h_fill()
                .w_fill()
                .placeholder(l.t("multi_instruction_hint"))
                .aria_label(l.t("multi_instructions"))
                .response()
                .changed()
            {
                edit.discard = false;
            }
            let valid = self.agent_instructions_fit(a, &text);
            let dirty = text != current;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if !valid {
                    let danger = ui.theme().danger;
                    ui.text(l.t("multi_long"))
                        .text_color(danger)
                        .text_size(12)
                        .w_fill();
                } else if dirty {
                    ui.text(l.t("instructions_dirty")).muted().text_size(12);
                }
                ui.spacer();
                ui.text(format!("{} {}", text.len(), l.t("instructions_bytes")))
                    .muted()
                    .text_size(12);
            });
            line(ui);
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if dirty && edit.discard {
                    ui.spacer();
                    if ui.button(l.t("cancel")).ghost().clicked() {
                        edit.discard = false;
                    }
                    if ui.button(l.t("instructions_reload")).danger().clicked() {
                        text = current.into();
                        edit.discard = false;
                    }
                } else {
                    if ui
                        .button(l.t("discard"))
                        .ghost()
                        .icon(I::Refresh)
                        .disabled(!dirty)
                        .clicked()
                    {
                        edit.discard = true;
                    }
                    ui.spacer();
                    save = ui
                        .button(l.t("save"))
                        .primary()
                        .disabled(!valid || !dirty)
                        .clicked();
                }
            });
        });
        if save && self.save_agent_instructions(a, text.clone()) {
            ui.toast(l.t("agent_saved"));
        } else {
            if save {
                ui.toast(l.t("agent_save_error"));
            }
            self.agents.configs.entry(a).or_default().instructions = Some(text);
        }
        self.agents.editors.insert(a, edit);
    }

    pub(crate) fn backend_runtime_preferences(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let l = self.data.lang;
        let mut edit = self.editor_for(a);
        let file_dialog = match a {
            Agent::Codex => "prefs-codex-file",
            Agent::Claude => "prefs-claude-file",
            Agent::Jcode => "prefs-jcode-file",
            Agent::Antigravity => "prefs-agy-file",
            Agent::OpenCode => "prefs-oc-file",
            Agent::Pi => "prefs-pi-file",
            Agent::Muse => "prefs-muse-file",
            Agent::Acp => "prefs-acp-file",
            Agent::CodeWhale => return,
        };
        if let Some(files) = ui.file_dialog_result(file_dialog)
            && let Some(p) = files.first()
        {
            edit.path = p.display().to_string();
        }
        let detected = self.agents.detected.get(&a).cloned().unwrap_or_default();
        let dirty = {
            let saved = self
                .data
                .agents
                .paths
                .get(&a)
                .map(|p| p.to_string_lossy())
                .unwrap_or_default();
            edit.path.trim().trim_matches('"') != saved
                || (a == Agent::Acp
                    && serde_json::from_str::<Vec<String>>(&edit.args)
                        .as_ref()
                        .ok()
                        != Some(&self.data.agents.args))
        };
        group(ui, l.t("prefs_executable"), |ui| {
            if dirty || a == Agent::Acp {
                edit.releases.draw(ui, a, &edit.program(&detected), l);
            } else {
                self.cli_update_panel(ui, a);
            }
            if a == Agent::Muse {
                ui.text(l.t("muse_setup")).muted().text_size(12).w_fill();
            }
            line(ui);
            ui.column().w_fill().py(12).gap(8).children(|ui| {
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    ui.text(l.t("agent_path")).font_medium().w_fill();
                    if ui
                        .button(l.t("refresh"))
                        .small()
                        .ghost()
                        .icon(I::Refresh)
                        .icon_only()
                        .tooltip(l.t("refresh"))
                        .clicked()
                    {
                        self.agents.detect();
                        edit.releases = Default::default();
                        self.clear_cli_release(a);
                        ui.request_repaint();
                    }
                });
                ui.row().w_fill().gap(6).children(|ui| {
                    ui.text_input(&mut edit.path)
                        .placeholder(detected.display().to_string())
                        .aria_label(l.t("agent_path"))
                        .w_fill();
                    if ui.button(l.t("browse")).icon(I::FolderOpen).clicked() {
                        ui.show_file_dialog(
                            file_dialog,
                            FileDialog::open_file().title(l.t("agent_path")),
                        );
                    }
                    if a != Agent::Acp
                        && ui.button(l.t("save")).primary().disabled(!dirty).clicked()
                    {
                        Change::Program(&edit).save(ui, self, a);
                    }
                });
                if a == Agent::Acp {
                    ui.text(l.t("agent_args")).text_size(13).w_fill();
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text_input(&mut edit.args)
                            .aria_label(l.t("agent_args"))
                            .w_fill();
                        if ui.button(l.t("save")).primary().disabled(!dirty).clicked() {
                            Change::Program(&edit).save(ui, self, a);
                        }
                    });
                }
            });
        });
        edit.limits.draw(ui, self, a);
        group(ui, l.t("runtime_section"), |ui| {
            self.backend_processes(ui, a, &mut edit.stop_confirm);
        });
        group(ui, l.t("config"), |ui| {
            if a.features().native_history {
                let mut import = self.data.agents.import.contains(&a);
                field(ui, l.t("multi_import"), "", |ui| {
                    if ui
                        .switch(&mut import, "")
                        .aria_label(l.t("multi_import"))
                        .changed()
                    {
                        Change::Import(import).save(ui, self, a);
                    }
                });
                line(ui);
            }
            let mut delivery = self
                .data
                .agents
                .profiles
                .get(&a)
                .map_or(matches!(a, Agent::Claude | Agent::Codex), |p| p.delivery);
            let label = l.t(if a == Agent::Jcode {
                "multi_jcode_delivery"
            } else {
                "multi_delivery"
            });
            field(ui, label, "", |ui| {
                if ui.switch(&mut delivery, "").aria_label(label).changed() {
                    Change::Delivery(delivery).save(ui, self, a);
                }
            });
        });
        if a == Agent::Pi {
            ui.text(l.t("pi_help")).text_size(12).muted().w_fill();
        }
        ui.text(l.t("agent_help"))
            .text_size(12)
            .line_height(18)
            .muted()
            .w_fill();
        self.agents.editors.insert(a, edit);
    }

    fn backend_processes(
        &self,
        ui: &mut Ui<'_>,
        a: Agent,
        confirm: &mut Option<(u64, std::time::Instant)>,
    ) {
        let l = self.data.lang;
        let runs = || {
            self.data
                .chats
                .iter()
                .filter(|c| c.agent == a)
                .filter_map(|c| c.live.run.as_ref().map(|r| (c, r)))
        };
        let count = runs().count();
        field(
            ui,
            l.t("backend_processes"),
            l.t("backend_processes_help"),
            |ui| {
                ui.text(if count == 0 {
                    l.t("backend_idle").to_string()
                } else {
                    count.to_string()
                })
                .muted()
                .text_size(13);
            },
        );
        if confirm.is_some() && !runs().any(|(c, run)| Some((c.live.id, run.started)) == *confirm) {
            *confirm = None;
        }
        for (chat, run) in runs() {
            line(ui);
            ui.key(chat.live.id, |ui| {
                ui.row()
                    .w_fill()
                    .gap(8)
                    .py(8)
                    .items_center()
                    .children(|ui| {
                        ui.text(&chat.title).w_fill().truncate();
                        if let Some(pid) = run.pid {
                            ui.text(format!("#{pid}")).text_size(12).muted();
                        }
                        if run.job.stopping() {
                            ui.text(l.t("stopping")).text_size(12).muted();
                        } else if *confirm == Some((chat.live.id, run.started)) {
                            if ui.button(l.t("cancel")).small().ghost().clicked() {
                                *confirm = None;
                            }
                            if ui.button(l.t("jobs_stop")).small().danger().clicked() {
                                run.job.cancel();
                                *confirm = None;
                            }
                        } else if ui.button(l.t("jobs_stop")).small().outline().clicked() {
                            *confirm = Some((chat.live.id, run.started));
                        }
                    });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_control, click_named, preview};
    use cpui::{Context, Offscreen};
    #[test]
    fn backend_preferences_keep_drafts_and_saves_separate_from_chat() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(temp.path().into());
        app.data.cwd = temp.path().into();
        app.data.lang = Lang::Zh;
        app.data.dark = true;
        app.data.night_theme = "ink".into();
        app.select_agent(Agent::Jcode);
        app.data.model = "chat-model".into();
        app.mode_override = Some(Mode::Edit);
        app.draft = "unfinished".into();
        let mut theme = crate::chrome::chosen(&app.data, true).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(crate::Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        let name = |a: Agent| format!("{} · {}", Lang::Zh.t("settings"), a.name());
        let visible = |ctx: &mut Context, label: &str| {
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(label))
        };
        assert!(!visible(&mut ctx, Lang::Zh.t("default_permission")));
        for a in Agent::ALL {
            assert!(visible(&mut ctx, &name(a)));
        }
        click_control(&mut ctx, &mut canvas, &mut app, "agents");
        assert_eq!(app.prefs.backend, Agent::Jcode);
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-jcode");
        assert!(visible(&mut ctx, Lang::Zh.t("default_permission")));
        click_control(&mut ctx, &mut canvas, &mut app, "manage");
        assert!(visible(&mut ctx, Lang::Zh.t("multi_add")));
        preview(&canvas, "prefs-models");
        app.agents.editors.get_mut(&Agent::Jcode).unwrap().model = "jcode-draft".into();
        click_named(&mut ctx, &mut canvas, &mut app, &name(Agent::Claude));
        assert_eq!(app.prefs.backend, Agent::Claude);
        assert!(visible(&mut ctx, Lang::Zh.t("default_permission")));
        click_control(&mut ctx, &mut canvas, &mut app, "manage");
        let edit = app.agents.editors.get_mut(&Agent::Claude).unwrap();
        assert!(edit.model.is_empty());
        edit.model = "claude-demo".into();
        for _ in 0..2 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "save");
        assert_eq!(app.data.agents.models[&Agent::Claude], "claude-demo");
        assert!(!app.data.agents.models.contains_key(&Agent::Jcode));
        click_named(&mut ctx, &mut canvas, &mut app, Agent::Claude.name());
        click_control(&mut ctx, &mut canvas, &mut app, "prefs_open");
        assert!(visible(&mut ctx, Lang::Zh.t("multi_instructions")));
        app.agents
            .configs
            .get_mut(&Agent::Claude)
            .unwrap()
            .instructions = Some("demo instructions".into());
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-external-instructions");
        click_control(&mut ctx, &mut canvas, &mut app, "save");
        assert_eq!(app.profile(Agent::Claude).instructions, "demo instructions");
        assert!(app.profile(Agent::Jcode).instructions.is_empty());
        click_named(&mut ctx, &mut canvas, &mut app, &name(Agent::Jcode));
        assert_eq!(app.agents.editors[&Agent::Jcode].model, "jcode-draft");
        click_named(&mut ctx, &mut canvas, &mut app, &name(Agent::CodeWhale));
        assert!(visible(&mut ctx, Lang::Zh.t("default_permission")));
        assert!(visible(&mut ctx, Lang::Zh.t("manage")));
        app.set_default_mode(Mode::Chat);
        assert_eq!(app.mode(), Mode::Edit);
        click_control(&mut ctx, &mut canvas, &mut app, "agents");
        assert!(!visible(&mut ctx, &name(Agent::Jcode)));
        app.prefs.query = "codex".into();
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_named(&mut ctx, &mut canvas, &mut app, "Codex CLI");
        assert_eq!(app.prefs.backend, Agent::Codex);
        assert!(app.prefs.query.is_empty());
        assert!(visible(&mut ctx, Lang::Zh.t("default_permission")));
        assert!(visible(&mut ctx, Lang::Zh.t("manage")));
        for (agent, tag) in [
            (Agent::Antigravity, "prefs-antigravity"),
            (Agent::OpenCode, "prefs-opencode"),
            (Agent::Pi, "prefs-pi"),
            (Agent::Muse, "prefs-muse"),
        ] {
            click_named(&mut ctx, &mut canvas, &mut app, &name(agent));
            for _ in 0..3 {
                ctx.frame(&mut canvas, &mut app);
            }
            assert_eq!(app.prefs.backend, agent);
            assert!(visible(&mut ctx, Lang::Zh.t("default_permission")));
            assert!(visible(&mut ctx, Lang::Zh.t("multi_import")));
            assert!(!visible(&mut ctx, Lang::Zh.t("agent_args")));
            preview(&canvas, tag);
            click_control(&mut ctx, &mut canvas, &mut app, "manage");
            assert_eq!(
                visible(&mut ctx, Lang::Zh.t("mb_acp_test")),
                agent != Agent::Pi
            );
            assert!(visible(&mut ctx, Lang::Zh.t("backend_get_models")));
            assert!(visible(&mut ctx, Lang::Zh.t("route_test")));
            preview(
                &canvas,
                if agent == Agent::Pi {
                    "pi-models"
                } else if agent == Agent::Muse {
                    "muse-models"
                } else if agent == Agent::OpenCode {
                    "oc-models"
                } else {
                    "agy-models"
                },
            );
        }
        click_named(&mut ctx, &mut canvas, &mut app, &name(Agent::Acp));
        assert!(visible(&mut ctx, Lang::Zh.t("agent_args")));
        assert!(!visible(&mut ctx, Lang::Zh.t("multi_import")));
        assert_eq!(app.agent(), Agent::Jcode);
        assert_eq!(app.data.model, "chat-model");
        assert_eq!(app.draft, "unfinished");
        assert_eq!(app.data.agents.default, Agent::CodeWhale);
        app.data.lang = Lang::En;
        ctx.input.pointer = None;
        let mut small = Offscreen::new(740., 550., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut small, &mut app);
        }
        preview(&small, "prefs-acp");
    }
    #[test]
    fn program_and_model_updates_preserve_each_other_and_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let mut deck = Deck::new();
        deck.file = Some(dir.path().into());
        let a = Agent::Acp;
        let mut form = Editor::new(&deck, a);
        form.path = env::current_exe().unwrap().display().to_string();
        form.args = "oops".into();
        form.model = "draft".into();
        assert_eq!(
            Change::Program(&form).apply(&mut deck, a),
            Err("agent_bad_args")
        );
        assert!(deck.data.agents.paths.is_empty());
        assert!(Change::Model("bad id").apply(&mut deck, a).is_err());
        form.args = r#"["--acp"]"#.into();
        Change::Program(&form).apply(&mut deck, a).unwrap();
        assert!(deck.data.agents.models.is_empty());
        assert_eq!(deck.data.agents.args, ["--acp"]);
        Change::Model("model-a").apply(&mut deck, a).unwrap();
        assert!(deck.save_agent_instructions(a, "keep".into()));
        Change::Delivery(true).apply(&mut deck, a).unwrap();
        let saved: crate::state::Store =
            crate::state::read(dir.path().join("config.json")).unwrap();
        assert_eq!(saved.agents.models[&a], "model-a");
        assert_eq!(saved.agents.profiles[&a].instructions, "keep");
        assert!(saved.agents.profiles[&a].delivery);
        assert_eq!(saved.agents.args, ["--acp"]);
        deck.file = Some(dir.path().join("config.json"));
        assert!(Change::Model("fail").apply(&mut deck, a).is_err());
        assert_eq!(deck.data.agents.models[&a], "model-a");
    }

    #[test]
    fn process_stop_is_scoped_to_the_confirmed_backend_and_turn() {
        use crate::{
            engine::Job,
            state::{Chat, RunningTurn, Turn},
        };
        use std::sync::atomic::Ordering;
        let mut app = Deck::new();
        let temp = tempfile::tempdir().unwrap();
        app.data.cwd = temp.path().to_owned();
        app.file = Some(temp.path().into());
        app.data.lang = Lang::Zh;
        let mut jobs = Vec::new();
        for a in [Agent::Claude, Agent::Jcode] {
            let (job, tx, stop) = Job::simulated();
            let mut chat = Chat {
                agent: a,
                local_pin: false,
                live: Default::default(),
                external: false,
                stamp: 1,
                provider: String::new(),
                title: a.name().into(),
                cwd: temp.path().to_owned(),
                session: None,
                turns: vec![Turn {
                    prompt: "test".into(),
                    ..Default::default()
                }],
            };
            chat.live.run = Some(RunningTurn::new(job, None));
            app.data.chats.push(chat);
            jobs.push((tx, stop));
        }
        app.selected = Some(0);
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(crate::Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_named(
            &mut ctx,
            &mut canvas,
            &mut app,
            &format!("{} · Jcode", Lang::Zh.t("settings")),
        );
        ctx.input.pointer = Some((700., 400.));
        ctx.input.scroll = 1700.;
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-jcode-runtime");
        let stops = ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, n)| n.label() == Some(Lang::Zh.t("jobs_stop")))
            .count();
        assert_eq!(stops, 1);
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_stop");
        assert!(app.agents.editors[&Agent::Jcode].stop_confirm.is_some());
        assert!(!jobs[1].1.load(Ordering::Acquire));
        // A task may finish and be replaced while the user is reading the confirmation.
        let (job, _tx, stop) = Job::simulated();
        app.data.chats[1].live.run = Some(RunningTurn::new(job, None));
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.agents.editors[&Agent::Jcode].stop_confirm.is_none());
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_stop");
        click_control(&mut ctx, &mut canvas, &mut app, "cancel");
        assert!(!stop.load(Ordering::Acquire));
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_stop");
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_stop");
        assert!(stop.load(Ordering::Acquire));
        assert!(!jobs[0].1.load(Ordering::Acquire));
        assert_eq!(app.agent(), Agent::Claude);
    }
}
