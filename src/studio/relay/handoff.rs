use super::*;
use compose::{LIMIT, Scope};
const DIALOG: &str = "handoff";

#[derive(PartialEq)]
struct Destination {
    agent: Agent,
    binding: ProviderBinding,
    label: String,
    models: Vec<String>,
    mode: Mode,
}
impl Destination {
    fn read(app: &Deck, agent: Agent) -> Self {
        let binding = app.current_provider_binding(agent);
        let l = app.data.lang;
        let profile = app
            .data
            .agents
            .profiles
            .get(&agent)
            .and_then(|p| p.active());
        let mut label = app.provider_binding_label(&binding);
        let mut models = vec![];
        if agent.native() {
            if app.routes.authenticated("") {
                models.extend(app.routes.options("", &app.models).cloned());
            }
            if !app.routes.active.is_empty() {
                label = app.routes.active.clone();
            }
        } else {
            if let Some(p) = profile {
                if !p.model.is_empty() {
                    models.push(p.model.clone());
                }
                if let Ok(uri) = p.value.parse::<ureq::http::Uri>()
                    && let Some(host) = uri.host()
                {
                    label.push_str(&format!(" ({host})"));
                }
            }
            if models.is_empty()
                && let Some(m) = app.data.agents.models.get(&agent)
                && !m.is_empty()
            {
                models.push(m.clone());
            }
            if models.is_empty() {
                models.push(String::new());
            }
            if let Some(p) = profile {
                for m in &p.models {
                    if !m.is_empty() && !models.contains(m) {
                        models.push(m.clone());
                    }
                }
            }
        }
        if models.is_empty() {
            models.push(String::new());
        }
        if !agent.features().permissions {
            label = l.t("relay_managed").into();
        }
        Self {
            agent,
            binding,
            label,
            models,
            mode: app.backend_default_mode(agent),
        }
    }

    fn elevated(&self) -> bool {
        !self.agent.features().permissions
            || self.agent == Agent::Muse
            || matches!(self.mode, Mode::Edit | Mode::Yolo)
    }
    fn permission(&self, l: Lang) -> &'static str {
        if !self.agent.features().permissions {
            l.t("relay_managed")
        } else {
            self.mode.label_for(self.agent, l)
        }
    }
}

pub(in crate::studio) struct Handoff {
    source: u64,
    session: Option<String>,
    stamp: u64,
    count: usize,
    destination: Destination,
    model: usize,
    permit: bool,
    scope: Scope,
    include_files: bool,
    text: String,
    alternatives: Vec<(Scope, bool, String)>,
    error: String,
}

impl Handoff {
    fn new(app: &Deck, chat: &Chat, dest: Agent) -> Self {
        let scope = Scope::Recent;
        Self {
            source: chat.live.id,
            session: chat.session.clone(),
            stamp: chat.stamp,
            count: chat.turns.len(),
            destination: Destination::read(app, dest),
            model: 0,
            permit: false,
            scope,
            include_files: false,
            text: compose::compose(chat, scope, false, app.data.lang).unwrap_or_default(),
            alternatives: vec![],
            error: String::new(),
        }
    }

    fn can_send(&self, app: &Deck) -> Result<usize, &'static str> {
        let i = app.selected.ok_or("relay_stale")?;
        let c = &app.data.chats[i];
        let target = &self.destination;
        if c.live.id != self.source
            || c.session != self.session
            || c.stamp != self.stamp
            || c.cwd != app.data.cwd
            || c.turns.len() != self.count
            || c.turns.is_empty()
            || c.live.run.is_some()
            || app.desktop.exiting
            || app.agents.pending_origin.is_some()
            || c.history_notice(app.data.lang, app.syncing.is_some())
                .is_some()
        {
            return Err("relay_stale");
        }
        if !app.agent_available(target.agent) {
            return Err("agent_unavailable");
        }
        if !target.agent.features().temporary && app.workspaces.temporary(&c.cwd) {
            return Err("multi_temp_acp");
        }
        if self.text.trim().is_empty() || self.text.len() > LIMIT || self.text.contains('\0') {
            return Err("relay_size");
        }
        if target != &Destination::read(app, target.agent) || self.model >= target.models.len() {
            return Err("origin_changed");
        }
        if !target.agent.native() {
            app.validate_provider_binding(target.agent, &c.cwd, &target.binding)?;
        }
        if target.elevated() && !self.permit {
            return Err("relay_permit");
        }
        Ok(i)
    }

    fn select_scope(&mut self, scope: Scope, files: bool, chat: &Chat, l: Lang) {
        let files = files && scope != Scope::Custom;
        if scope == self.scope && files == self.include_files {
            return;
        }
        self.error.clear();
        if scope != self.scope {
            let (included, next) =
                if let Some(i) = self.alternatives.iter().position(|(s, _, _)| *s == scope) {
                    let (_, included, next) = self.alternatives.swap_remove(i);
                    (included, next)
                } else if let Some(text) = compose::compose(chat, scope, false, l) {
                    (false, text)
                } else {
                    self.error = l.t("relay_overflow").into();
                    return;
                };
            self.alternatives.push((
                self.scope,
                self.include_files,
                std::mem::replace(&mut self.text, next),
            ));
            self.scope = scope;
            self.include_files = included;
        }
        // Never regenerate an edited body to toggle paths. The user may
        // already have removed sensitive text from this exact preview.
        if files != self.include_files {
            let mut appendix = String::new();
            compose::files(&mut appendix, chat, l);
            if files {
                if appendix.is_empty() {
                    self.error = l.t("relay_no_paths").into();
                    return;
                }
                if self.text.len() + appendix.len() > LIMIT {
                    self.error = l.t("relay_overflow").into();
                    return;
                }
                self.text.push_str(&appendix);
            } else if !appendix.is_empty() {
                if let Some(pos) = self.text.rfind(&appendix) {
                    self.text.replace_range(pos..pos + appendix.len(), "");
                } else {
                    // The user may have redacted the paths or replaced the entire
                    // message. Keep their work, uncheck the option and flag it.
                    self.error = l.t("relay_edited_paths").into();
                }
            }
            self.include_files = files;
        }
    }

    fn target_row(&mut self, ui: &mut Ui<'_>, app: &Deck, chat: &Chat) {
        let l = app.data.lang;
        let t = ui.theme();
        let current = self.destination.agent;
        let mut target = current;
        ui.row().items_center().gap(8).w_fill().children(|ui| {
            ui.image(chat.agent.icon(t.is_dark())).size(18, 18);
            ui.text(chat.agent.name()).font_medium().truncate();
            ui.icon(I::ArrowRight)
                .text_color(t.muted_foreground)
                .size(16);
            let trigger = ui
                .button(current.name())
                .icon(current.icon(t.is_dark()))
                .icon_end(I::ChevronDown)
                .outline()
                .w_fill()
                .response();
            ui.dropdown_menu(&trigger).children(|ui| {
                for a in Agent::ALL {
                    let unavailable =
                        !a.features().temporary && app.workspaces.temporary(&chat.cwd);
                    if a.menu_item(ui, a.name(), current, unavailable) {
                        target = a;
                    }
                }
            });
        });
        if target != current {
            self.destination = Destination::read(app, target);
            self.model = 0;
            self.error.clear();
            self.permit = false;
        }
        ui.row().items_center().gap(8).w_fill().children(|ui| {
            ui.text(l.t("model")).muted().text_size(13);
            let options = self
                .destination
                .models
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    (
                        i,
                        if m.is_empty() {
                            l.t("default_model")
                        } else {
                            m.as_str()
                        },
                    )
                })
                .collect::<Vec<_>>();
            ui.select(&mut self.model, &options)
                .aria_label(l.t("model"))
                .w_fill();
            let color = if self.destination.elevated() {
                t.warning
            } else {
                t.ring
            };
            parts::badge(ui, I::ShieldCheck, color, self.destination.permission(l));
        });
        ui.text(format!(
            "{} · {}",
            self.destination.label,
            chat.cwd.display()
        ))
        .text_size(12)
        .w_fill()
        .muted()
        .selectable();
    }

    fn editor(&mut self, ui: &mut Ui<'_>, l: Lang, c: &Chat, rows: u32) {
        let mut scope = self.scope;
        let mut files = self.include_files;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.select(
                &mut scope,
                &[
                    (Scope::Recent, l.t("relay_recent")),
                    (Scope::Requests, l.t("relay_requests")),
                    (Scope::Full, l.t("relay_full")),
                    (Scope::Custom, l.t("relay_custom")),
                ],
            )
            .w_fill()
            .aria_label(l.t("relay_scope"));
            if scope != Scope::Custom {
                ui.checkbox(&mut files, l.t("relay_files"));
            }
        });
        self.select_scope(scope, files, c, l);
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(l.t("relay_preview")).text_size(13).font_semibold();
            ui.spacer();
            ui.text(format!(
                "{} / {} KiB",
                (self.text.len() as f64 * 10.0 / 1024.).ceil() / 10.,
                LIMIT / 1024
            ))
            .muted()
            .text_size(12);
        });
        ui.key((self.source, self.scope as u8, self.include_files), |ui| {
            ui.textarea(&mut self.text)
                .multiline(rows)
                .aria_label(l.t("relay_preview"))
                .w_fill()
                .response();
        });
        ui.text(l.t("relay_privacy")).muted().text_size(12).w_fill();
        if self.destination.elevated() {
            if self.destination.agent == Agent::Muse && self.destination.mode == Mode::Read {
                ui.text(l.t("muse_ask_hint")).text_size(12).w_fill().muted();
            }
            ui.checkbox(&mut self.permit, l.t("relay_permit"));
        }
    }
}

impl Deck {
    pub(crate) fn open_handoff(&mut self, ui: &mut Ui<'_>, live: u64, restart: bool) {
        let Some(i) = self.data.chats.iter().position(|c| c.live.id == live) else {
            return;
        };
        if self.data.chats[i].live.run.is_some() || self.data.chats[i].turns.is_empty() {
            return;
        }
        if self.selected != Some(i) {
            self.switch(Some(i));
        }
        let chat = &self.data.chats[i];
        let temporary = self.workspaces.temporary(&chat.cwd);
        let target = if restart {
            chat.agent
        } else {
            Agent::ALL
                .into_iter()
                .filter(|&a| a != chat.agent && (!temporary || a.features().temporary))
                .find(|&a| self.agent_available(a))
                .unwrap_or(chat.agent)
        };
        self.studio.handoff = Some(Handoff::new(self, chat, target));
        ui.open_dialog(DIALOG);
    }

    fn send_handoff(&mut self, form: &Handoff) -> Result<(), String> {
        let l = self.data.lang;
        let i = form.can_send(self).map_err(|key| l.t(key).to_owned())?;
        let destination = &form.destination;
        let model = destination.models[form.model].clone();
        let c = &self.data.chats[i];
        let previous = (self.data.model.clone(), self.mode_override, self.effort);
        let title = format!(
            "{} · {}",
            destination.agent.name(),
            state::short(&c.title, 60)
        );
        let child = Chat {
            agent: destination.agent,
            title: title.clone(),
            external: false,
            local_pin: false,
            cwd: c.cwd.clone(),
            session: None,
            stamp: history::now(),
            provider: String::new(),
            turns: vec![],
            live: Default::default(),
        };
        let live = child.live.id;
        let index = self.data.chats.len();
        // A confirmed handoff supersedes the previous one-shot continuation.
        // Claim its cancellation on disk before starting another agent.
        let prior = form
            .session
            .as_ref()
            .and_then(|id| self.data.quota_waits.remove(id));
        if prior.is_some() && !self.save_preferences() {
            return Err(l.t("save_fail").into());
        }
        self.data.chats.push(child);
        self.switch(Some(index));
        self.data.model = model;
        self.draft = form.text.clone();
        self.notice.clear();
        self.send();
        if self.data.chats[0].live.id != live || self.current_run().is_none() {
            self.switch(Some(i));
            self.data.chats.pop();
            if let (Some(id), Some(wait)) = (&form.session, prior) {
                self.data.quota_waits.insert(id.clone(), wait);
                self.save_preferences();
            }
            (self.data.model, self.mode_override, self.effort) = previous;
            return Err(if self.notice.is_empty() {
                l.t("relay_stale").to_owned()
            } else {
                self.notice.clone()
            });
        }
        // send moves the new row to the front, leaving the source at i + 1.
        let link = self.anchor(i + 1, form.count - 1, false);
        let child = &mut self.data.chats[0];
        child.title = title;
        let trace = &mut child.turns[0].trace;
        trace.parent = Some(link);
        trace.transfer = true;
        self.save();
        self.flush_drafts();
        Ok(())
    }

    pub(crate) fn handoff_header(&mut self, ui: &mut Ui<'_>, i: usize) {
        let l = self.data.lang;
        let c = &self.data.chats[i];
        let live = c.live.id;
        let trigger = ui
            .button(l.t("relay_title"))
            .ghost()
            .icon(I::ArrowLeftRight)
            .icon_only()
            .tooltip(l.t("relay_title"))
            .disabled(c.turns.is_empty())
            .response();
        let mut open = false;
        let mut visit = None;
        let dark = ui.theme().is_dark();
        ui.dropdown_menu(&trigger)
            .align(cpui::Align::End)
            .children(|ui| {
                open = ui
                    .menu_item(l.t("relay_title"))
                    .icon(I::ArrowRight)
                    .disabled(c.live.run.is_some())
                    .clicked();
                if let Some(link) = c
                    .turns
                    .first()
                    .filter(|t| t.trace.transfer)
                    .and_then(|t| t.trace.parent.as_ref())
                    && let Some(parent) = self.data.chats.iter().find(|p| team::linked(p, link))
                    && ui
                        .menu_item(format!(
                            "{} · {}",
                            l.t("desk_parent"),
                            state::short(&parent.title, 36)
                        ))
                        .icon(I::ArrowLeft)
                        .clicked()
                {
                    visit = Some((parent.live.id, Some(link.turn)));
                }
                for child in self
                    .data
                    .chats
                    .iter()
                    .filter(|s| {
                        s.turns.first().is_some_and(|t| {
                            t.trace.transfer
                                && t.trace.parent.as_ref().is_some_and(|p| team::linked(c, p))
                        })
                    })
                    .take(8)
                {
                    if ui
                        .menu_item(state::short(&child.title, 44))
                        .icon(child.agent.icon(dark))
                        .clicked()
                    {
                        visit = Some((child.live.id, None));
                    }
                }
            });
        if open {
            self.open_handoff(ui, live, false);
        }
        if let Some((id, turn)) = visit {
            self.visit_chat(id, turn);
        }
    }

    pub(crate) fn handoff_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(mut form) = self.studio.handoff.take() else {
            return;
        };
        let Some(i) = self
            .data
            .chats
            .iter()
            .position(|c| c.live.id == form.source)
        else {
            ui.close_dialog(DIALOG);
            return;
        };
        let chat = &self.data.chats[i];
        let l = self.data.lang;
        let t = ui.theme();
        let (ww, wh) = ui.window_size();
        let (w, h) = ((ww - 40.).clamp(370., 676.), (wh - 50.).clamp(340., 692.));
        let mut send = false;
        let mut settings = false;
        let mut available = false;
        crate::preferences::panel(ui, DIALOG, w, h, |ui| {
            ui.row()
                .px(18)
                .w_fill()
                .h(50)
                .gap(9)
                .items_center()
                .children(|ui| {
                    ui.icon(I::ArrowLeftRight).size(18).text_color(t.accent);
                    ui.text(l.t("relay_title")).font_semibold().text_size(16);
                    ui.spacer();
                    if icon(ui, I::Close, l.t("close")) {
                        ui.close_dialog(DIALOG);
                    }
                });
            line(ui);
            ui.scroll().fill().p(18).gap(12).children(|ui| {
                parts::card(ui, |ui| form.target_row(ui, self, chat));
                available = self.agent_available(form.destination.agent);
                if !available {
                    ui.text(l.t("agent_unavailable"))
                        .text_size(13)
                        .muted()
                        .w_fill();
                }
                form.editor(ui, l, chat, ((h - 423.) / 19.).clamp(4., 13.) as u32);
                if self.quota_waiting(chat).is_some() {
                    ui.text(l.t("relay_supersede"))
                        .text_size(12)
                        .text_color(t.warning)
                        .w_fill();
                }
                if !form.error.is_empty() {
                    ui.text(&form.error)
                        .text_size(13)
                        .text_color(t.danger)
                        .w_fill()
                        .selectable();
                }
            });
            line(ui);
            ui.row()
                .w_fill()
                .h(57)
                .px(16)
                .gap(7)
                .items_center()
                .children(|ui| {
                    if !available {
                        settings = ui
                            .button(l.t("settings"))
                            .ghost()
                            .icon(I::Gear)
                            .tooltip(l.t("agent_unavailable"))
                            .clicked();
                    }
                    ui.spacer();
                    if ui.button(l.t("cancel")).ghost().clicked() {
                        ui.close_dialog(DIALOG);
                    }
                    send = ui
                        .button(l.t("relay_send"))
                        .primary()
                        .disabled(
                            !available
                                || form.text.trim().is_empty()
                                || form.text.len() > LIMIT
                                || form.destination.elevated() && !form.permit,
                        )
                        .clicked();
                });
        });
        if settings {
            ui.close_dialog(DIALOG);
            self.agent_settings(ui, form.destination.agent);
        } else if send {
            match self.send_handoff(&form) {
                Ok(()) => ui.close_dialog(DIALOG),
                Err(message) => form.error = message,
            }
        }
        if ui.is_dialog_open(DIALOG) {
            self.studio.handoff = Some(form);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::tests::sample;
    use crate::tests::{click_control, click_menu_item, preview};
    use cpui::{Context, Offscreen};

    fn fixture(dir: &Path) -> Deck {
        let mut app = sample(dir);
        let synthetic = dir.join("mock.exe");
        fs::write(&synthetic, []).unwrap();
        app.data
            .agents
            .paths
            .insert(Agent::Claude, synthetic.clone());
        app.data.agents.paths.insert(Agent::Muse, synthetic.clone());
        app.data.agents.paths.insert(Agent::Acp, synthetic);
        app.data
            .agents
            .models
            .insert(Agent::Claude, "demo-compact".into());
        app.data.model = "source-model".into();
        app.mode_override = Some(Mode::Yolo);
        app.draft = "Unsent draft".into();
        app
    }

    #[test]
    fn revalidate_source_destination_and_permissions_before_sharing() {
        let d = tempfile::tempdir().unwrap();
        let mut app = fixture(d.path());
        let h = Handoff::new(&app, &app.data.chats[0], Agent::Claude);
        assert_eq!(h.destination.mode, Mode::Read);
        assert_eq!(h.can_send(&app), Ok(0));
        app.data.agents.models.insert(Agent::Claude, "new".into());
        assert_eq!(h.can_send(&app), Err("origin_changed"));
        app.data
            .agents
            .models
            .insert(Agent::Claude, "demo-compact".into());
        app.data.backend_modes.insert(Agent::Claude, Mode::Edit);
        assert_eq!(h.can_send(&app), Err("origin_changed"));
        for agent in [Agent::Claude, Agent::Acp, Agent::Muse] {
            let mut edited = Handoff::new(&app, &app.data.chats[0], agent);
            if agent == Agent::Muse {
                assert_eq!(
                    edited.destination.permission(Lang::En),
                    Lang::En.t("muse_ask")
                );
            }
            assert_eq!(edited.can_send(&app), Err("relay_permit"));
            edited.permit = true;
            assert_eq!(edited.can_send(&app), Ok(0));
        }
        app.data.chats[0].stamp += 1;
        assert_eq!(h.can_send(&app), Err("relay_stale"));
        assert!(!app.any_running());
    }

    #[test]
    fn handoff_uses_a_fresh_session_and_keeps_drafts_and_permissions_separate() {
        let d = tempfile::tempdir().unwrap();
        let mut app = fixture(d.path());
        let key = (Agent::Claude, app.data.cwd.clone());
        app.new_drafts
            .insert(key.clone(), ("different draft".into(), vec![]));
        let mut h = Handoff::new(&app, &app.data.chats[0], Agent::Claude);
        h.text = "Keep the blue theme".into();
        app.send_handoff(&h).unwrap();
        let child = &app.data.chats[0];
        assert!(child.session.is_none());
        assert_ne!(child.live.id, h.source);
        assert_eq!(child.agent, Agent::Claude);
        assert_eq!(child.turns[0].prompt, h.text);
        assert_eq!(child.turns[0].model, "demo-compact");
        assert_eq!(child.turns[0].mode, Mode::Read);
        assert!(child.turns[0].trace.transfer);
        let link = child.turns[0].trace.parent.as_ref().unwrap();
        assert!(team::linked(&app.data.chats[1], link));
        assert_eq!(app.data.chats[1].live.draft, "Unsent draft");
        assert_eq!(app.new_drafts[&key].0, "different draft");
        assert_eq!(app.timeline(), vec![0]);
        // The empty fixture cannot run a real CLI.
        let end = Instant::now() + Duration::from_secs(5);
        while app.any_running() && Instant::now() < end {
            app.poll();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.any_running());
        assert!(!app.data.chats[0].turns[0].error.is_empty());
        app.switch(Some(1));
        assert_eq!(app.draft, "Unsent draft");
        assert_eq!(app.agent(), Agent::Codex);
    }

    #[test]
    fn toggling_file_paths_never_undoes_preview_redactions() {
        let d = tempfile::tempdir().unwrap();
        let mut app = fixture(d.path());
        let chat = &mut app.data.chats[0];
        chat.turns[0].prompt = "private example".into();
        chat.turns[0].activity.tools.push(crate::activity::Tool {
            name: "edit".into(),
            status: crate::activity::Status::Success,
            input: json!({"path":"src/view.rs"}).to_string(),
            ..Default::default()
        });
        let c = &app.data.chats[0];
        let mut h = Handoff::new(&app, c, Agent::Claude);
        h.text = "reviewed".into();
        h.select_scope(Scope::Recent, true, c, Lang::En);
        assert!(h.text.contains("src/view.rs") && !h.text.contains("private"));
        h.text.insert_str(0, "safe ");
        h.select_scope(Scope::Custom, false, c, Lang::En);
        h.select_scope(Scope::Recent, false, c, Lang::En);
        assert_eq!(h.text, "safe reviewed");
        assert!(!h.include_files);
        h.select_scope(Scope::Recent, true, c, Lang::En);
        h.text = "manually rewritten".into();
        h.select_scope(Scope::Recent, false, c, Lang::En);
        assert_eq!(h.text, "manually rewritten");
        assert!(!h.include_files && !h.error.is_empty());
    }

    #[test]
    fn preview_is_editable_and_cancels_without_sending() {
        for (l, tag) in [(Lang::Zh, "zh"), (Lang::En, "en")] {
            let d = tempfile::tempdir().unwrap();
            let mut app = fixture(d.path());
            app.data.lang = l;
            app.data.cwd = "Atlas".into();
            app.data.chats[0].cwd = app.data.cwd.clone();
            if l == Lang::En {
                let chat = &mut app.data.chats[0];
                chat.title = "Review keyboard navigation".into();
                chat.turns[0].prompt = "Review keyboard navigation".into();
                chat.turns[0].answer = "The menu needs an Escape handler.".into();
            }
            let mut theme = crate::theme(false);
            theme.motion = 0.;
            let mut ctx = Context::new(theme);
            let mut canvas = Offscreen::new(1180., 800., 1.).unwrap();
            for _ in 0..5 {
                ctx.frame(&mut canvas, &mut app);
            }
            click_control(&mut ctx, &mut canvas, &mut app, "relay_title");
            for _ in 0..3 {
                ctx.frame(&mut canvas, &mut app);
            }
            click_menu_item(&mut ctx, &mut canvas, &mut app, "relay_title");
            for _ in 0..5 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, &format!("handoff-{tag}"));
            let f = app.studio.handoff.as_mut().unwrap();
            f.text = "My edits".into();
            f.select_scope(Scope::Custom, false, &app.data.chats[0], l);
            f.select_scope(Scope::Recent, false, &app.data.chats[0], l);
            assert_eq!(f.text, "My edits");
            click_control(&mut ctx, &mut canvas, &mut app, "cancel");
            assert!(app.studio.handoff.is_none());
            assert_eq!(app.draft, "Unsent draft");
            assert!(!app.any_running());
        }
    }
}
