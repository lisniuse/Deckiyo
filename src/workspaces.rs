//! Private workspaces. Only an exclusive creation here can register a folder
//! for deletion. Never take a deletion path from chat history or preferences.
use crate::{
    history::{home, identity},
    state::{Deck, name},
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Workspaces {
    runtime: Option<Runtime>,
    root: PathBuf,
    sessions: Option<PathBuf>,
    pending: BTreeSet<String>,
    pub query: String,
    panel_rows: usize,
    pub previous: PathBuf,
}
fn hash(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn plain(path: &Path, dir: bool) -> io::Result<bool> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::InvalidInput.into());
        }
    }
    if (dir && m.is_dir()) || (!dir && m.is_file()) {
        Ok(true)
    } else {
        Err(ErrorKind::InvalidInput.into())
    }
}
fn ensure(path: &Path) -> io::Result<()> {
    if !plain(path, true)? {
        fs::create_dir(path)?;
    }
    Ok(())
}
// A schedule outlives its originating chat. Reserve a separate directory
// per temporary workspace without copying any of its files or history.
pub(crate) fn task_root(cwd: &Path, temporary: bool) -> PathBuf {
    if temporary && let Some(base) = cwd.parent().and_then(Path::parent) {
        return base.join("schedules").join(name(cwd));
    }
    cwd.to_owned()
}
pub(crate) fn prepare_task_root(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && parent.file_name() == Some("schedules".as_ref())
        && hash(&name(path))
    {
        ensure(parent)?;
        ensure(path)?;
    }
    if !path.is_dir() {
        return Err(ErrorKind::NotFound.into());
    }
    Ok(())
}
impl Workspaces {
    pub fn load(dir: &Path) -> Self {
        Self::recover(dir, home().map(|p| p.join("sessions")))
    }
    pub(crate) fn recover(dir: &Path, sessions: Option<PathBuf>) -> Self {
        let mut this = Self {
            root: dir.into(),
            runtime: None,
            sessions,
            pending: BTreeSet::new(),
            query: String::new(),
            panel_rows: 0,
            previous: PathBuf::new(),
        };
        let registry = dir.join("temporary");
        if plain(&registry, true).unwrap_or(false)
            && let Ok(entries) = fs::read_dir(registry)
        {
            for file in entries.flatten() {
                let id = name(&file.path());
                if hash(&id)
                    && plain(&file.path(), false).unwrap_or(false)
                    && fs::read(file.path()).is_ok_and(|b| b == id.as_bytes())
                {
                    this.pending.insert(id);
                }
            }
        }
        this.cleanup();
        this
    }

    pub fn has_temporary(&self) -> bool {
        !self.pending.is_empty()
    }
    fn id<'a>(&self, path: &'a Path) -> Option<&'a str> {
        let id = path.file_name()?.to_str()?;
        (hash(id)
            && !self.root.as_os_str().is_empty()
            && identity(path.parent()?) == identity(&self.root.join("workspace")))
        .then_some(id)
    }
    pub fn managed(&self, path: &Path) -> bool {
        self.id(path).is_some() || self.temporary(path)
    }
    pub fn temporary(&self, path: &Path) -> bool {
        self.has_temporary()
            && path
                .ancestors()
                .any(|p| self.id(p).is_some_and(|id| self.pending.contains(id)))
    }
    pub fn label(&self, path: &Path, l: crate::Lang) -> String {
        if self.temporary(path) {
            l.t("temporary_chat").into()
        } else if self.managed(path) {
            l.t("no_project").into()
        } else {
            name(path)
        }
    }
    fn create(&mut self, temporary: bool) -> io::Result<PathBuf> {
        use std::io::Write;
        if !self.root.is_absolute() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let parent = self.root.join("workspace");
        ensure(&parent)?;
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| io::Error::other("RNG"))?;
        let id = format!("{:032x}", u128::from_be_bytes(bytes));
        let path = parent.join(&id);
        fs::create_dir(&path)?;
        if temporary {
            let record = || -> io::Result<()> {
                let registry = self.root.join("temporary");
                ensure(&registry)?;
                let mut f = fs::File::create_new(registry.join(&id))?;
                f.write_all(id.as_bytes())?;
                f.sync_all()
            };
            if let Err(e) = record() {
                let _ = fs::remove_dir(&path);
                return Err(e);
            }
            self.pending.insert(id);
        }
        Ok(path)
    }
    // Store CLI records outside the project. Only a registered workspace
    // can acquire a private store, and recovery uses the same ownership marker.
    pub(crate) fn private_store(cwd: &Path) -> io::Result<PathBuf> {
        for path in cwd.ancestors() {
            let Some(parent) = path.parent() else {
                continue;
            };
            if parent.file_name().and_then(|v| v.to_str()) != Some("workspace") {
                continue;
            }
            let Some(root) = parent.parent() else {
                continue;
            };
            let id = name(path);
            if !hash(&id) {
                continue;
            }
            let marker = root.join("temporary").join(&id);
            if !plain(path, true)? || !plain(&marker, false)? || fs::read(marker)? != id.as_bytes()
            {
                break;
            }
            let stores = root.join("temporary-agents");
            ensure(&stores)?;
            let owned = stores.join(id);
            ensure(&owned)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&owned, fs::Permissions::from_mode(0o700))?;
            }
            return Ok(owned);
        }
        Err(ErrorKind::InvalidInput.into())
    }
    fn cleanup(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        // A failed removal keeps its marker for the next launch. Process the
        // engine directory just once, including sessions interrupted before
        // the first session ID arrived on stdout.
        let parent = self.root.join("workspace");
        let registry = self.root.join("temporary");
        if !plain(&registry, true).unwrap_or(false) || plain(&parent, true).is_err() {
            return;
        }
        if let Some(dir) = &self.sessions
            && self.remove_snapshots(dir).is_err()
        {
            return;
        }
        self.pending.retain(|id| {
            let marker = registry.join(id);
            let path = parent.join(id);
            if !plain(&marker, false).unwrap_or(false)
                || !fs::read(&marker).is_ok_and(|b| b == id.as_bytes())
            {
                return true;
            }
            let stores = self.root.join("temporary-agents");
            match plain(&stores, true) {
                Ok(true) => {
                    let owned = stores.join(id);
                    match plain(&owned, true) {
                        Ok(true) => {
                            if fs::remove_dir_all(&owned).is_err() {
                                return true;
                            }
                        }
                        Ok(false) => {}
                        Err(_) => return true,
                    }
                }
                Ok(false) => {}
                Err(_) => return true,
            }
            match plain(&path, true) {
                Ok(true) => {
                    if fs::remove_dir_all(&path).is_err() {
                        return true;
                    }
                }
                Ok(false) => {}
                Err(_) => return true,
            }
            fs::remove_file(marker).is_err()
        });
    }
    fn remove_snapshots(&self, dir: &Path) -> io::Result<()> {
        #[derive(Deserialize)]
        struct Record {
            metadata: Meta,
        }
        #[derive(Deserialize)]
        struct Meta {
            id: String,
            workspace: PathBuf,
        }
        if !plain(dir, true)? {
            return Ok(());
        }
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.extension() != Some("json".as_ref())
                || (!thread_id(id)
                    && (id.len() != 36
                        || !id.bytes().enumerate().all(|(i, b)| {
                            if matches!(i, 8 | 13 | 18 | 23) {
                                b == b'-'
                            } else {
                                b.is_ascii_hexdigit()
                            }
                        })))
                || !plain(&path, false).unwrap_or(false)
            {
                continue;
            }
            let file = fs::File::open(&path)?;
            let Ok(record) = serde_json::from_reader::<_, Record>(io::BufReader::new(file)) else {
                continue;
            };
            if record.metadata.id != id
                || !self
                    .id(&record.metadata.workspace)
                    .is_some_and(|key| self.pending.contains(key))
            {
                continue;
            }
            fs::remove_file(path)?;
        }
        Ok(())
    }
}
// Uploads have their own registry and no CodeWhale sessions to scan.
// The instance lock ensures crash recovery cannot collect another live run.
#[derive(Default)]
pub struct Uploads {
    registry: Workspaces,
    base: Option<PathBuf>,
}
impl Uploads {
    pub fn load(profile: &Path) -> Self {
        Self {
            registry: Workspaces::recover(&profile.join("attachments"), None),
            base: None,
        }
    }
    pub fn archive(&self, path: &Path) -> io::Result<String> {
        let root = &self.registry.root;
        if !root.is_absolute() {
            return Err(ErrorKind::InvalidInput.into());
        }
        ensure(root)?;
        let dir = root.join("sent");
        ensure(&dir)?;
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| io::Error::other("RNG"))?;
        let id = format!("{:032x}", u128::from_be_bytes(bytes));
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        io::copy(&mut fs::File::open(path)?, &mut file)?;
        file.persist_noclobber(dir.join(format!("{id}.png")))?;
        Ok(id)
    }
    pub fn archived(&self, id: &str) -> Option<PathBuf> {
        let dir = self.registry.root.join("sent");
        if !hash(id)
            || !self.registry.root.is_absolute()
            || !plain(&self.registry.root, true).ok()?
            || !plain(&dir, true).ok()?
        {
            return None;
        }
        let file = dir.join(format!("{id}.png"));
        plain(&file, false).ok()?.then_some(file)
    }
    pub fn scratch(&mut self) -> io::Result<tempfile::TempDir> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("pilotdeck-upload-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        if self.registry.root.as_os_str().is_empty() {
            return builder.tempdir();
        }
        if self.base.is_none() {
            ensure(&self.registry.root)?;
            self.base = Some(self.registry.create(true)?);
        }
        builder.tempdir_in(self.base.as_ref().unwrap())
    }
}
impl Drop for Workspaces {
    fn drop(&mut self) {
        if let Some(api) = self.runtime.take() {
            clean_threads(&self.root, &api, true);
        }
        self.cleanup()
    }
}
impl Deck {
    pub fn fresh_workspace(&mut self, temporary: bool) {
        let next = self.agent();
        if temporary && !next.features().temporary {
            self.notice = self.data.lang.t("multi_temp_acp").into();
            return;
        }
        match self.workspaces.create(temporary) {
            Ok(path) => {
                self.start_at(path);
                if temporary {
                    self.notice = self.data.lang.t("temporary_note").into();
                }
            }
            Err(e) => self.notice = format!("{} {e}", self.data.lang.t("create_workspace_failed")),
        }
    }
    pub fn start_at(&mut self, path: PathBuf) {
        if !path.is_dir() {
            self.notice = self.data.lang.t("missing_dir").into();
            return;
        }
        if self.selected.is_none() {
            self.stash_draft();
        }
        self.change_workspace(path);
    }
}

use crate::{I, hit, line, preferences};
use cpui::{FileDialog, Response, Ui};

impl Deck {
    pub fn new_menu(&mut self, ui: &mut Ui<'_>, response: &Response) {
        let l = self.data.lang;
        if response.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
        }
        ui.dropdown_menu(response).children(|ui| {
            if ui
                .menu_item(l.t("new_outside"))
                .icon(I::MessageSquare)
                .clicked()
            {
                self.fresh_workspace(false);
            }
            if ui.menu_item(l.t("new_temporary")).icon(I::Timer).clicked() {
                self.fresh_workspace(true);
            }
            ui.menu_separator();
            if ui
                .menu_item(l.t("new_directory"))
                .icon(I::FolderOpen)
                .clicked()
            {
                self.workspaces.query.clear();
                self.workspaces.panel_rows = self.candidates().len().clamp(2, 5);
                ui.open_dialog("directory");
            }
        });
    }
    fn candidates(&self) -> Vec<PathBuf> {
        let mut seen = BTreeSet::new();
        let q = self.workspaces.query.trim().to_lowercase();
        [&self.data.cwd, &self.workspaces.previous]
            .into_iter()
            .chain(&self.data.projects)
            .chain(&self.data.directories)
            .chain(self.data.chats.iter().map(|c| &c.cwd))
            .filter(|p| {
                !p.as_os_str().is_empty()
                    && !self.workspaces.managed(p)
                    && seen.insert(identity(p))
                    && p.to_string_lossy().to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }
    pub fn directory_dialog(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let h = (ui.window_size().1 - 96.).min(136. + self.workspaces.panel_rows as f32 * 57.);
        let mut pick = None;
        preferences::panel(ui, "directory", 534., h, |ui| {
            let t = ui.theme();
            let mut submit = false;
            ui.row().h(60).w_fill().px(16).gap(10).children(|ui| {
                ui.icon(I::Search).size(19).text_color(t.muted_foreground);
                submit = ui
                    .text_input(&mut self.workspaces.query)
                    .aria_label(l.t("directory_hint"))
                    .placeholder(l.t("directory_hint"))
                    .unframed()
                    .autofocus()
                    .clearable()
                    .w_fill()
                    .h(38)
                    .response()
                    .submitted()
                    && ui.input().preedit.is_empty();
                if ui.button(l.t("search_esc")).outline().small().clicked() {
                    ui.close_dialog("directory");
                }
            });
            line(ui);
            let dirs = self.candidates();
            if dirs.is_empty() {
                ui.column().fill().items_center().gap(12).children(|ui| {
                    ui.spacer();
                    ui.icon(I::Folder).size(30).text_color(t.muted_foreground);
                    ui.text(l.t("no_match")).muted();
                    ui.spacer();
                });
            } else {
                ui.scroll().fill().p(8).gap(3).children(|ui| {
                    for (n, path) in dirs.into_iter().enumerate() {
                        let r = ui
                            .row()
                            .w_fill()
                            .h(54)
                            .px(12)
                            .gap(12)
                            .rounded(8)
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                ui.icon(I::Folder).size(19).text_color(t.muted_foreground);
                                ui.column().gap(3).w_fill().children(|ui| {
                                    ui.text(name(&path)).font_medium().w_fill().truncate();
                                    ui.text(path.display())
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .truncate();
                                });
                                ui.icon(I::ChevronRight)
                                    .size(14)
                                    .text_color(t.muted_foreground);
                            })
                            .1;
                        ui.tooltip(&r, path.display());
                        if hit(ui, r) || (submit && n == 0) {
                            pick = Some(path);
                        }
                    }
                });
            }
            line(ui);
            ui.row().h(54).w_fill().px(12).children(|ui| {
                if ui
                    .button(l.t("browse_directory"))
                    .ghost()
                    .icon(I::FolderOpen)
                    .clicked()
                {
                    ui.close_dialog("directory");
                    ui.show_file_dialog(
                        "new-directory",
                        FileDialog::open_folder().title(l.t("workspace")).directory(
                            if self.workspaces.managed(&self.data.cwd) {
                                &self.workspaces.previous
                            } else {
                                &self.data.cwd
                            },
                        ),
                    );
                }
            });
        });
        if let Some(path) = pick {
            if path.is_dir() {
                ui.close_dialog("directory");
            }
            self.start_at(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Chat, Turn};
    const ID: &str = "12345678-aaaa-bbbb-cccc-012345678901";
    #[test]
    fn clean_shutdown_and_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let store = root.join("sessions");
        fs::create_dir(&store).unwrap();
        let mut spaces = Workspaces::recover(root, Some(store.clone()));
        let keep = spaces.create(false).unwrap();
        let remove = spaces.create(true).unwrap();
        let orphan = spaces.create(true).unwrap();
        assert!(Workspaces::private_store(&keep).is_err());
        let db = Workspaces::private_store(&remove).unwrap();
        fs::write(db.join("opencode.db"), "test").unwrap();
        assert_ne!(keep, remove);
        assert_eq!(remove.parent().unwrap(), root.join("workspace"));
        fs::write(remove.join("note"), "test").unwrap();
        for (n, path) in [(1, &remove), (2, &keep), (3, &orphan)] {
            let id = format!("12345678-aaaa-bbbb-cccc-01234567890{n}");
            let doc = serde_json::json!({"metadata":{"id":if n==3 {ID}else{&id},"workspace":path}});
            fs::write(store.join(format!("{id}.json")), doc.to_string()).unwrap();
        }
        drop(spaces);
        assert!(keep.is_dir() && !remove.exists() && !orphan.exists() && !db.exists());
        assert!(!store.join(format!("{ID}.json")).exists());
        assert_eq!(fs::read_dir(&store).unwrap().count(), 2);
        let mut crashed = Workspaces::recover(root, Some(store.clone()));
        let stale = crashed.create(true).unwrap();
        let db = Workspaces::private_store(&stale).unwrap();
        fs::create_dir(db.join("antigravity-cli")).unwrap();
        crashed.pending.clear(); // Simulate process loss without running the guard.
        let marker = root.join("temporary").join(name(&keep));
        fs::write(marker, "invalid").unwrap();
        let recovered = Workspaces::recover(root, Some(store));
        assert!(keep.is_dir() && !stale.exists() && !recovered.has_temporary() && !db.exists());
    }
    #[test]
    fn temporary_chat_never_enters_persistent_history() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut app = Deck::new();
        app.workspaces = Workspaces::recover(root, None);
        app.file = Some(root.into());
        app.fresh_workspace(true);
        let path = app.data.cwd.clone();
        let chat = || Chat {
            cwd: path.clone(),
            title: "private".into(),
            session: Some(ID.into()),
            agent: Default::default(),
            external: false,
            live: Default::default(),
            local_pin: true,
            stamp: 1,
            provider: String::new(),
            turns: vec![Turn::default()],
        };
        app.data.chats.push(chat());
        app.merge_history(vec![chat()]);
        app.switch(Some(0));
        app.set_effort(Some(crate::effort::Effort::Medium));
        app.switch(None);
        app.switch(Some(0));
        assert_eq!(app.effort, Some(crate::effort::Effort::Medium));
        app.switch(None);
        app.save();
        assert!(app.data.session_efforts.is_empty());
        assert!(
            !fs::read_to_string(root.join("config.json"))
                .unwrap()
                .contains(ID)
        );
        assert_eq!(app.data.chats.len(), 1);
        assert_eq!(fs::read_to_string(root.join("history.json")).unwrap(), "[]");
        assert!(
            !fs::read_to_string(root.join("config.json"))
                .unwrap()
                .contains(&name(&path))
        );
        app.desktop.hidden = true;
        app.poll();
        assert!(path.is_dir());
        app.data.chats.clear();
        app.merge_history(vec![chat()]);
        assert!(app.data.chats.is_empty());
        drop(app);
        assert!(!path.exists());
    }
    #[cfg(unix)]
    #[test]
    fn never_follow_workspace_link() {
        let dir = tempfile::tempdir().unwrap();
        let mut spaces = Workspaces::recover(dir.path(), None);
        let keep = spaces.create(false).unwrap();
        let path = spaces.create(true).unwrap();
        fs::remove_dir(&path).unwrap();
        std::os::unix::fs::symlink(&keep, &path).unwrap();
        drop(spaces);
        assert!(keep.is_dir() && path.is_symlink());
    }
}

#[test]
fn upload_recovery_is_scoped_to_registered_scratch() {
    let root = tempfile::tempdir().unwrap();
    let mut uploads = Uploads::load(root.path());
    let dir = uploads.scratch().unwrap().keep();
    fs::write(dir.join("test.txt"), "data").unwrap();
    let unrelated = root.path().join("attachments/ordinary");
    fs::create_dir(&unrelated).unwrap();
    uploads.registry.pending.clear();
    drop(uploads);
    drop(Uploads::load(root.path()));
    assert!(!dir.exists() && unrelated.is_dir());
}

type Runtime = crate::manage::runtime::Api;
fn thread_id(s: &str) -> bool {
    s.strip_prefix("thr_").is_some_and(hash)
}
// Register before the first prompt. After a crash the service may not be
// available until well after local workspace cleanup has finished.
pub(crate) fn register_thread(cwd: &Path, thread: &str) -> io::Result<()> {
    use std::io::Write;
    let id = name(cwd);
    let root = cwd
        .parent()
        .and_then(Path::parent)
        .ok_or(ErrorKind::InvalidInput)?;
    if !hash(&id)
        || !thread_id(thread)
        || root.join("workspace").join(&id) != cwd
        || fs::read(root.join("temporary").join(&id))? != id.as_bytes()
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let dir = root.join("temporary-threads");
    ensure(&dir)?;
    let file = dir.join(thread);
    if plain(&file, false)? && fs::read(&file)? == id.as_bytes() {
        return Ok(());
    }
    let mut f = fs::File::create_new(file)?;
    f.write_all(id.as_bytes())?;
    f.sync_all()
}
fn clean_threads(root: &Path, api: &Runtime, exiting: bool) {
    use serde_json::Value;
    let dir = root.join("temporary-threads");
    if !plain(&dir, true).unwrap_or(false) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let thread = name(&path);
        if !thread_id(&thread) || !plain(&path, false).unwrap_or(false) {
            continue;
        }
        let Ok(id) = fs::read_to_string(&path) else {
            continue;
        };
        if !hash(&id) || (!exiting && root.join("temporary").join(&id).exists()) {
            continue;
        }
        let url = format!("threads/{thread}");
        let request = |method| api.request(method, &url, &Value::Null, crate::Lang::En);
        let Ok(snap) = request("GET") else { continue };
        let record = &snap["thread"];
        let expected = root.join("workspace").join(id);
        if record["id"] == thread
            && record["workspace"]
                .as_str()
                .is_some_and(|p| identity(Path::new(p)) == identity(&expected))
            && (record["session_id"].is_null() || record["session_id"] == thread)
            && request("DELETE")
                .is_ok_and(|receipt| receipt["deleted"] == true || receipt["deleted"] == thread)
        {
            let _ = fs::remove_file(path);
        }
    }
}
impl Workspaces {
    pub fn connected(&mut self, api: Runtime) {
        if self.root.as_os_str().is_empty() {
            return;
        }
        self.runtime = Some(api.clone());
        let root = self.root.clone();
        std::thread::spawn(move || clean_threads(&root, &api, false));
    }
}

#[test]
fn task_folder_survives_temporary_chat_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut spaces = Workspaces::recover(dir.path(), None);
    let temp = spaces.create(true).unwrap();
    let normal = spaces.create(false).unwrap();
    let scheduled = task_root(&temp, true);
    assert_eq!(task_root(&normal, false), normal);
    assert_eq!(task_root(dir.path(), false), dir.path());
    assert!(!scheduled.exists());
    prepare_task_root(&scheduled).unwrap();
    fs::write(scheduled.join("sample"), "keep").unwrap();
    drop(spaces);
    drop(Workspaces::recover(dir.path(), None));
    assert!(scheduled.join("sample").is_file());
    assert!(!temp.exists());
}
