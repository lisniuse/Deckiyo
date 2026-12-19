//! In-chat navigation. Positions come from the laid-out prompt bubbles, not estimated turn heights.
use crate::{Lang, Response, Ui, hit, state::Turn};
use cpui::{Align, Place, Rect, Scrollbar, Side};

const STEP: f32 = 10.;
const WIDTH: f32 = 30.;
pub const TOP: f32 = 20.;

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

pub fn draw(ui: &mut Ui<'_>, area: &Response, turns: &[Turn], starts: &[f32], l: Lang, busy: bool) {
    if turns.len() < 2 {
        return;
    }
    let (Some(view), Some(metrics)) = (ui.scroll_viewport(area), ui.scroll_metrics(area)) else {
        return;
    };
    if view.h < 52. {
        return;
    }
    let count = turns.len();
    let end = metrics.max_offset();
    let offset = metrics.offset;
    // Several short turns can share the same clamped position at the end.
    let selected = ui.local_mut(
        "jump",
        || None::<(usize, f32)>,
        |last| {
            if last.is_some_and(|(i, at)| i >= count || (at - offset).abs() > 1.) {
                *last = None;
            }
            last.map(|(i, _)| i)
        },
    );
    let active = selected.unwrap_or_else(|| {
        if offset >= end - 1. {
            count - 1
        } else {
            starts
                .partition_point(|&y| y <= view.y + TOP + 32.)
                .saturating_sub(1)
        }
    });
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
            let (_, rail) = ui
                .scroll()
                .fill()
                .scrollbar(Scrollbar::Never)
                .gap(0)
                .children_with_response(|ui| {
                    for i in 0..count {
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
                    }
                });
            if previous != active && height < count as f32 * STEP {
                let y = active as f32 * STEP;
                let top = ui.scroll_offset(&rail);
                if y < top || y + STEP > top + height {
                    ui.set_scroll_offset(&rail, (y - (height - STEP) * 0.5).max(0.));
                }
            }
        });
    if let Some(i) = jump {
        let target = (offset + starts[i] - view.y - TOP).clamp(0., end);
        ui.set_scroll_offset(area, target);
        ui.local_mut(
            "jump",
            || None::<(usize, f32)>,
            |last| *last = Some((i, target)),
        );
        ui.request_repaint();
    } else if let Some((i, marker)) = hover {
        preview(ui, &marker, &turns[i], i, count, l, busy && i + 1 == count);
    }
}
