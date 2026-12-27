use super::*;
// Keep CPUI button focus, keyboard handling and the full hit area. Draw
// the contents separately because button labels are always centered.
pub(super) fn list_row(
    ui: &mut Ui<'_>,
    label: &str,
    selected: bool,
    draw: impl FnOnce(&mut Ui<'_>),
) -> bool {
    ui.row().w_fill().children(|ui| {
        let b = ui.button("").aria_label(label).tooltip(label).w_fill();
        let target = if selected { b.primary() } else { b.ghost() }.response();
        ui.row()
            .absolute()
            .inset(0)
            .px(10)
            .gap(8)
            .items_center()
            .children(draw);
        target.clicked()
    })
}

pub(super) fn file_row(ui: &mut Ui<'_>, name: &str, kind: I) -> bool {
    list_row(ui, name, false, |ui| {
        let tint = ui.theme().muted_foreground;
        ui.icon(kind).size(15).text_color(tint);
        ui.text(name).w_fill().text_size(13).truncate();
    })
}

fn symbol(p: Page) -> I {
    match p {
        Page::Inbox => I::Bell,
        Page::Queue => I::Clock,
        Page::Find => I::Search,
        Page::Files => I::Folder,
        Page::Context => I::Cube,
        Page::Stats => I::Receipt,
        Page::Review => I::Code,
        Page::Pulls => I::Link,
        Page::Team => I::SplitView,
        Page::Tree => I::Files,
    }
}
impl Deck {
    pub(crate) fn studio_header(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let mut pending = self.approval_count();
        let mut unread = 0;
        for c in &self.data.chats {
            if self.quota_waiting(c).is_some() {
                continue;
            }
            if inbox::attention(c) {
                pending += 1
            } else if c.live.unread {
                unread += 1
            }
        }
        let count = if pending > 0 { pending } else { unread };
        let label = if count > 0 {
            count.to_string()
        } else {
            l.t("desk_title").into()
        };
        let tip = format!(
            "{}\n{} · {pending}     {} · {unread}",
            l.t("desk_title"),
            l.t("desk_needs"),
            l.t("inbox_unread")
        );
        let mut theme = ui.theme();
        if pending > 0 {
            theme.foreground = theme.warning;
        } else if unread > 0 {
            theme.foreground = theme.ring;
        }
        let show = ui.with_theme(theme, |ui| {
            let b = ui
                .button(label)
                .ghost()
                .icon(I::Bell)
                .aria_label(l.t("desk_title"))
                .tooltip(&tip);
            (if count == 0 { b.icon_only() } else { b.small() }).clicked()
        });
        if show {
            self.open_desk(ui, Page::Inbox);
        }
    }
    pub(crate) fn desk_dialog(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if self.studio.dirty.is_some() {
            ui.request_repaint_after(Duration::from_millis(360));
        }
        let (ww, wh) = ui.window_size();
        let (width, height) = ((ww - 48.).clamp(420., 1020.), (wh - 58.).clamp(360., 700.));
        let rail = if width < 750. { 52. } else { 184. };
        let page = self.studio.page;
        let mut next = None;
        let t = ui.theme();
        crate::preferences::panel(ui, ID, width, height, |ui| {
            ui.row().w_fill().h(54).px(18).gap(10).children(|ui| {
                ui.icon(symbol(page)).text_color(t.accent).size(20);
                ui.text(l.t(Page::PAGES.iter().find(|a| a.0 == page).unwrap().1))
                    .font_semibold()
                    .text_size(17);
                if self.studio.worker.is_some() {
                    ui.spinner().size(16);
                }
                ui.spacer();
                ui.text(state::short(&state::name(&self.data.cwd), 25))
                    .muted()
                    .text_size(12);
                if icon(ui, I::Close, l.t("close")) {
                    ui.close_dialog(ID);
                }
            });
            line(ui);
            ui.row().fill().children(|ui| {
                ui.scroll()
                    .w(rail)
                    .h_fill()
                    .p(9)
                    .gap(4)
                    .bg(crate::chrome::panel_fill(t))
                    .children(|ui| {
                        for (p, k) in Page::PAGES {
                            let selected = page == p;
                            let clicked = if rail < 100. {
                                let b = ui
                                    .button(l.t(k))
                                    .icon(symbol(p))
                                    .icon_only()
                                    .tooltip(l.t(k));
                                (if selected { b.primary() } else { b.ghost() }).clicked()
                            } else {
                                list_row(ui, l.t(k), selected, |ui| {
                                    let color = if selected {
                                        t.accent_foreground
                                    } else {
                                        t.foreground
                                    };
                                    ui.icon(symbol(p)).size(16).text_color(color);
                                    ui.text(l.t(k))
                                        .text_size(13)
                                        .text_color(color)
                                        .w_fill()
                                        .truncate();
                                })
                            };
                            if clicked {
                                next = Some(p);
                            }
                        }
                    });
                ui.column().fill().p(18).gap(10).children(|ui| {
                    if !self.studio.note.is_empty() {
                        ui.text(&self.studio.note)
                            .text_size(13)
                            .text_color(t.warning)
                            .w_fill()
                            .selectable();
                    }
                    ui.key(
                        ("desk-body", page as usize, self.studio.selected_task),
                        |ui| {
                            ui.scroll().fill().gap(12).pr(5).children(|ui| match page {
                                Page::Files | Page::Find => self.desk_find(ui, page == Page::Files),
                                Page::Inbox => self.inbox(ui),
                                Page::Queue => self.queue_view(ui),
                                Page::Context => self.context_view(ui),
                                Page::Stats => self.stats_view(ui),
                                Page::Review => self.review_view(ui),
                                Page::Pulls => self.pull_view(ui),
                                Page::Tree => self.tree_view(ui),
                                Page::Team => self.team_view(ui),
                            });
                        },
                    );
                });
            });
        });
        if let Some(p) = next {
            self.open_desk(ui, p);
        }
    }
    fn desk_find(&mut self, ui: &mut Ui<'_>, files: bool) {
        let l = self.data.lang;
        ui.text_input(&mut self.studio.query)
            .w_fill()
            .autofocus()
            .placeholder(l.t(if files { "desk_filter" } else { "desk_find" }))
            .clearable()
            .response();
        let query = self.studio.query.trim().to_lowercase();
        if files {
            let mut pick = None;
            for path in self
                .studio
                .paths
                .iter()
                .filter(|p| p.to_string_lossy().to_lowercase().contains(&query))
                .take(120)
            {
                let isdir = self.data.cwd.join(path).is_dir();
                if file_row(
                    ui,
                    &path.to_string_lossy(),
                    if isdir { I::Folder } else { I::File },
                ) {
                    pick = Some(path.clone());
                }
            }
            if let Some(path) = pick {
                let full = self.data.cwd.join(&path);
                if full
                    .canonicalize()
                    .ok()
                    .zip(self.data.cwd.canonicalize().ok())
                    .is_some_and(|(p, d)| p.starts_with(d))
                {
                    if self.draft.ends_with('@') {
                        self.draft.pop();
                    }
                    self.draft.push_str(&format!("@\"{}\" ", path.display()));
                    self.focus = true;
                    self.drafts_changed();
                    ui.close_dialog(ID);
                }
            }
        } else if let Some(c) = self.current() {
            let mut go = None;
            let mut result = None;
            let rows: Vec<_> = if query.is_empty() {
                (0..c.turns.len())
                    .rev()
                    .take(150)
                    .map(|i| (i, None))
                    .collect()
            } else {
                crate::find::collect(&c.turns, &query)
                    .into_iter()
                    .rev()
                    .take(150)
                    .map(|h| (h.row, Some(h)))
                    .collect()
            };
            for (rank, (index, hit)) in rows.into_iter().enumerate() {
                let turn = &c.turns[index];
                ui.key(rank, |ui| {
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text(format!(
                            "{} · {}",
                            index + 1,
                            state::short(crate::attachments::user_text(turn), 90)
                        ))
                        .font_semibold()
                        .w_fill()
                        .truncate();
                        if icon(ui, I::MessageSquare, l.t("desk_quote")) {
                            result = Some(index);
                        }
                        if icon(ui, I::ArrowUp, l.t("desk_jump")) {
                            go = Some((c.live.id, index, hit));
                        }
                    });
                    if let Some(hit) = hit {
                        hit.snippet(ui, turn);
                    } else {
                        ui.text(state::short(&turn.answer, 230))
                            .text_size(13)
                            .muted()
                            .w_fill()
                            .selectable();
                    }
                    line(ui);
                });
            }
            if let Some(pos) = result {
                self.quote_turn(pos);
                ui.close_dialog(ID);
            }
            if let Some((id, pos, hit)) = go {
                if let Some(hit) = hit
                    && let Some(chat) = self.data.chats.iter_mut().find(|c| c.live.id == id)
                {
                    chat.live.find.start(Some((query, hit)));
                }
                self.visit_chat(id, Some(pos));
                if hit.is_some() {
                    self.focus = false;
                    self.focused = false;
                }
                ui.close_dialog(ID);
            }
        } else {
            ui.text(l.t("desk_choose")).muted();
        }
    }
    pub(crate) fn quote_turn(&mut self, pos: usize) {
        let Some(turn) = self.current().and_then(|c| c.turns.get(pos)) else {
            return;
        };
        let body = if turn.answer.is_empty() {
            crate::attachments::user_text(turn).to_owned()
        } else {
            turn.activity.copy_answer(&turn.answer).into_owned()
        };
        let quote = state::short(&body, 12000)
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        self.append_draft(&format!("{quote}\n\n"));
    }
    pub(crate) fn studio_bar(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        let Some(i) = self.selected else { return };
        let c = &self.data.chats[i];
        let flow = &c.live.flow;
        let mut next = None;
        let t = ui.theme();
        if !flow.queue.is_empty()
            || flow.inject.is_some()
            || flow.failed.is_some()
            || flow.queue_edit.is_some()
        {
            let label = if flow.inject.is_some() {
                l.t("desk_sending")
            } else if flow.failed.is_some() {
                l.t("desk_unconfirmed")
            } else if flow.queue_edit.is_some() {
                l.t("desk_editing")
            } else if flow.paused {
                l.t("desk_paused")
            } else {
                l.t("desk_queue")
            };
            let preview = flow
                .queue
                .first()
                .map(|q| state::short(&q.text, 32))
                .unwrap_or_default();
            let hint = format!("{label}    {}    {preview}", flow.queue.len());
            if ui.row().w(w).children(|ui| {
                list_row(ui, &hint, false, |ui| {
                    ui.icon(I::Clock)
                        .text_color(if flow.paused || flow.failed.is_some() {
                            t.warning
                        } else {
                            t.ring
                        })
                        .size(15);
                    ui.text(label).text_size(13).font_medium().truncate();
                    ui.text(preview).text_size(13).w_fill().muted().truncate();
                    ui.text(flow.queue.len().to_string()).text_size(12).muted();
                    ui.icon(I::ChevronRight)
                        .size(14)
                        .text_color(t.muted_foreground);
                })
            }) {
                next = Some(Page::Queue);
            }
        }
        if let Some(turn) = c.turns.last() {
            let plan = &turn.trace.plan;
            if !plan.is_empty() {
                let done = plan.iter().filter(|x| x.1 == 2).count();
                let name = plan
                    .iter()
                    .find(|x| x.1 == 1)
                    .map(|x| state::short(&x.0, 38))
                    .unwrap_or_default();
                let label = format!("{}   {done}/{}     {name}", l.t("desk_plan"), plan.len());
                if ui.row().w(w).children(|ui| {
                    list_row(ui, &label, false, |ui| {
                        ui.icon(I::SquareCheck).size(15).text_color(t.ring);
                        ui.text(l.t("desk_plan")).font_medium().text_size(13);
                        ui.text(format!("{done}/{}", plan.len()))
                            .muted()
                            .text_size(12);
                        ui.text(&name).muted().text_size(13).w_fill().truncate();
                        if w > 425. {
                            ui.progress(done as f64 / plan.len() as f64).w(76);
                        }
                        ui.icon(if self.studio.steps {
                            I::ChevronDown
                        } else {
                            I::ChevronUp
                        })
                        .size(14)
                        .text_color(t.muted_foreground);
                    })
                }) {
                    self.studio.steps = !self.studio.steps;
                }
                if self.studio.steps {
                    ui.scroll()
                        .h(88)
                        .w(w)
                        .px(12)
                        .gap(6)
                        .children(|ui| parts::plan(ui, plan));
                }
            }
        }
        if let Some(page) = next {
            self.open_desk(ui, page);
        }
    }
    pub(crate) fn resume_draft(&mut self, index: usize) {
        let Some(t) = self.current().and_then(|c| c.turns.get(index)) else {
            return;
        };
        let l = self.data.lang;
        let prompt = crate::attachments::user_text(t);
        let reason = l.t(crate::conversation::failure_key(t));
        let summary = state::short(&t.answer, 1400);
        let body = l
            .t("desk_continue_prompt")
            .replace("{reason}", reason)
            .replace("{summary}", &summary)
            .replace("{prompt}", prompt);
        self.append_draft(&body);
    }
}
