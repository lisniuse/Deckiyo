use super::*;
use chrono::{DateTime, Local, Utc};
use cpui::Key;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SendKey {
    #[default]
    Enter,
    Command,
    Shift,
}
impl SendKey {
    pub fn label(self, l: Lang) -> &'static str {
        l.t(match self {
            Self::Enter => "prefs_enter",
            Self::Command if cfg!(target_os = "macos") => "send_cmd",
            Self::Command => "send_ctrl",
            Self::Shift => "prefs_shift_enter",
        })
    }
    pub fn newline(self, l: Lang) -> &'static str {
        if self == Self::Enter {
            l.t("prefs_shift_enter")
        } else {
            l.t("prefs_enter")
        }
    }
    pub fn steer(self, l: Lang) -> String {
        let key = Self::Command.label(l);
        if self == Self::Command {
            key.replace("Enter", "Shift + Enter")
        } else {
            key.to_owned()
        }
    }
    pub fn hint(self, l: Lang, busy: bool) -> String {
        if busy {
            l.t("input_busy_keys")
                .replace("{send}", self.label(l))
                .replace("{steer}", &self.steer(l))
        } else {
            l.t("input_action_keys")
                .replace("{send}", self.label(l))
                .replace("{newline}", self.newline(l))
        }
    }
    fn keys(self, ui: &mut Ui<'_>, busy: bool) -> (bool, bool) {
        let enter = Shortcut::new(Key::Enter);
        let cmd = Shortcut::command(Key::Enter);
        let send = match self {
            Self::Enter => enter,
            Self::Shift => enter.shift(),
            Self::Command => cmd,
        };
        let steer = if self == Self::Command {
            cmd.shift()
        } else {
            cmd
        };
        let inject = busy && ui.input().shortcuts.contains(&steer);
        let submit = ui.input().shortcuts.contains(&send);
        if (submit || inject) && ui.input().preedit.is_empty() && ui.take_key(Key::Enter) {
            (submit && !inject, inject)
        } else {
            (false, false)
        }
    }
}
fn output_rate(output: u64, elapsed_ms: Option<u64>, l: Lang) -> Option<String> {
    let ms = elapsed_ms.filter(|&ms| ms > 0)?;
    if output == 0 {
        return None;
    }
    let rate = output as f64 * 1000. / ms as f64;
    let value = if rate < 0.05 {
        "<0.1".into()
    } else {
        format!("{rate:.1}")
    };
    Some(format!("{value} {}", l.t("token_rate")))
}

fn completed_at(ms: i64, l: Lang) -> Option<String> {
    Some(
        DateTime::<Utc>::from_timestamp_millis(ms)?
            .with_timezone(&Local)
            .format(l.t("completed_at"))
            .to_string(),
    )
}

#[test]
fn zen_error_summary_is_specific_to_the_client_restriction() {
    assert!(zen_client_error(
        "endpoint: https://opencode.ai/zen/v1/chat/completions\nstatus: 429\nFreeUsageLimitError Free models work in OpenCode"
    ));
    assert!(!zen_client_error(
        "endpoint: https://opencode.ai/zen/v1/chat/completions\nstatus: 429\nFreeUsageLimitError Free usage limit reached."
    ));
    assert!(!zen_client_error("429 Too Many Requests"));
}

fn zen_client_error(error: &str) -> bool {
    error.contains("FreeUsageLimitError")
        && error.contains("https://opencode.ai/zen/")
        && error.contains("Free models work in OpenCode")
}

pub(crate) fn cancelled(turn: &state::Turn) -> bool {
    [Lang::En, Lang::Zh]
        .iter()
        .any(|lang| turn.error == lang.t("cancelled"))
}
pub(crate) fn failure_key(turn: &state::Turn) -> &'static str {
    if turn.accounting_failed() {
        return "cost_save_error";
    }
    if zen_client_error(&turn.error) {
        return "jc_zen_client_only";
    }
    let failure = crate::studio::Failure::get(turn);
    if failure == crate::studio::Failure::Quota && turn.trace.reset_time().is_some() {
        return "relay_quota";
    }
    failure.message()
}

pub(crate) fn turn_error(
    ui: &mut Ui<'_>,
    turn: &state::Turn,
    agent: crate::agents::Agent,
    l: Lang,
) {
    let danger = ui.theme().danger;
    for key in [
        "cancelled",
        "interrupted",
        "safe_close",
        "no_reply",
        "agent_no_reply",
        "no_session",
    ] {
        if [Lang::En, Lang::Zh]
            .iter()
            .any(|lang| turn.error == lang.t(key))
        {
            let color = if key == "cancelled" {
                ui.theme().muted_foreground
            } else {
                danger
            };
            ui.text(l.t(key)).text_color(color).selectable().w_fill();
            return;
        }
    }
    if agent == crate::agents::Agent::Jcode
        && crate::agents::jcode::background::denied(&turn.error)
        && turn.mode != crate::Mode::Yolo
    {
        ui.text(
            l.t("jc_bg_restricted")
                .replace("{mode}", turn.mode.label(l)),
        )
        .text_color(danger)
        .selectable()
        .w_fill();
    } else {
        ui.text(l.t(failure_key(turn)))
            .text_color(danger)
            .selectable()
            .w_fill();
    }
    diagnostic(ui, &turn.error, l.t("error_details"));
}

fn diagnostic(ui: &mut Ui<'_>, detail: &str, label: &str) {
    let show = ui.local_mut("error-detail", || false, |v| *v);
    if ui
        .button(label)
        .small()
        .ghost()
        .icon_end(if show {
            I::ChevronDown
        } else {
            I::ChevronRight
        })
        .clicked()
    {
        ui.local_mut("error-detail", || false, |v| *v = !show);
        ui.request_repaint();
    }
    if show {
        ui.text(detail).muted().text_size(12).selectable().w_fill();
    }
}

impl Deck {
    pub fn composer(&mut self, ui: &mut Ui<'_>, w: f32, compact: bool) {
        let l = self.data.lang;
        let t = ui.theme();
        let busy = self.current_run().is_some();
        let modal = [
            "prefs",
            "close-pilotdeck",
            "rewind",
            "rewind-review",
            "studio",
            "chat-origin",
            "handoff",
            "quota-confirm",
            "rename-chat",
            "attachment-preview",
            "directory",
            "find",
            "delete",
            "edit",
            "yolo",
            "default-edit",
            "default-yolo",
            "licenses",
            "engine-report",
            "route-save",
            "route-clear",
            "apply-native",
            "manage-confirm",
        ]
        .iter()
        .any(|s| ui.is_dialog_open(*s));
        let pushing = self.current_run().is_some()
            || self
                .selected
                .is_some_and(|i| self.data.chats[i].live.flow.editing());
        let key = self.data.send_key;
        let (mut send, steer) = if self.focused && !modal {
            key.keys(ui, busy)
        } else {
            (false, false)
        };
        let hint_keys = key.hint(l, busy);
        let hovering = !modal && ui.files_hovering();
        let over = hovering && ui.local_mut("drag-over-composer", || false, |state| *state);
        let (_, composer) = ui
            .column()
            .w(w)
            .p(12)
            .rounded(18)
            .bg(if over {
                t.surface.mix(t.ring, 0.09)
            } else {
                t.surface
            })
            .border(1, if over { t.ring } else { t.border_strong })
            .shadow(
                16,
                5,
                t.shadow.alpha(if self.data.dark { 0.18 } else { 0.06 }),
            )
            .focus_within(|s| s.border(1, t.ring))
            .children_with_response(|ui| {
                self.file_chips(ui);
                let mut editor_theme = ui.theme();
                editor_theme.font_size = self.data.fonts.chat(l).size;
                ui.with_theme(editor_theme, |ui| {
                    ui.column()
                        .font(crate::fonts::CHAT)
                        .w_fill()
                        .px(3)
                        .pt(3)
                        .pb(9)
                        .children(|ui| {
                            let hint = l.t(if self.selected.is_some() {
                                "follow_up"
                            } else if !self.agent().native() {
                                "agent_prompt"
                            } else {
                                "placeholder"
                            });
                            let before = self.draft.clone();
                            let field = ui
                                .textarea(&mut self.draft)
                                .multiline(if self.panes.open() && compact {
                                    1
                                } else if compact {
                                    2
                                } else {
                                    3
                                })
                                .max_rows(if self.panes.open() && compact {
                                    2
                                } else if compact {
                                    3
                                } else {
                                    6
                                })
                                .placeholder(if busy {
                                    hint_keys.clone()
                                } else {
                                    format!("{hint}   ·   {hint_keys}")
                                })
                                .aria_label(hint)
                                .unframed()
                                .w_fill()
                                .response();
                            if before != self.draft {
                                self.drafts_changed();
                                if self.draft.ends_with('@')
                                    && !field.pasted()
                                    && !modal
                                    && (self.draft.len() == 1
                                        || self.draft[..self.draft.len() - 1]
                                            .ends_with(char::is_whitespace))
                                {
                                    self.open_desk(ui, crate::studio::Page::Files);
                                }
                            }
                            if field.pasted() && !modal {
                                self.pasted(ui, before);
                                ui.request_repaint();
                            }
                            self.focused = field.focused();
                            if self.focus && !modal {
                                ui.focus(&field);
                                self.focused = true;
                                self.focus = false;
                            }
                        })
                });
                ui.row().w_fill().gap(5).children(|ui| {
                    if ui
                        .button(l.t("reference"))
                        .icon(I::Paperclip)
                        .icon_only()
                        .ghost()
                        .tooltip(l.t("reference"))
                        .clicked()
                    {
                        ui.show_file_dialog(
                            "reference",
                            FileDialog::open_files()
                                .title(l.t("reference"))
                                .directory(&self.data.cwd),
                        );
                    }
                    self.agent_picker(ui, w);
                    if self.agent() != crate::agents::Agent::Acp {
                        self.permission_picker(ui, permissions::Scope::Session);
                    } else {
                        self.agent_permission(ui, w);
                    }
                    if over {
                        ui.spacer();
                        ui.text(l.t("drop_files"))
                            .font_medium()
                            .text_color(t.ring)
                            .text_size(13);
                        ui.spacer();
                        return;
                    }
                    ui.spacer();
                    if w >= 550. {
                        self.context_ring(ui);
                    }
                    self.effort_picker(ui, w);
                    if busy
                        && (!self.draft.trim().is_empty() || !self.files.is_empty())
                        && icon(ui, I::ArrowUp, l.t("desk_enqueue"))
                    {
                        send = true;
                    }
                    let mut action_theme = t;
                    action_theme.radius = t.control_height_lg / 2.;
                    if !busy {
                        // The large icon slot is font_size + 3. Keep the arrow at 22/40 of the disc.
                        action_theme.font_size = t.control_height_lg * 0.55 - 3.;
                    }
                    let clicked = ui.with_theme(action_theme, |ui| {
                        let button = if busy {
                            ui.button(l.t("stop")).icon(I::Stop).danger()
                        } else {
                            ui.button(l.t("send")).icon(&self.send_icon).primary()
                        };
                        button
                            .icon_only()
                            .large()
                            .tooltip(if busy { l.t("stop") } else { &hint_keys })
                            .clicked()
                    });
                    if clicked && let Some(run) = self.current_run() {
                        run.job.cancel();
                    } else if clicked {
                        if self.draft.trim().is_empty() {
                            self.focus = true;
                        }
                        send = true;
                    }
                });
            });
        // Some Linux compositors deliver only a window-level file drop.
        let target = !modal
            && (composer.hovered() || (cfg!(target_os = "linux") && ui.input().pointer.is_none()));
        let hot = target && hovering;
        if ui.local_mut(
            "drag-over-composer",
            || false,
            |state| std::mem::replace(state, hot),
        ) != hot
        {
            ui.request_repaint();
        }
        if target && !ui.dropped_files().is_empty() {
            let paths = ui
                .dropped_files()
                .iter()
                .filter(|p| !p.is_dir())
                .cloned()
                .collect::<Vec<_>>();
            if !paths.is_empty() {
                self.attach_paths(paths);
            }
            send = false;
            ui.request_repaint();
        }
        if self.agent().native() && self.mode() == Mode::Edit {
            ui.text(l.t("editing")).text_color(t.warning).text_size(12);
        }
        if steer || send && pushing {
            self.enqueue(steer);
            ui.request_repaint();
            return;
        }
        if send {
            let agent = self.agent();
            if !agent.native() && !self.agent_available(agent) {
                self.agent_settings(ui, agent);
                return;
            }
            if agent.native() && (self.missing_cli() || !self.data.exe.is_file()) {
                self.engine_settings(ui);
                return;
            }
            self.send();
            ui.request_repaint();
        }
    }
    pub fn conversation(&mut self, ui: &mut Ui<'_>, w: f32, h: f32) {
        self.conversation_at(ui, w, h, self.selected.unwrap(), true);
    }
    pub(crate) fn conversation_at(
        &mut self,
        ui: &mut Ui<'_>,
        w: f32,
        h: f32,
        index: usize,
        active: bool,
    ) {
        let l = self.data.lang;
        let t = ui.theme();
        let style = self.data.fonts.chat(l);
        let mut recovery = crate::studio::RecoveryCard::new(self, index);
        let chat = &mut self.data.chats[index];
        let live = chat.live.id;
        let busy = chat.live.run.is_some();
        if let Some(notice) = chat.history_notice(l, self.syncing.is_some()) {
            let retry = ui.column().fill().gap(10).p(22).children(|ui| {
                if notice.loading {
                    ui.row().gap(8).items_center().children(|ui| {
                        ui.spinner().size(16);
                        ui.text(notice.text).muted();
                    });
                    ui.request_repaint_after(std::time::Duration::from_millis(120));
                    false
                } else {
                    ui.text(notice.text).w_fill();
                    ui.button(l.t("backend_retry_history"))
                        .icon(I::Refresh)
                        .clicked()
                }
            });
            if retry {
                self.sync_history();
            }
            return;
        }
        let waiting = chat
            .live
            .run
            .as_ref()
            .is_some_and(|r| !r.questions.is_empty() && !r.job.stopping());
        let stopping = chat.live.run.as_ref().is_some_and(|r| r.job.stopping());
        let compacting = !stopping && chat.live.run.as_ref().is_some_and(|r| r.compacting);
        let count = chat.turns.len();
        let find = if active {
            chat.live
                .find
                .bar(ui, &chat.turns, &mut chat.live.jump, l, w)
        } else {
            None
        };
        let mut recall = false;
        let mut extra = None;
        let mut rewind = None;
        // CPUI measures rows as they appear and preserves the reading position
        // when estimates change or a process disclosure expands.
        let area = ui
            .list(count)
            .estimated_row_height(270)
            .fill()
            .stick_to_end()
            .show(|ui, idx| {
                let mark = find.filter(|m| m.row == idx);
                let turn = &mut chat.turns[idx];
                ui.column()
                    .w_fill()
                    .items_center()
                    .pt(20)
                    .pb(if idx + 1 == count { 20 } else { 4 })
                    .children(|ui| {
                        let running = busy && idx + 1 == count;
                        ui.key((chat.live.id, idx), |ui| {
                            ui.column().w(w).gap(16).children(|ui| {
                                ui.column().w_fill().gap(2).children(|ui| {
                                    ui.row().w_fill().justify_end().children(|ui| {
                                        ui.column()
                                            .max_w(w * 0.86)
                                            .px(16)
                                            .py(12)
                                            .rounded(14)
                                            .bg(t.background.mix(
                                                t.accent,
                                                if self.data.dark { 0.22 } else { 0.09 },
                                            ))
                                            .children(|ui| {
                                                attachments::bubble(
                                                    ui,
                                                    turn,
                                                    &self.uploads,
                                                    style,
                                                    &mut self.file_preview,
                                                    &mut self.images,
                                                    mark,
                                                );
                                            });
                                    });
                                    ui.row().w_fill().gap(3).justify_end().children(|ui| {
                                        if ui
                                            .button(l.t("copy_prompt"))
                                            .small()
                                            .ghost()
                                            .icon(I::Copy)
                                            .icon_only()
                                            .tooltip(l.t("copy_prompt"))
                                            .clicked()
                                        {
                                            ui.copy_text(attachments::display(&turn.prompt));
                                            ui.toast(l.t("copied"));
                                        }
                                        if running {
                                            if chat
                                                .live
                                                .run
                                                .as_ref()
                                                .is_some_and(|run| run.recalling)
                                            {
                                                ui.text(l.t("recall_pending"))
                                                    .text_size(12)
                                                    .muted();
                                            } else if icon(ui, I::Edit, l.t("recall")) {
                                                recall = true;
                                            }
                                        } else if !busy {
                                            if icon(ui, I::Edit, l.t("rewind_edit")) {
                                                rewind = Some((idx, true));
                                            }
                                            if icon(ui, I::RotateCcw, l.t("rewind_title")) {
                                                rewind = Some((idx, false));
                                            }
                                        }
                                    });
                                });
                                let show_time =
                                    ui.local_mut("reply-hover", || false, |hover| *hover);
                                let (_, reply) =
                                    ui.column().w_fill().gap(16).children_with_response(|ui| {
                                        ui.row().gap(9).w_fill().children(|ui| {
                                            ui.image(chat.agent.icon(t.is_dark())).size(22, 22);
                                            ui.text(chat.agent.name()).font_semibold();
                                            ui.text(&turn.model).text_size(12).muted();
                                            if !turn.imported {
                                                ui.text("·").muted();
                                                ui.text(turn.mode.label_for(chat.agent, l))
                                                    .text_size(12)
                                                    .muted();
                                            }
                                            ui.spacer();
                                            if running && waiting {
                                                ui.text(
                                                    chat.live.run.as_ref().unwrap().questions[0]
                                                        .status(l),
                                                )
                                                .text_size(12)
                                                .text_color(t.ring);
                                            } else if running {
                                                ui.spinner().size(15);
                                                ui.text(format!(
                                                    "{}  {}{}",
                                                    l.t("working"),
                                                    chat.live
                                                        .run
                                                        .as_ref()
                                                        .unwrap()
                                                        .started
                                                        .elapsed()
                                                        .as_secs(),
                                                    l.t("elapsed")
                                                ))
                                                .text_size(12)
                                                .muted();
                                            }
                                        });
                                        turn.activity.draw(
                                            ui,
                                            &turn.tools,
                                            &turn.answer,
                                            style,
                                            if running && (compacting || waiting || stopping) {
                                                activity::Phase::Paused
                                            } else if running {
                                                activity::Phase::Running
                                            } else if turn.error.is_empty() {
                                                activity::Phase::Completed(turn.duration_ms)
                                            } else {
                                                activity::Phase::Interrupted
                                            },
                                            &mut crate::images::Inline {
                                                root: &chat.cwd,
                                                images: &mut self.images,
                                                mark,
                                            },
                                        );
                                        crate::deliverables::draw(ui, l, &chat.cwd, &turn.activity);
                                        if !running
                                            && let Some(profile) = self.file.as_deref()
                                            && let Some(id) =
                                                turn.checkpoint.as_deref().filter(|id| {
                                                    *id != crate::rewind::files::NONE
                                                        && crate::rewind::files::available(id)
                                                })
                                        {
                                            use crate::studio::review::inline::{Action, Request};
                                            let req = Request {
                                                profile,
                                                cwd: &chat.cwd,
                                                id,
                                                lang: l,
                                                width: w,
                                                can_restore: !busy && !turn.trace.inherited,
                                            };
                                            match self.studio.cards.draw(ui, req) {
                                                Some(Action::Review) => extra = Some((idx, 3)),
                                                Some(Action::Restore) => extra = Some((idx, 4)),
                                                None => {}
                                            }
                                        }
                                        for (n, msg) in turn.trace.steers.iter().enumerate() {
                                            if let Some(h) = mark
                                                .filter(|m| m.field == crate::find::Field::Steer(n))
                                            {
                                                h.show(ui, msg, 0, 13.);
                                                continue;
                                            }
                                            ui.text(format!("{}  {}", l.t("desk_injected"), msg))
                                                .w_fill()
                                                .muted()
                                                .selectable();
                                        }
                                        if running && compacting {
                                            activity::compaction(ui, l);
                                        }
                                        if !turn.error.is_empty() {
                                            if active
                                                && !busy
                                                && idx + 1 == count
                                                && !cancelled(turn)
                                            {
                                                recovery.draw(ui, turn, chat.agent, l, w);
                                            } else {
                                                turn_error(ui, turn, chat.agent, l);
                                            }
                                            if let Some(h) = mark
                                                .filter(|m| m.field == crate::find::Field::Error)
                                            {
                                                h.show(ui, &turn.error, 0, 13.);
                                            }
                                        } else if !running
                                            && !turn.trace.jcode_bg_warning.is_empty()
                                        {
                                            ui.column().w_fill().gap(3).children(|ui| {
                                                ui.row().w_fill().gap(6).items_center().children(
                                                    |ui| {
                                                        let tint = ui.theme().muted_foreground;
                                                        ui.icon(I::Info).size(14).text_color(tint);
                                                        ui.text(l.t("jc_bg_note"))
                                                            .muted()
                                                            .text_size(12)
                                                            .w_fill();
                                                    },
                                                );
                                                diagnostic(
                                                    ui,
                                                    &turn.trace.jcode_bg_warning,
                                                    l.t("jc_bg_details"),
                                                );
                                            });
                                        }
                                        if !running {
                                            if w < 580.
                                                && show_time
                                                && turn.error.is_empty()
                                                && let Some(text) = turn
                                                    .completed_ms
                                                    .and_then(|ms| completed_at(ms, l))
                                            {
                                                ui.text(text).muted().text_size(12).truncate();
                                            }
                                            ui.row().w_fill().gap(6).children(|ui| {
                                                if !turn.answer.is_empty()
                                                    && icon(ui, I::Copy, l.t("copy"))
                                                {
                                                    ui.copy_text(
                                                        turn.activity.copy_answer(&turn.answer),
                                                    );
                                                    ui.toast(l.t("copied"));
                                                }
                                                if !turn.answer.is_empty()
                                                    && icon(ui, I::MessageSquare, l.t("desk_quote"))
                                                {
                                                    extra = Some((idx, 0));
                                                }
                                                if !turn.answer.is_empty()
                                                    && icon(ui, I::SplitView, l.t("desk_fork"))
                                                {
                                                    extra = Some((idx, 1));
                                                }
                                                if !turn.error.is_empty()
                                                    && icon(ui, I::Play, l.t("desk_continue"))
                                                {
                                                    extra = Some((idx, 2));
                                                }
                                                if icon(ui, I::Code, l.t("desk_review")) {
                                                    extra = Some((idx, 3));
                                                }
                                                if show_time
                                                    && w >= 580.
                                                    && turn.error.is_empty()
                                                    && let Some(text) = turn
                                                        .completed_ms
                                                        .and_then(|ms| completed_at(ms, l))
                                                {
                                                    ui.text(text).muted().text_size(12).truncate();
                                                }
                                                ui.spacer();
                                                if let Some((a, b)) = turn.usage
                                                    && w < 580.
                                                {
                                                    let rate = output_rate(b, turn.duration_ms, l)
                                                        .unwrap_or_else(|| {
                                                            format!("{} {}", b, l.t("tokens"))
                                                        });
                                                    let tooltip = format!(
                                                        "{} {} · {} {} {}\n{}",
                                                        l.t("token_in"),
                                                        a,
                                                        l.t("token_out"),
                                                        b,
                                                        l.t("tokens"),
                                                        l.t("token_rate_hint")
                                                    );
                                                    ui.text(rate)
                                                        .text_size(12)
                                                        .muted()
                                                        .truncate()
                                                        .tooltip(tooltip);
                                                } else if let Some((a, b)) = turn.usage {
                                                    if let Some(rate) =
                                                        output_rate(b, turn.duration_ms, l)
                                                    {
                                                        let (_, r) =
                                                            ui.row().children_with_response(|ui| {
                                                                ui.text(rate).muted().text_size(12);
                                                            });
                                                        ui.tooltip(&r, l.t("token_rate_hint"));
                                                        ui.text("·").muted().text_size(12);
                                                    }
                                                    ui.text(format!(
                                                        "{} {}   ·   {} {} {}",
                                                        l.t("token_in"),
                                                        a,
                                                        l.t("token_out"),
                                                        b,
                                                        l.t("tokens")
                                                    ))
                                                    .muted()
                                                    .text_size(12);
                                                }
                                            });
                                        }
                                    });
                                let hovered =
                                    reply.hovered() && !running && turn.completed_ms.is_some();
                                if hovered != show_time {
                                    ui.local_mut("reply-hover", || false, |value| *value = hovered);
                                    ui.request_repaint();
                                }
                            });
                        });
                    });
            });
        if !active {
            self.panes.track(ui, &area, chat);
        } else if let Some(row) = chat.live.jump.take() {
            ui.set_top_row(&area, row, 0.);
            self.end = false;
        } else if let Some((id, anchor)) = self.layout.jump
            && id == chat.live.id
        {
            if !chat.live.needs_details {
                anchor.apply(ui, &area, count);
                self.layout.jump = None;
                self.layout.reading = Some((id, anchor));
                ui.request_repaint();
            }
            self.end = false;
        } else if self.end {
            ui.scroll_to_end(&area);
            self.end = false;
        } else if let Some(anchor) = crate::layout::Anchor::read(ui, &area) {
            self.layout.reading = Some((chat.live.id, anchor));
        }
        ui.key(
            ("outline", chat.session.as_deref(), chat.stamp, count),
            |ui| {
                outline::draw(ui, &area, &chat.turns, l, busy);
            },
        );
        if recall && let Some(run) = &mut chat.live.run {
            run.recalling = true;
            run.review_on_stop = !chat.live.flow.queue.is_empty()
                || count > 1 && !self.workspaces.temporary(&chat.cwd);
            run.job.cancel();
            ui.request_repaint();
        }
        if !active && (extra.is_some() || rewind.is_some()) {
            self.switch(Some(index));
        }
        if active {
            recovery.dispatch(self, ui, live);
        }
        if let Some((idx, kind)) = extra {
            match kind {
                0 => self.quote_turn(idx),
                1 => self.branch_dialog(idx, ui),
                2 => self.resume_draft(idx),
                4 => self.restore_turn_files(idx, ui),
                _ => {
                    self.studio_review_turn(idx, ui);
                }
            }
        }
        if let Some((idx, edit)) = rewind {
            self.begin_rewind(idx, edit, ui);
        }
        if !active || self.selected != Some(index) {
            return;
        }
        ui.column()
            .w(w)
            .pt(6)
            .pb(15)
            .gap(8)
            .items_center()
            .children(|ui| {
                let chat = &mut self.data.chats[index];
                if waiting
                    && let Some(run) = &mut chat.live.run
                    && let Some(form) = run.questions.first_mut()
                {
                    self.focused = false;
                    ui.key(("ask", chat.live.id), |ui| form.draw(ui, &run.job, l, w, h));
                } else {
                    self.studio_bar(ui, w);
                    self.suggested_followup(ui, w);
                    self.composer(ui, w, h < 700.);
                }
            });
    }
}

#[test]
fn rate_uses_total_output_and_unrounded_milliseconds() {
    assert_eq!(
        output_rate(1773, Some(18000), Lang::Zh).as_deref(),
        Some("98.5 词元/秒")
    );
    assert_eq!(
        output_rate(12, Some(125), Lang::En).as_deref(),
        Some("96.0 tokens/s")
    );
    assert_eq!(
        output_rate(1, Some(60000), Lang::En).as_deref(),
        Some("<0.1 tokens/s")
    );
    assert!(output_rate(1, None, Lang::En).is_none());
    assert!(output_rate(1, Some(0), Lang::En).is_none());
    assert!(output_rate(0, Some(1), Lang::En).is_none());
}

#[test]
fn localized_wall_clock() {
    use chrono::TimeZone;
    let at = Local
        .with_ymd_and_hms(2026, 12, 19, 15, 7, 9)
        .single()
        .unwrap()
        .timestamp_millis();
    assert_eq!(
        completed_at(at, Lang::Zh).unwrap(),
        "2026年12月19日 15:07:09 完成"
    );
    assert_eq!(
        completed_at(at, Lang::En).unwrap(),
        "Completed Dec 19, 2026 at 3:07:09 PM"
    );
}
