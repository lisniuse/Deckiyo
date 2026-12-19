//! Files come only from the OS picker or a paste into the composer. Never
//! infer filesystem permissions from prompt text (including a pasted path).
use crate::{Deck, I, Lang, Mode, state::name, workspaces::Uploads};
use cpui::{Bitmap, ClipboardImage, Ui};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const IMAGE_LIMIT: u64 = 20 * 1024 * 1024;
pub struct Attachment {
    path: PathBuf,
    image: bool,
    preview: Option<Bitmap>,
    // Each external file gets its own directory. The handle stays with the
    // running turn or recalled draft and removes the copy on drop.
    staging: Option<TempDir>,
}

impl Attachment {
    pub fn file(path: PathBuf, l: Lang) -> Result<Self, &'static str> {
        let bad = l.t("file_unavailable");
        let meta = fs::metadata(&path).map_err(|_| bad)?;
        if !path.is_absolute()
            || !meta.is_file()
            || !path
                .to_str()
                .is_some_and(|p| !p.contains(['\n', '\r', '"']))
        {
            return Err(bad);
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let image = matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp");
        if image && meta.len() > IMAGE_LIMIT {
            return Err(l.t("image_limit"));
        }
        let preview = if extension == "png" && meta.len() <= IMAGE_LIMIT {
            fs::read(&path)
                .ok()
                .and_then(|bytes| Bitmap::from_png(&bytes).ok())
        } else {
            None
        };
        Ok(Self {
            path,
            image,
            preview,
            staging: None,
        })
    }
    pub fn screenshot(
        uploads: &mut Uploads,
        image: ClipboardImage,
        l: Lang,
    ) -> Result<Self, &'static str> {
        if image.png().len() as u64 > IMAGE_LIMIT {
            return Err(l.t("image_limit"));
        }
        let err = l.t("attachment_failed");
        let dir = uploads.scratch().map_err(|_| err)?;
        let path = dir.path().join(format!(
            "{}-{}.png",
            l.t("screenshot"),
            chrono::Local::now().format("%H%M%S-%3f")
        ));
        fs::write(&path, image.png()).map_err(|_| err)?;
        Ok(Self {
            path,
            image: true,
            preview: Bitmap::from_png(image.png()).ok(),
            staging: Some(dir),
        })
    }
}

pub fn prepare(
    uploads: &mut Uploads,
    files: &mut [Attachment],
    draft: &str,
    cwd: &Path,
    mode: Mode,
    l: Lang,
) -> Result<(String, Vec<PathBuf>), &'static str> {
    let mut prompt = draft.to_owned();
    let mut dirs = Vec::new();
    let bad = l.t("file_unavailable");
    for file in files {
        if !file.path.is_file() {
            return Err(bad);
        }
        if !prompt.is_empty() {
            prompt.push('\n');
        }
        if file.image {
            // CodeWhale expands this line into an image content block.
            prompt.push_str(&format!("[Attached image: {}]", file.path.display()));
        } else {
            if mode == Mode::Chat {
                return Err(l.t("file_tools_needed"));
            }
            let relative = file.path.strip_prefix(cwd).ok().filter(|_| {
                fs::canonicalize(&file.path)
                    .ok()
                    .zip(fs::canonicalize(cwd).ok())
                    .is_some_and(|(p, root)| p.starts_with(root))
            });
            if let Some(local) = relative {
                prompt.push_str(&format!("@\"{}\"", local.display()));
            } else {
                // Do not pass the user's real source folder to --add-dir.
                let err = l.t("attachment_failed");
                let dir = uploads.scratch().map_err(|_| err)?;
                let copy = dir.path().join(file.path.file_name().ok_or(bad)?);
                fs::copy(&file.path, &copy).map_err(|_| err)?;
                prompt.push_str(&format!("@\"{}\"", copy.display()));
                dirs.push(dir.path().to_owned());
                file.staging = Some(dir);
            }
        }
    }
    Ok((prompt, dirs))
}

// Preserve the original wire prompt for CodeWhale replay and cancellation.
// Only shorten generated attachment lines for presentation.
pub fn display(prompt: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if !prompt.contains("[Attached image: ") && !prompt.contains("pilotdeck-upload-") {
        return Cow::Borrowed(prompt);
    }
    Cow::Owned(
        prompt
            .lines()
            .map(|line| {
                if let Some(p) = line
                    .strip_prefix("[Attached image: ")
                    .and_then(|v| v.strip_suffix(']'))
                {
                    return format!("📎 {}", name(Path::new(p)));
                }
                if let Some(p) = line.strip_prefix("@\"").and_then(|v| v.strip_suffix('"'))
                    && p.contains("pilotdeck-upload-")
                {
                    return format!("📎 {}", name(Path::new(p)));
                }
                line.to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

impl Deck {
    pub fn attach_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if self.files.iter().any(|f| f.path == path) {
                continue;
            }
            match Attachment::file(path, self.data.lang) {
                Ok(file) => self.files.push(file),
                Err(e) => self.notice = e.into(),
            }
        }
        self.focus = true;
    }
    pub fn pasted(&mut self, ui: &Ui<'_>, before: String) {
        #[cfg(test)]
        let paths = Vec::<PathBuf>::new();
        #[cfg(not(test))]
        let paths = arboard::Clipboard::new()
            .and_then(|mut c| c.get().file_list())
            .unwrap_or_default();
        if !paths.is_empty() {
            self.draft = before;
            self.attach_paths(paths);
        } else if self.draft == before
            && let Some(image) = ui.clipboard_image()
        {
            match Attachment::screenshot(&mut self.uploads, image, self.data.lang) {
                Ok(file) => self.files.push(file),
                Err(e) => self.notice = e.into(),
            }
        }
    }
    pub fn file_chips(&mut self, ui: &mut Ui<'_>) {
        if self.files.is_empty() {
            return;
        }
        let t = ui.theme();
        let l = self.data.lang;
        let mut remove = None;
        ui.scroll().w_fill().max_h(90).gap(4).children(|ui| {
            for (i, item) in self.files.iter().enumerate() {
                let r = ui
                    .row()
                    .w_fill()
                    .px(8)
                    .gap(9)
                    .h(40)
                    .rounded(9)
                    .bg(t.muted)
                    .children_with_response(|ui| {
                        if let Some(bitmap) = &item.preview {
                            let (w, h) = bitmap.size();
                            let factor = 30. / w.max(h) as f32;
                            ui.image(bitmap)
                                .size((w as f32 * factor).max(1.), (h as f32 * factor).max(1.));
                        } else {
                            ui.icon(I::Paperclip)
                                .size(16)
                                .text_color(t.muted_foreground);
                        }
                        ui.text(name(&item.path))
                            .font_medium()
                            .text_size(13)
                            .w_fill()
                            .truncate();
                        if item.image {
                            ui.text(l.t("image_file")).muted().text_size(12);
                        }
                        if ui
                            .button(l.t("remove_attachment"))
                            .icon(I::Close)
                            .ghost()
                            .icon_only()
                            .small()
                            .tooltip(l.t("remove_attachment"))
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    })
                    .1;
                ui.tooltip(&r, item.path.display());
            }
        });
        if let Some(i) = remove {
            self.files.remove(i);
            self.focus = true;
        }
        ui.row().h(6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Chat, Turn};
    use cpui::{App, Context, Offscreen, Shortcut};
    fn screenshot() -> ClipboardImage {
        ClipboardImage::from_png(include_bytes!("../assets/pilot.png").to_vec()).unwrap()
    }
    #[test]
    fn paste_clipboard_into_composer() {
        struct Fixture(Deck, bool);
        impl App for Fixture {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.1 {
                    ui.copy_image(screenshot());
                }
                self.0.ui(ui);
            }
        }
        let mut app = Fixture(Deck::new(), false);
        app.0.data.lang = Lang::Zh;
        app.0.data.cwd = "PilotDeck".into();
        app.0.version = "0.10.5".into();
        app.0.focus = true;
        app.0.draft = "帮我看一下这两个附件".into();
        let mut t = crate::theme(false);
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.0.focused);
        app.1 = true;
        ctx.input.push_shortcut(Shortcut::command('v'));
        ctx.frame(&mut canvas, &mut app);
        app.1 = false;
        assert_eq!(app.0.files.len(), 1);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("meeting notes.md");
        fs::write(&path, "fixture").unwrap();
        app.0.attach_paths(vec![path.clone(), path.clone()]);
        assert_eq!(app.0.files.len(), 2);
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        crate::tests::preview(&canvas, "attachments");
        assert_eq!(app.0.draft, "帮我看一下这两个附件");
        let png = app.0.files[0].path.clone();
        app.0.data.chats.push(Chat {
            local_pin: false,
            live: Default::default(),
            stamp: 1,
            provider: String::new(),
            external: false,
            title: "demo".into(),
            session: None,
            cwd: app.0.data.cwd.clone(),
            turns: vec![Turn::default()],
        });
        app.0.switch(Some(0));
        assert!(app.0.files.is_empty());
        app.0.switch(None);
        assert_eq!(app.0.files.len(), 2);
        let (prompt, dirs) = prepare(
            &mut Uploads::default(),
            &mut app.0.files,
            "",
            tmp.path(),
            Mode::Read,
            Lang::Zh,
        )
        .unwrap();
        assert!(
            dirs.is_empty()
                && prompt.contains("[Attached image: ")
                && prompt.contains("meeting notes.md")
        );
        crate::tests::click_control(&mut ctx, &mut canvas, &mut app.0, "remove_attachment");
        assert_eq!(app.0.files.len(), 1);
        drop(app);
        assert!(!png.exists() && path.is_file());
    }
    #[test]
    fn external_file_has_a_private_root() {
        let project = tempfile::tempdir().unwrap();
        let origin = tempfile::tempdir().unwrap();
        let file = origin.path().join("example.txt");
        fs::write(&file, "test").unwrap();
        fs::write(origin.path().join("private.txt"), "excluded").unwrap();
        let mut files = vec![Attachment::file(file.clone(), Lang::En).unwrap()];
        assert!(
            prepare(
                &mut Uploads::default(),
                &mut files,
                "",
                project.path(),
                Mode::Chat,
                Lang::En
            )
            .is_err()
        );
        let (prompt, dirs) = prepare(
            &mut Uploads::default(),
            &mut files,
            "read",
            project.path(),
            Mode::Read,
            Lang::En,
        )
        .unwrap();
        assert_eq!(dirs.len(), 1);
        assert_ne!(dirs[0], origin.path());
        assert!(!dirs[0].join("private.txt").exists());
        assert_eq!(
            fs::read_to_string(dirs[0].join("example.txt")).unwrap(),
            "test"
        );
        assert!(prompt.contains("example.txt") && !display(&prompt).contains("pilotdeck-upload-"));
        drop(files);
        assert!(!dirs[0].exists() && file.is_file());
    }
}
