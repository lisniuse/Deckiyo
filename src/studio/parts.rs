use super::*;
use crate::{Color, Theme, activity::Status};

pub(crate) fn card(ui: &mut Ui<'_>, body: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .border(1, t.border)
        .bg(crate::chrome::panel_fill(t))
        .rounded(10)
        .px(14)
        .py(11)
        .gap(7)
        .children(body);
}
pub(crate) fn heading(ui: &mut Ui<'_>, title: &str, n: usize) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(title).font_semibold().text_size(14).truncate();
        ui.text(n.to_string()).muted().text_size(12);
    });
}
pub(crate) fn empty(ui: &mut Ui<'_>, kind: I, text: &str) {
    let t = ui.theme();
    ui.row()
        .w_fill()
        .items_center()
        .gap(9)
        .px(12)
        .py(10)
        .rounded(8)
        .bg(crate::chrome::panel_fill(t))
        .children(|ui| {
            ui.icon(kind).size(16).text_color(t.muted_foreground);
            ui.text(text).w_fill().muted().text_size(13);
        });
}
pub(crate) fn good(t: Theme) -> Color {
    crate::c(if t.is_dark() { 0x61ceaa } else { 0x087654 })
}
pub(crate) fn badge(ui: &mut Ui<'_>, kind: I, color: Color, label: &str) {
    ui.row()
        .gap(5)
        .px(7)
        .py(3)
        .items_center()
        .rounded(6)
        .bg(color.alpha(0.10))
        .children(|ui| {
            ui.icon(kind).size(13).text_color(color);
            ui.text(label).text_size(12).font_medium().text_color(color);
        });
}
pub(crate) fn status_key(s: Status) -> &'static str {
    match s {
        Status::Running => "desk_running",
        Status::Success => "desk_done",
        Status::Failed => "desk_failed",
        Status::Denied => "desk_denied",
        Status::Stopped => "desk_stopped",
        Status::Unknown => "desk_unknown",
    }
}
pub(crate) fn status(ui: &mut Ui<'_>, s: Status, l: Lang) {
    let t = ui.theme();
    let (kind, tint) = match s {
        Status::Running => (I::Play, t.ring),
        Status::Success => (I::Check, good(t)),
        Status::Failed => (I::Error, t.danger),
        Status::Denied => (I::Lock, t.danger),
        Status::Stopped => (I::Stop, t.muted_foreground),
        Status::Unknown => (I::Info, t.muted_foreground),
    };
    badge(ui, kind, tint, l.t(status_key(s)));
}
pub(crate) fn plan(ui: &mut Ui<'_>, steps: &[(String, u8)]) {
    let t = ui.theme();
    for (name, n) in steps {
        let (kind, tint) = match n {
            2 => (I::Check, good(t)),
            1 => (I::Play, t.ring),
            _ => (I::Clock, t.muted_foreground),
        };
        ui.row().items_center().w_fill().gap(8).children(|ui| {
            ui.icon(kind).size(14).text_color(tint);
            ui.text(name).text_size(13).w_fill().text_color(if *n == 1 {
                t.foreground
            } else {
                t.muted_foreground
            });
        });
    }
}
pub(crate) fn tabs(ui: &mut Ui<'_>, l: Lang, keys: &[&'static str], active: &mut usize) {
    ui.row().gap(4).items_center().children(|ui| {
        for (i, key) in keys.iter().enumerate() {
            let b = ui.button(l.t(key)).small();
            if (if *active == i { b.primary() } else { b.ghost() }).clicked() {
                *active = i
            }
        }
    });
}
