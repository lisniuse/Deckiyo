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
        let root = team::toplevel(cwd)?;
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
        // The source may rely on a local change to .gitignore. Check all
        // destinations against the actual checkout before writing any file.
        for (rel, _) in &files {
            if !ignored_destination(&dest, rel) {
                return Err(format!(
                    "{}  {}\n{}",
                    l.t("tree_include_exposed"),
                    rel.display(),
                    dest.display()
                ));
            }
        }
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
fn ignored_destination(dest: &Path, rel: &Path) -> bool {
    // Copying rule files could invalidate the preflight of a later entry.
    let Some(name) = rel.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.eq_ignore_ascii_case(".gitignore") {
        return false;
    }
    let Some(path) = rel.to_str() else {
        return false;
    };
    resolve(dest, rel, true).is_ok_and(|p| p.try_exists().is_ok_and(|exists| !exists))
        && git(dest, &["check-ignore", "-q", "--", path]).is_ok()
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
        let mut stale = Plan::scan(p).unwrap();
        stale.entries[0].selected = true;
        let rules = p.join(".worktreeinclude");
        let archived = p.join(".worktreeinclude.previous");
        fs::rename(&rules, &archived).unwrap();
        assert_eq!(stale.prepare(p), Err("tree_include_missing"));
        fs::rename(&archived, &rules).unwrap();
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

    #[test]
    #[cfg(any(unix, windows))]
    fn linked_destination_directory_cannot_receive_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("checkout");
        let other = temp.path().join("outside");
        let link = root.join("private");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&other).unwrap();
        git(&root, &["init", "-q"]).unwrap();
        fs::write(root.join(".gitignore"), "private/\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&other, &link).unwrap();
        #[cfg(windows)]
        {
            // Junctions exercise the Windows reparse-point guard without
            // needing an elevated token or enabling developer mode.
            let result = std::process::Command::new("pwsh.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command",
                    "New-Item -ItemType Junction -Path $env:CHECKOUT_LINK -Target $env:CHECKOUT_TARGET -ErrorAction Stop | Out-Null"])
                .env("CHECKOUT_LINK", &link)
                .env("CHECKOUT_TARGET", &other)
                .output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
        let rel = Path::new("private/.env");
        assert!(!ignored_destination(&root, rel));
        assert_eq!(store(&root, rel, b"secret"), Err(INVALID));
        assert!(!other.join(".env").exists());
    }
    #[test]
    fn destination_must_ignore_every_selection_before_copying_any_file() {
        let temp = tempfile::tempdir().unwrap();
        let p = temp.path().join("project");
        fs::create_dir(&p).unwrap();
        git(&p, &["init", "-q"]).unwrap();
        fs::write(p.join(".gitignore"), "a.local\nprivate/\n").unwrap();
        fs::write(p.join(".worktreeinclude"), "*.local\nprivate/*.txt\n").unwrap();
        git(&p, &["add", ".gitignore", ".worktreeinclude"]).unwrap();
        git(
            &p,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "test: ignore only a.local",
            ],
        )
        .unwrap();
        fs::write(p.join(".gitignore"), "a.local\nz.local\nprivate/\n").unwrap();
        fs::write(p.join("a.local"), "first secret").unwrap();
        fs::write(p.join("z.local"), "last secret").unwrap();
        fs::create_dir(p.join("private")).unwrap();
        fs::write(p.join("private/one.txt"), "nested").unwrap();
        let mut plan = Plan::scan(&p).unwrap();
        assert_eq!(plan.entries.len(), 3);
        for e in &mut plan.entries {
            e.selected = true;
        }
        let error = plan
            .create(&p, temp.path(), "unsafe", Lang::Zh)
            .err()
            .unwrap();
        assert!(error.contains("z.local"), "{error}");
        let dest = team::trees(&p)
            .unwrap()
            .into_iter()
            .find(|t| t.branch == "deckiyo/unsafe")
            .unwrap()
            .path;
        assert!(!dest.join("a.local").exists());
        assert!(!dest.join("z.local").exists());
        assert!(!dest.join("private/one.txt").exists());
        assert!(git(&dest, &["status", "--porcelain"]).unwrap().is_empty());
        let mut safe = Plan::scan(&p).unwrap();
        for e in &mut safe.entries {
            e.selected = e.path != Path::new("z.local");
        }
        let Report::Created(safe) = safe.create(&p, temp.path(), "safe", Lang::Zh).unwrap() else {
            panic!("expected a new checkout")
        };
        assert_eq!(fs::read(safe.join("a.local")).unwrap(), b"first secret");
        assert_eq!(fs::read(safe.join("private/one.txt")).unwrap(), b"nested");
        assert!(!safe.join("z.local").exists());
        assert!(git(&safe, &["status", "--porcelain"]).unwrap().is_empty());
    }
}
