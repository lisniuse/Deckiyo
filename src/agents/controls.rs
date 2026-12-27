use super::*;
use crate::{I, Ui};
use serde_json::{Value as V, json};

pub(in crate::agents) mod probe;
mod providers;

pub(super) const GUIDANCE_LIMIT: usize = 24_000;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    #[serde(skip)]
    pub(crate) fork: Option<crate::rewind::claude::Fork>,
    #[serde(skip)]
    pub(crate) compact: bool,
    #[serde(skip)]
    pub(crate) jcode_tasks: Vec<(String, crate::activity::Status)>,
    pub instructions: String,
    pub delivery: bool,
    pub skills: Vec<Entry>,
    pub servers: Vec<Entry>,
    pub providers: Vec<Entry>,
    pub(super) limits: super::limits::Limits,
    #[serde(skip)]
    pub(super) diagnostic: bool,
    #[serde(skip)]
    pub(super) unattended: bool,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    pub value: String,
    pub extra: String,
    pub model: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    pub enabled: bool,
}
#[derive(Default)]
pub struct Panel {
    edit: Option<(usize, Entry)>,
    note: String,
    confirm: Option<usize>,
    pub(super) instructions: Option<String>,
    files: Option<Vec<PathBuf>>,
    native_servers: Option<(PathBuf, Vec<(String, bool)>)>,
    pick: Option<PathBuf>,
    batch: String,
    search: String,
    filter: usize,
    probe: probe::Probe,
}
fn skill_files(agent: Agent, cwd: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if agent == Agent::Muse {
        roots.push(cwd.join(".muse/skills"));
        if let Some(base) = native::config_home(agent) {
            roots.push(base.join("skills"));
        }
    }
    if agent == Agent::Pi {
        roots.push(cwd.join(".pi/skills"));
    }
    if let Some(h) = history::home(agent) {
        roots.push(h.join("skills"))
    }
    if let Some(h) = env::home_dir() {
        if agent == Agent::Antigravity {
            for path in [
                ".gemini/antigravity/skills",
                ".gemini/config/skills",
                ".gemini/antigravity-cli/skills",
                ".gemini/skills",
            ] {
                roots.push(h.join(path));
            }
        }
        if agent == Agent::OpenCode {
            if let Some(base) = native::config_home(agent) {
                roots.push(base.join("skills"))
            }
            if let Some(dir) = env::var_os("OPENCODE_CONFIG_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
            {
                roots.push(dir.join("skills"));
            }
            roots.push(h.join(".claude/skills"));
        }
        roots.push(h.join(".agents/skills"))
    }
    for hidden in [
        ".agents",
        ".codex",
        ".claude",
        ".jcode",
        ".opencode",
        ".agent",
    ] {
        roots.push(cwd.join(hidden).join("skills"))
    }
    let mut out = Vec::new();
    for root in roots {
        let Ok(dir) = std::fs::read_dir(root) else {
            continue;
        };
        for d in dir.flatten() {
            let f = d.path().join("SKILL.md");
            if f.is_file() {
                out.push(f)
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
impl Profile {
    fn items(&mut self, page: &str) -> &mut Vec<Entry> {
        match page {
            "skills" => &mut self.skills,
            "mcp" => &mut self.servers,
            _ => &mut self.providers,
        }
    }
    pub fn active(&self) -> Option<&Entry> {
        self.providers.iter().find(|e| e.enabled)
    }
    pub fn guidance(&self) -> String {
        let mut text = self.instructions.trim().to_string();
        for item in self.skills.iter().filter(|e| e.enabled) {
            text.push_str(&format!(
                "\n\n<skill name={:?}>\n{}\n</skill>",
                item.name, item.value
            ))
        }
        text
    }
}
impl Entry {
    pub fn args(&self) -> Vec<String> {
        serde_json::from_str(&self.extra).unwrap_or_default()
    }
    pub(super) fn valid(&self, page: &str, agent: Agent) -> bool {
        if self.name.trim().is_empty()
            || self.name.len() > 120
            || self.name.contains(char::is_control)
        {
            return false;
        }
        match page {
            "skills" => !self.value.trim().is_empty() && self.value.len() <= 65536,
            "mcp" => {
                self.name != "present"
                    && self
                        .name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                    && !self.value.is_empty()
                    && !self.value.contains(char::is_control)
                    && serde_json::from_str::<Vec<String>>(&self.extra).is_ok()
            }
            _ => self.valid_provider(agent),
        }
    }
}
// Jcode ignores session-scoped MCP entries. Limit native edits to owned names.
pub(super) fn write_jcode(old: &Profile, next: &Profile) -> std::io::Result<()> {
    let root = history::home(Agent::Jcode).ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(&root)?;
    let file = root.join("mcp.json");
    let mut document = if file.exists() {
        crate::state::read::<V>(file.clone())?
    } else {
        json!({})
    };
    if !document.is_object() || file.is_symlink() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let key = if document.get("mcpServers").is_some() {
        "mcpServers"
    } else {
        "servers"
    };
    if document.get(key).is_none() {
        document[key] = json!({})
    }
    let map = document[key]
        .as_object_mut()
        .ok_or(std::io::ErrorKind::InvalidData)?;
    let config = |e: &Entry| json!({"command":e.value,"args":e.args(),"enabled":e.enabled});
    for e in old
        .servers
        .iter()
        .chain(old.delivery.then(bridge::presenter).flatten().iter())
    {
        let name = format!("deckiyo_{}", e.name);
        if map.get(&name).is_some_and(|v| v != &config(e)) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        map.remove(&name);
    }
    for e in next
        .servers
        .iter()
        .chain(next.delivery.then(bridge::presenter).flatten().iter())
    {
        let name = format!("deckiyo_{}", e.name);
        if map.contains_key(&name) {
            return Err(std::io::ErrorKind::AlreadyExists.into());
        }
        map.insert(name, config(e));
    }
    crate::state::write(file, &document)
}
impl Deck {
    pub fn backend_page(&mut self, page: &'static str) {
        self.hub = Default::default();
        self.hub.page = page;
        self.agents.panel = Default::default();
        if page == "schedules" {
            self.agents.scheduler.backend = self.agent();
        }
        self.agents.scheduler.copy = false;
        self.agents.scheduler.edit = None;
        self.agents.scheduler.history = None;
        self.agents.scheduler.confirm = None;
    }
    pub(super) fn reset_model_check(&mut self, a: Agent) {
        if let Some(panel) = self.agents.configs.get_mut(&a) {
            panel.probe = Default::default();
        }
    }

    pub(crate) fn profile(&self, a: Agent) -> Profile {
        self.data
            .agents
            .profiles
            .get(&a)
            .cloned()
            .unwrap_or_else(|| Profile {
                delivery: matches!(a, Agent::Codex | Agent::Claude),
                ..Default::default()
            })
    }
    pub fn agent_launch(&self, a: Agent, images: Vec<PathBuf>) -> Launch {
        Launch {
            agent: a,
            acp_mode: None,
            images,
            args: self.data.agents.args.clone(),
            profile: self.profile(a),
        }
    }
    fn store_profile(&mut self, a: Agent, profile: Profile, page: &str, panel: &mut Panel) -> bool {
        if profile.guidance().len() > GUIDANCE_LIMIT {
            panel.note = self.data.lang.t("multi_long").into();
            return false;
        }
        let existed = self.data.agents.profiles.contains_key(&a);
        let old = self.profile(a);
        let jcode = a == Agent::Jcode && page == "mcp";
        if jcode && write_jcode(&old, &profile).is_err() {
            panel.note = self.data.lang.t("multi_conflict").into();
            return false;
        }
        self.data.agents.profiles.insert(a, profile.clone());
        if !self.save_preferences() {
            if existed {
                self.data.agents.profiles.insert(a, old.clone());
            } else {
                self.data.agents.profiles.remove(&a);
            }
            if jcode {
                let _ = write_jcode(&profile, &old);
            }
            panel.note = self.data.lang.t("agent_save_error").into();
            return false;
        }
        panel.note = self.data.lang.t("agent_saved").into();
        true
    }
    pub(crate) fn agent_instructions_fit(&self, a: Agent, text: &str) -> bool {
        if text.len() > GUIDANCE_LIMIT {
            return false;
        }
        self.data.agents.profiles.get(&a).is_none_or(|profile| {
            let skills = profile.guidance().len() - profile.instructions.trim().len();
            skills + text.trim().len() <= GUIDANCE_LIMIT
        })
    }
    pub(crate) fn save_agent_instructions(&mut self, a: Agent, text: String) -> bool {
        let mut profile = self.profile(a);
        if !self.agent_instructions_fit(a, &text) {
            return false;
        }
        profile.instructions = text.clone();
        let mut panel = self.agents.configs.remove(&a).unwrap_or_default();
        let saved = self.store_profile(a, profile, "config", &mut panel);
        if saved {
            panel.instructions = Some(text);
        }
        self.agents.configs.insert(a, panel);
        saved
    }
    pub(crate) fn backend_models(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let mut panel = self.agents.configs.remove(&a).unwrap_or_default();
        self.providers_panel(ui, a, &mut panel);
        if !panel.note.is_empty() {
            ui.text(&panel.note).text_size(13).w_fill();
        }
        self.agents.configs.insert(a, panel);
    }
    pub(crate) fn agent_profile_summary(&self, a: Agent) -> String {
        let default = self.data.agents.models.get(&a).map_or("", String::as_str);
        if let Some(p) = self.data.agents.profiles.get(&a).and_then(Profile::active) {
            let model = if p.model.is_empty() {
                default
            } else {
                &p.model
            };
            if model.is_empty() {
                p.name.clone()
            } else {
                format!("{} · {model}", p.name)
            }
        } else if default.is_empty() {
            self.data.lang.t("mb_default").into()
        } else {
            default.into()
        }
    }
    pub fn multi_view(&mut self, ui: &mut Ui<'_>) {
        let page = self.hub.page;
        let a = if page == "schedules" {
            self.agents.scheduler.backend
        } else {
            self.agent()
        };
        let mut selected = None;
        let l = self.data.lang;
        ui.column().fill().p(20).gap(12).children(|ui| {
            ui.row().gap(9).w_fill().children(|ui| {
                ui.text(l.t(page)).font_semibold().text_size(19);
                if page == "schedules" {
                    selected = Self::schedule_picker(ui, l, &self.data.agents, a, false);
                } else {
                    ui.text(a.name()).muted();
                }
                ui.spacer();
                if ui
                    .button(l.t("agents"))
                    .small()
                    .ghost()
                    .icon(I::Gear)
                    .clicked()
                {
                    self.agent_settings(ui, a)
                }
                if ui
                    .button(l.t("close"))
                    .small()
                    .icon(I::Close)
                    .icon_only()
                    .ghost()
                    .clicked()
                {
                    self.hub.page = ""
                }
            });
            ui.scroll().fill().gap(11).children(|ui| {
                if page == "schedules" {
                    self.routines_ui(ui, a);
                    return;
                }
                self.profile_editor(ui, a, page);
            });
        });
        if let Some(agent) = selected {
            self.choose_local_schedule_backend(ui, agent);
        }
    }
    // The settings dialog and the configuration page share a draft for the
    // same agent. Skills and MCP keep their separate page-local form.
    pub(crate) fn profile_editor(&mut self, ui: &mut Ui<'_>, a: Agent, page: &str) {
        let mut panel = if page == "config" {
            self.agents.configs.remove(&a).unwrap_or_default()
        } else {
            std::mem::take(&mut self.agents.panel)
        };
        self.profile_ui(ui, a, page, &mut panel);
        if !panel.note.is_empty() {
            ui.text(&panel.note).text_size(13).w_fill();
        }
        if page == "config" {
            self.agents.configs.insert(a, panel);
        } else {
            self.agents.panel = panel;
        }
    }

    fn profile_ui(&mut self, ui: &mut Ui<'_>, a: Agent, page: &str, panel: &mut Panel) {
        let l = self.data.lang;
        let mut profile = self.profile(a);
        let theme = ui.theme();
        if page == "config" {
            let text = panel
                .instructions
                .get_or_insert_with(|| profile.instructions.clone());
            let mut save = false;
            ui.column()
                .w_fill()
                .gap(8)
                .p(14)
                .rounded(9)
                .bg(crate::preferences::group_fill(theme))
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(l.t("global_instructions")).font_medium().w_fill();
                        save = ui
                            .button(l.t("save"))
                            .small()
                            .outline()
                            .aria_label(l.t("backend_save_instructions"))
                            .disabled(
                                !self.agent_instructions_fit(a, text)
                                    || *text == profile.instructions,
                            )
                            .clicked();
                    });
                    ui.textarea(text)
                        .aria_label(l.t("multi_instructions"))
                        .placeholder(l.t("multi_instruction_hint"))
                        .multiline(3)
                        .max_rows(7)
                        .w_fill();
                    if !self.agent_instructions_fit(a, text) {
                        ui.text(l.t("multi_long")).text_size(12).w_fill();
                    }
                });
            if save {
                profile.instructions = text.clone();
                self.store_profile(a, profile.clone(), page, panel);
            }
            self.providers_panel(ui, a, panel);
            return;
        }
        let help = match page {
            "skills" => "multi_skill_hint",
            "mcp" if a == Agent::Jcode => "multi_jcode_mcp",
            "mcp" if a == Agent::Pi => "pi_mcp",
            _ => "multi_mcp_hint",
        };
        ui.text(l.t(help)).w_fill().muted().text_size(13);
        if page == "mcp" && (a.builtin_acp() || a == Agent::Pi) {
            if ui
                .button(l.t("backend_mcp_scan"))
                .icon(I::Refresh)
                .small()
                .ghost()
                .clicked()
            {
                panel.native_servers =
                    Some((self.data.cwd.clone(), native::servers(a, &self.data.cwd)));
            }
            if let Some((cwd, rows)) = &panel.native_servers
                && cwd == &self.data.cwd
            {
                ui.text(l.t("backend_mcp_native"))
                    .text_size(12)
                    .muted()
                    .w_fill();
                if rows.is_empty() {
                    ui.text(l.t("no_match")).muted();
                }
                for (name, enabled) in rows {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(name).w_fill().truncate();
                        ui.text(l.t(if *enabled {
                            "desk_enabled"
                        } else {
                            "desk_disabled"
                        }))
                        .text_size(12)
                        .muted();
                    });
                }
            }
        }
        if page == "skills"
            && let Some(files) = ui.file_dialog_result("import-md")
        {
            panel.pick = files.first().cloned()
        }
        if page == "skills"
            && let Some(path) = panel.pick.take().as_ref()
        {
            match std::fs::metadata(path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= 65536)
                .and_then(|_| std::fs::read_to_string(path).ok())
            {
                Some(value) => {
                    let name = path.parent().map(crate::state::name).unwrap_or_default();
                    panel.edit = Some((
                        usize::MAX,
                        Entry {
                            name,
                            value,
                            extra: path.display().to_string(),
                            ..Default::default()
                        },
                    ))
                }
                None => panel.note = l.t("file_unavailable").into(),
            }
        }
        if let Some((idx, mut item)) = panel.edit.take() {
            ui.text_input(&mut item.name)
                .placeholder(l.t("multi_name"))
                .w_fill();
            match page {
                "skills" => {
                    if !item.extra.is_empty() {
                        ui.text(&item.extra).text_size(12).w_fill().selectable();
                    }
                    ui.textarea(&mut item.value)
                        .placeholder(l.t("multi_skill_text"))
                        .multiline(9)
                        .max_rows(16)
                        .w_fill();
                }
                "mcp" => {
                    ui.text_input(&mut item.value)
                        .placeholder(l.t("multi_mcp_cmd"))
                        .w_fill();
                    ui.text(l.t("agent_args")).muted().text_size(12).w_fill();
                    ui.text_input(&mut item.extra).w_fill();
                }
                _ => unreachable!(),
            }
            ui.checkbox(&mut item.enabled, l.t("multi_enabled"));
            let mut save = false;
            let mut cancel = false;
            ui.row().gap(7).children(|ui| {
                save = ui.button(l.t("save")).primary().clicked();
                cancel = ui.button(l.t("cancel")).ghost().clicked()
            });
            if cancel {
                return;
            }
            if save {
                item.name = item.name.trim().into();
                let items = profile.items(page);
                if !item.valid(page, a)
                    || items
                        .iter()
                        .enumerate()
                        .any(|(i, e)| i != idx && e.name == item.name)
                {
                    panel.note = l.t("multi_invalid").into();
                } else {
                    if idx < items.len() {
                        items[idx] = item.clone()
                    } else {
                        items.push(item.clone())
                    }
                    if self.store_profile(a, profile, page, panel) {
                        return;
                    }
                }
            }
            panel.edit = Some((idx, item));
            return;
        }
        ui.row().gap(10).children(|ui| {
            if ui
                .button(l.t("multi_add"))
                .primary()
                .icon(I::Plus)
                .clicked()
            {
                panel.edit = Some((
                    usize::MAX,
                    Entry {
                        extra: if page == "mcp" {
                            "[]".into()
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    },
                ));
                panel.note.clear()
            }
            if page == "skills"
                && ui
                    .button(l.t("multi_import_skill"))
                    .icon(I::FolderOpen)
                    .clicked()
            {
                let mut dialog = cpui::FileDialog::open_file().title(l.t("multi_import_skill"));
                if let Some(path) = history::home(a)
                    .map(|p| p.join("skills"))
                    .filter(|p| p.is_dir())
                {
                    dialog = dialog.directory(path)
                }
                ui.show_file_dialog("import-md", dialog)
            }
        });
        if page == "skills" {
            if ui
                .button(l.t("multi_find_skills"))
                .small()
                .ghost()
                .icon(I::Search)
                .clicked()
            {
                panel.files = if panel.files.is_none() {
                    Some(skill_files(a, &self.data.cwd))
                } else {
                    None
                }
            }
            if let Some(files) = &panel.files {
                if files.is_empty() {
                    ui.text(l.t("multi_no_skills")).muted();
                }
                for path in files {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(path.display().to_string())
                            .w_fill()
                            .truncate()
                            .text_size(12);
                        if ui
                            .button(l.t("multi_import_skill"))
                            .small()
                            .disabled(profile.skills.iter().any(|s| Path::new(&s.extra) == path))
                            .clicked()
                        {
                            panel.pick = Some(path.clone());
                            ui.request_repaint()
                        }
                    });
                }
            }
        }
        let mut change = None;
        let items = profile.items(page);
        let parts_enabled = page == "skills" || page == "mcp";
        if parts_enabled {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text_input(&mut panel.search)
                    .icon(I::Search)
                    .clearable()
                    .placeholder(l.t("filter"))
                    .w_fill()
                    .response();
                crate::studio::parts::tabs(
                    ui,
                    l,
                    &["desk_all", "desk_enabled", "desk_disabled"],
                    &mut panel.filter,
                );
            });
        }
        let q = panel.search.trim().to_lowercase();
        let mut visible = 0;
        for (i, item) in items.iter().enumerate() {
            let source = if page == "skills" {
                &item.extra
            } else {
                &item.value
            };
            let matches = q.is_empty()
                || item.name.to_lowercase().contains(&q)
                || source.to_lowercase().contains(&q);
            if parts_enabled
                && (!matches
                    || (panel.filter == 1 && !item.enabled)
                    || (panel.filter == 2 && item.enabled))
            {
                continue;
            }
            visible += 1;
            ui.key(i, |ui| {
                crate::studio::parts::card(ui, |ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.icon(if page == "skills" {
                            I::Package
                        } else {
                            I::Plug
                        })
                        .size(16)
                        .text_color(if item.enabled {
                            theme.ring
                        } else {
                            theme.muted_foreground
                        });
                        ui.text(&item.name).font_semibold().w_fill().truncate();
                        let mut on = item.enabled;
                        if ui
                            .switch(&mut on, "")
                            .aria_label(l.t("multi_enabled"))
                            .changed()
                        {
                            change = Some((i, Some(on)))
                        }
                        if panel.confirm == Some(i) {
                            if ui.button(l.t("multi_remove")).small().danger().clicked() {
                                change = Some((i, None))
                            }
                            if ui.button(l.t("cancel")).small().ghost().clicked() {
                                panel.confirm = None
                            }
                        } else {
                            if ui.button(l.t("multi_edit")).small().ghost().clicked() {
                                panel.edit = Some((i, item.clone()));
                                panel.note.clear()
                            }
                            if ui.button(l.t("multi_delete")).small().ghost().clicked() {
                                panel.confirm = Some(i)
                            }
                        }
                    });
                    let summary = match page {
                        "skills" if !item.extra.is_empty() => &item.extra,
                        _ => &item.value,
                    };
                    ui.text(crate::short(summary, 130))
                        .w_fill()
                        .muted()
                        .text_size(12)
                        .truncate();
                })
            });
        }
        if visible == 0 && parts_enabled && (panel.filter != 0 || !q.is_empty()) {
            crate::studio::parts::empty(ui, I::Search, l.t("desk_no_match"));
        }
        if let Some((i, on)) = change {
            if let Some(on) = on {
                items[i].enabled = on;
            } else {
                items.remove(i);
            }
            panel.confirm = None;
            self.store_profile(a, profile, page, panel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn instructions_include_the_enabled_skill_budget() {
        let mut app = Deck::new();
        let profile = app.data.agents.profiles.entry(Agent::Jcode).or_default();
        profile.skills.push(Entry {
            name: "test".into(),
            value: "a".repeat(9000),
            enabled: true,
            ..Default::default()
        });
        let text = "测".repeat(5000);
        assert!(!app.agent_instructions_fit(Agent::Jcode, &text));
        assert!(app.agent_instructions_fit(Agent::Codex, &text));
        assert!(!app.save_agent_instructions(Agent::Jcode, text));
        assert!(app.profile(Agent::Jcode).instructions.is_empty());
        app.data
            .agents
            .profiles
            .get_mut(&Agent::Jcode)
            .unwrap()
            .skills[0]
            .enabled = false;
        assert!(app.agent_instructions_fit(Agent::Jcode, &"x".repeat(GUIDANCE_LIMIT)));
    }
    #[test]
    fn instructions_and_provider_drafts_belong_to_the_selected_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(tmp.path().into());
        app.data.cwd = tmp.path().into();
        app.agents.panel.note = "skills".into();
        let panel = app.agents.configs.entry(Agent::Jcode).or_default();
        panel.instructions = Some("one".into());
        panel.edit = Some((
            usize::MAX,
            Entry {
                name: "draft".into(),
                ..Default::default()
            },
        ));
        assert!(app.save_agent_instructions(Agent::Codex, "two".into()));
        assert_eq!(app.profile(Agent::Codex).instructions, "two");
        assert_eq!(
            app.agents.configs[&Agent::Codex].instructions.as_deref(),
            Some("two")
        );
        assert!(app.profile(Agent::Jcode).instructions.is_empty());
        let panel = &app.agents.configs[&Agent::Jcode];
        assert_eq!(panel.instructions.as_deref(), Some("one"));
        assert_eq!(panel.edit.as_ref().unwrap().1.name, "draft");
        assert_eq!(app.agents.panel.note, "skills");
    }
}
