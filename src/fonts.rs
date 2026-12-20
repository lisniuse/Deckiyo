//! Font families are loaded once by CPUI at startup. Size changes use live themes.
use super::*;
use cpui::{Bitmap, FontKind, FontSet, FontSpec, FontStack};
use serde::{Deserialize, Serialize};
use std::{
    sync::mpsc::{self, Receiver},
    thread,
};

pub const CHAT: FontKind = FontKind::Custom(0);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Face {
    family: String,
    size: Option<u8>,
}
impl Face {
    fn specs(&self) -> Vec<FontSpec> {
        if self.family.trim().is_empty() {
            Vec::new()
        } else {
            vec![FontSpec::Name(self.family.clone())]
        }
    }
    fn pixels(&self, index: usize) -> u8 {
        self.size
            .unwrap_or_else(|| {
                if index == 2 {
                    13
                } else {
                    Theme::light().font_size as u8
                }
            })
            .clamp(10, if index == 0 { 18 } else { 30 })
    }
}
#[derive(Default, Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Fonts {
    interface: Face,
    chat: Face,
    code: Face,
}
#[derive(Clone, Copy)]
pub struct ChatStyle {
    pub lang: Lang,
    pub size: f32,
    pub code: f32,
}
impl Fonts {
    pub fn set(&self) -> FontSet {
        let mut fonts = FontSet::default();
        fonts.ui = self.interface.specs();
        fonts.mono = self.code.specs();
        let mut chat = self.chat.specs();
        if chat.is_empty() && !fonts.ui.is_empty() {
            chat.push(FontSpec::Generic(cpui::GenericFamily::SystemUi));
        }
        fonts.add(FontStack::proportional(chat));
        fonts
    }
    pub fn chat(&self, lang: Lang) -> ChatStyle {
        ChatStyle {
            lang,
            size: self.chat.pixels(1).into(),
            code: self.code.pixels(2).into(),
        }
    }
    pub fn theme(&self, store: &state::Store, dark: bool) -> Theme {
        let skin = chrome::chosen(store, dark).skin();
        if self.interface.size.is_some() {
            skin.with_font_size(self.interface.pixels(0) as f32)
        } else {
            skin
        }
    }
}

#[derive(Default)]
pub(crate) struct Picker {
    loading: Option<Receiver<Vec<String>>>,
    families: Option<Vec<String>>,
    sample: Option<Bitmap>,
    sampling: Option<Receiver<Option<Bitmap>>>,
    previous: Option<(Fonts, bool, Lang)>,
}

struct Sample(Fonts, Lang);
impl App for Sample {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column()
            .fill()
            .items_start()
            .justify_center()
            .gap(5)
            .children(|ui| {
                for (kind, label, size) in [
                    (
                        FontKind::Ui,
                        self.1.t("font_ui"),
                        self.0.interface.pixels(0),
                    ),
                    (CHAT, self.1.t("font_sample"), self.0.chat.pixels(1)),
                    (FontKind::Mono, "let speed = 98.5;", self.0.code.pixels(2)),
                ] {
                    ui.text(label)
                        .font(kind)
                        .text_size(size as f32)
                        .w_fill()
                        .truncate();
                }
            });
    }
}
fn preview(fonts: Fonts, l: Lang, mut theme: Theme) -> Option<Bitmap> {
    let mut target = cpui::Offscreen::with_fonts(338., 122., 1., &fonts.set()).ok()?;
    theme.motion = 0.;
    let mut ctx = cpui::Context::new(theme);
    let mut app = Sample(fonts, l);
    for _ in 0..2 {
        ctx.frame(&mut target, &mut app);
    }
    let pixels = target
        .snapshot()
        .pixels
        .iter()
        .flat_map(|p| {
            let [b, g, r, _] = p.to_le_bytes();
            [r, g, b, 255]
        })
        .collect::<Vec<_>>();
    Bitmap::from_rgba(338, 122, pixels)
}
impl Picker {
    fn poll(&mut self, ui: &mut Ui<'_>, fonts: &Fonts, l: Lang) {
        if let Some(rx) = &self.loading
            && let Ok(families) = rx.try_recv()
        {
            self.families = Some(families);
            self.loading = None;
        }
        if self.families.is_none() && self.loading.is_none() {
            let wake = ui.waker();
            let (tx, rx) = mpsc::channel();
            self.loading = Some(rx);
            thread::spawn(move || {
                let list = cpui_render::installed_fonts()
                    .iter()
                    .map(|f| f.name.clone())
                    .collect();
                let _ = tx.send(list);
                wake.wake();
            });
        }
        if let Some(rx) = &self.sampling
            && let Ok(bitmap) = rx.try_recv()
        {
            self.sample = bitmap;
            self.sampling = None;
        }
        let theme = ui.theme();
        let key = (fonts.clone(), theme.is_dark(), l);
        if self.sampling.is_none() && self.previous.as_ref() != Some(&key) {
            let wake = ui.waker();
            let (tx, rx) = mpsc::channel();
            self.sampling = Some(rx);
            self.previous = Some(key);
            let fonts = fonts.clone();
            thread::spawn(move || {
                let _ = tx.send(preview(fonts, l, theme));
                wake.wake();
            });
        }
    }
    pub fn draw(&mut self, ui: &mut Ui<'_>, fonts: &mut Fonts, l: Lang) -> bool {
        let before = fonts.clone();
        self.poll(ui, fonts, l);
        let names = self.families.as_deref().unwrap_or_default();
        let mut choices = Vec::with_capacity(names.len() + 1);
        choices.push(("", l.t("font_default")));
        choices.extend(names.iter().map(|name| (name.as_str(), name.as_str())));
        for (i, (key, face)) in [
            ("font_ui", &mut fonts.interface),
            ("font_chat", &mut fonts.chat),
            ("font_code", &mut fonts.code),
        ]
        .into_iter()
        .enumerate()
        {
            let label = l.t(key);
            ui.key(key, |ui| {
                if i > 0 {
                    line(ui);
                }
                ui.row().w_fill().h(48).gap(7).children(|ui| {
                    ui.text(label).w(94).font_medium().truncate();
                    let mut selected = face.family.as_str();
                    if ui
                        .combobox(&mut selected, &choices)
                        .w_fill()
                        .aria_label(label)
                        .placeholder(if self.families.is_some() {
                            face.family.as_str()
                        } else {
                            l.t("font_loading")
                        })
                        .changed()
                    {
                        face.family = selected.to_string();
                    }
                    let mut size = face.pixels(i);
                    let sizes = (10..=if i == 0 { 18 } else { 30 })
                        .map(|v| (v, format!("{v} px")))
                        .collect::<Vec<_>>();
                    if ui
                        .select(&mut size, &sizes)
                        .w(86)
                        .aria_label(format!("{} · {}", label, l.t("font_size")))
                        .changed()
                    {
                        face.size = Some(size);
                    }
                    if icon(ui, I::RotateCcw, l.t("font_reset")) {
                        *face = Face::default();
                    }
                });
            });
        }
        line(ui);
        ui.row().w_fill().gap(12).py(4).children(|ui| {
            ui.text(l.t("font_preview")).w(82).muted().text_size(12);
            if let Some(bitmap) = &self.sample {
                ui.image(bitmap).size(338, 122);
            } else {
                ui.row().h(122).children(|ui| {
                    ui.spinner().size(16);
                });
            }
        });
        ui.column().w_fill().pb(10).children(|ui| {
            ui.text(l.t("font_note")).w_fill().muted().text_size(12);
        });
        *fonts != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fonts_are_independent_and_missing_families_fall_back() {
        let mut store = state::Store::default();
        store.fonts.interface.size = Some(16);
        store.fonts.chat.family = "PilotDeck Missing Family".into();
        store.fonts.chat.size = Some(20);
        store.fonts.code.size = Some(15);
        let f = &store.fonts;
        assert_eq!(f.theme(&store, true).font_size, 16.);
        assert_eq!(f.chat(Lang::En).size, 20.);
        assert_eq!(f.chat(Lang::En).code, 15.);
        let copy: state::Store =
            serde_json::from_slice(&serde_json::to_vec(&store).unwrap()).unwrap();
        assert_eq!(copy.fonts, *f);
        let set = f.set();
        assert_eq!(
            set.stacks[0].fonts,
            vec![FontSpec::Name(f.chat.family.clone())]
        );
        assert!(set.ui.is_empty() && set.mono.is_empty());
        assert!(preview(f.clone(), Lang::En, Theme::light()).is_some());
    }
    #[test]
    fn font_settings_preview_and_reset() {
        let mut app = Deck::new();
        let tmp = tempfile::tempdir().unwrap();
        app.file = Some(tmp.path().to_owned());
        app.data.lang = Lang::Zh;
        app.data.fonts.chat.size = Some(18);
        app.data.fonts.interface.size = Some(15);
        app.data.fonts.code.size = Some(14);
        let mut t = Theme::light();
        t.motion = 0.;
        let mut ctx = cpui::Context::new(t);
        let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(Shortcut::command(','));
        ctx.frame(&mut canvas, &mut app);
        app.prefs.query = "字体".into();
        for _ in 0..18 {
            ctx.frame(&mut canvas, &mut app);
            thread::sleep(Duration::from_millis(8));
        }
        crate::tests::preview(&canvas, "fontpicker");
        crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "font_reset");
        assert_eq!(app.data.fonts.interface.size, None);
        assert_eq!(app.data.fonts.chat.size, Some(18));
        let saved: state::Store = state::read(tmp.path().join("config.json")).unwrap();
        assert_eq!(saved.fonts, app.data.fonts);
    }
}
