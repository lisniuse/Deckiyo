use super::*;
use crate::agents::Agent;

#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    Default,
    Session,
}

impl Mode {
    fn available_for(self, agent: Agent) -> bool {
        agent.features().permissions
            && (self != Mode::Chat || agent.features().chat_only)
            && (self != Mode::Edit || agent != Agent::Muse)
    }

    pub(crate) fn label_for(self, agent: Agent, l: Lang) -> &'static str {
        match (self, agent) {
            (Mode::Read, Agent::Muse) => l.t("muse_ask"),
            (Mode::Read, a) if a == Agent::Claude || a.builtin_acp() => l.t("agent_plan"),
            _ => self.label(l),
        }
    }
    fn symbol(self) -> I {
        match self {
            Self::Read => I::ShieldCheck,
            Self::Edit => I::Edit,
            Self::Chat => I::MessageCircle,
            Self::Yolo => I::Unlock,
        }
    }
}

impl Deck {
    pub(crate) fn backend_default_mode(&self, backend: Agent) -> Mode {
        if backend.native() {
            return self.data.default_mode;
        }
        self.data
            .backend_modes
            .get(&backend)
            .copied()
            .filter(|mode| mode.available_for(backend))
            .unwrap_or_default()
    }

    fn set_backend_default_mode(&mut self, backend: Agent, mode: Mode) {
        if !mode.available_for(backend) {
            return;
        }
        if backend.native() {
            self.set_default_mode(mode);
            return;
        }
        let previous = self.data.backend_modes.insert(backend, mode);
        if !self.save_preferences() {
            if let Some(old) = previous {
                self.data.backend_modes.insert(backend, old);
            } else {
                self.data.backend_modes.remove(&backend);
            }
            return;
        }
        if self.agent() == backend {
            self.mode_override = None;
        }
    }

    pub fn permission_picker(&mut self, ui: &mut Ui<'_>, scope: Scope) {
        match scope {
            Scope::Session => self.draw_permission_picker(ui, scope, self.agent()),
            Scope::Default => self.backend_permission_picker(ui, Agent::CodeWhale),
        }
    }

    pub(crate) fn backend_permission_picker(&mut self, ui: &mut Ui<'_>, backend: Agent) {
        if backend != Agent::Acp {
            self.draw_permission_picker(ui, Scope::Default, backend);
        }
    }

    fn draw_permission_picker(&mut self, ui: &mut Ui<'_>, scope: Scope, backend: Agent) {
        let l = self.data.lang;
        let jcode = backend == Agent::Jcode;
        let label = |mode: Mode| mode.label_for(backend, l);
        let hint = |mode: Mode| {
            if backend == Agent::Pi {
                l.t(match mode {
                    Mode::Read => "pi_read",
                    Mode::Edit => "pi_edit",
                    Mode::Yolo => "pi_full",
                    Mode::Chat => "pi_chat",
                })
            } else if mode == Mode::Read && backend == Agent::Muse {
                l.t("muse_ask_hint")
            } else if mode == Mode::Read && backend.builtin_acp() {
                l.t("builtin_plan")
            } else if mode == Mode::Edit && backend == Agent::OpenCode {
                l.t("opencode_build")
            } else if jcode {
                l.t(match mode {
                    Mode::Chat => "jc_chat",
                    Mode::Read => "jc_read",
                    Mode::Edit => "jc_edit",
                    Mode::Yolo => "jc_full",
                })
            } else if !backend.native() {
                l.t(match mode {
                    Mode::Yolo => "agent_full",
                    Mode::Edit => "agent_edit_hint",
                    _ if (backend == Agent::Claude || backend.builtin_acp()) => "agent_plan",
                    _ => "mode_read",
                })
            } else {
                mode.hint(l)
            }
        };
        let current = match scope {
            Scope::Default => self.backend_default_mode(backend),
            Scope::Session => self.mode(),
        };
        let mut theme = ui.theme();
        if current == Mode::Yolo {
            theme.foreground = theme.danger;
        }
        let trigger = ui.with_theme(theme, |ui| {
            let button = ui
                .button(label(current))
                .icon(current.symbol())
                .icon_end(I::ChevronDown)
                .disabled(scope == Scope::Session && self.current_run().is_some())
                .tooltip(hint(current));
            match scope {
                Scope::Default => button
                    .outline()
                    .w(190)
                    .aria_label(l.t("default_permission"))
                    .response(),
                Scope::Session if self.panes.compact() => {
                    button.small().icon_only().ghost().response()
                }
                Scope::Session => button.ghost().response(),
            }
        });
        let mut selected = None;
        ui.dropdown_menu(&trigger).children(|ui| {
            for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
                if !mode.available_for(backend) {
                    continue;
                }
                if mode == Mode::Yolo {
                    ui.menu_separator();
                }
                let item = ui.menu_item(label(mode));
                let item = if mode == Mode::Yolo && current == mode {
                    item.danger()
                } else {
                    item
                };
                if item
                    .icon(if current == mode {
                        I::Check
                    } else {
                        mode.symbol()
                    })
                    .tooltip(hint(mode))
                    .clicked()
                    && mode != current
                {
                    selected = Some(mode);
                }
            }
        });
        let Some(mode) = selected else { return };
        match (scope, mode) {
            (Scope::Default, Mode::Edit | Mode::Yolo) => {
                ui.open_dialog(("permission-default", backend.short(), mode == Mode::Yolo));
            }
            (Scope::Session, Mode::Edit) => ui.open_dialog("edit"),
            (Scope::Session, Mode::Yolo) => ui.open_dialog("yolo"),
            (Scope::Default, _) => self.set_backend_default_mode(backend, mode),
            (Scope::Session, _) => self.mode_override = Some(mode),
        }
        ui.request_repaint();
    }

    pub fn permission_dialogs(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if ui
            .alert_dialog("edit", l.t("mode_edit"))
            .description(l.t(if self.agent() == agents::Agent::Jcode {
                "jc_edit"
            } else if self.agent() == Agent::Pi {
                "pi_edit"
            } else if self.agent().native() {
                "edit_hint"
            } else {
                "agent_edit_hint"
            }))
            .cancel(l.t("cancel"))
            .confirm(l.t("edit_accept"))
            .confirmed()
        {
            self.mode_override = Some(Mode::Edit);
        }
        if ui
            .alert_dialog("yolo", l.t("yolo_ask"))
            .description(format!(
                "{}\n\n{}",
                self.data.cwd.display(),
                l.t(if self.agent() == agents::Agent::Jcode {
                    "jc_full"
                } else if self.agent() == Agent::Pi {
                    "pi_full"
                } else if !self.agent().native() {
                    "agent_full"
                } else {
                    "yolo_hint"
                })
            ))
            .cancel(l.t("cancel"))
            .confirm(l.t("yolo_confirm"))
            .danger()
            .confirmed()
        {
            self.mode_override = Some(Mode::Yolo);
        }
        // Bind confirmation to the backend that opened it. The user may be
        // editing a different backend than the one serving the active chat.
        for backend in Agent::ALL {
            for mode in [Mode::Edit, Mode::Yolo] {
                let full = mode == Mode::Yolo;
                let key = ("permission-default", backend.short(), full);
                if !ui.is_dialog_open(key) {
                    continue;
                }
                let title = l.t(if full {
                    "default_yolo_ask"
                } else {
                    "default_edit_ask"
                });
                let help = if backend.native() {
                    l.t(if full {
                        "default_yolo_help"
                    } else {
                        "default_edit_help"
                    })
                    .to_owned()
                } else {
                    let scope = l
                        .t("backend_permission_scope")
                        .replace("{agent}", backend.name());
                    let risk = l.t(match (backend, full) {
                        (Agent::Pi, false) => "pi_edit",
                        (Agent::Pi, true) => "pi_full",
                        (Agent::OpenCode, false) => "opencode_build",
                        (Agent::Jcode, false) => "jc_edit",
                        (Agent::Jcode, true) => "backend_permission_jcode_full",
                        (_, true) => "agent_full",
                        (Agent::Claude, false) => "backend_permission_claude_edit",
                        _ => "backend_permission_codex_edit",
                    });
                    format!("{scope}\n\n{risk}")
                };
                let alert = ui
                    .alert_dialog(key, title)
                    .description(help)
                    .cancel(l.t("cancel"))
                    .confirm(l.t("set_default_permission"));
                if (if full { alert.danger() } else { alert }).confirmed() {
                    self.set_backend_default_mode(backend, mode);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Context, Offscreen, accesskit::Role};
    use serde_json::json;

    #[test]
    fn persisted_modes_are_per_backend_and_fail_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(tmp.path().into());
        app.data = serde_json::from_value(json!({"default_mode":"Yolo"})).unwrap();
        assert_eq!(app.mode(), Mode::Yolo);
        for agent in [Agent::Codex, Agent::Jcode, Agent::Claude, Agent::Acp] {
            app.select_agent(agent);
            assert_eq!(app.mode(), Mode::Read);
        }
        app.select_agent(Agent::Jcode);
        app.mode_override = Some(Mode::Edit);
        app.set_backend_default_mode(Agent::Codex, Mode::Yolo);
        app.set_backend_default_mode(Agent::Claude, Mode::Edit);
        assert_eq!(app.mode(), Mode::Edit);
        app.set_backend_default_mode(Agent::Jcode, Mode::Chat);
        assert_eq!(app.mode(), Mode::Chat);
        assert_eq!(app.mode_override, None);
        app.set_backend_default_mode(Agent::Acp, Mode::Yolo);
        app.set_backend_default_mode(Agent::Claude, Mode::Chat);
        let path = tmp.path().join("config.json");
        let mut restored = Deck::new();
        restored.data = crate::state::read(path.clone()).unwrap();
        for (agent, mode) in [
            (Agent::CodeWhale, Mode::Yolo),
            (Agent::Codex, Mode::Yolo),
            (Agent::Claude, Mode::Edit),
            (Agent::Acp, Mode::Read),
            (Agent::Jcode, Mode::Chat),
        ] {
            restored.select_agent(agent);
            assert_eq!(restored.mode(), mode);
        }
        restored.file = Some(path);
        restored.mode_override = Some(Mode::Read);
        restored.set_backend_default_mode(Agent::Jcode, Mode::Yolo);
        assert!(!restored.notice.is_empty());
        assert_eq!(restored.mode(), Mode::Read);
        assert_eq!(restored.backend_default_mode(Agent::Jcode), Mode::Chat);
        restored.data=serde_json::from_value(json!({"backend_modes":{"acp":"Yolo","claude":"Chat","codex":"Chat","code_whale":"Yolo"}})).unwrap();
        for agent in Agent::ALL {
            assert_eq!(restored.backend_default_mode(agent), Mode::Read);
        }
    }

    #[test]
    fn changing_defaults_preserves_running_turn_and_clears_only_same_agent_override() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(dir.path().into());
        let mut chat: crate::state::Chat = serde_json::from_value(
            json!({"agent":"codex","title":"fixture","cwd":dir.path(),"turns":[]}),
        )
        .unwrap();
        let (job, _tx, _stop) = crate::engine::Job::simulated();
        chat.turns.push(crate::state::Turn {
            mode: Mode::Read,
            ..Default::default()
        });
        chat.live.run = Some(crate::state::RunningTurn::new(job, None));
        app.data.chats.push(chat);
        app.switch(Some(0));
        app.mode_override = Some(Mode::Read);
        app.set_backend_default_mode(Agent::Claude, Mode::Edit);
        assert_eq!(app.mode_override, Some(Mode::Read));
        app.set_backend_default_mode(Agent::Codex, Mode::Yolo);
        assert_eq!(app.mode(), Mode::Read);
        app.data.chats[0].live.run = None;
        assert_eq!(app.mode(), Mode::Yolo);
        app.mode_override = Some(Mode::Edit);
        app.switch(None);
        assert_eq!(app.mode(), Mode::Yolo);
        app.select_agent(Agent::Claude);
        assert_eq!(app.mode(), Mode::Edit);
        app.switch(Some(0));
        assert_eq!(app.mode(), Mode::Yolo);
        assert_eq!(app.data.chats[0].turns[0].mode, Mode::Read);
    }

    struct Picker(Deck, Agent);
    impl App for Picker {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.backend_permission_picker(ui, self.1);
            self.0.permission_dialogs(ui);
        }
    }
    fn click(
        ctx: &mut Context,
        canvas: &mut Offscreen,
        app: &mut Picker,
        role: Role,
        key: &'static str,
    ) {
        let title = app.0.data.lang.t(key);
        let r = ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, n)| n.role() == role && n.label() == Some(title))
            .find_map(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("Control {title} not found"));
        for phase in 0..4 {
            ctx.input.pointer = Some((((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32));
            ctx.input.down = phase == 1;
            ctx.input.pressed = phase == 1;
            ctx.input.released = phase == 2;
            ctx.frame(canvas, app);
        }
    }
    #[test]
    fn elevated_backend_defaults_require_explicit_targeted_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = Picker(Deck::new(), Agent::Claude);
        app.0.file = Some(tmp.path().into());
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(740., 550., 1.).unwrap();
        for (backend, mode, key) in [
            (Agent::Claude, Mode::Edit, "mode_edit"),
            (Agent::Codex, Mode::Yolo, "mode_yolo"),
            (Agent::Jcode, Mode::Yolo, "mode_yolo"),
        ] {
            app.1 = backend;
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            for accept in [false, true] {
                click(
                    &mut ctx,
                    &mut canvas,
                    &mut app,
                    Role::Button,
                    "default_permission",
                );
                let has_chat = ctx.accessibility().nodes.iter().any(|(_, n)| {
                    n.role() == Role::MenuItem && n.label() == Some(app.0.data.lang.t("mode_chat"))
                });
                assert_eq!(has_chat, backend == Agent::Jcode);
                click(&mut ctx, &mut canvas, &mut app, Role::MenuItem, key);
                assert_eq!(app.0.backend_default_mode(backend), Mode::Read);
                click(
                    &mut ctx,
                    &mut canvas,
                    &mut app,
                    Role::Button,
                    if accept {
                        "set_default_permission"
                    } else {
                        "cancel"
                    },
                );
                assert_eq!(
                    app.0.backend_default_mode(backend),
                    if accept { mode } else { Mode::Read }
                );
                assert_eq!(app.0.mode(), Mode::Read);
            }
        }
    }
}
