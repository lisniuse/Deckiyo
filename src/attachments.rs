//! Files come only from the OS picker or a paste into the composer. Never
//! infer filesystem permissions from prompt text (including a pasted path).
use crate::{Deck, I, Lang, Mode, state::name, workspaces::Uploads};
use cpui::{Bitmap, ClipboardImage, Ui};
use std::sync::Arc;
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub(crate) const IMAGE_LIMIT: u64 = 20 * 1024 * 1024;
#[derive(Clone)]
pub struct Attachment {
    path: PathBuf,
    image: bool,
    preview: Option<Bitmap>,
    // Each external file gets its own directory. The handle stays with the
    // running turn or recalled draft and removes the copy on drop.
    staging: Option<Arc<TempDir>>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Sent {
    label: String,
    original: Option<PathBuf>,
    screenshot: Option<String>,
    #[serde(skip)]
    _keep: Option<Arc<TempDir>>,
}
impl Sent {
    pub fn forget(&self, uploads: &Uploads) {
        if let Some(path) = self
            .screenshot
            .as_deref()
            .and_then(|id| uploads.archived(id))
        {
            let _ = fs::remove_file(path);
        }
    }
    pub(crate) fn recall(&self, uploads: &mut Uploads, lang: Lang) -> Option<Attachment> {
        let source = self.path(uploads)?;
        if self.screenshot.is_none() && self._keep.is_none() {
            return Attachment::file(source, lang).ok();
        }
        let dir = uploads.scratch().ok()?;
        let label = Path::new(&self.label).file_name()?.to_str()?;
        let path = dir.path().join(label);
        fs::copy(source, &path).ok()?;
        let mut file = Attachment::file(path, lang).ok()?;
        file.staging = Some(Arc::new(dir));
        Some(file)
    }
    pub(crate) fn fork(&self, uploads: &Uploads) -> std::io::Result<Self> {
        let mut item = Self {
            label: self.label.clone(),
            original: self.original.clone(),
            screenshot: None,
            _keep: self._keep.clone(),
        };
        if let Some(path) = self
            .screenshot
            .as_deref()
            .and_then(|id| uploads.archived(id))
        {
            item.screenshot = Some(uploads.archive(&path)?);
        }
        Ok(item)
    }
    fn path(&self, uploads: &Uploads) -> Option<PathBuf> {
        let p = self
            .original
            .clone()
            .or_else(|| uploads.archived(self.screenshot.as_deref()?))?;
        (p.is_absolute() && p.is_file()).then_some(p)
    }
}
impl Attachment {
    pub(crate) fn source(&self) -> &Path {
        &self.path
    }
    pub fn sent(&self, uploads: &Uploads, persist: bool) -> std::io::Result<Sent> {
        let clipboard = self.image && self.staging.is_some();
        let archive = clipboard && persist;
        Ok(Sent {
            label: name(&self.path),
            original: (!archive).then(|| self.path.clone()),
            screenshot: if archive {
                Some(uploads.archive(&self.path)?)
            } else {
                None
            },
            _keep: if clipboard && !persist {
                self.staging.clone()
            } else {
                None
            },
        })
    }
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
            staging: Some(Arc::new(dir)),
        })
    }
}

impl Attachment {
    pub(crate) fn image_path(&self) -> Option<PathBuf> {
        self.image.then(|| self.path.clone())
    }
}
// Only remove image references generated from picker entries, never user text.
pub(crate) fn agent_prompt(prompt: &str, draft: &str, files: &[Attachment]) -> String {
    let mut text = draft.to_string();
    for (file, line) in files
        .iter()
        .zip(prompt[draft.len()..].trim_start_matches('\n').lines())
    {
        if !file.image {
            if !text.is_empty() {
                text.push('\n')
            }
            text.push_str(line);
        }
    }
    text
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
                file.staging = Some(Arc::new(dir));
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
        self.drafts_changed();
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
        self.drafts_changed();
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
                    .bg(crate::chrome::panel_fill(t))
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
                            if crate::icon(ui, I::Edit, l.t("desk_annotate")) {
                                self.images.annotate(ui, item.path.clone());
                            }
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
            self.drafts_changed();
            self.focus = true;
        }
        ui.row().h(6);
    }
}

pub fn user_text(turn: &crate::state::Turn) -> &str {
    let mut text = turn.prompt.as_str();
    for _ in &turn.attachments {
        text = text.rsplit_once('\n').map_or("", |(prefix, _)| prefix);
    }
    text
}

pub fn notification_text(turn: &crate::state::Turn) -> String {
    let body = user_text(turn);
    if body.trim().is_empty() {
        turn.attachments
            .iter()
            .map(|a| a.label.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        body.to_owned()
    }
}

pub struct Preview {
    path: PathBuf,
    text: String,
}
impl Preview {
    fn read(path: &Path) -> Option<Self> {
        use std::io::Read;
        let mut text = String::new();
        const MAX: u64 = 512 * 1024;
        let file = fs::File::open(path).ok()?;
        if file.metadata().ok()?.len() > MAX {
            return None;
        }
        file.take(MAX).read_to_string(&mut text).ok()?;
        (!text.contains('\0')).then(|| Self {
            path: path.to_owned(),
            text,
        })
    }
}
impl Deck {
    pub fn attachment_preview(&mut self, ui: &mut Ui<'_>) {
        let Some(view) = self.file_preview.as_ref() else {
            return;
        };
        let l = self.data.lang;
        let h = (ui.window_size().1 - 142.).min(530.);
        let w = (ui.window_size().0 - 92.).min(760.);
        crate::preferences::panel(ui, "attachment-preview", w, h, |ui| {
            ui.row().w_fill().h(50).px(16).gap(10).children(|ui| {
                ui.icon(I::FileText).size(16);
                ui.text(name(&view.path))
                    .font_semibold()
                    .w_fill()
                    .truncate();
                if crate::icon(ui, I::FolderOpen, l.t("open_explorer"))
                    && view
                        .path
                        .parent()
                        .is_none_or(|p| crate::open_folder(p).is_err())
                {
                    ui.toast(l.t("file_open_error"));
                }
                if crate::icon(ui, I::Close, l.t("close")) {
                    ui.close_dialog("attachment-preview");
                }
            });
            crate::line(ui);
            ui.scroll().fill().p(16).children(|ui| {
                ui.text(&view.text)
                    .mono()
                    .selectable()
                    .text_size(13)
                    .line_height(20)
                    .w_fill();
            });
        });
        if !ui.is_dialog_open("attachment-preview") {
            self.file_preview = None;
        }
    }
}
pub fn bubble(
    ui: &mut Ui<'_>,
    turn: &crate::state::Turn,
    uploads: &Uploads,
    style: crate::fonts::ChatStyle,
    preview: &mut Option<Preview>,
    images: &mut crate::images::Images,
    mark: Option<crate::find::Hit>,
) {
    let l = style.lang;
    let text = user_text(turn);
    if let Some(h) = mark.filter(|h| h.field == crate::find::Field::Prompt) {
        h.show(ui, text, 0, style.size);
    } else if turn.attachments.is_empty() {
        if turn.trace.transfer {
            let open = ui.local_mut("show-handoff", || false, |v| *v);
            if ui
                .button(l.t("relay_open"))
                .small()
                .ghost()
                .icon(if open {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                })
                .clicked()
            {
                ui.local_mut("show-handoff", || false, |v| *v = !open);
                ui.request_repaint();
            }
            if !open {
                ui.text(crate::state::short(
                    turn.prompt.lines().next().unwrap_or(""),
                    120,
                ))
                .font(crate::fonts::CHAT)
                .text_size(style.size)
                .selectable();
                return;
            }
        }
        ui.text(display(&turn.prompt))
            .font(crate::fonts::CHAT)
            .text_size(style.size)
            .line_height(style.size + 8.)
            .selectable();
        return;
    } else if !text.is_empty() {
        ui.text(text)
            .font(crate::fonts::CHAT)
            .text_size(style.size)
            .line_height(style.size + 8.)
            .selectable();
    }
    let color = ui.theme().ring;
    for (i, link) in turn.attachments.iter().enumerate() {
        ui.row().gap(6).pt(4).children(|ui| {
            ui.icon(I::Paperclip).size(15).text_color(color);
            if ui
                .rich_text::<usize>(|spans| {
                    spans.link(&link.label, i).underline().text_color(color);
                })
                .line_height(21)
                .clicked_key()
                .is_some()
            {
                let Some(path) = link.path(uploads) else {
                    ui.toast(l.t("attachment_gone"));
                    return;
                };
                // Never execute a script or program just to inspect an attachment.
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if crate::images::supported(&path) {
                    images.open(ui, path, None);
                } else if matches!(
                    ext.as_str(),
                    "pdf" | "docx" | "xlsx" | "pptx" | "mp3" | "mp4" | "wav" | "mov"
                ) {
                    if open::that_detached(&path).is_err() {
                        ui.toast(l.t("attachment_open_error"));
                    }
                } else if let Some(view) = Preview::read(&path) {
                    *preview = Some(view);
                    ui.open_dialog("attachment-preview");
                } else if path.parent().is_none_or(|p| crate::open_folder(p).is_err()) {
                    ui.toast(l.t("attachment_open_error"));
                } else {
                    ui.toast(l.t("attachment_reveal"));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Chat, Turn};
    use cpui::{App, Context, Offscreen, Shortcut};
    fn screenshot() -> ClipboardImage {
        ClipboardImage::from_png(include_bytes!("../assets/deckiyo.png").to_vec()).unwrap()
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
            agent: Default::default(),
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

    #[test]
    fn sent_files_reopen_after_reload() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        fs::create_dir(&project).unwrap();
        let source = root.path().join("文档 demo.md");
        fs::write(&source, "Hello").unwrap();
        let mut uploads = Uploads::load(root.path());
        let mut files = vec![
            Attachment::screenshot(&mut uploads, screenshot(), Lang::Zh).unwrap(),
            Attachment::file(source.clone(), Lang::Zh).unwrap(),
        ];
        let (prompt, _) = prepare(
            &mut uploads,
            &mut files,
            "检查附件",
            &project,
            Mode::Read,
            Lang::Zh,
        )
        .unwrap();
        let turn = Turn {
            prompt,
            attachments: files
                .iter()
                .map(|file| file.sent(&uploads, true).unwrap())
                .collect(),
            ..Default::default()
        };
        assert_eq!(user_text(&turn), "检查附件");
        let bytes = serde_json::to_vec(&turn).unwrap();
        drop(files);
        drop(uploads);
        let uploads = Uploads::load(root.path());
        let turn: Turn = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(turn.attachments[1].path(&uploads).unwrap(), source);
        let path = turn.attachments[0].path(&uploads).unwrap();
        assert!(path.is_file());
        let mut app = Deck::new();
        app.version = "0.10.5".into();
        app.data.lang = Lang::Zh;
        app.data.cwd = "PilotDeck".into();
        app.data.chats.push(Chat {
            local_pin: false,
            live: Default::default(),
            stamp: 1,
            provider: String::new(),
            agent: Default::default(),
            external: false,
            title: "附件".into(),
            session: None,
            cwd: app.data.cwd.clone(),
            turns: vec![turn],
        });
        app.selected = Some(0);
        let mut ctx = Context::new(crate::theme(false));
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        crate::tests::preview(&canvas, "sentfiles");
        assert_eq!(Preview::read(&source).unwrap().text, "Hello");
        for phase in 0..6 {
            ctx.input.pointer = Some((971., 142.));
            ctx.input.down = phase == 1;
            ctx.input.pressed = phase == 1;
            ctx.input.released = phase == 2;
            ctx.frame(&mut canvas, &mut app);
        }
        assert_eq!(app.file_preview.as_ref().unwrap().text, "Hello");
        assert!(Preview::read(&path).is_none());
        for link in &app.data.chats[0].turns[0].attachments {
            link.forget(&uploads);
        }
        assert!(source.exists() && !path.exists());
    }
}
