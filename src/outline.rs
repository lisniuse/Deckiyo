//! Navigate the virtual conversation by turn index, including unmeasured rows.
use crate::{Lang, Response, Ui, hit, state::Turn};
use cpui::{Align, Place, Rect, Scrollbar, Side};

const STEP: f32 = 10.;
const WIDTH: f32 = 30.;

fn snippet(text: &str, limit: usize) -> String {
    let flat = text.chars().take(limit + 1).collect::<String>();
    let clipped = flat.chars().count() > limit;
    let mut line = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if clipped {
        line.push('…');
    }
    line
}

fn preview(
    ui: &mut Ui<'_>,
    marker: &Response,
    turn: &Turn,
    index: usize,
    count: usize,
    l: Lang,
    busy: bool,
) {
    let t = ui.theme();
    let place = Place::Anchored {
        anchor: marker.rect(),
        side: Side::Right,
        align: Align::Center,
    };
    let text = if !turn.answer.trim().is_empty() {
        &turn.answer
    } else if !turn.error.is_empty() {
        &turn.error
    } else if busy {
        l.t("working")
    } else {
        l.t("no_reply")
    };
    ui.overlay_for(marker, place)
        .w(324)
        .p(12)
        .gap(6)
        .rounded(12)
        .bg(t.surface)
        .border(1, t.border)
        .shadow(16, 5, t.shadow)
        .children(|ui| {
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text(snippet(&turn.prompt, 120))
                    .w_fill()
                    .truncate()
                    .font_semibold()
                    .text_size(13);
                ui.text(format!("{} / {count}", index + 1))
                    .text_size(11)
                    .muted();
            });
            ui.text(snippet(text, 360))
                .w_fill()
                .text_size(13)
                .line_height(20)
                .line_clamp(3);
        });
}

pub fn draw(ui: &mut Ui<'_>, area: &Response, turns: &[Turn], l: Lang, busy: bool) {
    let (Some(view), Some(metrics)) = (ui.scroll_viewport(area), ui.scroll_metrics(area)) else {
        return;
    };
    if view.h < 52. {
        return;
    }
    let count = turns.len();
    let bottom = metrics.offset >= metrics.max_offset() - 1.;
    if !bottom {
        ui.key("jump-latest", |ui| {
            let mut t = ui.theme();
            let size = 36.;
            t.control_height = size;
            t.radius = size * 0.5;
            ui.column()
                .absolute()
                .left((view.w - size) * 0.5)
                .top(view.h - size - 12.)
                .size(size, size)
                .rounded(t.radius)
                .bg(t.surface)
                .shadow(10, 3, t.shadow)
                .children(|ui| {
                    ui.with_theme(t, |ui| {
                        if ui
                            .button(l.t("jump_latest"))
                            .icon(crate::I::ArrowDown)
                            .icon_only()
                            .outline()
                            .tooltip(l.t("jump_latest"))
                            .clicked()
                        {
                            ui.scroll_to_end(area);
                            ui.request_repaint();
                        }
                    });
                });
        });
    }
    if count < 2 {
        return;
    }
    // Several of the last rows may share the same clamped position.
    let selected = ui.local_mut(
        "jump",
        || None::<usize>,
        |last| {
            if !bottom {
                *last = None;
            }
            *last
        },
    );
    let active = if bottom {
        selected.unwrap_or(count - 1)
    } else {
        ui.top_row(area).0.min(count - 1)
    };
    let previous = ui.local_mut(
        "active",
        || usize::MAX,
        |prev| std::mem::replace(prev, active),
    );
    let height = (view.h - 32.).min(count as f32 * STEP);
    let mut jump = None;
    let mut hover = None;
    ui.column()
        .absolute()
        .left(6)
        .top(16)
        .w(WIDTH)
        .h(height)
        .children(|ui| {
            let rail = ui
                .list(count)
                .row_height(STEP)
                .fill()
                .scrollbar(Scrollbar::Never)
                .show(|ui, i| {
                    let marker = ui
                        .canvas(WIDTH, STEP)
                        .aria_label(l.t("jump_turn").replace("{n}", &(i + 1).to_string()))
                        .paint(|p| {
                            let t = p.theme();
                            let (width, color) = if p.response().hovered() {
                                (23., t.foreground)
                            } else if i == active {
                                (14., t.foreground)
                            } else {
                                (6., t.muted_foreground.alpha(0.48))
                            };
                            p.rect(Rect::new(4., 4., width, 2.), color);
                        });
                    if hit(ui, marker) {
                        jump = Some(i);
                    }
                    if marker.hovered() {
                        hover = Some((i, marker));
                    }
                });
            if previous != active && height < count as f32 * STEP {
                ui.scroll_to_row(&rail, active);
            }
        });
    if let Some(i) = jump {
        ui.set_top_row(area, i, 0.);
        ui.local_mut("jump", || None::<usize>, |last| *last = Some(i));
        ui.request_repaint();
    } else if let Some((i, marker)) = hover {
        preview(ui, &marker, &turns[i], i, count, l, busy && i + 1 == count);
    }
}
