//! A worktree initializer copies only reviewed, ignored regular files.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

const INVALID: &str = "tree_include_failed";
const CHANGED: &str = "tree_include_changed";
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FILES: usize = 512;

#[derive(Default)]
pub(in crate::studio) struct Plan {
    root: PathBuf,
    entries: Vec<Entry>,
}
struct Entry {
    path: PathBuf,
    size: u64,
    hash: [u8; 32],
    selected: bool,
}

fn resolve(root: &Path, path: &Path, create_dirs: bool) -> Result<PathBuf, &'static str> {
    if !tools::plain_dir(root) || path.as_os_str().is_empty() {
        return Err(INVALID);
    }
    let mut at = root.to_path_buf();
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        let std::path::Component::Normal(name) = part else {
            return Err(INVALID);
        };
        let text = name.to_str().ok_or(INVALID)?;
        if text.eq_ignore_ascii_case(".git")
            || text.contains(['\\', ':'])
            || text.ends_with([' ', '.'])
            || text.chars().any(char::is_control)
        {
            return Err(INVALID);
        }
        at.push(name);
        if parts.peek().is_some() {
            if create_dirs && !at.try_exists().map_err(|_| INVALID)? {
                fs::create_dir(&at).map_err(|_| INVALID)?;
            }
            if !tools::plain_dir(&at) {
                return Err(INVALID);
            }
        }
    }
    Ok(at)
}
fn read(root: &Path, path: &Path, limit: u64) -> Result<Vec<u8>, &'static str> {
    let at = resolve(root, path, false)?;
    let meta = at.symlink_metadata().map_err(|_| INVALID)?;
    if !meta.is_file() || meta.is_symlink() || meta.len() > limit {
        return Err(INVALID);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(INVALID);
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(at)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 != meta.len() {
        return Err(CHANGED);
    }
    Ok(bytes)
}
fn paths(bytes: &[u8]) -> Result<Vec<PathBuf>, &'static str> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|b| {
            std::str::from_utf8(b)
                .map(PathBuf::from)
                .map_err(|_| INVALID)
        })
        .collect()
}
impl Plan {
    pub(super) fn scan(cwd: &Path) -> Result<Self, &'static str> {
        let root = git(cwd, &["rev-parse", "--show-toplevel"])?;
        let root = PathBuf::from(
            std::str::from_utf8(&root)
                .map_err(|_| INVALID)?
                .trim_end_matches(['\r', '\n']),
        );
        if !root.is_absolute() {
            return Err(INVALID);
        }
        let rules = Path::new(".worktreeinclude");
        if !root.join(rules).try_exists().map_err(|_| INVALID)? {
            return Err("tree_include_missing");
        }
        read(&root, rules, 64 * 1024)?;
        let candidates = paths(&git(
            &root,
            &[
                "ls-files",
                "-o",
                "-i",
                "-z",
                "--exclude-from=.worktreeinclude",
            ],
        )?)?;
        if candidates.len() > MAX_FILES {
            return Err(INVALID);
        }
        let mut entries = vec![];
        let mut budget = MAX_BYTES;
        for chunk in candidates.chunks(24) {
            let mut args = vec!["ls-files", "-o", "-i", "-z", "--exclude-standard", "--"];
            for p in chunk {
                resolve(&root, p, false)?;
                args.push(p.to_str().ok_or(INVALID)?);
            }
            for path in paths(&git(&root, &args)?)? {
                if !chunk.contains(&path) {
                    return Err(INVALID);
                }
                let bytes = read(&root, &path, budget)?;
                let size = bytes.len() as u64;
                budget -= size;
                entries.push(Entry {
                    path,
                    size,
                    hash: Sha256::digest(bytes).into(),
                    selected: false,
                });
            }
        }
        Ok(Self { root, entries })
    }
    fn prepare(self, cwd: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, &'static str> {
        if !self.entries.iter().any(|e| e.selected) {
            return Ok(vec![]);
        }
        let fresh = Self::scan(cwd)?;
        if !team::same_dir(&fresh.root, &self.root) {
            return Err(CHANGED);
        }
        self.entries
            .into_iter()
            .filter(|e| e.selected)
            .map(|e| {
                if !fresh
                    .entries
                    .iter()
                    .any(|r| r.path == e.path && r.hash == e.hash)
                {
                    return Err(CHANGED);
                }
                let bytes = read(&self.root, &e.path, e.size)?;
                if Sha256::digest(&bytes)[..] != e.hash {
                    return Err(CHANGED);
                }
                Ok((e.path, bytes))
            })
            .collect()
    }
    pub(super) fn create(
        self,
        cwd: &Path,
        base: &Path,
        name: &str,
        l: Lang,
    ) -> Result<Report, String> {
        let files = self.prepare(cwd).map_err(|k| l.t(k))?;
        let dest = team::create(cwd, base, name).map_err(|k| l.t(k))?;
        for (rel, bytes) in files {
            if store(&dest, &rel, &bytes).is_err() {
                return Err(format!(
                    "{}  {}",
                    l.t("tree_include_partial"),
                    dest.display()
                ));
            }
        }
        Ok(Report::Created(dest))
    }
    pub(super) fn view(&mut self, ui: &mut Ui<'_>, l: Lang) {
        if self.entries.is_empty() {
            ui.text(l.t("tree_include_empty")).muted().w_fill();
            return;
        }
        let warning = ui.theme().warning;
        ui.text(l.t("tree_include_help"))
            .w_fill()
            .text_color(warning);
        for entry in &mut self.entries {
            let label = format!("{}   ·   {} B", entry.path.display(), entry.size);
            ui.checkbox(&mut entry.selected, label);
        }
    }
}
fn store(dest: &Path, rel: &Path, bytes: &[u8]) -> Result<(), &'static str> {
    let path = resolve(dest, rel, true)?;
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    open.open(&path)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|_| INVALID)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worktree_includes_reviewed_ignored_files_only() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        git(p, &["init", "-q"]).unwrap();
        fs::create_dir(p.join("local")).unwrap();
        fs::write(p.join(".gitignore"), "local/\n").unwrap();
        fs::write(
            p.join(".worktreeinclude"),
            "local/*.txt\n!local/other.txt\n*.md\n",
        )
        .unwrap();
        for name in ["local/config.txt", "local/other.txt", "public.md"] {
            fs::write(p.join(name), "demo").unwrap();
        }
        let mut plan = Plan::scan(p).unwrap();
        assert_eq!(plan.entries.len(), 1);
        assert_eq!(plan.entries[0].path, Path::new("local/config.txt"));
        assert!(!plan.entries[0].selected);
        plan.entries[0].selected = true;
        fs::write(p.join("local/config.txt"), "edit").unwrap();
        assert_eq!(plan.prepare(p), Err(CHANGED));
        let mut plan = Plan::scan(p).unwrap();
        plan.entries[0].selected = true;
        let data = plan.prepare(p).unwrap();
        let dest = tempfile::tempdir().unwrap();
        let (rel, bytes) = &data[0];
        store(dest.path(), rel, bytes).unwrap();
        assert!(store(dest.path(), rel, b"other").is_err());
        assert_eq!(fs::read(dest.path().join(rel)).unwrap(), b"edit");
        for bad in ["../escape", ".Git/config", "/root"] {
            assert!(store(dest.path(), Path::new(bad), bytes).is_err());
        }
    }
}
