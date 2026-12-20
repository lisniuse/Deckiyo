//! Native CodeWhale files. Keep only the editable data in the form, never the
//! other settings (which may contain credentials).
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use toml_edit::{DocumentMut, Item, Value};

pub(super) type Result<T> = std::result::Result<T, &'static str>;
const READ: &str = "instructions_read_error";
const WRITE: &str = "instructions_write_error";
const CONFLICT: &str = "instructions_conflict";
const INVALID: &str = "instructions_invalid";
const LIMIT: u64 = 8 * 1024 * 1024;

pub(super) fn agents_path() -> Result<PathBuf> {
    // CodeWhale uses the OS user home for global instructions even when
    // CODEWHALE_HOME redirects config.toml to a separate profile.
    let home = env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        })
        .or_else(env::home_dir)
        .filter(|p| p.is_absolute())
        .ok_or(READ)?;
    Ok(home.join(".codewhale").join("AGENTS.md"))
}

fn read(path: &Path) -> Result<Option<String>> {
    if !path.is_absolute() {
        return Err(READ);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(READ),
    };
    if meta.is_symlink() {
        return Err(WRITE);
    }
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(READ);
    }
    let mut text = String::new();
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_string(&mut text))
        .map_err(|_| READ)?;
    if text.len() as u64 > LIMIT || text.contains('\0') {
        return Err(READ);
    }
    Ok(Some(text))
}

fn replace(path: &Path, expected: Option<&str>, text: &str) -> Result<()> {
    let parent = path.parent().ok_or(WRITE)?;
    if text.len() as u64 > LIMIT || text.contains('\0') {
        return Err(WRITE);
    }
    fs::create_dir_all(parent).map_err(|_| WRITE)?;
    let mut out = tempfile::NamedTempFile::new_in(parent).map_err(|_| WRITE)?;
    out.write_all(text.as_bytes())
        .and_then(|_| out.as_file().sync_all())
        .map_err(|_| WRITE)?;
    if read(path)?.as_deref() != expected {
        return Err(CONFLICT);
    }
    if expected.is_some() {
        out.persist(path).map_err(|_| WRITE)?;
    } else {
        out.persist_noclobber(path).map_err(|_| CONFLICT)?;
    }
    Ok(())
}

pub(super) struct Agents {
    pub path: PathBuf,
    raw: Option<String>,
    original: String,
    pub text: String,
}
impl Agents {
    pub fn load(path: PathBuf) -> Result<Self> {
        let raw = read(&path)?;
        let text = raw
            .as_deref()
            .unwrap_or_default()
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n");
        Ok(Self {
            path,
            raw,
            original: text.clone(),
            text,
        })
    }
    pub fn missing(&self) -> bool {
        self.raw.is_none()
    }
    pub fn dirty(&self) -> bool {
        self.text != self.original
    }
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty() {
            return Ok(());
        }
        let old = self.raw.as_deref().unwrap_or_default();
        let mut text = self.text.replace("\r\n", "\n");
        if old.contains("\r\n") {
            text = text.replace('\n', "\r\n");
        }
        if old.starts_with('\u{feff}') {
            text.insert(0, '\u{feff}');
        }
        replace(&self.path, self.raw.as_deref(), &text)?;
        self.raw = Some(text);
        self.original.clone_from(&self.text);
        Ok(())
    }
}

fn parse(raw: Option<&str>) -> Result<(DocumentMut, Vec<String>)> {
    let doc = raw
        .unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| INVALID)?;
    let mut list = Vec::new();
    if let Some(item) = doc.get("instructions") {
        for value in item.as_array().ok_or(INVALID)? {
            list.push(value.as_str().ok_or(INVALID)?.to_owned());
        }
    }
    Ok((doc, list))
}

pub(super) struct Files {
    pub path: PathBuf,
    original: Vec<String>,
    pub paths: Vec<String>,
}
impl Files {
    pub fn load(path: PathBuf) -> Result<Self> {
        let (_, paths) = parse(read(&path)?.as_deref())?;
        Ok(Self {
            path,
            original: paths.clone(),
            paths,
        })
    }
    pub fn dirty(&self) -> bool {
        self.paths != self.original
    }
    pub fn add(&mut self, paths: &[PathBuf]) -> Result<()> {
        let mut result = Ok(());
        for path in paths {
            let Some(s) = path
                .to_str()
                .filter(|s| path.is_absolute() && path.is_file() && !s.contains(['\r', '\n']))
            else {
                result = Err("instructions_wrong_file");
                continue;
            };
            if self.paths.iter().any(|entry| Path::new(entry) == path) {
                result = Err("instructions_duplicate");
                continue;
            }
            self.paths.push(s.to_owned());
        }
        result
    }
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty() {
            return Ok(());
        }
        let before = read(&self.path)?;
        let (mut doc, current) = parse(before.as_deref())?;
        if current != self.original {
            return Err(CONFLICT);
        }
        // Re-read the current document so unrelated settings changed by the CLI
        // survive. Preserve each existing value's quoting and inline comments.
        let values = doc
            .entry("instructions")
            .or_insert(Item::Value(Value::Array(Default::default())))
            .as_array_mut()
            .ok_or(INVALID)?;
        let mut previous = std::collections::VecDeque::from_iter(values.iter().cloned());
        values.clear();
        for path in &self.paths {
            if let Some(index) = previous
                .iter()
                .position(|v| v.as_str() == Some(path.as_str()))
            {
                values.push_formatted(previous.remove(index).unwrap());
            } else {
                values.push(path.as_str());
            }
        }
        let mut text = doc.to_string();
        let old = before.as_deref().unwrap_or_default();
        if old.contains("\r\n") {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        if old.starts_with('\u{feff}') {
            text.insert(0, '\u{feff}');
        }
        if parse(Some(&text))?.1 != self.paths {
            return Err(INVALID);
        }
        replace(&self.path, before.as_deref(), &text)?;
        self.original.clone_from(&self.paths);
        Ok(())
    }
}
