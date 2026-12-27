//! Task rows use only the current backend's in-memory, structured tool records.
use super::*;
use crate::{Lang, studio::inbox};

pub(super) struct Workers {
    turn: usize,
    rows: Vec<usize>,
    open: bool,
}
impl Workers {
    pub(super) fn for_chat(c: &Chat, project: bool, auto: bool) -> Option<Self> {
        let (turn, t) = c
            .turns
            .iter()
            .enumerate()
            .rev()
            .find(|(_, t)| !t.trace.inherited && t.activity.tools.iter().any(inbox::task))?;
        let mut rows: Vec<_> = t
            .activity
            .tools
            .iter()
            .enumerate()
            .filter_map(|(i, call)| inbox::task(call).then_some(i))
            .collect();
        rows.sort_by_key(|&i| match t.activity.tools[i].status {
            Status::Running => 0,
            Status::Failed | Status::Denied => 1,
            _ => 2,
        });
        let live = t.activity.tools[rows[0]].status == Status::Running;
        let open = c.live.worker_fold[usize::from(project)]
            .filter(|(n, _)| *n == turn)
            .map_or(
                live && c.live.run.is_some() && turn + 1 == c.turns.len() && auto,
                |(_, v)| v,
            );
        Some(Self { turn, rows, open })
    }
    pub(super) fn button(
        &self,
        ui: &mut Ui<'_>,
        i: usize,
        project: bool,
        l: Lang,
        event: &mut TreeEvent,
    ) {
        let title = l
            .t("worker_count")
            .replace("{n}", &self.rows.len().to_string());
        if ui
            .button(self.rows.len().to_string())
            .small()
            .ghost()
            .icon_end(if self.open {
                I::ChevronDown
            } else {
                I::ChevronRight
            })
            .aria_label(&title)
            .tooltip(&title)
            .clicked()
        {
            event.fold = Some((i, project, self.turn, !self.open));
        }
    }
    pub(super) fn rows(&self, ui: &mut Ui<'_>, c: &Chat, l: Lang, event: &mut TreeEvent) {
        if !self.open {
            return;
        }
        let t = &c.turns[self.turn];
        let colors = ui.theme();
        let max = 6;
        ui.column().w_fill().pl(15).pb(4).gap(1).children(|ui| {
            for &j in self.rows.iter().take(max) {
                let tool = &t.activity.tools[j];
                let title = inbox::name(tool, l);
                let label = format!(
                    "{} · {}",
                    title,
                    l.t(crate::studio::parts::status_key(tool.status))
                );
                let tooltip = tool
                    .child_usage
                    .as_deref()
                    .map(|u| format!("{label}\n{}", u.label(l)));
                let latest = t.trace.last_child_step(&tool.id).or_else(|| {
                    (tool.status == Status::Running && !tool.output.is_empty())
                        .then_some(tool.output.as_str())
                });
                let model = inbox::child_model(tool);
                let detail = latest
                    .or(model.as_deref())
                    .filter(|s| !s.is_empty() && *s != title);
                let h = if detail.is_some() { 43. } else { 27. };
                ui.key((self.turn, j), |ui| {
                    ui.row().w_fill().gap(4).items_center().children(|ui| {
                        ui.row().w(1).h(h).bg(colors.border);
                        let mut theme = colors;
                        theme.control_height = h;
                        let btn = ui.with_theme(theme, |ui| {
                            ui.button("")
                                .ghost()
                                .aria_label(&label)
                                .tooltip(tooltip.as_deref().unwrap_or(&label))
                                .w_fill()
                                .response()
                        });
                        ui.row()
                            .absolute()
                            .left(8)
                            .right(7)
                            .top(0)
                            .bottom(0)
                            .items_center()
                            .gap(6)
                            .children(|ui| {
                                match tool.status {
                                    Status::Running => {
                                        ui.spinner().size(11);
                                    }
                                    s => {
                                        let (icon, tint) = match s {
                                            Status::Success => {
                                                (I::Check, crate::studio::parts::good(colors))
                                            }
                                            Status::Denied => (I::Lock, colors.warning),
                                            Status::Failed => (I::Error, colors.danger),
                                            Status::Stopped => (I::Stop, colors.muted_foreground),
                                            _ => (I::Clock, colors.muted_foreground),
                                        };
                                        ui.icon(icon).size(13).text_color(tint);
                                    }
                                };
                                ui.column().w_fill().gap(1).children(|ui| {
                                    ui.text(&title).text_size(12).w_fill().truncate();
                                    if let Some(detail) = detail {
                                        ui.text(detail.lines().next().unwrap_or(""))
                                            .text_size(11)
                                            .muted()
                                            .w_fill()
                                            .truncate();
                                    }
                                });
                                if let Some(time) = tool.elapsed(l) {
                                    ui.text(time).muted().text_size(11);
                                }
                            });
                        if btn.clicked() {
                            event.worker = Some((c.live.id, self.turn, j));
                        }
                    });
                });
            }
            if self.rows.len() > max && ui.button(l.t("worker_all")).small().ghost().clicked() {
                event.all = true;
            }
        });
    }
}
pub(crate) fn remaining(at: i64, l: Lang) -> String {
    let secs = at.saturating_sub(chrono::Local::now().timestamp()).max(0) as u64;
    if secs >= 60 {
        format!("{}{}", secs.div_ceil(60), l.t("turn_minute"))
    } else {
        format!("{secs}{}", l.t("turn_second"))
    }
}
