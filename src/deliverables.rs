//! Show only confirmed CodeWhale "present" calls. Free-form assistant
//! text and progress messages never become filesystem actions.
use crate::{
    I, Lang, Ui,
    activity::{Activity, Status},
    hit, name,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

fn relative(raw: &str) -> Option<PathBuf> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.starts_with(['/', '\\'])
        || raw.contains(':')
        || raw.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    let mut clean = PathBuf::new();
    for part in Path::new(raw).components() {
        match part {
            Component::Normal(s) => clean.push(s),
            Component::CurDir => (),
            _ => return None,
        }
    }
    clean.file_name()?;
    Some(clean)
}

pub fn paths(input: &Value) -> Vec<PathBuf> {
    input["files"]
        .as_array()
        .into_iter()
        .flatten()
        .take(32)
        .filter_map(|f| relative(f.as_str().or_else(|| f["path"].as_str())?))
        .collect()
}

pub fn files(activity: &Activity) -> impl Iterator<Item = (&Path, &str)> {
    let mut seen = HashSet::new();
    activity
        .tools
        .iter()
        .filter(|t| t.status == Status::Success && t.name == "present")
        .flat_map(|t| {
            t.presented
                .iter()
                .map(move |p| (p.as_path(), t.output.as_str()))
        })
        .filter(move |(p, _)| seen.insert(*p))
}

// Retain the workspace boundary on click, even if a link has changed since
// delivery. Return a normal path that native file managers can open.
pub(crate) fn resolve(root: &Path, relative: &Path) -> Option<PathBuf> {
    if !root.is_absolute()
        || relative
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return None;
    }
    #[cfg(windows)]
    if !matches!(root.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return None;
    }
    let base = root.canonicalize().ok()?;
    let resolved = base.join(relative).canonicalize().ok()?;
    let suffix = resolved.strip_prefix(&base).ok()?;
    if !resolved.is_file() {
        return None;
    }
    Some(root.join(suffix))
}

// Size is optional on older receipts. Never stat every row during scrolling.
fn size(receipt: &str, path: &Path) -> Option<String> {
    let bytes = receipt.lines().find_map(|line| {
        let (file, rest) = line.strip_prefix("- ")?.rsplit_once(" (")?;
        if Path::new(file) != path {
            return None;
        }
        rest.split_once(" bytes, sha256 ")?.0.parse::<u64>().ok()
    })?;
    Some(if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Open,
    Folder,
    Copy,
}

// A click on a document opens its registered handler. Never launch a program
// or shortcut supplied by an agent as though it were a document.
fn executable(file: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file
            .metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        {
            return true;
        }
    }
    let ext = file
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "exe"
            | "msi"
            | "com"
            | "bat"
            | "cmd"
            | "scr"
            | "lnk"
            | "url"
            | "hta"
            | "ps1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "wsh"
            | "pif"
            | "cpl"
            | "reg"
            | "desktop"
            | "command"
            | "appref-ms"
            | "jar"
    )
}

#[cfg(test)]
thread_local! {
    pub(crate) static LAST_OPEN: std::cell::RefCell<Option<(Action,PathBuf)>> = const {std::cell::RefCell::new(None)};
}

fn launch(action: Action, file: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    {
        LAST_OPEN.with(|last| last.replace(Some((action, file.to_owned()))));
        Ok(())
    }
    #[cfg(not(test))]
    match action {
        Action::Open => open::that_detached(file),
        Action::Folder => crate::open_folder(file),
        Action::Copy => unreachable!(),
    }
}

pub fn draw(ui: &mut Ui<'_>, l: Lang, root: &Path, activity: &Activity) {
    let mut items = files(activity).peekable();
    if items.peek().is_none() {
        return;
    }
    let t = ui.theme();
    ui.column().w_fill().gap(7).children(|ui| {
        ui.text(l.t("deliverables"))
            .text_size(12)
            .font_medium()
            .muted();
        for (path, receipt) in items {
            ui.key(("deliverable", path), |ui| {
                let mut action = None;
                let card = ui
                    .row()
                    .w_fill()
                    .gap(12)
                    .px(12)
                    .py(10)
                    .border(1, t.border)
                    .rounded(11)
                    .bg(t.surface)
                    .hover(|s| s.bg(t.muted))
                    .children_with_response(|ui| {
                        ui.row()
                            .size(36, 36)
                            .rounded(9)
                            .bg(crate::chrome::selected(t))
                            .justify_center()
                            .children(|ui| {
                                ui.icon(I::FileText).size(19).text_color(t.ring);
                            });
                        ui.column().w_fill().gap(2).children(|ui| {
                            ui.text(name(path))
                                .font_medium()
                                .text_size(14)
                                .w_fill()
                                .truncate();
                            let mut info = path
                                .extension()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_uppercase();
                            if let Some(bytes) = size(receipt, path) {
                                if !info.is_empty() {
                                    info.push_str("  ·  ");
                                }
                                info.push_str(&bytes);
                            }
                            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                                if !info.is_empty() {
                                    info.push_str("  ·  ");
                                }
                                info.push_str(&dir.to_string_lossy());
                            }
                            if !info.is_empty() {
                                ui.text(info).text_size(12).muted().w_fill().truncate();
                            }
                        });
                        if crate::icon(ui, I::FolderOpen, l.t("delivery_folder")) {
                            action = Some(Action::Folder);
                        }
                    })
                    .1;
                ui.tooltip(&card, root.join(path).display());
                ui.context_menu(&card).children(|ui| {
                    if ui
                        .menu_item(l.t("delivery_open"))
                        .icon(I::ExternalLink)
                        .clicked()
                    {
                        action = Some(Action::Open);
                    }
                    if ui
                        .menu_item(l.t("delivery_folder"))
                        .icon(I::FolderOpen)
                        .clicked()
                    {
                        action = Some(Action::Folder);
                    }
                    ui.menu_separator();
                    if ui
                        .menu_item(l.t("delivery_copy_path"))
                        .icon(I::Copy)
                        .clicked()
                    {
                        action = Some(Action::Copy);
                    }
                });
                if hit(ui, card) && action.is_none() {
                    action = Some(Action::Open);
                }
                let Some(action) = action else { return };
                let Some(file) = resolve(root, path) else {
                    ui.toast(l.t("delivery_unavailable"));
                    return;
                };
                match action {
                    Action::Open if !executable(&file) => {
                        if launch(Action::Open, &file).is_err() {
                            ui.toast(l.t("attachment_open_error"));
                        }
                    }
                    Action::Open | Action::Folder => {
                        if file
                            .parent()
                            .is_none_or(|p| launch(Action::Folder, p).is_err())
                        {
                            ui.toast(l.t("file_open_error"));
                        } else if action == Action::Open {
                            ui.toast(l.t("attachment_reveal"));
                        }
                    }
                    Action::Copy => {
                        ui.copy_text(file.to_string_lossy());
                        ui.toast(l.t("copied"));
                    }
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::Tool;
    use serde_json::json;

    #[test]
    fn only_successful_explicit_deliveries_are_listed() {
        let mut a = Activity::default();
        for (id, tool, status) in [
            ("1", "write", Status::Success),
            ("2", "present", Status::Denied),
            ("3", "present", Status::Failed),
            ("4", "present", Status::Running),
        ] {
            let mut t = Tool::start(id.into(), tool.into(), json!({"files":["draft.md"]}));
            t.status = status;
            a.append(t);
        }
        assert_eq!(files(&a).count(), 0);
        for id in ["5", "6"] {
            a.append(Tool::start(id.into(), "present".into(),json!({"files":[
                "./out/周报.md","data.csv","../outside.pdf","/etc/passwd","C:\\temp\\a.png",
                "\\\\host\\data\\doc.txt","https://example.com/", "x\n.md", "spoof\u{202e}gnp.exe"
            ]})));
            a.append(Tool {
                id: id.into(),
                status: Status::Success,
                ..Default::default()
            });
        }
        assert_eq!(
            files(&a).map(|(p, _)| p).collect::<Vec<_>>(),
            [Path::new("out/周报.md"), Path::new("data.csv")]
        );
        assert_eq!(
            size(
                "- out/周报.md (2048 bytes, sha256 abc)",
                Path::new("out/周报.md")
            )
            .as_deref(),
            Some("2.0 KB")
        );
    }

    #[test]
    fn actions_revalidate_on_click() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("work");
        std::fs::create_dir(&root).unwrap();
        let doc = Path::new("report (1).md");
        assert!(resolve(&root, doc).is_none());
        std::fs::write(root.join(doc), "sample").unwrap();
        assert_eq!(resolve(&root, doc), Some(root.join(doc)));
        assert!(!executable(&root.join(doc)));
        assert!(executable(Path::new("note.md.EXE")));
        assert!(resolve(&root, Path::new("..")).is_none());
        assert!(resolve(&root, &root.join(doc)).is_none());
        std::fs::remove_file(root.join(doc)).unwrap();
        assert!(resolve(&root, doc).is_none());
        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside.md");
            std::fs::write(&outside, "sample").unwrap();
            std::os::unix::fs::symlink(outside, root.join(doc)).unwrap();
            assert!(resolve(&root, doc).is_none());
        }
    }
}
