use super::*;
use crate::{I, Ui};
use serde_json::{Value as V, json};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub instructions: String,
    pub delivery: bool,
    pub skills: Vec<Entry>,
    pub servers: Vec<Entry>,
    pub providers: Vec<Entry>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    pub name: String,
    pub value: String,
    pub extra: String,
    pub model: String,
    pub enabled: bool,
}
#[derive(Default)]
pub struct Panel {
    edit: Option<(usize, Entry)>,
    note: String,
    confirm: Option<usize>,
    instructions: Option<String>,
    files: Option<Vec<PathBuf>>,
    pick: Option<PathBuf>,
}
fn skill_files(agent: Agent, cwd: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(h) = history::home(agent) {
        roots.push(h.join("skills"))
    }
    if let Some(h) = env::home_dir() {
        roots.push(h.join(".agents/skills"))
    }
    for hidden in [".agents", ".codex", ".claude", ".jcode"] {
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
            _ => {
                !self.model.starts_with('-')
                    && !self.model.contains(char::is_control)
                    && match agent {
                        Agent::Codex | Agent::Claude => {
                            self.value.is_empty() && self.extra.is_empty()
                                || (self.value.starts_with("https://")
                                    || self.value.starts_with("http://127.0.0.1:")
                                    || self.value.starts_with("http://localhost:"))
                                    && !self
                                        .value
                                        .contains(['@', '?', '#', ' ', '\n', '\r', '"', '\\'])
                                    && !self.extra.is_empty()
                                    && self
                                        .extra
                                        .bytes()
                                        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                        }
                        Agent::Jcode => {
                            !self.value.starts_with('-') && !self.value.contains(char::is_control)
                        }
                        _ => !self.model.is_empty(),
                    }
            }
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
        self.agents.scheduler.edit = None;
        self.agents.scheduler.confirm = None;
    }
    pub(super) fn profile(&self, a: Agent) -> Profile {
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
    fn store_profile(&mut self, a: Agent, profile: Profile, page: &str) -> bool {
        let old = self
            .data
            .agents
            .profiles
            .get(&a)
            .cloned()
            .unwrap_or_default();
        let jcode = a == Agent::Jcode && page == "mcp";
        if jcode && write_jcode(&old, &profile).is_err() {
            self.agents.panel.note = self.data.lang.t("multi_conflict").into();
            return false;
        }
        self.data.agents.profiles.insert(a, profile.clone());
        if !self.save_preferences() {
            self.data.agents.profiles.insert(a, old.clone());
            if jcode {
                let _ = write_jcode(&profile, &old);
            }
            self.agents.panel.note = self.data.lang.t("agent_save_error").into();
            return false;
        }
        self.agents.panel.note = self.data.lang.t("agent_saved").into();
        true
    }
    pub fn multi_view(&mut self, ui: &mut Ui<'_>) {
        let a = self.agent();
        let page = self.hub.page;
        let l = self.data.lang;
        ui.column().fill().p(20).gap(12).children(|ui| {
            ui.row().gap(9).w_fill().children(|ui| {
                ui.text(l.t(page)).font_semibold().text_size(19);
                ui.text(a.name()).muted();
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
                self.profile_ui(ui, a, page);
                if !self.agents.panel.note.is_empty() {
                    ui.text(&self.agents.panel.note).text_size(13).w_fill();
                }
            });
        });
    }
    fn profile_ui(&mut self, ui: &mut Ui<'_>, a: Agent, page: &str) {
        let l = self.data.lang;
        let mut profile = self.profile(a);
        let theme = ui.theme();
        if page == "config" {
            ui.text(l.t("multi_instructions")).font_semibold();
            let text = self
                .agents
                .panel
                .instructions
                .get_or_insert_with(|| profile.instructions.clone());
            ui.textarea(text)
                .placeholder(l.t("multi_instruction_hint"))
                .multiline(3)
                .max_rows(7)
                .w_fill();
            profile.instructions = text.clone();
            if ui
                .button(l.t("save"))
                .small()
                .disabled(profile.instructions.len() > 32768)
                .clicked()
            {
                self.store_profile(a, profile.clone(), page);
            }
            ui.text(l.t("providers")).font_semibold();
        }
        let help = match page {
            "skills" => "multi_skill_hint",
            "mcp" if a == Agent::Jcode => "multi_jcode_mcp",
            "mcp" => "multi_mcp_hint",
            _ if a == Agent::Jcode => "multi_jcode_provider",
            _ if a == Agent::Acp => "multi_acp_provider",
            _ => "multi_provider_hint",
        };
        ui.text(l.t(help)).w_fill().muted().text_size(13);
        if page == "skills"
            && let Some(files) = ui.file_dialog_result("import-md")
        {
            self.agents.panel.pick = files.first().cloned()
        }
        if page == "skills"
            && let Some(path) = self.agents.panel.pick.take().as_ref()
        {
            match std::fs::metadata(path)
                .ok()
                .filter(|m| m.is_file() && m.len() <= 65536)
                .and_then(|_| std::fs::read_to_string(path).ok())
            {
                Some(value) => {
                    let name = path.parent().map(crate::state::name).unwrap_or_default();
                    self.agents.panel.edit = Some((
                        usize::MAX,
                        Entry {
                            name,
                            value,
                            extra: path.display().to_string(),
                            ..Default::default()
                        },
                    ))
                }
                None => self.agents.panel.note = l.t("file_unavailable").into(),
            }
        }
        if let Some((idx, mut item)) = self.agents.panel.edit.take() {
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
                _ => {
                    if a != Agent::Acp {
                        ui.text_input(&mut item.value)
                            .placeholder(l.t(if a == Agent::Jcode {
                                "multi_provider_id"
                            } else {
                                "multi_url"
                            }))
                            .w_fill();
                    }
                    if matches!(a, Agent::Codex | Agent::Claude) {
                        ui.text_input(&mut item.extra)
                            .placeholder(l.t("multi_key"))
                            .w_fill();
                    }
                    ui.text_input(&mut item.model)
                        .placeholder(l.t("agent_default_model"))
                        .w_fill();
                }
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
                    self.agents.panel.note = l.t("multi_invalid").into();
                } else {
                    if page == "config" && item.enabled {
                        for row in items.iter_mut() {
                            row.enabled = false
                        }
                    }
                    if idx < items.len() {
                        items[idx] = item.clone()
                    } else {
                        items.push(item.clone())
                    }
                    if self.store_profile(a, profile, page) {
                        return;
                    }
                }
            }
            self.agents.panel.edit = Some((idx, item));
            return;
        }
        ui.row().gap(10).children(|ui| {
            if ui
                .button(l.t("multi_add"))
                .primary()
                .icon(I::Plus)
                .clicked()
            {
                self.agents.panel.edit = Some((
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
                self.agents.panel.note.clear()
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
                self.agents.panel.files = if self.agents.panel.files.is_none() {
                    Some(skill_files(a, &self.data.cwd))
                } else {
                    None
                }
            }
            if let Some(files) = &self.agents.panel.files {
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
                            self.agents.panel.pick = Some(path.clone());
                            ui.request_repaint()
                        }
                    });
                }
            }
        }
        let mut change = None;
        let items = profile.items(page);
        for (i, item) in items.iter().enumerate() {
            ui.key(i, |ui| {
                ui.column()
                    .w_fill()
                    .p(12)
                    .gap(5)
                    .bg(theme.muted)
                    .rounded(10)
                    .children(|ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(&item.name).font_semibold().w_fill().truncate();
                            let mut on = item.enabled;
                            if ui
                                .switch(&mut on, "")
                                .aria_label(l.t("multi_enabled"))
                                .changed()
                            {
                                change = Some((i, Some(on)))
                            }
                            if self.agents.panel.confirm == Some(i) {
                                if ui.button(l.t("multi_remove")).small().danger().clicked() {
                                    change = Some((i, None))
                                }
                                if ui.button(l.t("cancel")).small().ghost().clicked() {
                                    self.agents.panel.confirm = None
                                }
                            } else {
                                if ui.button(l.t("multi_edit")).small().ghost().clicked() {
                                    self.agents.panel.edit = Some((i, item.clone()));
                                    self.agents.panel.note.clear()
                                }
                                if ui.button(l.t("multi_delete")).small().ghost().clicked() {
                                    self.agents.panel.confirm = Some(i)
                                }
                            }
                        });
                        let summary = match page {
                            "skills" if !item.extra.is_empty() => &item.extra,
                            "config" if !item.model.is_empty() => &item.model,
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
        if let Some((i, on)) = change {
            if let Some(on) = on {
                if on && page == "config" {
                    for e in items.iter_mut() {
                        e.enabled = false
                    }
                }
                items[i].enabled = on;
            } else {
                items.remove(i);
            }
            self.agents.panel.confirm = None;
            self.store_profile(a, profile, page);
        }
    }
}
