use super::*;

pub(super) fn counts(ui: &mut Ui<'_>, plus: usize, minus: usize) {
    let t = ui.theme();
    ui.text(format!("+{plus}"))
        .text_size(12)
        .font_medium()
        .text_color(parts::good(t));
    ui.text(format!("−{minus}"))
        .text_size(12)
        .font_medium()
        .text_color(t.danger);
}

impl Diff {
    pub(super) fn list_label(&self, ui: &mut Ui<'_>, l: Lang, name: &str) {
        let t = ui.theme();
        let color = match self.kind {
            Kind::Added => parts::good(t),
            Kind::Deleted => t.danger,
            Kind::Modified => t.ring,
            Kind::Renamed => t.muted_foreground,
        };
        ui.text(self.kind.label())
            .w(15)
            .mono()
            .text_color(color)
            .text_size(12)
            .tooltip(l.t(self.kind.key()));
        ui.text(name).w_fill().truncate().text_size(13);
        if self.unknown {
            ui.text("…").muted().tooltip(l.t("desk_big"));
        } else {
            counts(ui, self.added, self.removed);
        }
    }
    fn range(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let (start, end) = (from.min(to), from.max(to));
        let rows = self.lines.get(start..=end)?;
        (rows.len() <= 200 && rows.iter().all(|r| r.n > 0)).then_some((start, end))
    }
    fn line_label(&self, start: usize, end: usize) -> String {
        let rows = &self.lines[start..=end];
        let span = |nums: Vec<usize>| {
            if nums.len() > 1 {
                format!("{}–{}", nums[0], nums.last().unwrap())
            } else {
                nums[0].to_string()
            }
        };
        let plus = rows.iter().filter_map(|r| r.new).collect::<Vec<_>>();
        let minus = rows.iter().filter_map(|r| r.old).collect::<Vec<_>>();
        if plus.len() == rows.len() {
            span(plus)
        } else if minus.len() == rows.len() {
            span(minus)
        } else {
            format!("−{} / +{}", span(minus), span(plus))
        }
    }
}

impl Row {
    pub(super) fn draw(
        &self,
        ui: &mut Ui<'_>,
        selected: bool,
        noted: bool,
        compact: bool,
        l: Lang,
    ) -> (bool, bool, cpui::Rect) {
        let t = ui.theme();
        let tint = if self.body.starts_with('+') {
            parts::good(t)
        } else if self.body.starts_with('-') {
            t.danger
        } else if self.n == 0 {
            t.ring
        } else {
            t.muted_foreground
        };
        let bg = if selected {
            t.ring.alpha(0.22)
        } else if noted {
            t.ring.alpha(0.12)
        } else if self.body.starts_with(' ') {
            t.background
        } else {
            tint.alpha(0.09)
        };
        let mut down = false;
        let mut clicked = false;
        let (_, row) = ui
            .row()
            .w_fill()
            .h(if compact { 23 } else { 26 })
            .gap(6)
            .items_center()
            .bg(bg)
            .children_with_response(|ui| {
                let numbers = |ui: &mut Ui<'_>| {
                    for n in [self.old, self.new] {
                        ui.text(n.map_or_else(String::new, |n| format!("{n:>5}")))
                            .mono()
                            .text_size(if compact { 11 } else { 12 })
                            .w(if compact { 35 } else { 43 })
                            .text_color(t.muted_foreground);
                    }
                };
                if compact {
                    numbers(ui)
                } else {
                    let label = if self.n > 0 {
                        format!("+ {}", self.n)
                    } else {
                        "@@".into()
                    };
                    ui.row().w(112).children(|ui| {
                        let r = ui
                            .button("")
                            .aria_label(&label)
                            .w_fill()
                            .small()
                            .ghost()
                            .disabled(self.n == 0)
                            .tooltip(l.t("desk_note"))
                            .response();
                        down = r.pressed();
                        clicked = r.clicked();
                        ui.row()
                            .absolute()
                            .inset(0)
                            .gap(4)
                            .items_center()
                            .children(|ui| {
                                ui.icon(if noted {
                                    I::MessageSquare
                                } else if self.n == 0 {
                                    I::Code
                                } else {
                                    I::Plus
                                })
                                .size(13)
                                .text_color(if noted {
                                    t.ring
                                } else {
                                    t.muted_foreground
                                });
                                numbers(ui);
                            });
                    });
                }
                let text = if self.n == 0 && self.body == "∅ ↵" {
                    l.t("diff_no_newline")
                } else {
                    &self.body
                };
                ui.text(text)
                    .mono()
                    .w_fill()
                    .text_size(if compact { 12 } else { 13 })
                    .text_color(if self.n == 0 { tint } else { t.foreground })
                    .truncate()
                    .tooltip(text)
                    .selectable();
            });
        (down, clicked, row.rect())
    }
}

impl Review {
    pub(super) fn note(&self, index: usize, line: usize) -> Option<Note> {
        let f = self.files.get(index)?;
        let tail = self
            .tail
            .filter(|_| self.selected == Some((index, line)))
            .unwrap_or(line);
        let (start, end) = f.range(line, tail)?;
        let comment = self.text.trim();
        if comment.is_empty() {
            return None;
        }
        let content = f.lines[start..=end]
            .iter()
            .map(|r| r.body.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Some(Note {
            file: index,
            line: start,
            end,
            comment: comment.to_owned(),
            range: format!(
                "{}:{}\n{}",
                f.path,
                f.line_label(start, end),
                state::short(&content, 8000)
            ),
        })
    }

    pub(super) fn draw_notes(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let tint = ui.theme().ring;
        let mut remove = None;
        for (i, n) in self.notes.iter().enumerate() {
            let file = &self.files[n.file];
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                ui.icon(I::MessageSquare).size(14).text_color(tint);
                ui.text(format!(
                    "{}:{} · {}",
                    file.path,
                    file.line_label(n.line, n.end),
                    n.comment
                ))
                .w_fill()
                .truncate()
                .text_size(13)
                .tooltip(&n.comment);
                if icon(ui, I::Trash, l.t("delete")) {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.notes.remove(i);
        }
    }

    pub(super) fn draw_file(&mut self, ui: &mut Ui<'_>, l: Lang, active: usize) {
        let t = ui.theme();
        let file = &self.files[active];
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if icon(ui, I::ArrowLeft, l.t("desk_return")) {
                if !self.text.trim().is_empty() {
                    ui.toast(l.t("diff_unsaved"));
                    return;
                }
                self.active = None;
                self.selected = None;
                self.tail = None;
                self.drag = None;
            }
            file.list_label(ui, l, &file.path);
        });
        if file.lines.is_empty() && !file.trimmed {
            ui.text(l.t("diff_no_text")).muted().w_fill();
        }
        if file.trimmed {
            ui.text(l.t("desk_big"))
                .text_color(t.warning)
                .w_fill()
                .text_size(12);
        }
        if file.lines.is_empty() {
            return;
        }
        let width = (ui.window_size().0 - 48.).clamp(420., 1020.)
            - if ui.window_size().0 < 798. {
                105.
            } else {
                235.
            };
        let mut save = false;
        if let Some((idx, ln)) = self.selected
            && idx == active
        {
            let end = self.tail.unwrap_or(ln);
            let span = file.range(ln, end).unwrap_or((ln, ln));
            ui.row().w_fill().gap(7).items_center().children(|ui| {
                ui.text(format!(
                    "L{}  ·  {}",
                    file.line_label(span.0, span.1),
                    file.lines[span.0].body
                ))
                .w_fill()
                .truncate()
                .muted()
                .text_size(12);
                if icon(ui, I::Close, l.t("cancel")) {
                    self.selected = None;
                    self.tail = None;
                    self.text.clear();
                }
            });
            ui.textarea(&mut self.text)
                .multiline(2)
                .w_fill()
                .placeholder(l.t("desk_note"))
                .response();
            save = ui
                .button(l.t("desk_save_note"))
                .small()
                .outline()
                .disabled(self.text.trim().is_empty())
                .clicked();
        } else {
            ui.text(l.t("diff_range_hint"))
                .w_fill()
                .muted()
                .text_size(12);
        }
        let height = (ui.window_size().1 - if self.selected.is_some() { 395. } else { 308. })
            .clamp(146., 408.)
            .min(27. * file.lines.len() as f32);
        let shift = ui.input().shift;
        let anchor = self
            .selected
            .filter(|(idx, _)| *idx == active)
            .map(|(_, line)| line);
        let mut pick = None;
        let mut drag = self.drag;
        ui.key((&file.path, active), |ui| {
            ui.list(file.lines.len())
                .w(width)
                .h(height)
                .row_height(27.)
                .show(|ui, i| {
                    let row = &file.lines[i];
                    let noted = self
                        .notes
                        .iter()
                        .any(|n| n.file == active && (n.line..=n.end).contains(&i));
                    let highlight =
                        drag.or_else(|| anchor.map(|start| (start, self.tail.unwrap_or(start))));
                    let selected =
                        highlight.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&i));
                    let (down, clicked, rect) = row.draw(ui, selected, noted, false, l);
                    if row.n == 0 {
                        return;
                    }
                    let extend = if shift { anchor.unwrap_or(i) } else { i };
                    if down && drag.is_none() {
                        drag = Some((extend, i));
                    }
                    if let Some((start, _)) = drag
                        && let Some((x, y)) = ui.pointer()
                        && rect.w > 0.
                        && x >= rect.x
                        && x < rect.x + rect.w
                        && y >= rect.y
                        && y < rect.y + rect.h
                        && file.range(start, i).is_some()
                    {
                        drag = Some((start, i));
                    }
                    if clicked {
                        pick = Some((extend, i));
                    }
                });
        });
        if ui.input().released
            && let Some(range) = drag
        {
            pick = Some(range);
        }
        self.drag = if ui.input().down { drag } else { None };
        if let Some((from, to)) = pick {
            if file.range(from, to).is_some() {
                self.selected = Some((active, from));
                self.tail = Some(to);
            } else {
                ui.toast(l.t("diff_range_hint"));
            }
            ui.request_repaint();
        }
        if save
            && let Some((_, ln)) = self.selected
            && let Some(note) = self.note(active, ln)
        {
            self.notes.push(note);
            self.text.clear();
            self.selected = None;
            self.tail = None;
        }
    }
}
