//! Only visible turns schedule reads. Keep decoded patches out of the
//! persisted session and off the UI thread.
use super::*;
use std::collections::VecDeque;

type Key = (PathBuf, String);
type Loaded = Result<Review, &'static str>;

#[derive(Default)]
pub(crate) struct Cards {
    active: Option<(Key, Receiver<Loaded>)>,
    ready: VecDeque<(Key, Loaded)>,
}

pub(crate) enum Action {
    Review,
    Restore,
}

pub(crate) struct Request<'a> {
    pub profile: &'a Path,
    pub cwd: &'a Path,
    pub id: &'a str,
    pub lang: Lang,
    pub width: f32,
    pub can_restore: bool,
}

impl Cards {
    fn get(&mut self, ui: &mut Ui<'_>, req: &Request<'_>) -> Option<&Loaded> {
        if let Some((_, rx)) = &self.active {
            let loaded = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => None,
                Ok(v) => Some(v),
                Err(_) => Some(Err("rewind_files_missing")),
            };
            if let Some(report) = loaded {
                let (key, _) = self.active.take().unwrap();
                self.ready.push_front((key, report));
                self.ready.truncate(16);
            }
        }
        if let Some(i) = self
            .ready
            .iter()
            .position(|((cwd, id), _)| cwd == req.cwd && id == req.id)
        {
            if i != 0 {
                let previous = self.ready.remove(i).unwrap();
                self.ready.push_front(previous);
            }
            return self.ready.front().map(|(_, v)| v);
        }
        if self.active.is_none() {
            let profile = req.profile.to_owned();
            let key = (req.cwd.to_owned(), req.id.to_owned());
            let (cwd, id) = key.clone();
            let (tx, rx) = mpsc::channel();
            self.active = Some((key, rx));
            thread::spawn(move || {
                let _ = tx.send(checkpoint_review(&profile, &cwd, id));
            });
        }
        ui.request_repaint_after(Duration::from_millis(65));
        None
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui<'_>, req: Request<'_>) -> Option<Action> {
        let l = req.lang;
        let tint = ui.theme().muted_foreground;
        let report = match self.get(ui, &req) {
            Some(Ok(r)) => r,
            Some(Err(e)) => {
                ui.row().gap(7).w_fill().items_center().children(|ui| {
                    ui.icon(I::Info).size(14).text_color(tint);
                    ui.text(l.t("turn_unavailable"))
                        .muted()
                        .w_fill()
                        .text_size(12)
                        .tooltip(l.t(e));
                });
                return None;
            }
            None => {
                ui.row().gap(7).items_center().children(|ui| {
                    ui.spinner().size(13);
                    ui.text(l.t("turn_loading")).text_size(12).muted();
                });
                return None;
            }
        };
        if report.files.is_empty() {
            return None;
        }
        let t = ui.theme();
        let mut action = None;
        let mut state = ui.local_mut(
            ("turn-files", req.id),
            || (false, None::<usize>, 4usize),
            |s| *s,
        );
        let initial = state;
        let totals = report
            .files
            .iter()
            .fold((0usize, 0usize), |(a, b), f| (a + f.added, b + f.removed));
        let exact = report.files.iter().all(|f| !f.unknown);
        parts::card(ui, |ui| {
            let heading = l
                .t("turn_files")
                .replace("{n}", &report.files.len().to_string());
            if view::list_row(ui, &heading, false, |ui| {
                ui.icon(if state.0 {
                    I::ChevronRight
                } else {
                    I::ChevronDown
                })
                .size(14)
                .text_color(t.muted_foreground);
                ui.text(&heading)
                    .w_fill()
                    .truncate()
                    .font_medium()
                    .text_size(13);
                if exact {
                    counts(ui, totals.0, totals.1);
                }
            }) {
                state.0 = !state.0;
            }
            if state.0 {
                return;
            }
            for (i, f) in report.files.iter().take(state.2).enumerate() {
                let selected = state.1 == Some(i);
                ui.key(i, |ui| {
                    if view::list_row(ui, &f.path, false, |ui| {
                        f.list_label(ui, l, &f.path);
                        ui.icon(if selected {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .size(13)
                        .text_color(t.muted_foreground);
                    }) {
                        state.1 = (!selected).then_some(i);
                    }
                    if selected {
                        if f.trimmed {
                            ui.text(l.t("desk_big")).w_fill().text_size(12).muted();
                        }
                        if f.lines.is_empty() && !f.trimmed {
                            ui.text(l.t("diff_no_text")).w_fill().text_size(12).muted();
                        }
                        if !f.lines.is_empty() {
                            let width = (req.width - 32.).max(120.);
                            let h = (f.lines.len().min(9) as f32) * 24.;
                            ui.list(f.lines.len())
                                .w(width)
                                .h(h)
                                .row_height(24.)
                                .show(|ui, i| {
                                    f.lines[i].draw(ui, false, false, true, l);
                                });
                        }
                    }
                });
            }
            if report.files.len() > state.2
                && ui
                    .button(
                        l.t("turn_more")
                            .replace("{n}", &(report.files.len() - state.2).to_string()),
                    )
                    .ghost()
                    .small()
                    .clicked()
            {
                state.2 += 12;
            }
            line(ui);
            ui.row().gap(6).w_fill().items_center().children(|ui| {
                if ui.button(l.t("desk_review")).small().outline().clicked() {
                    action = Some(Action::Review);
                }
                if req.can_restore {
                    let restore = ui
                        .button(l.t("turn_restore"))
                        .small()
                        .ghost()
                        .icon(I::RotateCcw)
                        .tooltip(l.t("turn_restore_help"));
                    if (if req.width < 340. {
                        restore.icon_only()
                    } else {
                        restore
                    })
                    .clicked()
                    {
                        action = Some(Action::Restore);
                    }
                }
            });
        });
        if state != initial {
            ui.local_mut(("turn-files", req.id), || state, |s| *s = state);
            ui.request_repaint();
        }
        action
    }
}
