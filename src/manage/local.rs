//! Local inventory only. CodeWhale remains the authority for activation,
//! workspace trust, effective skill precedence and every mutation.
use super::*;
use std::{
    fs,
    io::{self, Read},
};

const MAX_BYTES: u64 = 1024 * 1024;

fn plain(path: &Path, dir: bool) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    if dir {
        meta.is_dir()
    } else {
        meta.is_file() && meta.len() <= MAX_BYTES
    }
}

fn read(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}
fn split(text: &str) -> (&str, &str) {
    if let Some(raw) = text.strip_prefix("---\n")
        && let Some((head, body)) = raw.split_once("\n---\n")
    {
        (head, body.trim_start())
    } else {
        ("", text)
    }
}
// Only read the two display fields, never interpret instructions or settings.
fn field(header: &str, key: &str) -> String {
    let mut lines = header.lines();
    while let Some(line) = lines.next() {
        if let Some((k, v)) = line.split_once(':')
            && k == key
        {
            let value = v.trim();
            if value.is_empty() || value.starts_with(['|', '>']) {
                return lines
                    .take_while(|s| s.starts_with([' ', '\t']) || s.is_empty())
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            return value.trim_matches(['"', '\'']).to_owned();
        }
    }
    String::new()
}
fn dirs(cwd: &Path, home: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let mut roots = Vec::new();
    for (scope, base) in [
        ("skill_project", Some(cwd.join(".codewhale"))),
        ("skill_global", home.map(Path::to_owned)),
    ] {
        let Some(base) = base else { continue };
        if !plain(&base, true) {
            continue;
        }
        let root = base.join("skills");
        if !plain(&root, true) {
            continue;
        }
        // A workspace can be the user's home directory. Keep the global
        // classification and the bundled subdirectory in that case.
        roots.retain(|(_, p)| p != &root);
        roots.push((scope, root.clone()));
        let system = root.join(".system");
        if scope == "skill_global" && plain(&system, true) {
            roots.push(("skill_builtin", system));
        }
    }
    roots
}
pub fn catalog(cwd: &Path, home: Option<&Path>) -> V {
    let mut items = vec![];
    for (scope, root) in dirs(cwd, home) {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        let mut paths = entries.flatten().map(|e| e.path()).collect::<Vec<_>>();
        paths.sort();
        for dir in paths {
            if !plain(&dir, true) || name(&dir).starts_with('.') {
                continue;
            }
            let path = dir.join("SKILL.md");
            if !plain(&path, false) {
                continue;
            }
            let Ok(text) = read(&path) else { continue };
            let (head, body) = split(&text);
            let mut title = field(head, "name");
            if title.is_empty() {
                title = name(&dir);
            }
            let mut description = field(head, "description");
            if description.is_empty() {
                description = body
                    .lines()
                    .find(|line| !line.trim().is_empty() && !line.starts_with('#'))
                    .unwrap_or_default()
                    .into();
            }
            items.push(json!({"name":short(&title,160),"description":short(&description,400),"local_scope":scope,
                "path":path.to_string_lossy(),"id":path.to_string_lossy()}));
        }
    }
    V::Array(items)
}
fn within(path: &Path, dir: &Path) -> bool {
    let root = history::identity(dir);
    path.ancestors()
        .any(|parent| history::identity(parent) == root)
}

// A service's /skills result can contain another project's files. Keep
// global entries live, and add read-only previews from the selected folder.
pub(super) fn inventory(data: V, cwd: &Path, service: &Path, home: Option<&Path>) -> V {
    let same = history::identity(cwd) == history::identity(service);
    let mut skills = Vec::new();
    let known_root = home.map(|p| p.join("skills"));
    let project_root = service.join(".codewhale/skills");
    for mut row in data.as_array().into_iter().flatten().cloned() {
        let path = Path::new(val(&row, "path"));
        let owned = known_root.as_ref().is_some_and(|p| within(path, p));
        let project = !owned && within(path, &project_root);
        let local = !owned
            && (project
                || [
                    ".agents/skills",
                    ".claude/skills",
                    ".cursor/skills",
                    ".opencode/skills",
                    "skills",
                ]
                .iter()
                .any(|s| within(path, &service.join(s))));
        if local && !same {
            continue;
        }
        row["managed_scope"] = if project {
            json!("project")
        } else if owned {
            json!("global")
        } else {
            V::Null
        };
        skills.push(row);
    }
    // Do not re-read the global catalog on each refresh.
    let local = if home
        .is_some_and(|p| history::identity(&cwd.join(".codewhale")) == history::identity(p))
    {
        V::Null
    } else {
        catalog(cwd, None)
    };
    for mut row in rows(&local)
        .iter()
        .filter(|v| v["local_scope"] == "skill_project")
        .cloned()
    {
        let path = history::identity(Path::new(val(&row, "path")));
        if skills
            .iter()
            .any(|s| history::identity(Path::new(val(s, "path"))) == path)
        {
            continue;
        }
        row["managed_scope"] = json!("project");
        skills.push(row);
    }
    skills.sort_by_key(|s| s["managed_scope"] != "project");
    V::Array(skills)
}
pub fn detail(cwd: &Path, home: Option<&Path>, item: &V, l: Lang) -> Result<V, String> {
    let path = Path::new(val(item, "path"));
    let fail = || l.t("skill_unreadable").to_owned();
    let dir = path.parent().ok_or_else(fail)?;
    if path.file_name() != Some("SKILL.md".as_ref())
        || !dirs(cwd, home)
            .iter()
            .any(|(_, root)| dir.parent() == Some(root))
        || !plain(dir, true)
        || !plain(path, false)
    {
        return Err(fail());
    }
    let text = read(path).map_err(|_| fail())?;
    let mut row = item.clone();
    row["body"] = split(&text).1.into();
    Ok(row)
}

#[test]
fn preview_uses_file_identity_without_execution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let home = root.join("profile");
    for (parent, scope) in [
        (root.join(".codewhale/skills"), "project"),
        (home.join("skills"), "user"),
        (home.join("skills/.system"), "builtin"),
    ] {
        let dir = parent.join("demo");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"),format!("\u{feff}---\r\nname: 'demo'\r\ndescription: >-\r\n  你好\r\n  {scope}\r\n---\r\n# {scope}")).unwrap();
    }
    let list = catalog(root, Some(&home));
    assert_eq!(rows(&list).len(), 3);
    assert_eq!(list[1]["description"], "你好 user");
    assert_eq!(list[2]["local_scope"], "skill_builtin");
    assert_eq!(
        detail(root, Some(&home), &list[0], Lang::Zh).unwrap()["body"],
        "# project"
    );
    assert!(detail(root, None, &list[1], Lang::En).is_err());
    fs::remove_file(root.join(".codewhale/skills/demo/SKILL.md")).unwrap();
    assert!(detail(root, Some(&home), &list[0], Lang::En).is_err());
}

#[test]
fn inventories_keep_only_the_current_project_and_service_globals() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("new");
    let service = dir.path().join("old");
    let home = dir.path().join("profile");
    let skill = cwd.join(".codewhale/skills/project");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "# Sample").unwrap();
    let data = json!([
        {"name":"wrong","path":service.join(".codewhale/skills/wrong/SKILL.md")},
        {"name":"global","path":home.join("skills/global/SKILL.md"),"enabled":true},
        {"name":"builtin","is_bundled":true},
        {"name":"plugin","plugin_id":"sample"}
    ]);
    let merged = inventory(data.clone(), &cwd, &service, Some(&home));
    assert_eq!(rows(&merged).len(), 4);
    assert_eq!(merged[0]["local_scope"], "skill_project");
    assert_eq!(merged[1]["managed_scope"], "global");
    assert!(rows(&merged).iter().all(|v| v["name"] != "wrong"));
    let same = inventory(data, &service, &service, Some(&home));
    assert_eq!(same[0]["managed_scope"], "project");
}
