use super::*;
use chrono::Local;

#[derive(Default)]
pub(crate) struct RecoveryCard {
    compact: bool,
    waiting: bool,
    eligible: bool,
    can_pick_once: bool,
    one_message: Option<String>,
    action: Option<Action>,
    model: Option<cpui::Response>,
}

#[derive(Clone, Copy)]
enum Action {
    Continue,
    Handoff,
    Restart,
    Compact,
    Settings,
    Providers,
    Output,
    Wait,
    Cancel,
    Revert,
}
impl Action {
    fn label(self) -> &'static str {
        match self {
            Self::Continue => "relay_continue",
            Self::Handoff => "relay_share",
            Self::Restart => "relay_restart",
            Self::Compact => "desk_compact",
            Self::Settings => "settings",
            Self::Providers => "routes",
            Self::Output => "output_group",
            Self::Wait => "relay_wait",
            Self::Cancel => "relay_cancel_wait",
            Self::Revert => "relay_revert_model",
        }
    }
}

impl RecoveryCard {
    pub(crate) fn new(app: &Deck, i: usize) -> Self {
        let c = &app.data.chats[i];
        let Some(t) = c.turns.last().filter(|t| !t.error.is_empty()) else {
            return Self::default();
        };
        if c.live.run.is_some() {
            return Self::default();
        }
        let saved = c.session.is_some() && !app.workspaces.temporary(&c.cwd);
        Self {
            compact: saved && app.caps().compact == Support::Native,
            waiting: app.quota_waiting(c).is_some(),
            one_message: c.live.next_model.as_ref().map(|m| m.model.clone()),
            can_pick_once: matches!(c.agent, Agent::Claude | Agent::Codex)
                && Failure::get(t) == Failure::Quota
                && !c.live.flow.editing()
                && c.live.flow.queue.is_empty(),
            eligible: saved
                && app.data.allow_quota_wait
                && !c.external
                && !t.imported
                && !t.trace.inherited
                && app.file.is_some()
                && matches!(c.agent, Agent::Codex | Agent::Claude),
            ..Self::default()
        }
    }

    fn button(&mut self, ui: &mut Ui<'_>, action: Action, l: Lang, primary: bool) {
        let item = ui.button(l.t(action.label())).small();
        if (if primary {
            item.primary()
        } else {
            item.outline()
        })
        .clicked()
        {
            self.action = Some(action);
        }
    }

    pub(crate) fn draw(&mut self, ui: &mut Ui<'_>, t: &Turn, agent: Agent, l: Lang, w: f32) {
        use Action::*;
        let cause = Failure::get(t);
        let theme = ui.theme();
        let at = (cause == Failure::Quota)
            .then(|| t.trace.reset_time())
            .flatten();
        let mut ready = false;
        parts::card(ui, |ui| {
            crate::conversation::turn_error(ui, t, agent, l);
            if let Some(at) = at
                && let Some(date) = wait::when(at, l)
            {
                let secs = at.saturating_sub(Local::now().timestamp());
                ready = secs > 0;
                let remaining = if secs > 0 {
                    ui.request_repaint_after(Duration::from_secs(if secs > 3600 { 30 } else { 1 }));
                    if secs > 3600 {
                        l.t("relay_clock")
                            .replace("{h}", &(secs / 3600).to_string())
                            .replace("{m}", &format!("{:02}", secs % 3600 / 60))
                    } else {
                        format!("{:02}:{:02}", secs / 60, secs % 60)
                    }
                } else {
                    l.t("relay_due").to_owned()
                };
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    ui.icon(I::Clock).size(15).text_color(theme.warning);
                    ui.text(
                        l.t(if self.waiting {
                            "relay_scheduled"
                        } else {
                            "relay_reset"
                        })
                        .replace("{when}", &date)
                        .replace("{time}", &remaining),
                    )
                    .text_size(13)
                    .font_medium()
                    .w_fill()
                    .text_color(theme.warning);
                });
            } else if cause == Failure::Quota {
                ui.text(l.t("relay_reset_unknown"))
                    .text_size(12)
                    .w_fill()
                    .muted();
            }
            if self.waiting {
                self.button(ui, Cancel, l, false);
                return;
            }
            if let Some(model) = &self.one_message {
                let text = l.t("relay_next_model").replace("{model}", model);
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(&text)
                        .text_size(13)
                        .w_fill()
                        .truncate()
                        .tooltip(&text);
                    self.button(ui, Revert, l, false);
                });
            }
            let first = match cause {
                Failure::Quota if ready && self.eligible && self.one_message.is_none() => Wait,
                Failure::Context | Failure::Compaction if self.compact => Compact,
                Failure::Context | Failure::Compaction => Restart,
                Failure::Auth | Failure::Billing => Providers,
                Failure::Disconnected
                    if [Lang::En, Lang::Zh]
                        .iter()
                        .any(|l| t.error == l.t("no_session")) =>
                {
                    Restart
                }
                _ => Continue,
            };
            let second = match cause {
                Failure::Output => Some(Output),
                Failure::Disconnected | Failure::Offline => Some(Settings),
                Failure::Context | Failure::Compaction if self.compact => Some(Restart),
                _ => None,
            };
            let model = matches!(cause, Failure::Quota | Failure::Billing | Failure::Auth);
            ui.row().gap(7).w_fill().items_center().children(|ui| {
                self.button(ui, first, l, true);
                if let Some(action) = second {
                    self.button(ui, action, l, false);
                }
                if model {
                    self.model = Some(
                        ui.button(l.t("relay_model"))
                            .small()
                            .outline()
                            .icon_end(I::ChevronDown)
                            .response(),
                    );
                }
                if w >= 475. || (!model && second.is_none()) {
                    self.button(ui, Handoff, l, false);
                }
            });
            if w < 475. && (model || second.is_some()) {
                self.button(ui, Handoff, l, false);
            }
        });
    }

    pub(crate) fn dispatch(self, app: &mut Deck, ui: &mut Ui<'_>, live: u64) {
        let Some(i) = app.selected.filter(|&i| app.data.chats[i].live.id == live) else {
            return;
        };
        if let Some(trigger) = self.model {
            if app.agent().native() {
                app.model_menu(ui, &trigger);
            } else {
                app.picker_options(ui, &trigger, self.can_pick_once);
            }
        }
        match self.action {
            None => {}
            Some(Action::Continue) => app.resume_draft(app.data.chats[i].turns.len() - 1),
            Some(Action::Handoff) => app.open_handoff(ui, live, false),
            Some(Action::Restart) => app.open_handoff(ui, live, true),
            Some(Action::Wait) => app.request_quota_wait(ui, i),
            Some(Action::Cancel) => app.cancel_quota_wait(i),
            Some(Action::Revert) => app.revert_next_model(),
            Some(Action::Compact) => {
                app.open_desk(ui, Page::Context);
                app.studio.settings.confirm = true;
            }
            Some(Action::Settings) => app.agent_settings(ui, app.agent()),
            Some(Action::Providers) => app.open_backend_models(ui),
            Some(Action::Output) => {
                let a = app.agent();
                app.agent_settings(ui, a);
                if a.native() {
                    app.prefs.query = app.data.lang.t("output_group").into();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::tests::sample;
    use crate::tests::{click_control, preview};
    use cpui::{Context, Offscreen};

    #[test]
    fn failure_actions_use_the_current_chat_and_never_send_diagnostics() {
        for (error, key) in [
            ("context_length_exceeded", "desk_compact"),
            ("invalid api key", "routes"),
            ("timeout: private diagnostic", "relay_continue"),
            ("output limit reached", "relay_share"),
            ("HTTP 429: too many requests", "relay_model"),
        ] {
            let d = tempfile::tempdir().unwrap();
            let mut app = sample(d.path());
            let t = &mut app.data.chats[0].turns[0];
            t.error = error.into();
            t.trace.plan.clear();
            let mut theme = crate::theme(false);
            theme.motion = 0.;
            let mut ctx = Context::new(theme);
            let mut canvas = Offscreen::new(1060., 790., 1.).unwrap();
            for _ in 0..5 {
                ctx.frame(&mut canvas, &mut app);
            }
            click_control(&mut ctx, &mut canvas, &mut app, key);
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, &format!("recovery-{key}"));
            match key {
                "desk_compact" => assert!(app.studio.settings.confirm),
                "routes" => assert_eq!(app.prefs.backend, Agent::Codex),
                "relay_continue" => {
                    assert!(app.draft.contains("检查界面布局"));
                    assert!(!app.draft.contains("private diagnostic"));
                }
                "relay_share" => assert!(app.studio.handoff.is_some()),
                "relay_model" => assert!(
                    ctx.accessibility()
                        .nodes
                        .iter()
                        .any(|(_, n)| n.role() == cpui::accesskit::Role::TextInput)
                ),
                _ => unreachable!(),
            }
            assert!(!app.any_running());
        }
    }
}
