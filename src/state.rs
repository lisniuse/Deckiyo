use crate::attachments::{self, Attachment};
use crate::engine::{self, Event, Job, Mode, Request};
use crate::i18n::Lang;
use cpui::Bitmap;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

#[derive(Serialize, Deserialize, Default)]
pub struct Turn {
    #[serde(default)]
    pub imported: bool,
    // Fingerprints of runtime messages that older history readers split off.
    #[serde(skip)]
    pub(crate) runtime_splits: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<attachments::Sent>,
    pub prompt: String,
    pub answer: String,
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) calls: Vec<crate::agents::history::SavedCall>,
    #[serde(skip)]
    pub activity: crate::activity::Activity,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delivered: Vec<PathBuf>,
    pub usage: Option<(u64, u64)>,
    pub error: String,
    pub model: String,
    pub mode: Mode,
}
impl Turn {
    pub(crate) fn accounting_failed(&self) -> bool {
        self.error
            .starts_with("Failed to reconcile thread source accounting:")
    }
}

// The receiver travels with its conversation even before CodeWhale assigns
// a session ID. Moving a row to the top must never redirect a stream.
pub struct RunningTurn {
    pub files: Vec<Attachment>,
    pub original: Option<String>,
    pub job: Job,
    pub pid: Option<u32>,
    pub questions: Vec<crate::questions::Form>,
    pub started: Instant,
    pub recalling: bool,
    pub compacting: bool,
    pub effort: Option<crate::effort::Effort>,
}
impl RunningTurn {
    pub fn new(job: Job, effort: Option<crate::effort::Effort>) -> Self {
        Self {
            job,
            pid: None,
            questions: vec![],
            started: Instant::now(),
            files: Vec::new(),
            original: None,
            recalling: false,
            compacting: false,
            effort,
        }
    }
}
pub struct Live {
    pub id: u64,
    pub run: Option<RunningTurn>,
    pub draft: String,
    pub files: Vec<Attachment>,
    pub unread: bool,
    pub draft_only: bool,
    pub jump: Option<usize>,
    pub effort: Option<crate::effort::Effort>,
    pub(crate) revision: Option<crate::history::Revision>,
    pub(crate) needs_details: bool,
    pub(crate) transcript: Option<PathBuf>,
    pub(crate) acp: crate::agents::Capabilities,
}
impl Default for Live {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            run: None,
            draft: String::new(),
            files: Vec::new(),
            unread: false,
            draft_only: false,
            jump: None,
            effort: None,
            revision: None,
            needs_details: false,
            transcript: None,
            acp: Default::default(),
        }
    }
}
#[derive(Serialize, Deserialize)]
pub struct Chat {
    #[serde(default)]
    pub agent: crate::agents::Agent,
    #[serde(default)]
    pub local_pin: bool,
    #[serde(skip)]
    pub live: Live,
    #[serde(default)]
    pub stamp: u64,
    #[serde(default)]
    pub provider: String,
    #[serde(skip)]
    pub external: bool,
    pub title: String,
    pub cwd: PathBuf,
    pub session: Option<String>,
    pub turns: Vec<Turn>,
}
pub(crate) const DEFAULT_OUTPUT_TOKENS: std::num::NonZeroU32 =
    std::num::NonZeroU32::new(512 * 1024).unwrap();

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub agents: crate::agents::Settings,
    pub hidden: Vec<String>,
    pub schedule_read: std::collections::BTreeMap<String, String>,
    pub task_sessions: std::collections::BTreeSet<String>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub session_efforts: std::collections::BTreeMap<String, crate::effort::Effort>,
    pub pinned_sessions: std::collections::BTreeSet<String>,
    pub pinned_folders: std::collections::BTreeSet<String>,
    pub closed_sections: std::collections::BTreeSet<String>,
    pub directories: Vec<PathBuf>,
    pub projects: Vec<PathBuf>,
    pub editors: Vec<crate::folder_actions::Editor>,
    pub withdrawn: std::collections::BTreeMap<String, std::collections::BTreeMap<usize, String>>,
    pub fonts: crate::fonts::Fonts,
    pub sidebar_width: Option<u16>,
    pub closed_folders: std::collections::BTreeSet<String>,
    pub lang: Lang,
    pub default_mode: Mode,
    pub close_action: crate::tray::CloseAction,
    pub auto_check: bool,
    pub auto_install: bool,
    pub completion_banner: bool,
    pub completion_sound: bool,
    pub runtime_workspace: Option<PathBuf>,
    pub runtime_autostart: bool,
    // Preserve absence during deserialization so startup can backfill old profiles once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<std::num::NonZeroU32>,
    pub exe: PathBuf,
    pub cwd: PathBuf,
    pub dark: bool,
    #[serde(default)]
    pub day_theme: String,
    #[serde(default)]
    pub night_theme: String,
    #[serde(skip_serializing)]
    pub day_alt: bool,
    #[serde(skip_serializing)]
    pub night_alt: bool,
    pub system_chrome: bool,
    #[serde(skip)]
    pub model: String,
    #[serde(skip)]
    pub chats: Vec<Chat>,
}
impl Store {
    fn ensure_output_limit(&mut self) -> bool {
        if self.max_output_tokens.is_some() {
            return false;
        }
        self.max_output_tokens = Some(DEFAULT_OUTPUT_TOKENS);
        true
    }
    pub(crate) fn any_running(&self) -> bool {
        self.chats.iter().any(|c| c.live.run.is_some())
    }
}
#[test]
fn default_output_is_written_once_and_preserves_custom_values() {
    let fresh = Store::default();
    assert_eq!(
        serde_json::to_value(&fresh).unwrap()["max_output_tokens"],
        524288
    );
    for json in [r#"{}"#, r#"{"max_output_tokens":null}"#] {
        let mut old: Store = serde_json::from_str(json).unwrap();
        assert!(old.ensure_output_limit());
        let saved = serde_json::to_value(&old).unwrap();
        assert_eq!(saved["max_output_tokens"], 524288);
        let mut next: Store = serde_json::from_value(saved).unwrap();
        assert!(!next.ensure_output_limit());
    }
    let mut custom: Store = serde_json::from_str(r#"{"max_output_tokens":8192}"#).unwrap();
    assert!(!custom.ensure_output_limit());
    assert_eq!(custom.max_output_tokens.unwrap().get(), 8192);
}

impl Default for Store {
    fn default() -> Self {
        let project = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            agents: Default::default(),
            lang: Lang::default(),
            default_mode: Mode::default(),
            close_action: Default::default(),
            auto_check: true,
            auto_install: false,
            completion_banner: true,
            completion_sound: false,
            runtime_workspace: None,
            runtime_autostart: true,
            max_output_tokens: Some(DEFAULT_OUTPUT_TOKENS),
            hidden: Vec::new(),
            schedule_read: Default::default(),
            task_sessions: Default::default(),
            session_efforts: Default::default(),
            pinned_sessions: Default::default(),
            pinned_folders: Default::default(),
            closed_sections: Default::default(),
            directories: Vec::new(),
            projects: vec![],
            editors: Vec::new(),
            withdrawn: Default::default(),
            fonts: Default::default(),
            sidebar_width: None,
            closed_folders: Default::default(),
            // Resolve the executable only after deserializing the saved path.
            exe: PathBuf::new(),
            cwd: project,
            dark: false,
            day_theme: "winc-day".into(),
            night_theme: "winc-night".into(),
            day_alt: false,
            night_alt: false,
            system_chrome: false,
            model: String::new(),
            chats: vec![],
        }
    }
}
pub fn locate() -> PathBuf {
    let filename = if cfg!(windows) {
        "codewhale.exe"
    } else {
        "codewhale"
    };
    let mut dirs = Vec::<PathBuf>::new();
    if let Some(path) = env::var_os("PATH") {
        dirs.extend(env::split_paths(&path).filter(|p| p.is_absolute()));
    }
    if let Some(home) = env::home_dir() {
        dirs.extend([home.join(".local/bin"), home.join(".cargo/bin")]);
    }
    #[cfg(windows)]
    if let Some(local) = env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.extend([
            local.join("Microsoft/WinGet/Links"),
            local.join("Programs/CodeWhale"),
        ]);
    }
    #[cfg(unix)]
    dirs.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    dirs.into_iter()
        .map(|d| d.join(filename))
        .find(|p| p.is_file())
        .unwrap_or_default()
}
pub(crate) fn read<T: serde::de::DeserializeOwned + Default>(p: PathBuf) -> std::io::Result<T> {
    match fs::read(p) {
        Ok(buf) => Ok(serde_json::from_slice(&buf)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}
pub(crate) fn write<T: Serialize>(p: PathBuf, data: &T) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = std::io::BufWriter::with_capacity(64 * 1024, opts.open(&tmp)?);
    serde_json::to_writer_pretty(&mut file, data)?;
    file.flush()?;
    file.get_ref().sync_all()?;
    drop(file);
    fs::rename(tmp, p)
}
pub fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
pub fn short(s: &str, n: usize) -> String {
    if s.chars().nth(n).is_some() {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_owned()
    }
}
pub struct Deck {
    pub agents: crate::agents::Manager,
    pub data: Store,
    pub hub: crate::hub::Hub,
    // Clean temporary threads while their service is still alive.
    pub workspaces: crate::workspaces::Workspaces,
    pub center: crate::manage::Center,
    pub native_bar: bool,
    pub file: Option<PathBuf>,
    pub selected: Option<usize>,
    pub history_action: Option<crate::history::HistoryAction>,
    pub titles: std::collections::BTreeMap<String, String>,
    pub mode_override: Option<Mode>,
    pub effort: Option<crate::effort::Effort>,
    pub configured_effort: Option<crate::effort::Effort>,
    pub draft: String,
    pub files: Vec<Attachment>,
    pub search: crate::search::Search,
    pub focus: bool,
    pub focused: bool,
    pub collapsed: bool,
    pub(crate) layout: crate::layout::Layout,
    pub end: bool,
    pub models: Vec<String>,
    pub version: String,
    pub updates: crate::updates::Updates,
    pub app_update: crate::app_update::Updater,
    pub probing: Option<Receiver<engine::Probe>>,
    pub(crate) new_drafts: std::collections::HashMap<PathBuf, (String, Vec<Attachment>)>,
    pub notice: String,
    pub edit_exe: String,
    pub prefs: crate::preferences::Preferences,
    pub routes: crate::routes::Routes,
    pub(crate) local_history: Option<thread::JoinHandle<std::io::Result<Vec<Chat>>>>,
    pub(crate) sessions_dir: PathBuf,
    pub(crate) recent_details: std::collections::VecDeque<u64>,
    pub(crate) syncing: Option<Receiver<std::io::Result<crate::history::Scan>>>,
    pub(crate) details: Option<crate::history::Details>,
    pub refresh_pending: bool,
    // Clean after runtime handles are dropped and before releasing the instance lock.
    pub uploads: crate::workspaces::Uploads,
    pub desktop: crate::tray::Desktop,
    pub notifications: crate::notifications::Notifications,
    pub file_preview: Option<attachments::Preview>,
    pub images: crate::images::Images,
    pub logo: Bitmap,
    pub welcome_art: Bitmap,
    pub send_icon: Bitmap,
}
impl Deck {
    pub fn load(dir: PathBuf) -> Self {
        let mut app = Self::new();
        app.workspaces = crate::workspaces::Workspaces::load(&dir);
        app.uploads = crate::workspaces::Uploads::load(&dir);
        match (
            read::<Store>(dir.join("config.json")),
            read::<std::collections::BTreeMap<String, String>>(dir.join("titles.json")),
        ) {
            (Ok(mut config), Ok(titles)) => {
                app.titles = titles;
                let old_themes = (config.day_theme.clone(), config.night_theme.clone());
                crate::chrome::migrate(&mut config);
                let mut save_config = config.ensure_output_limit()
                    || !dir.join("config.json").is_file()
                    || old_themes.0 != config.day_theme
                    || old_themes.1 != config.night_theme;
                if !config.exe.is_file() {
                    let detected = locate();
                    if detected.is_file() {
                        config.exe = detected;
                        save_config = true;
                    }
                }
                app.data = config;
                app.read_layout(&dir);
                app.start_local_history(dir.join("history.json"));
                app.file = Some(dir);
                if let Some(workspace) = env::args_os()
                    .nth(1)
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
                {
                    app.layout.pending = false;
                    app.data.cwd = env::current_dir().unwrap_or_default().join(workspace);
                    save_config = true;
                }
                if app.workspaces.managed(&app.data.cwd) {
                    app.data.cwd = env::current_dir().unwrap_or_default();
                    save_config = true;
                }
                app.workspaces.previous = app.data.cwd.clone();
                if app.workspaces.has_temporary() {
                    app.notice = app.data.lang.t("cleanup_pending").into();
                }
                // Reading a profile should not serialize and flush its whole history.
                if save_config {
                    app.save_preferences();
                }
            }
            _ => app.notice = app.data.lang.t("bad_load").into(),
        }
        app.agents.detect();
        app.probe();
        app.sync_history();
        app
    }
    pub fn new() -> Self {
        Self {
            data: Store::default(),
            agents: Default::default(),
            hub: Default::default(),
            center: Default::default(),
            native_bar: false,
            file: None,
            selected: None,
            history_action: None,
            titles: Default::default(),
            mode_override: None,
            effort: None,
            configured_effort: None,
            draft: String::new(),
            files: Vec::new(),
            search: Default::default(),
            focus: false,
            focused: false,
            collapsed: false,
            layout: Default::default(),
            end: false,
            models: Vec::new(),
            version: String::new(),
            updates: Default::default(),
            app_update: Default::default(),
            probing: None,
            new_drafts: Default::default(),
            notice: String::new(),
            edit_exe: String::new(),
            prefs: Default::default(),
            routes: Default::default(),
            local_history: None,
            sessions_dir: PathBuf::new(),
            recent_details: Default::default(),
            syncing: None,
            details: None,
            refresh_pending: false,
            workspaces: Default::default(),
            uploads: Default::default(),
            desktop: Default::default(),
            notifications: Default::default(),
            file_preview: None,
            images: Default::default(),
            logo: Bitmap::from_png(include_bytes!("../assets/deckiyo.png")).unwrap(),
            welcome_art: Bitmap::from_png(include_bytes!("../assets/deck-slice.png")).unwrap(),
            // CPUI button icons take bitmaps. This is the 4x rendering of send.svg.
            send_icon: Bitmap::from_png(include_bytes!("../assets/send.png")).unwrap(),
        }
    }
    pub fn probe(&mut self) {
        let exe = self.data.exe.clone();
        self.updates = Default::default();
        if exe.is_file() {
            self.routes.load(&exe);
        }
        let (tx, rx) = mpsc::channel();
        self.probing = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(if exe.is_file() {
                engine::probe(&exe)
            } else {
                engine::Probe::default()
            });
        });
    }
    fn write_config(&self, dir: &Path) -> std::io::Result<()> {
        let mut prefs = serde_json::to_value(&self.data)?;
        if self.workspaces.managed(&self.data.cwd) {
            prefs["cwd"] = serde_json::to_value(&self.workspaces.previous)?;
        }
        write(dir.join("config.json"), &prefs)
    }
    pub(crate) fn start_local_history(&mut self, path: PathBuf) {
        let lang = self.data.lang;
        self.local_history = Some(thread::spawn(move || {
            let mut chats = read::<Vec<Chat>>(path)?;
            for chat in &mut chats {
                for turn in &mut chat.turns {
                    if !chat.agent.native() {
                        turn.restore_calls();
                    }
                    if !turn.delivered.is_empty()
                        && !turn.activity.tools.iter().any(|t| !t.presented.is_empty())
                    {
                        turn.activity.tools.push(crate::activity::Tool {
                            name: "present".into(),
                            status: crate::activity::Status::Success,
                            presented: turn.delivered.clone(),
                            ..Default::default()
                        });
                    }
                }
                if let Some(last) = chat.turns.last_mut()
                    && last.error.is_empty()
                    && last.answer.is_empty()
                    // A confirmed file-only delivery can finish without prose.
                    && last.completed_ms.is_none()
                {
                    last.error = lang.t("safe_close").into();
                }
            }
            Ok(chats)
        }));
    }
    // Append behind any chats started during launch so UI indices remain valid.
    // Only an immediate history write needs to wait for the reader.
    pub(crate) fn finish_local_history(&mut self) {
        let Some(job) = self.local_history.take() else {
            return;
        };
        match job.join() {
            Ok(Ok(chats)) => {
                self.data.chats.extend(chats);
                self.search.invalidate();
            }
            _ => {
                self.file = None;
                self.notice = self.data.lang.t("bad_load").into();
            }
        }
    }
    pub fn save(&mut self) {
        self.finish_local_history();
        let Some(path) = &self.file else { return };
        let save = || -> std::io::Result<()> {
            fs::create_dir_all(path)?;
            self.write_config(path)?;
            let names = path.join("titles.json");
            if !self.titles.is_empty() || names.exists() {
                write(names, &self.titles)?;
            }
            write(
                path.join("history.json"),
                &self
                    .data
                    .chats
                    .iter()
                    .filter(|ch| {
                        !ch.external && !ch.live.draft_only && !self.workspaces.temporary(&ch.cwd)
                    })
                    .collect::<Vec<_>>(),
            )
        };
        if let Err(e) = save() {
            self.notice = format!("{} {e}", self.data.lang.t("save_fail"));
        }
    }
    pub fn save_preferences(&mut self) -> bool {
        let Some(dir) = &self.file else {
            self.notice = self.data.lang.t("save_fail").into();
            return false;
        };
        if let Err(error) = self.write_config(dir) {
            self.notice = format!("{} {error}", self.data.lang.t("save_fail"));
            return false;
        }
        true
    }
    pub fn current_run(&self) -> Option<&RunningTurn> {
        self.selected
            .and_then(|i| self.data.chats[i].live.run.as_ref())
    }
    pub fn any_running(&self) -> bool {
        self.data.any_running()
    }
    pub fn mode(&self) -> Mode {
        if let Some(i) = self.selected
            && self.data.chats[i].live.run.is_some()
            && let Some(turn) = self.data.chats[i].turns.last()
        {
            return turn.mode;
        }
        if !self.agent().native() {
            return if self.agent() == crate::agents::Agent::Acp {
                Mode::Read
            } else {
                self.mode_override.unwrap_or(Mode::Read)
            };
        }
        self.mode_override.unwrap_or(self.data.default_mode)
    }
    // A default is a client preference. Do not rewrite the engine config or chat history.
    pub fn set_default_mode(&mut self, mode: Mode) {
        let previous = std::mem::replace(&mut self.data.default_mode, mode);
        if !self.save_preferences() {
            self.data.default_mode = previous;
            return;
        }
        self.mode_override = None;
    }
    pub(crate) fn take_draft(&mut self) -> (String, Vec<Attachment>) {
        (
            std::mem::take(&mut self.draft),
            std::mem::take(&mut self.files),
        )
    }
    pub(crate) fn stash_draft(&mut self) {
        if self.draft.is_empty() && self.files.is_empty() {
            return;
        }
        let draft = self.take_draft();
        self.new_drafts.insert(self.data.cwd.clone(), draft);
    }
    pub fn switch(&mut self, idx: Option<usize>) {
        self.layout.pending = false;
        self.layout.jump = None;
        if let Some(i) = self.selected {
            (self.data.chats[i].live.draft, self.data.chats[i].live.files) = self.take_draft();
        } else if idx.is_some() {
            self.stash_draft();
        }
        if let Some(i) = idx {
            if self.data.cwd != self.data.chats[i].cwd {
                self.hub = Default::default();
            }
            if !self.workspaces.managed(&self.data.cwd) {
                self.workspaces.previous = self.data.cwd.clone();
            }
            self.open_group(i);
            self.data.cwd = self.data.chats[i].cwd.clone();
        }
        self.hub.page = "";
        self.selected = idx;
        self.agents.draft = None;
        self.data.model.clear();
        if let Some(i) = idx
            && !self.data.chats[i].agent.native()
            && let Some(id) = &self.data.chats[i].session
            && let Some(model) = self.data.agents.session_models.get(id)
        {
            self.data.model.clone_from(model);
        }
        (self.draft, self.files) = match idx {
            Some(i) => {
                let live = &mut self.data.chats[i].live;
                live.unread = false;
                (
                    std::mem::take(&mut live.draft),
                    std::mem::take(&mut live.files),
                )
            }
            None => self.new_drafts.remove(&self.data.cwd).unwrap_or_default(),
        };
        self.mode_override = None;
        self.effort = idx.and_then(|i| {
            let chat = &self.data.chats[i];
            if let Some(id) = &chat.session
                && !self.workspaces.temporary(&chat.cwd)
            {
                self.data.session_efforts.get(id).copied()
            } else {
                chat.live.effort
            }
        });
        self.focus = true;
        self.end = true;
    }
    pub fn change_workspace(&mut self, path: PathBuf) {
        // A new-chat draft can be moved to another project. A follow-up
        // draft belongs to its original conversation.
        let draft = if self.selected.is_none() {
            self.take_draft()
        } else {
            Default::default()
        };
        if !self.workspaces.managed(&self.data.cwd) {
            self.workspaces.previous = self.data.cwd.clone();
        }
        if !self.workspaces.managed(&path) {
            self.data
                .directories
                .retain(|d| crate::history::identity(d) != crate::history::identity(&path));
            self.data.directories.insert(0, path.clone());
            self.data.directories.truncate(40);
        }
        let picked = if self.selected.is_none() {
            self.agents.draft
        } else {
            None
        };
        let old_workspace = std::mem::replace(&mut self.data.cwd, path);
        self.switch(None);
        self.agents.draft = picked;
        if !draft.0.is_empty() || !draft.1.is_empty() {
            if self.draft.is_empty() && self.files.is_empty() {
                (self.draft, self.files) = draft;
            } else {
                self.new_drafts.insert(old_workspace, draft);
            }
        }
        self.hub = Default::default();
        self.save_preferences();
    }
    pub fn model(&self) -> &str {
        if !self.agent().native() {
            let m = self.agent_model();
            return if m.is_empty() {
                self.data.lang.t("default_model")
            } else {
                m
            };
        }
        if self.data.model.is_empty()
            && let Some(i) = self.selected
            && let Some(turn) = self.data.chats[i].turns.last()
            && !turn.model.is_empty()
        {
            return &turn.model;
        }
        if self.data.model.is_empty() {
            self.models
                .first()
                .map(String::as_str)
                .unwrap_or(self.data.lang.t("default_model"))
        } else {
            &self.data.model
        }
    }
    pub fn send(&mut self) {
        if self.desktop.exiting
            || self.current_run().is_some()
            || (self.draft.trim().is_empty() && self.files.is_empty())
        {
            return;
        }
        if !self.data.cwd.is_dir() {
            self.notice = self.data.lang.t("missing_dir").into();
            return;
        }
        let agent = self.agent();
        let exe = self.agent_path(agent).to_owned();
        if !agent.native() && !self.agent_available(agent) {
            self.notice = self.data.lang.t("agent_unavailable").into();
            return;
        }
        if !exe.is_file() {
            self.notice = self.data.lang.t("missing_exe").into();
            return;
        }
        if let Some(i) = self.selected
            && let Some(id) = &self.data.chats[i].session
            && self
                .data
                .chats
                .iter()
                .any(|c| c.live.run.is_some() && c.session.as_ref() == Some(id))
        {
            self.notice = self.data.lang.t("wait").into();
            return;
        }
        if !agent.native()
            && (self.data.model.starts_with('-') || self.data.model.contains(char::is_control))
        {
            self.notice = self.data.lang.t("agent_bad_model").into();
            return;
        }
        let mode = self.mode();
        let (prompt, extra_dirs) = match attachments::prepare(
            &mut self.uploads,
            &mut self.files,
            &self.draft,
            &self.data.cwd,
            mode,
            self.data.lang,
        ) {
            Ok(input) => input,
            Err(e) => {
                self.notice = e.into();
                return;
            }
        };
        let persist = self.file.is_some() && !self.workspaces.temporary(&self.data.cwd);
        let mut sent = vec![];
        for file in &self.files {
            match file.sent(&self.uploads, persist) {
                Ok(link) => sent.push(link),
                Err(_) => {
                    for link in sent {
                        link.forget(&self.uploads);
                    }
                    self.notice = self.data.lang.t("attachment_failed").into();
                    return;
                }
            }
        }
        let model = if agent.native() {
            self.model().to_string()
        } else {
            self.agent_model().to_string()
        };
        let images = if agent.native() {
            vec![]
        } else {
            self.files
                .iter()
                .filter_map(Attachment::image_path)
                .collect()
        };
        let mut wire_prompt = if agent.native() {
            prompt.clone()
        } else {
            attachments::agent_prompt(&prompt, &self.draft, &self.files)
        };
        let mut chat = if let Some(i) = self.selected {
            self.data.chats.remove(i)
        } else {
            Chat {
                local_pin: false,
                live: Default::default(),
                title: String::new(),
                cwd: self.data.cwd.clone(),
                session: None,
                provider: self.routes.active.clone(),
                agent,
                external: false,
                stamp: 0,
                turns: Vec::new(),
            }
        };
        chat.stamp = crate::history::now();
        if !agent.native() {
            chat.provider.clear()
        } else if chat.provider.is_empty() {
            chat.provider = self.routes.active.clone();
        }
        if chat.turns.is_empty() {
            chat.title = short(
                attachments::display(&prompt)
                    .lines()
                    .next()
                    .unwrap_or(self.data.lang.t("empty_draft")),
                35,
            );
        }
        // Directory grants on threads outlive the turn. External files
        // staged for one prompt must use the disposable process instead.
        let temporary = self.workspaces.temporary(&chat.cwd);
        if temporary
            && matches!(
                agent,
                crate::agents::Agent::Claude | crate::agents::Agent::Codex
            )
            && !chat.turns.is_empty()
        {
            let history: Vec<_> = chat
                .turns
                .iter()
                .filter(|t| t.error.is_empty())
                .map(|t| serde_json::json!({"user":t.prompt,"assistant":t.answer}))
                .collect();
            wire_prompt = format!(
                "<temporary-chat-history>{}</temporary-chat-history>\n\n{}",
                serde_json::Value::Array(history),
                wire_prompt
            )
        }
        let api = if agent.native()
            && extra_dirs.is_empty()
            && (!temporary
                || chat
                    .session
                    .as_ref()
                    .is_none_or(|id| id.starts_with("thr_")))
        {
            self.chat_connection()
        } else {
            None
        };
        if agent.native() && api.is_none() && self.file.is_some() && self.desktop.waker.is_some() {
            self.notice = self.data.lang.t("review_unavailable").into();
        }
        if api.is_some() || !agent.native() {
            chat.external = false;
        }
        let job = Job::start(
            Request {
                temporary,
                extra_dirs,
                provider: if api.is_some() || chat.session.is_some() {
                    chat.provider.clone()
                } else {
                    String::new()
                },
                lang: self.data.lang,
                exe,
                cwd: chat.cwd.clone(),
                model: if !agent.native()
                    || (chat.session.is_some() && model != self.data.lang.t("default_model"))
                {
                    model.clone()
                } else {
                    self.data.model.clone()
                },
                mode,
                effort: self.effort,
                session: chat.session.clone(),
                prompt: wire_prompt,
            },
            crate::agents::Launch {
                acp_mode: chat.live.acp.selected.clone(),
                ..self.agent_launch(agent, images)
            },
            api,
            self.data.max_output_tokens,
            self.desktop.waker.clone(),
        );
        let mut run = RunningTurn::new(
            job,
            if agent.native() {
                self.effort.or(self.configured_effort)
            } else {
                self.effort
            },
        );
        if !self.files.is_empty() {
            run.files = std::mem::take(&mut self.files);
            run.original = Some(std::mem::take(&mut self.draft));
        }
        chat.live.effort = self.effort;
        chat.live.run = Some(run);
        chat.live.unread = false;
        chat.live.draft_only = false;
        self.search.invalidate();
        // A scan taken before this turn could replace its result after it
        // finishes. Re-scan once all processes have drained instead.
        if self.syncing.take().is_some() {
            self.refresh_pending = true;
        }
        if !sent.is_empty() {
            chat.external = false;
        }
        chat.turns.push(Turn {
            attachments: sent,
            prompt,
            model,
            mode,
            ..Default::default()
        });
        self.data.chats.insert(0, chat);
        self.selected = Some(0);
        self.agents.draft = None;
        self.open_group(0);
        self.draft.clear();
        self.end = true;
        self.focus = true;
        self.save();
    }
    pub fn poll(&mut self) {
        if self.refresh_pending && !self.any_running() && !self.desktop.exiting {
            self.refresh_pending = false;
            self.sync_history();
        }
        self.poll_history();
        if let Some(rx) = &self.probing
            && let Ok(probe) = rx.try_recv()
        {
            self.version = probe.version;
            self.models = probe.models;
            self.configured_effort = probe.effort;
            self.probing = None;
        }
        let mut reload = false;
        let mut changed = false;
        let mut completed = Vec::new();
        let mut discard = None;
        // A bounded batch per conversation prevents one fast stream from
        // starving the rest. A hidden app wakes at the end of each process.
        let limit = if self.desktop.hidden || self.desktop.exiting {
            usize::MAX
        } else {
            512
        };
        for (i, chat) in self.data.chats.iter_mut().enumerate() {
            let Some(run) = chat.live.run.as_mut() else {
                continue;
            };
            let turn = chat
                .turns
                .last_mut()
                .expect("a running conversation has a turn");
            let mut done = None;
            for _ in 0..limit {
                let e = match run.job.rx.try_recv() {
                    Ok(e) => e,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        turn.error = self.data.lang.t("interrupted").into();
                        Event::End(false)
                    }
                };
                match e {
                    Event::Applied(model) => {
                        reload |= model;
                        if self.selected == Some(i) {
                            self.notice = self.data.lang.t("review_saved").into();
                        }
                    }
                    Event::Questions(mut pending) => {
                        for form in &mut pending {
                            if let Some(pos) =
                                run.questions.iter().position(|old| old.matches(form))
                            {
                                *form = run.questions.remove(pos);
                            }
                        }
                        run.questions = pending;
                    }
                    Event::AnswerFailed(id) => {
                        if let Some(form) = run.questions.iter_mut().find(|f| f.id == id) {
                            form.sending = false;
                            form.failed = true;
                        }
                    }
                    Event::Text(s) => turn.activity.text(&mut turn.answer, &s),
                    Event::Interrupted(id, index) => {
                        if run.recalling && !self.workspaces.temporary(&chat.cwd) {
                            self.data
                                .withdrawn
                                .entry(id)
                                .or_default()
                                .insert(index, crate::history::fingerprint(&turn.prompt));
                        }
                    }
                    Event::ActualModel(model) => turn.model = model,
                    Event::AcpOptions(options) => chat.live.acp = *options,
                    Event::Models(names) => {
                        self.agents.models.insert(chat.agent, names);
                    }
                    Event::Session(s) => {
                        if !self.workspaces.temporary(&chat.cwd)
                            && (std::mem::take(&mut chat.local_pin)
                                || chat
                                    .session
                                    .as_ref()
                                    .is_some_and(|id| self.data.pinned_sessions.remove(id)))
                        {
                            self.data.pinned_sessions.insert(s.clone());
                        }
                        // A background turn can receive its session ID after
                        // the user has already switched to a different chat.
                        if !self.workspaces.temporary(&chat.cwd) {
                            let previous = chat
                                .session
                                .as_ref()
                                .and_then(|id| self.data.session_efforts.remove(id));
                            if let Some(level) = chat.live.effort.or(previous) {
                                self.data.session_efforts.insert(s.clone(), level);
                            }
                        }
                        chat.session = Some(s);
                    }
                    Event::Child(pid) => run.pid = Some(pid),
                    Event::Tool(mut call) => {
                        if !chat.agent.native() {
                            crate::agents::bridge::complete(&mut call, &turn.activity, &chat.cwd);
                            turn.delivered.extend(call.presented.iter().cloned());
                        }
                        if call.status == crate::activity::Status::Running {
                            turn.tools.push(call.name.clone());
                        }
                        turn.activity.append(call);
                    }
                    Event::Thinking(text) => turn.activity.think(&text),
                    Event::Compacting(active) => run.compacting = active,
                    Event::Snapshot(activity) => turn.activity.supplement(activity, &turn.answer),
                    Event::Usage(a, b) => turn.usage = Some((a, b)),
                    Event::Error(s) => {
                        if turn.error.is_empty() {
                            turn.error = s;
                        }
                    }
                    Event::End(stopped) => {
                        turn.activity.finish(stopped);
                        if !chat.agent.native() && !self.workspaces.temporary(&chat.cwd) {
                            turn.save_calls(chat.agent);
                        }
                        if stopped {
                            turn.error = self.data.lang.t("cancelled").into();
                        } else if turn.error.is_empty()
                            && turn.answer.is_empty()
                            && crate::deliverables::files(&turn.activity).next().is_none()
                        {
                            turn.error = self
                                .data
                                .lang
                                .t(if chat.agent.native() {
                                    "no_reply"
                                } else {
                                    "agent_no_reply"
                                })
                                .into();
                        }
                        if !stopped
                            && turn.error.is_empty()
                            && chat.session.is_none()
                            && !turn.answer.is_empty()
                        {
                            turn.error = self.data.lang.t("no_session").into();
                        }
                        done = Some(stopped);
                        break;
                    }
                }
            }

            let Some(stopped) = done else { continue };
            changed = true;
            let recall = run.recalling && stopped;
            let mut finished = chat.live.run.take().unwrap();
            let selected = self.selected == Some(i);
            let foreground = selected && self.hub.page.is_empty() && !self.desktop.hidden;
            if recall {
                let turn = chat.turns.pop().unwrap();
                for link in &turn.attachments {
                    link.forget(&self.uploads);
                }
                if chat.turns.is_empty() {
                    if let Some(id) = chat.session.take()
                        && !self.workspaces.temporary(&chat.cwd)
                        && !self.data.hidden.contains(&id)
                    {
                        self.data.pinned_sessions.remove(&id);
                        self.data.session_efforts.remove(&id);
                        self.data.agents.session_models.remove(&id);
                        self.data.hidden.push(id);
                    }
                    // An off-screen recall keeps a draft row until the user
                    // returns. It has no session and is never persisted.
                    chat.external = false;
                    chat.live.draft_only = true;
                    if selected && self.history_action.is_none() {
                        discard = Some(i);
                    }
                }
                let draft = if selected {
                    &mut self.draft
                } else {
                    &mut chat.live.draft
                };
                let files = if selected {
                    &mut self.files
                } else {
                    &mut chat.live.files
                };
                finished.files.append(files);
                *files = finished.files;
                let tail = std::mem::replace(draft, finished.original.unwrap_or(turn.prompt));
                if !tail.is_empty() {
                    draft.push_str("\n\n");
                    draft.push_str(&tail);
                }
                if foreground {
                    self.notice = self
                        .data
                        .lang
                        .t(if tail.is_empty() {
                            "recall_done"
                        } else {
                            "recall_draft"
                        })
                        .into();
                    self.focus = true;
                    self.end = true;
                }
            } else {
                if !stopped && turn.error.is_empty() {
                    turn.completed_ms = Some(chrono::Utc::now().timestamp_millis());
                    turn.duration_ms = Some(finished.started.elapsed().as_millis() as u64);
                    turn.activity.process_open = false;
                    completed.push(crate::notifications::Completion::chat(
                        chat.live.id,
                        chat.session.clone(),
                        &attachments::notification_text(turn),
                    ));
                }
                chat.live.unread = !foreground;
            }
        }
        if let Some(i) = discard {
            self.data.chats.remove(i);
            self.selected = None;
        }
        if reload {
            self.probe();
        }
        if changed {
            self.search.invalidate();
            self.save();
        }
        for notice in completed {
            self.notify_complete(notice);
        }
    }
}
