use super::*;
use image::{ImageEncoder, Rgba, RgbaImage};
pub(super) struct Mark {
    a: (u32, u32),
    b: (u32, u32),
    note: String,
}
#[derive(Default)]
pub(super) struct Editor {
    pub active: bool,
    marks: Vec<Mark>,
    selected: usize,
    start: Option<(u32, u32)>,
    preview: Option<Bitmap>,
    pub source: Option<PathBuf>,
    pub result: Option<(Vec<u8>, String)>,
}
fn draw(bitmap: &Bitmap, marks: &[Mark]) -> Option<Bitmap> {
    let (w, h) = bitmap.size();
    let mut img = RgbaImage::from_raw(w, h, bitmap.rgba().to_vec())?;
    let red = Rgba([223, 51, 48, 255]);
    let white = Rgba([255, 255, 255, 255]);
    let scale = (w.max(h) / 320).clamp(3, 16) as i32;
    let radius = 6 * scale;
    const DIGITS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 1, 1, 1],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    let mut pixel = |x: i32, y: i32, col| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            img.put_pixel(x as u32, y as u32, col)
        }
    };
    for (i, m) in marks.iter().enumerate() {
        let x = m.a.0.min(m.b.0) as i32;
        let y = m.a.1.min(m.b.1) as i32;
        let u = m.a.0.max(m.b.0) as i32;
        let v = m.a.1.max(m.b.1) as i32;
        if u - x > 3 && v - y > 3 {
            for d in 0..scale + 1 {
                for col in x..=u {
                    pixel(col, y + d, red);
                    pixel(col, v - d, red);
                }
                for row in y..=v {
                    pixel(x + d, row, red);
                    pixel(u - d, row, red);
                }
            }
        }
        let x = x.max(radius + 1).min(w as i32 - radius - 2);
        let y = y.max(radius + 1).min(h as i32 - radius - 2);
        for a in -radius - 1..=radius + 1 {
            for b in -radius - 1..=radius + 1 {
                let dist = a * a + b * b;
                if dist <= (radius + 1).pow(2) {
                    pixel(
                        x + a,
                        y + b,
                        if dist <= radius.pow(2) { red } else { white },
                    );
                }
            }
        }
        let s = (i + 1).to_string();
        for (j, c) in s.bytes().enumerate() {
            for row in 0..5 * scale {
                for col in 0..3 * scale {
                    if DIGITS[(c - b'0') as usize][(row / scale) as usize] & (4 >> (col / scale))
                        != 0
                    {
                        pixel(
                            x + col + 4 * j as i32 * scale - (4 * s.len() as i32 - 1) * scale / 2,
                            y + row - 5 * scale / 2,
                            white,
                        );
                    }
                }
            }
        }
    }
    Bitmap::from_rgba(w, h, img.into_raw())
}
impl Editor {
    pub fn image<'a>(&'a self, base: &'a Bitmap) -> &'a Bitmap {
        self.preview.as_ref().unwrap_or(base)
    }
    pub fn stroke(
        &mut self,
        ui: &mut Ui<'_>,
        area: &cpui::Response,
        origin: (f32, f32),
        scale: f32,
        base: &Bitmap,
    ) {
        let Some((px, py)) = ui.pointer() else {
            self.start = None;
            return;
        };
        let r = area.rect();
        let (w, h) = base.size();
        let x = (px - r.x - origin.0) / scale;
        let y = (py - r.y - origin.1) / scale;
        let xy = ((x as u32).min(w - 1), (y as u32).min(h - 1));
        if ui.input().pressed
            && area.hovered()
            && (0.0..w as f32).contains(&x)
            && (0.0..h as f32).contains(&y)
        {
            self.start = Some(xy);
        }
        if let Some(start) = self.start {
            let a = origin.0 + start.0.min(xy.0) as f32 * scale;
            let b = origin.1 + start.1.min(xy.1) as f32 * scale;
            ui.row()
                .absolute()
                .left(a)
                .top(b)
                .size(
                    (start.0.abs_diff(xy.0) as f32 * scale).max(3.),
                    (start.1.abs_diff(xy.1) as f32 * scale).max(3.),
                )
                .border(2, crate::c(0xdf3330));
            if ui.input().released {
                self.start = None;
                if self.marks.len() < 50 {
                    self.selected = self.marks.len();
                    self.marks.push(Mark {
                        a: start,
                        b: xy,
                        note: String::new(),
                    });
                    self.preview = draw(base, &self.marks);
                    ui.request_repaint();
                }
            }
        }
    }
    pub fn controls(&mut self, ui: &mut Ui<'_>, l: Lang, base: &Bitmap) {
        ui.column().w_fill().h(92).gap(7).p(9).children(|ui| {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(l.t("desk_mark_help"))
                    .w_fill()
                    .truncate()
                    .text_size(12)
                    .muted();
                if icon(ui, I::RotateCcw, l.t("desk_undo")) {
                    self.marks.pop();
                    self.selected = self.marks.len().saturating_sub(1);
                    self.preview = draw(base, &self.marks);
                }
                if ui
                    .button(l.t("desk_apply_marks"))
                    .primary()
                    .disabled(self.marks.is_empty())
                    .clicked()
                {
                    let mut bytes = vec![];
                    let b = self.image(base);
                    let (w, h) = b.size();
                    if image::codecs::png::PngEncoder::new(&mut bytes)
                        .write_image(b.rgba(), w, h, image::ExtendedColorType::Rgba8)
                        .is_ok()
                        && bytes.len() as u64 <= IMAGE_LIMIT
                    {
                        let mut text = l.t("desk_marks").to_owned();
                        for (i, m) in self.marks.iter().enumerate() {
                            text.push_str(&format!("\n{}. {}", i + 1, m.note));
                        }
                        self.result = Some((bytes, text));
                        ui.close_dialog(DIALOG);
                    } else {
                        ui.toast(l.t("image_limit"));
                    }
                }
            });
            if !self.marks.is_empty() {
                ui.row().w_fill().gap(6).children(|ui| {
                    if icon(ui, I::ChevronUp, l.t("desk_up")) {
                        self.selected = self.selected.saturating_sub(1);
                    }
                    ui.text(format!("{}/{}", self.selected + 1, self.marks.len()));
                    if icon(ui, I::ChevronDown, l.t("desk_down")) {
                        self.selected = (self.selected + 1).min(self.marks.len() - 1);
                    }
                    ui.text_input(&mut self.marks[self.selected].note)
                        .w_fill()
                        .placeholder(l.t("desk_caption"))
                        .response();
                });
            }
        });
    }
}
impl crate::Deck {
    pub(crate) fn marked_attachment(&mut self) {
        let Some((path, bytes, body)) = self.images.result.take() else {
            return;
        };
        let l = self.data.lang;
        let Some(item) = cpui::ClipboardImage::from_png(bytes).and_then(|img| {
            crate::attachments::Attachment::screenshot(&mut self.uploads, img, l).ok()
        }) else {
            self.notice = l.t("attachment_failed").into();
            return;
        };
        if let Some(old) = self
            .files
            .iter_mut()
            .find(|f| Some(f.source()) == path.as_deref())
        {
            *old = item;
        } else {
            self.files.push(item);
        }
        self.append_draft(&body);
    }
}

#[test]
fn annotation_draws_pixels_on_a_copy() {
    let b = Bitmap::from_rgba(100, 80, vec![255; 100 * 80 * 4]).unwrap();
    let copy = draw(
        &b,
        &[Mark {
            a: (20, 20),
            b: (65, 50),
            note: "a".into(),
        }],
    )
    .unwrap();
    let idx = 4 * (100 * 50 + 55);
    assert_eq!(&copy.rgba()[idx..idx + 4], &[223, 51, 48, 255]);
    assert!(b.rgba().iter().all(|v| *v == 255));
}
