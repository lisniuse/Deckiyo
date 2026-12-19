use crate::engine::{self, Event, Job, Mode, Request};
use crate::i18n::Lang;
use cpui::Bitmap;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

#[derive(Serialize, Deserialize, Default)]
pub struct Turn {
    #[serde(default)]
    pub imported: bool,
    pub prompt: String,
    pub answer: String,
    pub tools: Vec<String>,
    #[serde(skip)]
    pub activity: crate::activity::Activity,
    pub usage: Option<(u64, u64)>,
    pub error: String,
    pub model: String,
    pub mode: Mode,
}
#[derive(Serialize, Deserialize)]
pub struct Chat {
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
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub hidden: Vec<String>,
    pub withdrawn: std::collections::BTreeMap<String, std::collections::BTreeMap<usize, String>>,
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
impl Default for Store {
    fn default() -> Self {
        let project = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            lang: Lang::default(),
            default_mode: Mode::default(),
            close_action: Default::default(),
            auto_check: true,
            auto_install: false,
            completion_banner: true,
            completion_sound: false,
            runtime_workspace: None,
            hidden: Vec::new(),
            withdrawn: Default::default(),
            sidebar_width: None,
            closed_folders: Default::default(),
            exe: locate(),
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
fn read<T: serde::de::DeserializeOwned + Default>(p: PathBuf) -> std::io::Result<T> {
    match fs::read(p) {
        Ok(buf) => Ok(serde_json::from_slice(&buf)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}
fn write<T: Serialize>(p: PathBuf, data: &T) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(data)?)?;
    file.sync_all()?;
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
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_owned()
    }
}
pub struct Deck {
    pub data: Store,
    pub hub: crate::hub::Hub,
    pub center: crate::manage::Center,
    pub native_bar: bool,
    lock: Option<fs::File>,
    pub file: Option<PathBuf>,
    pub selected: Option<usize>,
    pub history_action: Option<crate::history::HistoryAction>,
    pub titles: std::collections::BTreeMap<String, String>,
    pub mode_override: Option<Mode>,
    pub effort: Option<crate::effort::Effort>,
    pub configured_effort: Option<crate::effort::Effort>,
    pub draft: String,
    pub search: crate::search::Search,
    pub focus: bool,
    pub focused: bool,
    pub collapsed: bool,
    pub end: bool,
    pub models: Vec<String>,
    pub version: String,
    pub updates: crate::updates::Updates,
    pub app_update: crate::app_update::Updater,
    pub probing: Option<Receiver<engine::Probe>>,
    pub job: Option<Job>,
    pub started: Instant,
    pub notice: String,
    pub edit_exe: String,
    pub prefs: crate::preferences::Preferences,
    pub routes: crate::routes::Routes,
    pub syncing: Option<Receiver<Vec<Chat>>>,
    pub desktop: crate::tray::Desktop,
    pub notifications: crate::notifications::Notifications,
    pub recalling: bool,
    pub logo: Bitmap,
    pub whale: Bitmap,
    pub send_icon: Bitmap,
}
impl Deck {
    pub fn load() -> Self {
        let mut app = Self::new();
        if let Some(dir) = env::home_dir().map(|p| p.join(".pilot-deck")) {
            let lock = fs::create_dir_all(&dir).and_then(|_| {
                fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .write(true)
                    .open(dir.join("instance.lock"))
            });
            match lock {
                Ok(lock) if lock.try_lock().is_ok() => app.lock = Some(lock),
                Ok(_) => {
                    app.notice = app.data.lang.t("already_running").into();
                    app.probe();
                    return app;
                }
                Err(_) => {
                    app.notice = app.data.lang.t("save_fail").into();
                    app.probe();
                    return app;
                }
            }
            match (
                read::<Store>(dir.join("config.json")),
                read::<Vec<Chat>>(dir.join("history.json")),
                read::<std::collections::BTreeMap<String, String>>(dir.join("titles.json")),
            ) {
                (Ok(mut config), Ok(chats), Ok(titles)) => {
                    app.titles = titles;
                    crate::chrome::migrate(&mut config);
                    config.chats = chats;
                    for chat in &mut config.chats {
                        if let Some(last) = chat.turns.last_mut()
                            && last.error.is_empty()
                            && last.answer.is_empty()
                        {
                            last.error = config.lang.t("safe_close").into();
                        }
                    }
                    if !config.exe.is_file() {
                        let detected = locate();
                        if detected.is_file() {
                            config.exe = detected;
                        }
                    }
                    app.data = config;
                    app.file = Some(dir);
                    if let Some(workspace) = env::args_os()
                        .nth(1)
                        .map(PathBuf::from)
                        .filter(|p| p.is_dir())
                    {
                        app.data.cwd = env::current_dir().unwrap_or_default().join(workspace);
                    }
                    app.save();
                }
                _ => app.notice = app.data.lang.t("bad_load").into(),
            }
        } else {
            app.notice = app.data.lang.t("missing_home").into();
        }
        app.probe();
        app.sync_history();
        app
    }
    pub fn new() -> Self {
        Self {
            data: Store::default(),
            hub: Default::default(),
            center: Default::default(),
            native_bar: false,
            lock: None,
            file: None,
            selected: None,
            history_action: None,
            titles: Default::default(),
            mode_override: None,
            effort: None,
            configured_effort: None,
            draft: String::new(),
            search: Default::default(),
            focus: false,
            focused: false,
            collapsed: false,
            end: false,
            models: Vec::new(),
            version: String::new(),
            updates: Default::default(),
            app_update: Default::default(),
            probing: None,
            job: None,
            started: Instant::now(),
            notice: String::new(),
            edit_exe: String::new(),
            prefs: Default::default(),
            routes: Default::default(),
            syncing: None,
            desktop: Default::default(),
            notifications: Default::default(),
            recalling: false,
            logo: Bitmap::from_png(include_bytes!("../assets/pilot.png")).unwrap(),
            whale: Bitmap::from_png(include_bytes!("../assets/whale.png")).unwrap(),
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
    pub fn save(&mut self) {
        let Some(path) = &self.file else { return };
        let save = || -> std::io::Result<()> {
            fs::create_dir_all(path)?;
            write(path.join("config.json"), &self.data)?;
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
                    .filter(|ch| !ch.external)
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
        if let Err(error) = write(dir.join("config.json"), &self.data) {
            self.notice = format!("{} {error}", self.data.lang.t("save_fail"));
            return false;
        }
        true
    }
    pub fn mode(&self) -> Mode {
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
    pub fn switch(&mut self, idx: Option<usize>) {
        if self.job.is_some() {
            return;
        }
        if let Some(i) = idx {
            if self.data.cwd != self.data.chats[i].cwd {
                self.hub = Default::default();
            }
            self.open_group(i);
            self.data.cwd = self.data.chats[i].cwd.clone();
        }
        self.hub.page = "";
        self.selected = idx;
        self.data.model.clear();
        self.draft.clear();
        self.mode_override = None;
        self.effort = None;
        self.focus = true;
        self.end = true;
    }
    pub fn model(&self) -> &str {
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
        if self.job.is_some() || self.draft.trim().is_empty() {
            return;
        }
        if !self.data.cwd.is_dir() {
            self.notice = self.data.lang.t("missing_dir").into();
            return;
        }
        if !self.data.exe.is_file() {
            self.notice = self.data.lang.t("missing_exe").into();
            return;
        }
        let mode = self.mode();
        let prompt = self.draft.clone();
        let model = self.model().to_string();
        let mut chat = if let Some(i) = self.selected {
            self.data.chats.remove(i)
        } else {
            Chat {
                title: short(
                    prompt
                        .lines()
                        .next()
                        .unwrap_or(self.data.lang.t("empty_draft")),
                    35,
                ),
                cwd: self.data.cwd.clone(),
                session: None,
                provider: self.routes.active.clone(),
                external: false,
                stamp: 0,
                turns: Vec::new(),
            }
        };
        chat.stamp = crate::history::now();
        if chat.provider.is_empty() {
            chat.provider = self.routes.active.clone();
        }
        self.job = Some(Job::start(
            Request {
                provider: if chat.session.is_some() {
                    chat.provider.clone()
                } else {
                    String::new()
                },
                lang: self.data.lang,
                exe: self.data.exe.clone(),
                cwd: chat.cwd.clone(),
                model: if chat.session.is_some() && model != self.data.lang.t("default_model") {
                    model.clone()
                } else {
                    self.data.model.clone()
                },
                mode,
                effort: self.effort,
                session: chat.session.clone(),
                prompt: prompt.clone(),
            },
            self.desktop.waker.clone(),
        ));
        self.started = Instant::now();
        chat.turns.push(Turn {
            prompt,
            model,
            mode,
            ..Default::default()
        });
        self.data.chats.insert(0, chat);
        self.selected = Some(0);
        self.open_group(0);
        self.draft.clear();
        self.end = true;
        self.focus = true;
        self.save();
    }
    pub fn poll(&mut self) {
        if self.job.is_none()
            && self.history_action.is_none()
            && let Some(rx) = &self.syncing
            && let Ok(chats) = rx.try_recv()
        {
            self.syncing = None;
            self.merge_history(chats);
        }
        if let Some(rx) = &self.probing
            && let Ok(probe) = rx.try_recv()
        {
            self.version = probe.version;
            self.models = probe.models;
            self.configured_effort = probe.effort;
            self.probing = None;
        }
        let Some(job) = &self.job else { return };
        let chat = &mut self.data.chats[0];
        let turn = chat.turns.last_mut().unwrap();
        let mut done = None;
        let limit = if self.desktop.hidden { usize::MAX } else { 512 };
        for e in job.rx.try_iter().take(limit) {
            match e {
                Event::Text(s) => turn.answer.push_str(&s),
                Event::Interrupted(id, index) => {
                    if self.recalling {
                        self.data
                            .withdrawn
                            .entry(id)
                            .or_default()
                            .insert(index, crate::history::fingerprint(&turn.prompt));
                    }
                }
                Event::Session(s) => chat.session = Some(s),
                Event::Tool(call) => {
                    if call.status == crate::activity::Status::Running {
                        turn.tools.push(call.name.clone());
                    }
                    turn.activity.append(call);
                }
                Event::Thinking(text) => turn.activity.thinking.push_str(&text),
                Event::Snapshot(activity) => turn.activity.supplement(activity),
                Event::Usage(a, b) => turn.usage = Some((a, b)),
                Event::Error(s) => {
                    if turn.error.is_empty() {
                        turn.error = s;
                    }
                }
                Event::End(stopped) => {
                    turn.activity.finish(stopped);
                    if stopped {
                        turn.error = self.data.lang.t("cancelled").into();
                    } else if turn.error.is_empty() && turn.answer.is_empty() {
                        turn.error = self.data.lang.t("no_reply").into();
                    }
                    if !stopped && chat.session.is_none() && !turn.answer.is_empty() {
                        turn.error = self.data.lang.t("no_session").into();
                    }
                    done = Some(stopped);
                }
            }
        }
        if let Some(stopped) = done {
            let completed = !stopped && !self.recalling && turn.error.is_empty();
            self.job = None;
            if std::mem::take(&mut self.recalling) && stopped {
                let turn = chat.turns.pop().unwrap();
                if chat.turns.is_empty() {
                    if let Some(id) = chat.session.take()
                        && !self.data.hidden.contains(&id)
                    {
                        self.data.hidden.push(id);
                    }
                    self.data.chats.remove(0);
                    self.selected = None;
                }
                let draft = std::mem::replace(&mut self.draft, turn.prompt);
                let key = if !draft.is_empty() {
                    self.draft.push_str("\n\n");
                    self.draft.push_str(&draft);
                    "recall_draft"
                } else {
                    "recall_done"
                };
                self.notice = self.data.lang.t(key).into();
                self.focus = true;
                self.end = true;
            }
            self.save();
            if completed {
                self.notify_complete(false);
            }
        }
    }
}
