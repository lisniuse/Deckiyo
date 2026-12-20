//! External applications are launched directly. A project name is never
//! interpolated into shell commands, even when it contains shell syntax.
use crate::{I, Lang};
use cpui::Ui;
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Editor {
    pub name: String,
    pub executable: PathBuf,
}
fn executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(target_os = "macos")]
    if path.extension() == Some("app".as_ref()) && path.is_dir() {
        return path.join("Contents/Info.plist").is_file();
    }
    #[cfg(windows)]
    {
        path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

impl Editor {
    pub fn validate(&self, others: &[Editor], editing: Option<usize>) -> Result<(), &'static str> {
        if self.name.trim().is_empty() || self.name.chars().any(char::is_control) {
            return Err("editor_invalid_name");
        }
        if others
            .iter()
            .enumerate()
            .any(|(i, e)| Some(i) != editing && e.name.to_lowercase() == self.name.to_lowercase())
        {
            return Err("editor_duplicate");
        }
        if !executable(&self.executable) {
            return Err("editor_invalid_path");
        }
        Ok(())
    }
    fn command(&self, folder: &Path) -> io::Result<Command> {
        if !executable(&self.executable) {
            return Err(io::ErrorKind::NotFound.into());
        }
        #[cfg(target_os = "macos")]
        if self.executable.is_dir() {
            let mut cmd = Command::new("/usr/bin/open");
            cmd.arg("-a").arg(&self.executable).arg(folder);
            return Ok(cmd);
        }
        let mut cmd = Command::new(&self.executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // No extra console for a GUI editor.
        }
        cmd.arg(folder);
        Ok(cmd)
    }
}

#[cfg(windows)]
fn terminal(folder: &Path) -> io::Result<Command> {
    use std::{env, os::windows::process::CommandExt};
    let installed =
        env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("PowerShell/7/pwsh.exe"));
    let paths = env::var_os("PATH").unwrap_or_default();
    let pwsh = installed
        .into_iter()
        .chain(env::split_paths(&paths).map(|p| p.join("pwsh.exe")))
        .find(|p| executable(p));
    let shell = pwsh
        .or_else(|| {
            env::var_os("SystemRoot")
                .map(|p| PathBuf::from(p).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
                .filter(|p| executable(p))
        })
        .ok_or(io::ErrorKind::NotFound)?;
    let mut cmd = Command::new(shell);
    cmd.current_dir(folder).creation_flags(0x00000010); // CREATE_NEW_CONSOLE
    Ok(cmd)
}
#[cfg(target_os = "macos")]
fn terminal(folder: &Path) -> io::Result<Command> {
    let mut cmd = Command::new("/usr/bin/open");
    cmd.args(["-a", "Terminal"]).arg(folder);
    Ok(cmd)
}
#[cfg(all(unix, not(target_os = "macos")))]
fn terminal(folder: &Path) -> io::Result<Command> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let program = [
        "xdg-terminal-exec",
        "x-terminal-emulator",
        "gnome-terminal",
        "konsole",
        "xfce4-terminal",
        "kitty",
        "alacritty",
        "xterm",
    ]
    .into_iter()
    .find_map(|name| {
        std::env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| executable(p))
    })
    .ok_or(io::ErrorKind::NotFound)?;
    let mut cmd = Command::new(program);
    cmd.current_dir(folder).env("PWD", folder);
    Ok(cmd)
}
fn launch(folder: &Path, editor: Option<&Editor>) -> Result<(), &'static str> {
    if !folder.is_absolute() || !folder.is_dir() {
        return Err("missing_dir");
    }
    let error = if editor.is_some() {
        "editor_open_error"
    } else {
        "terminal_open_error"
    };
    let command = match editor {
        Some(e) => e.command(folder),
        None => terminal(folder),
    };
    let child = command.and_then(|mut cmd| cmd.spawn()).map_err(|_| error)?;
    #[cfg(unix)]
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    #[cfg(windows)]
    drop(child);
    Ok(())
}

/// The tab and inset chevron form a single 18px glyph. Preserve the native
/// button's hit target, keyboard focus, tooltip and menu anchor.
pub fn workspace_button(ui: &mut Ui<'_>, l: Lang) -> cpui::Response {
    let label = l.t("open_workspace_in");
    let fg = ui.theme().foreground;
    ui.row().children(|ui| {
        let anchor = ui
            .button("")
            .ghost()
            .w(32)
            .aria_label(label)
            .tooltip(label)
            .response();
        ui.row().absolute().inset(0).center().children(|ui| {
            ui.canvas(18, 18).pointer_events_none().paint(|p| {
                let mut path = cpui::Path::new();
                path.move_to(1.5, 4.5)
                    .quad_to(1.5, 2.75, 3.25, 2.75)
                    .line_to(6., 2.75)
                    .quad_to(6.6, 2.75, 7.05, 3.2)
                    .line_to(8.4, 4.55)
                    .quad_to(8.85, 5., 9.5, 5.)
                    .line_to(14.75, 5.)
                    .quad_to(16.5, 5., 16.5, 6.75)
                    .line_to(16.5, 13.5)
                    .quad_to(16.5, 15.25, 14.75, 15.25)
                    .line_to(3.25, 15.25)
                    .quad_to(1.5, 15.25, 1.5, 13.5)
                    .close();
                path.move_to(6.6, 9.).line_to(9., 11.4).line_to(11.4, 9.);
                p.stroke_path(
                    &path,
                    cpui::StrokeStyle::new(1.45).cap(cpui::LineCap::Round),
                    fg,
                );
            });
        });
        anchor
    })
}

pub fn menu(ui: &mut Ui<'_>, l: Lang, folder: &Path, editors: &[Editor]) {
    if ui
        .menu_item(l.t("open_explorer"))
        .icon(I::FolderOpen)
        .clicked()
        && (!folder.is_absolute() || !folder.is_dir() || crate::open_folder(folder).is_err())
    {
        ui.toast(l.t("file_open_error"));
    }
    if ui
        .menu_item(l.t("open_terminal"))
        .icon(I::Terminal)
        .clicked()
        && let Err(key) = launch(folder, None)
    {
        ui.toast(l.t(key));
    }
    if !editors.is_empty() {
        ui.menu_separator();
    }
    for editor in editors {
        let title = l.t("open_editor").replace("{name}", &editor.name);
        if ui.menu_item(title).icon(I::Code).clicked()
            && let Err(key) = launch(folder, Some(editor))
        {
            ui.toast(l.t(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_is_a_single_literal_argument() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("项目 & demo $HOME ; (test) [1]");
        std::fs::create_dir(&folder).unwrap();
        let editor = Editor {
            name: "Test".into(),
            executable: std::env::current_exe().unwrap(),
        };
        let cmd = editor.command(&folder).unwrap();
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec![folder.as_os_str()]);
        assert_eq!(cmd.get_program(), editor.executable);
        assert!(editor.validate(&[], None).is_ok());
        assert_eq!(
            editor.validate(std::slice::from_ref(&editor), None),
            Err("editor_duplicate")
        );
        assert!(
            editor
                .validate(std::slice::from_ref(&editor), Some(0))
                .is_ok()
        );
        assert_eq!(launch(&folder.join("missing"), None), Err("missing_dir"));
        #[cfg(not(target_os = "macos"))]
        if let Ok(cmd) = terminal(&folder) {
            assert_eq!(cmd.get_current_dir(), Some(folder.as_path()));
            assert_eq!(cmd.get_args().count(), 0);
        }
        #[cfg(target_os = "macos")]
        assert_eq!(
            terminal(&folder).unwrap().get_args().last(),
            Some(folder.as_os_str())
        );
    }
}

#[test]
fn header_offers_folder_actions_and_configured_editors() {
    use crate::{
        Deck,
        tests::{click_control, preview},
    };
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.cwd = "PilotDeck".into();
    app.version = "0.10.5".into();
    app.data.editors = ["VS Code", "Zed"]
        .map(|n| Editor {
            name: n.into(),
            executable: PathBuf::new(),
        })
        .to_vec();
    let mut skin = crate::theme(true);
    skin.motion = 0.;
    app.data.dark = true;
    let mut ctx = cpui::Context::new(skin);
    let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click_control(&mut ctx, &mut canvas, &mut app, "open_workspace_in");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let nodes = ctx.accessibility().nodes;
    for title in [
        Lang::Zh.t("open_explorer").to_owned(),
        Lang::Zh.t("open_terminal").into(),
        Lang::Zh.t("open_editor").replace("{name}", "VS Code"),
        Lang::Zh.t("open_editor").replace("{name}", "Zed"),
    ] {
        assert!(
            nodes
                .iter()
                .any(|(_, node)| node.role() == cpui::accesskit::Role::MenuItem
                    && node.label() == Some(title.as_str()))
        );
    }
    preview(&canvas, "headeropen");
}
