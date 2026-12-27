//! Local images only. Tool paths are resolved relative to their own workspace.
//! Decoding stays off the UI thread. Keep only thumbnails after closing the viewer.
use crate::{CursorIcon, I, Lang, Ui, attachments::IMAGE_LIMIT, icon, line, name};
use cpui::{Bitmap, Key};
use image::ImageReader;
use std::{
    collections::VecDeque,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

pub const DIALOG: &str = "image-preview";
const THUMB: (f32, f32) = (232., 144.);
type Source = (PathBuf, Option<PathBuf>);

pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"
            )
        })
}

fn decode((path, root): &Source, small: bool) -> Option<Bitmap> {
    if !supported(path) {
        return None;
    }
    let resolved;
    let path = if let Some(root) = root {
        // Accept regular and extended Windows disk paths, never UNC or devices.
        let local = |p: &Path| {
            use std::path::{Component, Prefix};
            match p.components().next() {
                Some(Component::Prefix(prefix)) => {
                    matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
                }
                _ => {
                    !p.to_string_lossy().starts_with("//")
                        && !p.to_string_lossy().starts_with(r"\\")
                }
            }
        };
        if !root.is_absolute() || !path.is_absolute() || !local(path) || !local(root) {
            return None;
        }
        resolved = path.canonicalize().ok()?;
        if !local(&resolved) || !resolved.starts_with(root.canonicalize().ok()?) {
            return None;
        }
        &resolved
    } else {
        path
    };
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > IMAGE_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(IMAGE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > IMAGE_LIMIT {
        return None;
    }
    let reader = || {
        ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
    };
    let (w, h) = reader()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w.max(h) > 16384 || u64::from(w) * u64::from(h) > 24_000_000 {
        return None;
    }
    let mut reader = reader()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut img = reader.decode().ok()?;
    if small && (w > 464 || h > 288) {
        img = img.thumbnail(464, 288);
    }
    let rgba = img.into_rgba8();
    Bitmap::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
}

mod marks;
enum Picture {
    Loading(Receiver<Option<Bitmap>>),
    Ready(Bitmap),
    Failed,
}
impl Picture {
    fn load(source: Source, small: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(decode(&source, small));
        });
        Self::Loading(rx)
    }
    fn poll(&mut self, ui: &mut Ui<'_>) {
        if let Self::Loading(job) = self {
            match job.try_recv() {
                Ok(Some(bitmap)) => *self = Self::Ready(bitmap),
                Err(TryRecvError::Empty) => ui.request_repaint_after(Duration::from_millis(30)),
                _ => *self = Self::Failed,
            }
        }
    }
}

#[derive(Default)]
pub struct Images {
    result: Option<(Option<PathBuf>, Vec<u8>, String)>,
    thumbnails: VecDeque<(Source, Picture)>,
    viewer: Option<Viewer>,
}

pub struct Inline<'a> {
    pub root: &'a Path,
    pub images: &'a mut Images,
    pub mark: Option<crate::find::Hit>,
}
impl Inline<'_> {
    pub fn thumbnail(&mut self, ui: &mut Ui<'_>, path: &Path, l: Lang, ready: bool) {
        let t = ui.theme();
        let label = format!("{} · {}", l.t("preview_image"), name(path));
        let (w, h) = THUMB;
        // Reserve the final height even before a running read is allowed to open the file.
        ui.row().pl(29).pb(5).h(h + 5.).children(|ui| {
            ui.row()
                .size(w, h)
                .center()
                .rounded(9)
                .overflow_hidden()
                .bg(crate::chrome::panel_fill(t))
                .border(1, t.border)
                .hover(|s| s.border(1, t.ring))
                .children(|ui| {
                    let visible = ui.local_mut("visible", || true, |v| *v);
                    let source = (self.root.join(path), Some(self.root.to_owned()));
                    let state = if ready && visible {
                        self.images.thumbnail(ui, &source)
                    } else {
                        None
                    };
                    ui.row().size(w, h).center().children(|ui| match state {
                        Some(Picture::Ready(b)) => {
                            let (iw, ih) = b.size();
                            let scale = ((w - 6.) / iw as f32).min((h - 6.) / ih as f32).min(1.);
                            ui.image(b)
                                .size((iw as f32 * scale).max(1.), (ih as f32 * scale).max(1.));
                        }
                        Some(Picture::Failed) => {
                            ui.text(l.t("image_missing")).w(202).muted().text_size(12);
                        }
                        _ => {
                            ui.spinner().size(16);
                        }
                    });
                    let r = ui.row().absolute().inset(0).center().children(|ui| {
                        ui.canvas(w, h)
                            .rounded(9)
                            .focusable()
                            .keys(&[Key::Enter, Key::Space])
                            .aria_role(cpui::accesskit::Role::Button)
                            .aria_label(&label)
                            .paint(|_| {})
                    });
                    let rect = r.rect();
                    let on_screen = rect.y <= ui.window_size().1 && rect.y + h >= 0.;
                    if on_screen != visible {
                        ui.local_mut("visible", || true, |v| *v = on_screen);
                        ui.request_repaint();
                    }
                    if matches!(state, Some(Picture::Ready(_))) {
                        if r.hovered() {
                            ui.set_cursor(CursorIcon::ZoomIn);
                        }
                        ui.tooltip(&r, &label);
                        if r.clicked()
                            || ui.key_pressed_on(&r, Key::Enter)
                            || ui.key_pressed_on(&r, Key::Space)
                        {
                            self.images.open(ui, source.0, source.1);
                        }
                    }
                });
        });
    }
}

impl Images {
    fn thumbnail(&mut self, ui: &mut Ui<'_>, source: &Source) -> Option<&Picture> {
        // One outstanding thumbnail decode even if a tool group contains many files.
        if let Some((_, picture)) = self.thumbnails.front_mut() {
            picture.poll(ui);
        }
        if let Some(index) = self.thumbnails.iter().position(|(key, _)| key == source) {
            return Some(&self.thumbnails[index].1);
        }
        if matches!(self.thumbnails.front(), Some((_, Picture::Loading(_)))) {
            return None;
        }
        self.thumbnails.truncate(31);
        self.thumbnails
            .push_front((source.clone(), Picture::load(source.clone(), true)));
        ui.request_repaint();
        None
    }
    pub fn open(&mut self, ui: &mut Ui<'_>, path: PathBuf, root: Option<PathBuf>) {
        self.viewer = Some(Viewer {
            marks: Default::default(),
            title: name(&path),
            picture: Picture::load((path, root), false),
            zoom: None,
            pan: (0., 0.),
            drag: None,
        });
        ui.open_dialog(DIALOG);
    }
    pub(crate) fn annotate(&mut self, ui: &mut Ui<'_>, path: PathBuf) {
        self.open(ui, path.clone(), None);
        if let Some(view) = &mut self.viewer {
            view.marks.active = true;
            view.marks.source = Some(path);
        }
    }
    pub fn dialog(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let Some(view) = self.viewer.as_mut() else {
            return;
        };
        let (w, h) = ui.window_size();
        let (w, h) = ((w - 72.).max(300.), (h - 94.).max(220.));
        view.picture.poll(ui);
        crate::preferences::panel(ui, DIALOG, w, h, |ui| view.draw(ui, l, w - 2., h - 2.));
        if let Some((bytes, body)) = view.marks.result.take() {
            self.result = Some((view.marks.source.take(), bytes, body));
        }
        if !ui.is_dialog_open(DIALOG) {
            self.viewer = None;
        }
    }
}

struct Viewer {
    marks: marks::Editor,
    title: String,
    picture: Picture,
    zoom: Option<f32>,
    pan: (f32, f32),
    drag: Option<(f32, f32)>,
}
impl Viewer {
    fn draw(&mut self, ui: &mut Ui<'_>, l: Lang, width: f32, height: f32) {
        let t = ui.theme();
        let (w, h) = (width, height - if self.marks.active { 145. } else { 89. });
        let ready = if let Picture::Ready(b) = &self.picture {
            Some(b.clone())
        } else {
            None
        };
        let (iw, ih) = ready.as_ref().map_or((1, 1), Bitmap::size);
        let (iw, ih) = (iw as f32, ih as f32);
        let fit = ((w - 24.) / iw).min((h - 24.) / ih).min(1.);
        let scale = self.zoom.unwrap_or(fit);
        let mut next = self.zoom;
        ui.row()
            .w_fill()
            .h(52)
            .items_center()
            .gap(6)
            .px(14)
            .children(|ui| {
                ui.text(&self.title).font_semibold().w_fill().truncate();
                if ready.is_some() {
                    if icon(ui, I::Edit, l.t("desk_annotate")) {
                        self.marks.active = !self.marks.active;
                    }
                    ui.text(format!("{iw} × {ih}")).text_size(12).muted();
                    if icon(ui, I::Minus, l.t("zoom_out")) {
                        next = Some(scale / 1.25);
                    }
                    if ui
                        .button(format!("{:.0}%", scale * 100.))
                        .w(70)
                        .ghost()
                        .tooltip(l.t("image_actual"))
                        .clicked()
                    {
                        next = Some(1.);
                    }
                    if icon(ui, I::Plus, l.t("zoom_in")) {
                        next = Some(scale * 1.25);
                    }
                    if ui.button(l.t("fit_image")).ghost().clicked() {
                        next = None;
                    }
                }
                if icon(ui, I::Close, l.t("close")) {
                    ui.close_dialog(DIALOG);
                }
            });
        line(ui);
        ui.column()
            .size(w, h)
            .center()
            .overflow_hidden()
            .bg(crate::chrome::panel_fill(t))
            .children(|ui| {
                let Some(b) = &ready else {
                    let key = if matches!(self.picture, Picture::Failed) {
                        "image_missing"
                    } else {
                        "image_loading"
                    };
                    ui.text(l.t(key)).muted();
                    return;
                };
                let (dw, dh) = (iw * scale, ih * scale);
                let (dx, dy) = (((dw - w) / 2.).max(0.), ((dh - h) / 2.).max(0.));
                self.pan = (self.pan.0.clamp(-dx, dx), self.pan.1.clamp(-dy, dy));
                ui.row()
                    .absolute()
                    .left((w - dw) / 2. + self.pan.0)
                    .top((h - dh) / 2. + self.pan.1)
                    .size(dw, dh)
                    .children(|ui| {
                        ui.image(self.marks.image(b)).size(dw, dh).alt(&self.title);
                    });
                let area = ui.canvas(w, h).paint(|_| {});
                if self.marks.active {
                    self.marks.stroke(
                        ui,
                        &area,
                        ((w - dw) / 2. + self.pan.0, (h - dh) / 2. + self.pan.1),
                        scale,
                        b,
                    );
                    return;
                }
                let pointer = ui.pointer();
                let mut focus = (0., 0.);
                if area.hovered() || area.pressed() {
                    ui.set_cursor(if area.pressed() {
                        CursorIcon::Grabbing
                    } else if scale > fit {
                        CursorIcon::Grab
                    } else {
                        CursorIcon::ZoomIn
                    });
                    if area.double_clicked() {
                        next = if self.zoom.is_some() { None } else { Some(1.) };
                    }
                    let scroll = ui.input().scroll;
                    if scroll != 0. {
                        next = Some(scale * (-scroll / 240.).clamp(-0.6, 0.6).exp());
                        if let Some((x, y)) = pointer {
                            let rect = area.rect();
                            focus = (x - rect.x - w / 2., y - rect.y - h / 2.);
                        }
                    }
                }
                if area.pressed() {
                    if let (Some((x, y)), Some((a, b))) = (pointer, self.drag) {
                        self.pan.0 += x - a;
                        self.pan.1 += y - b;
                        ui.request_repaint();
                    }
                    self.drag = pointer;
                } else {
                    self.drag = None;
                }
                next = next.map(|z| z.clamp(fit.min(0.1), 8.));
                let zoom = next.unwrap_or(fit);
                if next != self.zoom {
                    let ratio = zoom / scale;
                    self.pan = (
                        focus.0 + (self.pan.0 - focus.0) * ratio,
                        focus.1 + (self.pan.1 - focus.1) * ratio,
                    );
                    self.zoom = next;
                    ui.request_repaint();
                }
            });
        if self.marks.active
            && let Some(base) = &ready
        {
            self.marks.controls(ui, l, base);
            return;
        }
        ui.row().w_fill().h(36).center().children(|ui| {
            ui.text(l.t("image_controls")).muted().text_size(12);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Deck,
        activity::{Status, Tool},
        tests::{click_control, click_named, preview},
    };
    use cpui::{Context, Offscreen};

    #[test]
    fn tool_previews_require_local_images_in_the_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let outside = tmp.path().join("outside.png");
        fs::copy("assets/deckiyo.png", &outside).unwrap();
        assert!(decode(&(root.join("../outside.png"), Some(root.clone())), true).is_none());
        assert!(decode(&(outside.clone(), Some(root.clone())), true).is_none());
        assert!(decode(&(outside, None), false).is_some());
        let bad = root.join("corrupt.jpg");
        fs::write(&bad, b"not an image").unwrap();
        assert!(decode(&(bad, Some(root.clone())), false).is_none());
        for ext in ["jpg", "png", "webp", "gif", "bmp"] {
            let path = root.join(format!("test.{ext}"));
            image::RgbImage::new(600, 300).save(&path).unwrap();
            let source = (path, Some(root.clone()));
            assert_eq!(decode(&source, true).unwrap().size(), (464, 232));
            assert_eq!(decode(&source, false).unwrap().size(), (600, 300));
        }
    }

    #[test]
    fn read_tool_opens_zoomable_image_and_preserves_details() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("PilotDeck");
        fs::create_dir(&project).unwrap();
        let root = project.as_path();
        let file = "界面  预览.png";
        fs::copy("docs/screenshots/home-zh.png", root.join(file)).unwrap();
        let mut app = Deck::new();
        app.data.lang = Lang::Zh;
        app.version = "0.10.5".into();
        app.data.cwd = root.into();
        let mut turn = crate::state::Turn {
            prompt: "检查界面截图，确认首页布局。".into(),
            model: "deepseek-flash".into(),
            ..Default::default()
        };
        for (id, status) in [("one", Status::Success), ("two", Status::Denied)] {
            let mut tool = Tool::start(
                id.into(),
                "read".into(),
                serde_json::json!({"path":if id=="one"{file}else{"other.png"}}),
            );
            tool.status = status;
            turn.activity.append(tool);
        }
        turn.activity.parts[0].open = true;
        turn.activity.process_open = true;
        turn.activity.text(&mut turn.answer, "已检查首页截图。");
        app.data.chats.push(crate::state::Chat {
            local_pin: false,
            live: Default::default(),
            stamp: 1,
            provider: String::new(),
            agent: Default::default(),
            external: false,
            title: "检查界面截图".into(),
            session: None,
            cwd: root.into(),
            turns: vec![turn],
        });
        app.selected = Some(0);
        let mut t = crate::theme(false);
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        let wait = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, full: bool| {
            let start = std::time::Instant::now();
            loop {
                ctx.frame(canvas, app);
                let state = if full {
                    app.images.viewer.as_ref().map(|v| &v.picture)
                } else {
                    app.images.thumbnails.front().map(|(_, p)| p)
                };
                if matches!(state, Some(Picture::Ready(_))) {
                    break;
                }
                assert!(
                    !matches!(state, Some(Picture::Failed))
                        && start.elapsed() < Duration::from_secs(5)
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            for _ in 0..5 {
                ctx.frame(canvas, app);
            }
        };
        let anchor = |ctx: &mut Context| {
            let tree = ctx.accessibility();
            tree.nodes
                .iter()
                .find_map(|(_, node)| {
                    if node.value() == Some("已检查首页截图。")
                        || node.label() == Some("已检查首页截图。")
                    {
                        node.bounds().map(|r| r.y0)
                    } else {
                        None
                    }
                })
                .expect("answer visible")
        };
        app.data.chats[0].turns[0].activity.tools[0].status = Status::Running;
        for _ in 0..7 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.images.thumbnails.is_empty());
        let before = anchor(&mut ctx);
        app.data.chats[0].turns[0].activity.tools[0].status = Status::Success;
        wait(&mut ctx, &mut canvas, &mut app, false);
        assert!(
            (before - anchor(&mut ctx)).abs() <= 1.,
            "the answer shifted when the image loaded"
        );
        assert_eq!(app.images.thumbnails.len(), 1);
        preview(&canvas, "imageinline");
        click_named(
            &mut ctx,
            &mut canvas,
            &mut app,
            &format!("{} · {file}", Lang::Zh.t("preview_image")),
        );
        assert!(app.images.viewer.is_some());
        wait(&mut ctx, &mut canvas, &mut app, true);
        preview(&canvas, "imageviewer");
        click_control(&mut ctx, &mut canvas, &mut app, "zoom_in");
        assert!(app.images.viewer.as_ref().unwrap().zoom.is_some());
        ctx.input.pointer = Some((580., 380.));
        ctx.input.scroll = -100.;
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.images.viewer.as_ref().unwrap().zoom.unwrap() > 1.);
        preview(&canvas, "imagezoom");
        let before = app.images.viewer.as_ref().unwrap().pan;
        for step in 0..4 {
            ctx.input.pointer = Some((580. + 20. * step as f32, 380.));
            ctx.input.down = step < 3;
            ctx.input.pressed = step == 0;
            ctx.input.released = step == 3;
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.images.viewer.as_ref().unwrap().pan.0 > before.0);
        click_control(&mut ctx, &mut canvas, &mut app, "fit_image");
        assert!(app.images.viewer.as_ref().unwrap().zoom.is_none());
        click_control(&mut ctx, &mut canvas, &mut app, "close");
        assert!(app.images.viewer.is_none());
        assert!(!app.data.chats[0].turns[0].activity.tools[0].open);
    }
}
