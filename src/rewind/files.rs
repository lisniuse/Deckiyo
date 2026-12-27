//! File checkpoints are independent of the backend's conversation rewind.
//! A directory diff is never permission to undo a file. We require a successful
//! structured tool operation whose predicted result matches the bytes on disk.
use crate::activity::{Status, Tool};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
const MISSING: &str = "rewind_files_missing";
const BUSY: &str = "rewind_files_busy";
const CONFLICT: &str = "rewind_files_conflict";
const IO: &str = "rewind_files_io";
const RECOVERY: &str = "rewind_files_recovery";
pub(crate) const NONE: &str = "none";
const FILE_LIMIT: usize = 512 * 1024;
const BASE_LIMIT: usize = 24 * 1024 * 1024;
const RECORD_LIMIT: usize = 8 * 1024 * 1024;
const STORE_LIMIT: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 256;
const MAX_RECORDS: usize = 128;
const MAX_ENTRIES: usize = 12_000;
const STORE: &str = "rewind-files";

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) fn available(id: &str) -> bool {
    id == NONE || valid_id(id)
}

// Both overlapping captures are ineligible. A restore keeps its reservation
// until the chat transaction has either committed or been rolled back.
struct Lease {
    path: PathBuf,
    overlap: AtomicBool,
}
static ACTIVE: Mutex<Vec<Weak<Lease>>> = Mutex::new(Vec::new());

impl Lease {
    fn acquire(path: &Path, restore: bool) -> Result<Arc<Self>> {
        let mut jobs = ACTIVE.lock().map_err(|_| BUSY)?;
        jobs.retain(|weak| weak.strong_count() != 0);
        let mut overlap = false;
        for other in jobs.iter().filter_map(Weak::upgrade) {
            if path.starts_with(&other.path) || other.path.starts_with(path) {
                if restore {
                    return Err(BUSY);
                }
                other.overlap.store(true, Ordering::Release);
                overlap = true;
            }
        }
        let lease = Arc::new(Self {
            path: path.to_owned(),
            overlap: AtomicBool::new(overlap),
        });
        jobs.push(Arc::downgrade(&lease));
        Ok(lease)
    }
    fn check(&self) -> Result<()> {
        if self.overlap.load(Ordering::Acquire) {
            Err(BUSY)
        } else {
            Ok(())
        }
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

#[cfg(windows)]
fn single_link(file: &File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the file owns a live handle and info is valid for a complete write.
    unsafe {
        GetFileInformationByHandle(file.as_raw_handle(), &mut info) != 0 && info.nNumberOfLinks == 1
    }
}
#[cfg(unix)]
fn single_link(file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|m| m.nlink() == 1)
}

fn real_dir(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m)) {
        return Err(CONFLICT);
    }
    path.canonicalize().map_err(|_| CONFLICT)
}

fn store(dir: &Path, create: bool) -> Result<PathBuf> {
    let dir = real_dir(dir)?.join(STORE);
    if create {
        #[cfg(unix)]
        let result = {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&dir)
        };
        #[cfg(windows)]
        let result = fs::create_dir(&dir);
        match result {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            _ => return Err(IO),
        }
    }
    real_dir(&dir).map_err(|_| MISSING)
}

fn eligible(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path.components().all(|part| {
            let Component::Normal(name) = part else {
                return false;
            };
            let Some(name) = name.to_str() else {
                return false;
            };
            let lower = name.to_ascii_lowercase();
            !lower.starts_with('.')
                && !lower.ends_with(['.', ' '])
                && !lower.contains([':', '\\'])
                && !lower.contains(char::is_control)
                && !matches!(
                    lower.as_str(),
                    "target"
                        | "node_modules"
                        | "dist"
                        | "build"
                        | "vendor"
                        | "__pycache__"
                        | "venv"
                        | "secrets"
                        | "id_rsa"
                        | "id_ed25519"
                        | "auth.json"
                        | "credentials"
                        | "credentials.json"
                        | "keychain"
                        | "kubeconfig"
                )
                && ![
                    ".pem",
                    ".key",
                    ".p12",
                    ".pfx",
                    ".pkcs12",
                    ".jks",
                    ".keystore",
                    ".env",
                    ".sqlite",
                    ".db",
                    ".lock",
                ]
                .iter()
                .any(|ext| lower.ends_with(ext))
                && ![
                    "secret",
                    "password",
                    "credential",
                    "private_key",
                    "api_key",
                    "apikey",
                    "token.json",
                ]
                .iter()
                .any(|s| lower.contains(s))
        })
}

fn safe_text(body: &str) -> bool {
    if body.len() > FILE_LIMIT || body.contains('\0') {
        return false;
    }
    let lower = body.to_ascii_lowercase();
    ![
        "private key-----",
        "bearer ",
        "authorization:",
        "api_key=",
        "apikey=",
        "api-key:",
        "access_token",
        "secret_key",
        "client_secret",
        "password=",
        "ghp_",
        "github_pat_",
        "sk-live-",
        "sk-proj-",
        "sk-ant-",
    ]
    .iter()
    .any(|s| lower.contains(s))
        && !lower.lines().any(|line| {
            line.split_once(['=', ':']).is_some_and(|(name, v)| {
                let name = name.trim_end_matches([' ', '\t', '"', '\'']);
                !v.trim().is_empty()
                    && [
                        "password",
                        "passwd",
                        "secret",
                        "token",
                        "apikey",
                        "api_key",
                        "api-key",
                        "private_key",
                        "authorization",
                        "access_key_id",
                    ]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
            })
        })
}

#[derive(Serialize, Deserialize)]
struct Image {
    text: String,
    mode: u32,
}
#[derive(Serialize, Deserialize, Clone, Eq, PartialEq)]
struct Stamp {
    digest: String,
    mode: u32,
}
fn stamp(image: Option<&Image>) -> Option<Stamp> {
    image.map(|f| Stamp {
        digest: hash(f.text.as_bytes()),
        mode: f.mode,
    })
}

fn checked_file(path: &Path, limit: usize) -> Result<Option<(Vec<u8>, fs::Metadata)>> {
    let stat = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CONFLICT),
    };
    if linked(&stat) || !stat.is_file() || stat.len() > limit as u64 {
        return Err(CONFLICT);
    }
    let f = File::open(path).map_err(|_| CONFLICT)?;
    if !single_link(&f) {
        return Err(CONFLICT);
    }
    let mut bytes = Vec::new();
    f.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() != stat.len() as usize {
        return Err(CONFLICT);
    }
    Ok(Some((bytes, stat)))
}

fn read_image(path: &Path) -> Result<Option<Image>> {
    let Some((bytes, stat)) = checked_file(path, FILE_LIMIT)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes).map_err(|_| CONFLICT)?;
    if !safe_text(&text) || stat.permissions().readonly() {
        return Err(CONFLICT);
    }
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::MetadataExt;
        if stat.mode() & 0o7000 != 0 {
            return Err(CONFLICT);
        }
        stat.mode() & 0o777
    };
    #[cfg(windows)]
    let mode = 0;
    Ok(Some(Image { text, mode }))
}

fn checked_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    if !eligible(relative) || real_dir(root)? != root {
        return Err(CONFLICT);
    }
    let path = root.join(relative);
    let mut cursor = root.to_owned();
    for component in relative.parent().ok_or(CONFLICT)?.components() {
        cursor.push(component);
        if !fs::symlink_metadata(&cursor).is_ok_and(|m| m.is_dir() && !linked(&m)) {
            return Err(CONFLICT);
        }
    }
    Ok(path)
}

#[derive(Default)]
struct Baseline {
    files: BTreeMap<PathBuf, Image>,
    // Presence is tracked separately so a skipped or unreadable file can
    // never be mistaken for a newly created file.
    seen: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
    bytes: usize,
}

impl Baseline {
    fn scan(&mut self, root: &Path, skip: &Path) {
        let started = Instant::now();
        let mut pending = vec![PathBuf::new()];
        while let Some(dir) = pending.pop() {
            let full = root.join(&dir);
            if real_dir(&full).is_err() || full.starts_with(skip) {
                continue;
            }
            let Ok(entries) = fs::read_dir(full) else {
                continue;
            };
            let mut complete = true;
            for entry in entries {
                if self.seen.len() >= MAX_ENTRIES || started.elapsed() > Duration::from_secs(2) {
                    return;
                }
                let Ok(entry) = entry else {
                    complete = false;
                    continue;
                };
                let rel = dir.join(entry.file_name());
                self.seen.insert(rel.clone());
                if !eligible(&rel) || entry.path().starts_with(skip) {
                    continue;
                }
                let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                    continue;
                };
                if linked(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    if rel.components().count() < 32 {
                        pending.push(rel);
                    }
                } else if meta.is_file()
                    && meta.len() <= (BASE_LIMIT - self.bytes) as u64
                    && let Ok(Some(image)) = read_image(&entry.path())
                {
                    self.bytes += image.text.len();
                    self.files.insert(rel, image);
                }
            }
            if complete {
                self.dirs.insert(dir);
            }
        }
    }

    fn original(&self, rel: &Path) -> Result<Option<&str>> {
        if let Some(f) = self.files.get(rel) {
            return Ok(Some(&f.text));
        }
        // On case-insensitive volumes a differently cased existing entry
        // must never be treated as a newly created file.
        let mut path = PathBuf::new();
        for name in rel.components() {
            let covered = self.dirs.contains(&path);
            path.push(name);
            if !self.seen.contains(&path) {
                let key = path.to_string_lossy().to_lowercase();
                if covered
                    && !self
                        .seen
                        .iter()
                        .any(|p| p.to_string_lossy().to_lowercase() == key)
                {
                    return Ok(None);
                }
                break;
            }
        }
        Err(CONFLICT)
    }
}

pub(crate) struct Capture {
    lease: Arc<Lease>,
    cwd: PathBuf,
    dir: PathBuf,
    baseline: Baseline,
    pending: BTreeMap<String, (String, String)>,
    expected: BTreeMap<PathBuf, Option<String>>,
    invalid: bool,
}

pub(crate) fn begin(dir: &Path, cwd: &Path) -> Option<Capture> {
    let root = real_dir(cwd).ok()?;
    let dir = real_dir(dir).ok()?;
    if root.parent().is_none()
        || root == dir
        || root.starts_with(dir.join(STORE))
        || std::env::home_dir().is_some_and(|home| root == home.canonicalize().unwrap_or(home))
    {
        return None;
    }
    let lease = Lease::acquire(&root, false).ok()?;
    let mut baseline = Baseline::default();
    if lease.check().is_ok() {
        let skip = if root.starts_with(&dir) {
            dir.join(STORE)
        } else {
            dir.clone()
        };
        baseline.scan(&root, &skip);
    }
    Some(Capture {
        lease,
        cwd: cwd.to_owned(),
        dir,
        baseline,
        pending: BTreeMap::new(),
        expected: BTreeMap::new(),
        invalid: false,
    })
}

fn field<'a>(v: &'a Value, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|k| v[*k].as_str())
}

// Replay a replacement only when the same original text can be identified.
// A fuzzy match or partial tool payload cannot justify a later overwrite.
fn edit(input: &Value, old: &str) -> Result<String> {
    let find = field(
        input,
        &[
            "search",
            "old_string",
            "oldString",
            "old_str",
            "oldText",
            "old_text",
        ],
    )
    .ok_or(CONFLICT)?;
    let replace = field(
        input,
        &[
            "replace",
            "new_string",
            "newString",
            "new_str",
            "newText",
            "new_text",
        ],
    )
    .ok_or(CONFLICT)?;
    if find.is_empty() {
        return Err(CONFLICT);
    }
    let count = old.matches(find).count();
    if count == 0
        || (count > 1 && input["replace_all"] != true && input["replaceAll"] != true)
        || old
            .len()
            .saturating_add(replace.len().saturating_mul(count))
            > FILE_LIMIT + find.len() * count
    {
        return Err(CONFLICT);
    }
    Ok(old.replace(find, replace))
}

// Validate each hunk against one unambiguous run of original lines. The
// final complete file must still match the bytes found at turn completion.
fn patch(old: &str, body: &str) -> Result<String> {
    let mut lines: Vec<_> = old.lines().collect();
    let mut cursor = 0;
    for group in body.split("\n@@") {
        let mut before = vec![];
        let mut after = vec![];
        for line in group.lines() {
            if line.starts_with("@@")
                || line.starts_with("+++ ")
                || line.starts_with("--- ")
                || line.starts_with("\\ No newline")
                || line == "*** End of File"
            {
                continue;
            }
            if let Some(text) = line.strip_prefix('-') {
                before.push(text);
            } else if let Some(text) = line.strip_prefix('+') {
                after.push(text);
            } else if let Some(text) = line.strip_prefix(' ')
                && !line.ends_with("@@")
            {
                before.push(text);
                after.push(text);
            }
        }
        if before.is_empty() && after.is_empty() {
            continue;
        }
        let start = if before.is_empty() && lines.is_empty() {
            0
        } else {
            if before.is_empty() {
                return Err(CONFLICT);
            }
            let mut matches = lines[cursor..]
                .windows(before.len())
                .enumerate()
                .filter(|(_, candidate)| *candidate == before.as_slice());
            let pos = matches.next().ok_or(CONFLICT)?.0 + cursor;
            if matches.next().is_some() {
                return Err(CONFLICT);
            }
            pos
        };
        cursor = start + after.len();
        lines.splice(start..start + before.len(), after);
    }
    let sep = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = lines.join(sep);
    if !lines.is_empty() && (old.ends_with('\n') || old.is_empty()) {
        out.push_str(sep);
    }
    Ok(out)
}

impl Capture {
    pub(crate) fn observe(&mut self, tool: &Tool) {
        if self.invalid {
            return;
        }
        if tool.id.len() > 1024 {
            self.invalid = true;
            return;
        }
        let name = tool.name.to_ascii_lowercase();
        let mutating = matches!(
            name.as_str(),
            "write"
                | "write_file"
                | "edit"
                | "edit_file"
                | "multiedit"
                | "apply_patch"
                | "filechange"
                | "delete"
                | "delete_file"
                | "file"
        );
        if tool.status == Status::Running {
            if mutating {
                if self.pending.len() >= 128 || tool.input.len() > FILE_LIMIT {
                    self.invalid = true;
                } else {
                    self.pending
                        .insert(tool.id.clone(), (name, tool.input.clone()));
                }
            }
            return;
        }
        let pending = self.pending.remove(&tool.id);
        if tool.status != Status::Success || (!mutating && pending.is_none()) {
            return;
        }
        if tool.id.is_empty() && !mutating {
            // An anonymous generic result could belong to an unrelated call.
            self.invalid = true;
            return;
        }
        let (kind, mut raw) = pending.unwrap_or((name, String::new()));
        if raw.is_empty() || (kind == "filechange" && !tool.input.is_empty()) {
            raw.clone_from(&tool.input);
        }
        if raw.len() > FILE_LIMIT || self.record(&kind, &raw).is_err() {
            self.invalid = true;
        }
    }

    fn record(&mut self, tool: &str, raw: &str) -> Result<()> {
        let input: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
        if input["dry_run"] == true || input["dryRun"] == true {
            return Ok(());
        }
        let kind = if tool == "file" {
            match input["action"].as_str() {
                Some("write") => "write",
                Some("edit") => "edit",
                Some("patch") => "apply_patch",
                Some("delete") => "delete",
                _ => return Ok(()),
            }
        } else {
            tool
        };
        match kind {
            "filechange" => {
                for change in input.as_array().ok_or(CONFLICT)? {
                    let name = change["path"].as_str().ok_or(CONFLICT)?;
                    let op = change["kind"]["type"]
                        .as_str()
                        .or_else(|| change["kind"].as_str())
                        .ok_or(CONFLICT)?;
                    if !change["kind"]["movePath"].is_null()
                        || !change["kind"]["move_path"].is_null()
                    {
                        return Err(CONFLICT);
                    }
                    self.change(name, op, change, change["diff"].as_str().unwrap_or(""))?;
                }
            }
            "apply_patch" => {
                let patch = field(&input, &["patch", "input", "diff"]).unwrap_or(raw);
                let patch = patch
                    .trim()
                    .strip_prefix("*** Begin Patch")
                    .and_then(|p| p.strip_suffix("*** End Patch"))
                    .ok_or(CONFLICT)?;
                for section in patch
                    .trim_start()
                    .trim_start_matches("*** ")
                    .split("\n*** ")
                {
                    if section.starts_with("End of File") {
                        continue;
                    }
                    let (header, body) = section.split_once('\n').unwrap_or((section, ""));
                    let (op, name) = header.split_once(" File: ").ok_or(CONFLICT)?;
                    self.change(name.trim_end(), &op.to_ascii_lowercase(), &input, body)?;
                }
            }
            _ => self.change(
                field(&input, &["path", "file_path", "filePath", "file"]).ok_or(CONFLICT)?,
                kind,
                &input,
                "",
            )?,
        }
        Ok(())
    }

    fn change(&mut self, name: &str, kind: &str, input: &Value, diff: &str) -> Result<()> {
        let path = Path::new(name);
        let rel = if path.is_absolute() {
            path.strip_prefix(&self.cwd)
                .or_else(|_| path.strip_prefix(&self.lease.path))
                .map_err(|_| CONFLICT)?
        } else {
            path
        };
        if !eligible(rel)
            || (self.dir.starts_with(&self.lease.path)
                && self.lease.path.join(rel).starts_with(&self.dir))
            || self.expected.len() >= MAX_FILES
        {
            return Err(CONFLICT);
        }
        let old = match self.expected.get(rel) {
            Some(current) => current.as_deref(),
            None => self.baseline.original(rel)?,
        };
        let next = match kind {
            "write" | "write_file" => Some(
                field(input, &["content", "text", "data"])
                    .ok_or(CONFLICT)?
                    .to_owned(),
            ),
            "edit" | "edit_file" => Some(edit(input, old.ok_or(CONFLICT)?)?),
            "multiedit" => {
                let mut body = old.ok_or(CONFLICT)?.to_owned();
                for change in input["edits"].as_array().ok_or(CONFLICT)? {
                    body = edit(change, &body)?;
                }
                Some(body)
            }
            "delete" | "delete_file" if old.is_some() => None,
            "add" if old.is_none() => Some(if diff.starts_with('+') {
                patch("", diff)?
            } else {
                diff.to_owned()
            }),
            "update" => Some(patch(old.ok_or(CONFLICT)?, diff)?),
            _ => return Err(CONFLICT),
        };
        if next.as_deref().is_some_and(|body| !safe_text(body)) {
            return Err(CONFLICT);
        }
        self.expected.insert(rel.to_owned(), next);
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Option<String> {
        if self.invalid || !self.pending.is_empty() || self.lease.check().is_err() {
            return None;
        }
        let root = &self.lease.path;
        let mut changes = BTreeMap::new();
        for (rel, expected) in self.expected {
            let before = self.baseline.files.remove(&rel);
            let current = read_image(&checked_path(root, &rel).ok()?).ok()?;
            if current.as_ref().map(|f| f.text.as_str()) != expected.as_deref() {
                return None;
            }
            let after = stamp(current.as_ref());
            if stamp(before.as_ref()) != after {
                changes.insert(
                    rel,
                    Change {
                        before,
                        after,
                        preview: current,
                    },
                );
            }
        }
        let id = if changes.is_empty() {
            NONE.to_owned()
        } else {
            persist(&self.dir, root, changes).ok()?
        };
        self.lease.check().ok()?;
        Some(id)
    }
}

#[derive(Serialize, Deserialize)]
struct Change {
    before: Option<Image>,
    after: Option<Stamp>,
    // Historical diffs can outlive the current contents of a file. This copy
    // is for display only. Restore still requires a fresh on-disk stamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview: Option<Image>,
}
#[derive(Serialize, Deserialize)]
struct Record {
    workspace: PathBuf,
    changes: BTreeMap<PathBuf, Change>,
}

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn persist(dir: &Path, root: &Path, changes: BTreeMap<PathBuf, Change>) -> Result<String> {
    let mut record = Record {
        workspace: root.to_owned(),
        changes,
    };
    // Keep a large restore point even if the optional preview cannot fit.
    let mut remaining = RECORD_LIMIT;
    for change in record.changes.values_mut() {
        if let Some(image) = &change.preview {
            if image.text.len() > remaining {
                change.preview = None;
            } else {
                remaining -= image.text.len();
            }
        }
    }
    let mut data = serde_json::to_vec(&record).map_err(|_| IO)?;
    if data.len() > RECORD_LIMIT {
        for change in record.changes.values_mut() {
            change.preview = None;
        }
        data = serde_json::to_vec(&record).map_err(|_| IO)?;
        if data.len() > RECORD_LIMIT {
            return Err(IO);
        }
    }
    let _lock = STORE_LOCK.lock().map_err(|_| IO)?;
    let store = store(dir, true)?;
    let id = hash(&data);
    let dest = store.join(&id);
    if let Some((existing, _)) = checked_file(&dest, RECORD_LIMIT)? {
        if existing == data {
            return Ok(id);
        }
        return Err(CONFLICT);
    }
    let mut records = Vec::new();
    let mut size = data.len();
    for item in fs::read_dir(&store).map_err(|_| IO)? {
        let item = item.map_err(|_| IO)?;
        if !item.file_name().to_str().is_some_and(valid_id) {
            continue;
        }
        let meta = fs::symlink_metadata(item.path()).map_err(|_| IO)?;
        if meta.is_file() && !linked(&meta) {
            size = size.saturating_add(meta.len() as usize);
            records.push((
                meta.modified().map_err(|_| IO)?,
                item.path(),
                meta.len() as usize,
            ));
        }
    }
    records.sort_unstable_by_key(|r| std::cmp::Reverse(r.0));
    while records.len() >= MAX_RECORDS || size > STORE_LIMIT {
        let (_, path, bytes) = records.pop().ok_or(IO)?;
        let (body, _) = checked_file(&path, RECORD_LIMIT)?.ok_or(IO)?;
        if path.file_name().and_then(|p| p.to_str()) != Some(&hash(&body)) {
            return Err(CONFLICT);
        }
        fs::remove_file(path).map_err(|_| IO)?;
        size = size.saturating_sub(bytes);
    }
    let mut file = tempfile::NamedTempFile::new_in(&store).map_err(|_| IO)?;
    file.write_all(&data).map_err(|_| IO)?;
    file.as_file().sync_all().map_err(|_| IO)?;
    file.persist_noclobber(dest).map_err(|_| IO)?;
    Ok(id)
}

// Fold oldest -> newest. A second edit must start exactly where the
// preceding one ended, even when a different chat intervened between them.
fn records(dir: &Path, root: &Path, ids: &[String]) -> Result<BTreeMap<PathBuf, Change>> {
    if ids.is_empty() {
        return Err(MISSING);
    }
    let mut changes: BTreeMap<PathBuf, Change> = BTreeMap::new();
    let _lock = STORE_LOCK.lock().map_err(|_| IO)?;
    let mut budget = STORE_LIMIT;
    for id in ids.iter().filter(|id| id.as_str() != NONE) {
        if !valid_id(id) {
            return Err(MISSING);
        }
        let store = store(dir, false)?;
        let (body, _) = checked_file(&store.join(id), RECORD_LIMIT)?.ok_or(MISSING)?;
        budget = budget.checked_sub(body.len()).ok_or(MISSING)?;
        if hash(&body) != *id {
            return Err(MISSING);
        }
        let record: Record = serde_json::from_slice(&body).map_err(|_| MISSING)?;
        if record.workspace != root || record.changes.is_empty() {
            return Err(MISSING);
        }
        for (path, change) in record.changes {
            if !eligible(&path)
                || (store.starts_with(root)
                    && root
                        .join(&path)
                        .starts_with(store.parent().ok_or(CONFLICT)?))
                || change
                    .before
                    .iter()
                    .chain(&change.preview)
                    .any(|i| !safe_text(&i.text) || i.mode > 0o777)
                || change.preview.is_some() && stamp(change.preview.as_ref()) != change.after
            {
                return Err(CONFLICT);
            }
            if let Some(prior) = changes.get_mut(&path) {
                if prior.after != stamp(change.before.as_ref()) {
                    return Err(CONFLICT);
                }
                prior.after = change.after;
                prior.preview = change.preview;
            } else {
                changes.insert(path, change);
            }
            if changes.len() > MAX_FILES {
                return Err(MISSING);
            }
        }
    }
    changes.retain(|_, change| stamp(change.before.as_ref()) != change.after);
    Ok(changes)
}

fn plan(dir: &Path, root: &Path, ids: &[String]) -> Result<BTreeMap<PathBuf, Change>> {
    let changes = records(dir, root, ids)?;
    for (rel, change) in &changes {
        let current = read_image(&checked_path(root, rel)?)?;
        if stamp(current.as_ref()) != change.after {
            return Err(CONFLICT);
        }
    }
    Ok(changes)
}

pub(crate) fn preview(dir: &Path, cwd: &Path, ids: &[String]) -> Result<Vec<PathBuf>> {
    let root = real_dir(cwd)?;
    let lease = Lease::acquire(&root, true)?;
    let changes = plan(dir, &root, ids)?;
    lease.check()?;
    Ok(changes.into_keys().collect())
}

pub(crate) struct Pair {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}
pub(crate) fn review(dir: &Path, cwd: &Path, id: String) -> Result<Vec<Pair>> {
    let root = real_dir(cwd)?;
    let changes = records(dir, &root, &[id])?;
    changes
        .into_iter()
        .map(|(rel, c)| {
            let after = match (c.preview, &c.after) {
                (Some(image), _) => Some(image),
                (None, None) => None,
                // Older or oversized records only carry the final hash.
                (None, Some(_)) => {
                    let current = read_image(&checked_path(&root, &rel)?)?;
                    if stamp(current.as_ref()) != c.after {
                        return Err(CONFLICT);
                    }
                    current
                }
            };
            Ok(Pair {
                path: rel,
                before: c.before.map(|i| i.text),
                after: after.map(|i| i.text),
            })
        })
        .collect()
}
// Stage replacements on the same volume. Never clobber an unexpected new file.
fn install(
    root: &Path,
    rel: &Path,
    expected: Option<&Stamp>,
    next: Option<&Image>,
) -> Result<Option<Image>> {
    let path = checked_path(root, rel)?;
    let staged = if let Some(image) = next {
        let mut staged =
            tempfile::NamedTempFile::new_in(path.parent().ok_or(IO)?).map_err(|_| IO)?;
        staged.write_all(image.text.as_bytes()).map_err(|_| IO)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(image.mode))
                .map_err(|_| IO)?;
        }
        staged.as_file().sync_all().map_err(|_| IO)?;
        Some(staged)
    } else {
        None
    };
    let previous = read_image(&checked_path(root, rel)?)?;
    if stamp(previous.as_ref()).as_ref() != expected {
        return Err(CONFLICT);
    }
    match staged {
        Some(file) if previous.is_none() => {
            file.persist_noclobber(path).map_err(|_| CONFLICT)?;
        }
        Some(file) => {
            file.persist(path).map_err(|_| IO)?;
        }
        None if previous.is_some() => fs::remove_file(path).map_err(|_| IO)?,
        _ => {}
    }
    Ok(previous)
}

pub(crate) struct Applied {
    lease: Arc<Lease>,
    undo: Vec<(PathBuf, Option<Stamp>, Option<Image>)>,
}

impl Applied {
    pub(crate) fn commit(mut self) {
        self.undo.clear();
    }

    pub(crate) fn rollback(mut self) -> Result<()> {
        self.revert()
    }

    fn revert(&mut self) -> Result<()> {
        let mut result = Ok(());
        while let Some((rel, expected, image)) = self.undo.pop() {
            if install(&self.lease.path, &rel, expected.as_ref(), image.as_ref()).is_err() {
                // A further external modification wins, even during recovery.
                result = Err(RECOVERY);
            }
        }
        result
    }
}

impl Drop for Applied {
    fn drop(&mut self) {
        let _ = self.revert();
    }
}

pub(crate) fn restore(
    dir: &Path,
    cwd: &Path,
    ids: &[String],
    approved: &[PathBuf],
) -> Result<Applied> {
    let root = real_dir(cwd)?;
    let lease = Lease::acquire(&root, true)?;
    let changes = plan(dir, &root, ids)?;
    if !changes.keys().eq(approved) {
        return Err(CONFLICT);
    }
    apply(lease, changes)
}

fn apply(lease: Arc<Lease>, changes: BTreeMap<PathBuf, Change>) -> Result<Applied> {
    let mut applied = Applied {
        lease,
        undo: Vec::new(),
    };
    for (rel, change) in changes {
        let result = applied.lease.check().and_then(|_| {
            install(
                &applied.lease.path,
                &rel,
                change.after.as_ref(),
                change.before.as_ref(),
            )
        });
        match result {
            Ok(image) => applied
                .undo
                .push((rel, stamp(change.before.as_ref()), image)),
            Err(e) => {
                applied.rollback()?;
                return Err(e);
            }
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn done(capture: &mut Capture, name: &str, input: Value) {
        let input = input
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| input.to_string());
        capture.observe(&Tool {
            id: "call".into(),
            name: name.into(),
            status: Status::Running,
            input,
            ..Default::default()
        });
        capture.observe(&Tool {
            id: "call".into(),
            name: "tool".into(),
            status: Status::Success,
            ..Default::default()
        });
    }

    fn write(dir: &Path, cwd: &Path, name: &str, text: &str) -> String {
        let mut capture = begin(dir, cwd).unwrap();
        fs::write(cwd.join(name), text).unwrap();
        done(
            &mut capture,
            "Write",
            json!({"file_path":name,"content":text}),
        );
        capture.finish().unwrap()
    }

    #[test]
    fn continuous_turns_validate_the_preview_and_leave_unclaimed_changes_alone() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        fs::write(cwd.join("source.txt"), "local unsaved edits\n").unwrap();
        let a = write(dir, cwd, "source.txt", "first\n");
        let blank = begin(dir, cwd).unwrap().finish().unwrap();
        let mut capture = begin(dir, cwd).unwrap();
        fs::write(cwd.join("source.txt"), "second\n").unwrap();
        fs::write(cwd.join("new.txt"), "new").unwrap();
        fs::write(cwd.join("other.txt"), "user").unwrap();
        done(
            &mut capture,
            "Edit",
            json!({"file_path":"source.txt","old_string":"first","new_string":"second"}),
        );
        done(
            &mut capture,
            "write_file",
            json!({"path":"new.txt","content":"new"}),
        );
        let ids = [a, blank, capture.finish().unwrap()];
        assert!(ids.iter().all(|s| available(s)));
        let names = preview(dir, cwd, &ids).unwrap();
        assert_eq!(
            names,
            [PathBuf::from("new.txt"), PathBuf::from("source.txt")]
        );
        assert!(restore(dir, cwd, &ids, &names[..1]).is_err());
        let tx = restore(dir, cwd, &ids, &names).unwrap();
        assert!(!cwd.join("new.txt").exists());
        assert_eq!(
            fs::read_to_string(cwd.join("source.txt")).unwrap(),
            "local unsaved edits\n"
        );
        assert_eq!(fs::read_to_string(cwd.join("other.txt")).unwrap(), "user");
        tx.rollback().unwrap();
        assert_eq!(
            fs::read_to_string(cwd.join("source.txt")).unwrap(),
            "second\n"
        );
        assert_eq!(fs::read_to_string(cwd.join("new.txt")).unwrap(), "new");
        restore(dir, cwd, &ids, &names).unwrap().commit();
        assert!(!cwd.join("new.txt").exists());
        assert!(preview(dir, cwd, &ids).is_err());
    }

    #[test]
    fn preview_preserves_a_turn_after_further_edits_without_granting_restore() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let id = write(dir, cwd, "source.txt", "first\n");
        let later = write(dir, cwd, "source.txt", "after\n");
        fs::write(cwd.join("source.txt"), "unsaved").unwrap();
        let pair = review(dir, cwd, id.clone()).unwrap().remove(0);
        assert!(pair.before.is_none());
        assert_eq!(pair.after.as_deref(), Some("first\n"));
        let pair = review(dir, cwd, later).unwrap().remove(0);
        assert_eq!(pair.before.as_deref(), Some("first\n"));
        assert_eq!(pair.after.as_deref(), Some("after\n"));
        assert_eq!(preview(dir, cwd, &[id]).unwrap_err(), CONFLICT);
        assert_eq!(
            fs::read_to_string(cwd.join("source.txt")).unwrap(),
            "unsaved"
        );
    }

    #[test]
    fn old_preview_with_only_a_stamp_fails_closed_on_drift() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let id = write(dir, cwd, "empty.txt", "");
        let mut legacy = records(dir, &real_dir(cwd).unwrap(), &[id]).unwrap();
        legacy.values_mut().next().unwrap().preview = None;
        let legacy_id = persist(dir, &real_dir(cwd).unwrap(), legacy).unwrap();
        let pair = review(dir, cwd, legacy_id.clone()).unwrap().remove(0);
        assert_eq!(pair.after.as_deref(), Some(""));
        fs::write(cwd.join("empty.txt"), "other").unwrap();
        assert!(matches!(review(dir, cwd, legacy_id), Err(CONFLICT)));
    }

    #[test]
    fn user_edits_after_preview_and_between_turns_block_rewind() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let a = write(dir, cwd, "first", "one");
        let b = write(dir, cwd, "last", "two");
        let ids = [a, b];
        let paths = preview(dir, cwd, &ids).unwrap();
        fs::write(cwd.join("last"), "user").unwrap();
        assert!(restore(dir, cwd, &ids, &paths).is_err());
        assert!(cwd.join("first").exists());
        assert_eq!(fs::read_to_string(cwd.join("last")).unwrap(), "user");
        let c = write(dir, cwd, "last", "three");
        assert_eq!(preview(dir, cwd, &[ids[1].clone(), c]), Err(CONFLICT));
    }

    #[test]
    fn overlapping_ancestor_and_child_runs_cannot_claim_the_same_workspace() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let nested = cwd.join("child");
        fs::create_dir(&nested).unwrap();
        let a = begin(dir, cwd).unwrap();
        let b = begin(dir, &nested).unwrap();
        assert_eq!(preview(dir, cwd, &[NONE.to_owned()]), Err(BUSY));
        assert!(a.finish().is_none());
        assert!(b.finish().is_none());
        assert!(preview(dir, cwd, &[NONE.to_owned()]).unwrap().is_empty());
    }

    #[test]
    fn ignored_secrets_links_and_unproven_writes_never_become_checkpoints() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        for name in [
            ".env",
            ".git/config",
            "src/private.key",
            "../outside",
            "key.pem",
            "node_modules/a",
            "cache/credentials.json",
        ] {
            assert!(!eligible(Path::new(name)));
        }
        let secret = cwd.join("private.txt");
        fs::write(&secret, "password = 'synthetic'").unwrap();
        let mut capture = begin(dir, cwd).unwrap();
        fs::write(&secret, "safe").unwrap();
        done(
            &mut capture,
            "write",
            json!({"path":"private.txt","content":"safe"}),
        );
        assert!(capture.finish().is_none());
        let original = cwd.join("base");
        let hardlink = cwd.join("copy");
        fs::write(&original, "test").unwrap();
        fs::hard_link(&original, &hardlink).unwrap();
        assert!(read_image(&hardlink).is_err());
        let mut capture = begin(dir, cwd).unwrap();
        done(
            &mut capture,
            "write",
            json!({"path":"user.txt","content":"tool output"}),
        );
        fs::write(cwd.join("user.txt"), "later edit").unwrap();
        assert!(capture.finish().is_none());
        assert!(!dir.join(STORE).exists());
    }

    #[test]
    fn supported_patches_and_deletion_restore_original_file_bytes() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        fs::write(cwd.join("a"), "one\r\ntwo\r\n").unwrap();
        fs::write(cwd.join("b"), "remove").unwrap();
        let mut capture = begin(dir, cwd).unwrap();
        done(
            &mut capture,
            "apply_patch",
            json!(
                "*** Begin Patch\n*** Update File: a\n@@\n one\n-two\n+new\n*** Delete File: b\n*** End Patch"
            ),
        );
        fs::write(cwd.join("a"), "one\r\nnew\r\n").unwrap();
        fs::remove_file(cwd.join("b")).unwrap();
        let a = capture.finish().unwrap();
        let mut capture = begin(dir, cwd).unwrap();
        done(
            &mut capture,
            "fileChange",
            json!([{"path":"a","kind":{"type":"update"},"diff":"@@ -1,2 +1,2 @@\n one\n-new\n+next\n"}]),
        );
        fs::write(cwd.join("a"), "one\r\nnext\r\n").unwrap();
        let ids = [a, capture.finish().unwrap()];
        let paths = preview(dir, cwd, &ids).unwrap();
        restore(dir, cwd, &ids, &paths).unwrap().commit();
        assert_eq!(fs::read_to_string(cwd.join("a")).unwrap(), "one\r\ntwo\r\n");
        assert_eq!(fs::read_to_string(cwd.join("b")).unwrap(), "remove");
    }

    #[test]
    fn failed_dry_run_and_unstructured_commands_are_never_ownership_evidence() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let mut capture = begin(dir, cwd).unwrap();
        let mut tool = Tool {
            id: "failed".into(),
            name: "write".into(),
            input: json!({"path":"first","content":"first"}).to_string(),
            status: Status::Running,
            ..Default::default()
        };
        capture.observe(&tool);
        tool.status = Status::Failed;
        capture.observe(&tool);
        done(
            &mut capture,
            "write",
            json!({"path":"other","content":"second","dry_run":true}),
        );
        done(
            &mut capture,
            "shell",
            json!({"command":"echo test > notes.txt"}),
        );
        fs::write(cwd.join("first"), "first").unwrap();
        fs::write(cwd.join("other"), "second").unwrap();
        fs::write(cwd.join("notes.txt"), "test").unwrap();
        assert_eq!(capture.finish().as_deref(), Some(NONE));
        assert!(!dir.join(STORE).exists());
    }

    #[test]
    fn failure_during_second_write_restores_first_and_respects_the_intervening_edit() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let ids = [
            write(dir, cwd, "a", "first"),
            write(dir, cwd, "b", "second"),
        ];
        let root = real_dir(cwd).unwrap();
        let lease = Lease::acquire(&root, true).unwrap();
        let changes = plan(dir, &root, &ids).unwrap();
        fs::write(cwd.join("b"), "edited after preflight").unwrap();
        assert!(matches!(apply(lease, changes), Err(CONFLICT)));
        assert_eq!(fs::read_to_string(cwd.join("a")).unwrap(), "first");
        assert_eq!(
            fs::read_to_string(cwd.join("b")).unwrap(),
            "edited after preflight"
        );
    }

    #[test]
    fn storage_limit_prunes_only_owned_records() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        let root = real_dir(cwd).unwrap();
        let cache = store(dir, true).unwrap();
        fs::write(cache.join("notes.txt"), "personal").unwrap();
        let mut newest = String::new();
        for i in 0..MAX_RECORDS + 2 {
            let change = Change {
                before: Some(Image {
                    text: i.to_string(),
                    mode: 0,
                }),
                after: None,
                preview: None,
            };
            newest = persist(dir, &root, BTreeMap::from([(PathBuf::from("a"), change)])).unwrap();
        }
        assert_eq!(fs::read_dir(&cache).unwrap().count(), MAX_RECORDS + 1);
        assert_eq!(
            fs::read_to_string(cache.join("notes.txt")).unwrap(),
            "personal"
        );
        assert!(cache.join(newest).is_file());
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_parent_with_a_symlink_blocks_restore() {
        use std::os::unix::fs::symlink;
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        fs::create_dir(cwd.join("nested")).unwrap();
        let ids = [write(dir, cwd, "nested/a", "after")];
        let approved = preview(dir, cwd, &ids).unwrap();
        fs::rename(cwd.join("nested"), cwd.join("original")).unwrap();
        symlink(cwd.join("original"), cwd.join("nested")).unwrap();
        assert!(matches!(restore(dir, cwd, &ids, &approved), Err(CONFLICT)));
        assert_eq!(fs::read_to_string(cwd.join("original/a")).unwrap(), "after");
    }

    #[test]
    fn tamper_wrong_workspace_and_recovery_conflict_are_refused() {
        let config = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let (dir, cwd) = (config.path(), work.path());
        fs::write(cwd.join("a"), "previous").unwrap();
        let ids = [write(dir, cwd, "a", "current")];
        fs::write(other.path().join("a"), "current").unwrap();
        assert_eq!(preview(dir, other.path(), &ids), Err(MISSING));
        let approved = preview(dir, cwd, &ids).unwrap();
        let tx = restore(dir, cwd, &ids, &approved).unwrap();
        fs::write(cwd.join("a"), "own edit").unwrap();
        assert_eq!(tx.rollback(), Err(RECOVERY));
        assert_eq!(fs::read_to_string(cwd.join("a")).unwrap(), "own edit");
        fs::write(dir.join(STORE).join(&ids[0]), b"{}").unwrap();
        assert_eq!(preview(dir, cwd, &ids), Err(MISSING));
        assert!(!available("../path"));
    }
}
