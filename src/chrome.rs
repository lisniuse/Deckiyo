use super::*;
use serde::Deserialize;
use state::Store;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub struct Palette {
    pub id: String,
    name: [String; 2],
    dark: bool,
    tinted_tab: bool,
    frame: u32,
    card: u32,
    popup: u32,
    text: u32,
    text_muted: u32,
    text_dim: u32,
    accent: u32,
    accent_fill: u32,
    selection: u32,
    error: u32,
    warning: u32,
    gutter: [u32; 2],
    git: [u32; 5],
    pub(crate) syntax: [u32; 10],
}
pub static THEMES: LazyLock<Vec<Palette>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../locales/themes.json")).expect("embedded themes")
});
impl Palette {
    pub fn name(&self, l: Lang) -> &str {
        self.name[usize::from(l == Lang::En)].as_str()
    }
    pub fn skin(&self) -> Theme {
        let mut t = if self.dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        let ink = c(if self.dark { 0xffffff } else { 0 });
        t.background = c(self.card);
        t.surface = c(self.popup);
        t.foreground = c(self.text);
        t.muted_foreground = c(self.text_muted);
        t.accent = c(self.accent_fill);
        t.ring = c(self.accent);
        t.accent_foreground = c(0xffffff);
        t.accent_hover = t.accent.mix(ink, 0.095);
        t.accent_active = t.accent.mix(c(0), 0.17);
        // CPUI draws menu indicators on the popup surface, including text edit menus.
        t.muted = if self.dark {
            t.surface.mix(ink, 0.145).mix(t.ring, 0.07)
        } else {
            t.background.mix(ink, 0.045)
        };
        t.secondary = t.background.mix(ink, if self.dark { 0.085 } else { 0.05 });
        t.secondary_foreground = t.foreground;
        t.border = t.background.mix(ink, if self.dark { 0.07 } else { 0.09 });
        t.border_strong = t.background.mix(ink, if self.dark { 0.16 } else { 0.14 });
        t.selection = c(self.selection);
        t.scrim = c(0).alpha(if self.dark { 0.5 } else { 0.3 });
        t.shadow = c(0).alpha(if self.dark { 0.5 } else { 0.14 });
        t.success = c(self.git[1]);
        t.warning = c(self.warning);
        t.danger = c(self.error);
        t.danger_foreground = c(if self.dark { 0x121315 } else { 0xffffff });
        t.danger_hover = t.danger.mix(ink, 0.1);
        t.danger_active = t.danger.mix(c(0), 0.15);
        t.radius = 6.;
        t.radius_lg = 10.;
        t
    }
}
pub fn chosen(s: &Store, dark: bool) -> &'static Palette {
    let id = if dark { &s.night_theme } else { &s.day_theme };
    let alt = if dark { s.night_alt } else { s.day_alt };
    THEMES
        .iter()
        .find(|p| p.id == *id && p.dark == dark)
        .unwrap_or_else(|| &THEMES[usize::from(dark) * 8 + usize::from(alt)])
}
// Static panels retain their subtle fill independently of the menu hover color.
pub fn panel_fill(t: Theme) -> Color {
    if t.is_dark() {
        t.background.mix(c(0xffffff), 0.05)
    } else {
        t.muted
    }
}

pub fn selected(t: Theme) -> Color {
    t.background
        .mix(t.accent, if t.is_dark() { 0.32 } else { 0.16 })
}
pub fn frame(s: &Store) -> Color {
    c(chosen(s, s.dark).frame)
}
pub fn migrate(s: &mut Store) {
    s.night_theme = chosen(s, true).id.clone();
    s.day_theme = chosen(s, false).id.clone();
}
fn miniature(ui: &mut Ui<'_>, p: &Palette) {
    ui.column()
        .w_fill()
        .p(4)
        .gap(3)
        .rounded(5)
        .bg(c(p.frame))
        .children(|ui| {
            ui.row().gap(3).w_fill().children(|ui| {
                ui.row().size(7, 5).rounded(2).bg(c(p.accent_fill));
                ui.row().size(21, 5).rounded(2).bg(if p.tinted_tab {
                    c(p.card).mix(c(p.accent_fill), if p.dark { 0.24 } else { 0.1 })
                } else {
                    c(p.popup)
                });
                ui.spacer();
                ui.row().size(5, 2).rounded(1).bg(c(p.text_dim));
            });
            ui.row().h(35).gap(3).w_fill().children(|ui| {
                ui.column()
                    .w(20)
                    .h_fill()
                    .gap(4)
                    .p(3)
                    .rounded(3)
                    .bg(c(p.card))
                    .children(|ui| {
                        ui.row().size(12, 3).rounded(1).bg(c(p.text_muted));
                        ui.row().size(14, 5).rounded(1).bg(c(p.selection));
                        ui.row().size(10, 2).rounded(1).bg(c(p.gutter[0]));
                    });
                ui.column()
                    .fill()
                    .rounded(3)
                    .gap(4)
                    .p(5)
                    .bg(c(p.card))
                    .children(|ui| {
                        for (i, len) in [(1, 18), (5, 9), (3, 12), (9, 7)] {
                            ui.row().gap(3).children(|ui| {
                                ui.row().size(len, 3).rounded(1).bg(c(p.syntax[i]));
                                ui.row().size(25 - len, 3).rounded(1).bg(c(p.syntax[6]));
                            });
                        }
                    });
            });
        });
}
impl Deck {
    fn choose_theme(&mut self, p: &Palette, ui: &mut Ui<'_>) {
        self.data.dark = p.dark;
        if p.dark {
            self.data.night_theme = p.id.clone();
        } else {
            self.data.day_theme = p.id.clone();
        }
        ui.set_themes(
            self.data.fonts.theme(&self.data, false),
            self.data.fonts.theme(&self.data, true),
        );
        ui.set_appearance(appearance(p.dark));
        self.save_preferences();
        ui.request_repaint();
    }
    pub fn palette(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        for dark in [false, true] {
            let current = chosen(&self.data, dark);
            let t = ui.theme();
            ui.row().w_fill().gap(7).children(|ui| {
                ui.icon(if dark { I::Moon } else { I::Sun })
                    .size(15)
                    .text_color(t.muted_foreground);
                ui.text(l.t(if dark { "dark" } else { "light" }))
                    .font_semibold();
                ui.spacer();
                ui.text(current.name(l)).text_size(12).muted();
            });
            for row in THEMES[if dark { 8..16 } else { 0..8 }].chunks(4) {
                ui.row().w_fill().gap(8).children(|ui| {
                    for item in row {
                        let selected = item.id == current.id;
                        let active = selected && dark == self.data.dark;
                        let border = if selected { t.ring } else { t.border };
                        let resp = ui
                            .column()
                            .w_fill()
                            .gap(4)
                            .p(4)
                            .items_center()
                            .rounded(8)
                            .border(if active { 2 } else { 1 }, border)
                            .hover(|x| x.bg(t.muted))
                            .children_with_response(|ui| {
                                miniature(ui, item);
                                ui.text(item.name(l))
                                    .text_size(if l == Lang::En { 11 } else { 12 })
                                    .text_color(if active { t.ring } else { t.foreground })
                                    .truncate();
                            })
                            .1;
                        ui.tooltip(&resp, item.name(l));
                        if hit(ui, resp) {
                            self.choose_theme(item, ui);
                        }
                    }
                });
            }
        }
    }
    pub fn title_style(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        ui.row().w_fill().min_h(40).children(|ui| {
            ui.text(l.t("title_style"));
            ui.spacer();
            if ui
                .select(
                    &mut self.data.system_chrome,
                    &[
                        (false, l.t("title_integrated")),
                        (true, l.t("title_native")),
                    ],
                )
                .w(190)
                .aria_label(l.t("title_style"))
                .changed()
            {
                self.save_preferences();
            }
        });
    }
    pub fn controls(&mut self, ui: &mut Ui<'_>) {
        if self.native_bar || cfg!(target_os = "macos") {
            return;
        }
        let l = self.data.lang;
        let t = ui.theme();
        let max = ui.window_maximized();
        for (i, key) in [
            (I::Minus, "minimize"),
            if max {
                (I::WindowRestore, "restore")
            } else {
                (I::WindowMaximize, "maximize")
            },
            (I::Close, "close"),
        ] {
            let r = ui
                .row()
                .size(28, 28)
                .center()
                .rounded(6)
                .hover(|s| {
                    s.bg(if key == "close" {
                        t.danger
                    } else {
                        t.border_strong
                    })
                })
                .children_with_response(|ui| {
                    ui.icon(i).size(15).text_color(t.foreground);
                })
                .1;
            ui.tooltip(&r, l.t(key));
            if hit(ui, r) {
                match key {
                    "minimize" => ui.minimize_window(),
                    "close" => ui.request_close(),
                    _ => ui.set_window_maximized(!max),
                }
            }
        }
    }
}

const MIN_SIDE: f32 = 210.;
fn side_limit(width: f32) -> f32 {
    (width - 652.).clamp(MIN_SIDE, 480.)
}

impl Deck {
    pub fn sidebar_size(&self, width: f32) -> f32 {
        let preferred = self
            .data
            .sidebar_width
            .map(f32::from)
            .unwrap_or(if width < 1030. { 215. } else { 241. });
        preferred.clamp(MIN_SIDE, side_limit(width))
    }
    pub fn sidebar_handle(&mut self, ui: &mut Ui<'_>, width: f32, side: f32) {
        use cpui::{Key, Rect, Sizing};
        let limit = side_limit(width);
        let label = self.data.lang.t("resize_sidebar");
        ui.column()
            .absolute()
            .left(side - 1.)
            .top(0)
            .bottom(0)
            .w(8)
            .children(|ui| {
                let bar = ui
                    .canvas(8., Sizing::FILL)
                    .keys(&[Key::Left, Key::Right, Key::Home, Key::End])
                    .aria_role(cpui::accesskit::Role::Splitter)
                    .aria_label(label)
                    .aria_range(side.into(), MIN_SIDE.into(), limit.into())
                    .track_pointer()
                    .paint(|p| {
                        let r = p.response();
                        let t = p.theme();
                        if !r.pressed() && !r.hovered() {
                            return;
                        }
                        let color = if r.pressed() {
                            t.ring
                        } else {
                            t.ring.alpha(0.68)
                        };
                        let (w, h) = p.size();
                        let thickness = 2.;
                        p.rounded(
                            Rect::new(
                                ((w - thickness) * 0.5).floor(),
                                6.,
                                thickness,
                                (h - 12.).max(0.),
                            ),
                            1.,
                            color,
                        );
                    });
                if bar.hovered() || bar.pressed() {
                    ui.set_cursor(CursorIcon::ResizeHorizontal);
                }
                let pointer = ui.pointer().map(|(x, _)| x);
                let grab = ui.input().pressed && bar.pressed();
                let drag = ui.local_mut(
                    "sidebar-grab",
                    || None::<f32>,
                    |start| {
                        if grab {
                            *start = pointer.map(|x| x - side);
                        }
                        let before = *start;
                        if !bar.pressed() {
                            *start = None;
                        }
                        before
                    },
                );
                let key_width = if ui.key_pressed_on(&bar, Key::Left) {
                    Some(side - 16.)
                } else if ui.key_pressed_on(&bar, Key::Right) {
                    Some(side + 16.)
                } else if ui.key_pressed_on(&bar, Key::Home) {
                    Some(MIN_SIDE)
                } else if ui.key_pressed_on(&bar, Key::End) {
                    Some(limit)
                } else {
                    None
                };
                if bar.double_clicked() {
                    self.data.sidebar_width = None;
                    self.save_preferences();
                    ui.request_repaint();
                    return;
                }
                let resize = pointer.zip(drag).map(|(x, d)| x - d).or(key_width);
                if let Some(request) = resize {
                    let new = request.round().clamp(MIN_SIDE, limit);
                    if new != side {
                        self.data.sidebar_width = Some(new as u16);
                        ui.request_repaint();
                    }
                }
                if key_width.is_some() || (drag.is_some() && !bar.pressed()) {
                    self.save_preferences();
                }
            });
    }
}
