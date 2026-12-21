use super::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Scope {
    Default,
    Session,
}

impl Mode {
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
    pub fn permission_picker(&mut self, ui: &mut Ui<'_>, scope: Scope) {
        let l = self.data.lang;
        use agents::Agent;
        let backend = if scope == Scope::Session {
            self.agent()
        } else {
            Agent::CodeWhale
        };
        let jcode = backend == Agent::Jcode;
        let label = |mode: Mode| {
            if mode == Mode::Read && backend == Agent::Claude {
                l.t("agent_plan")
            } else {
                mode.label(l)
            }
        };
        let hint = |mode: Mode| {
            if jcode {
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
                    _ if backend == Agent::Claude => "agent_plan",
                    _ => "mode_read",
                })
            } else {
                mode.hint(l)
            }
        };
        let current = match scope {
            Scope::Default => self.data.default_mode,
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
                Scope::Default => button.outline().w(190).response(),
                Scope::Session => button.ghost().response(),
            }
        });
        let mut selected = None;
        ui.dropdown_menu(&trigger).children(|ui| {
            for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
                if mode == Mode::Chat && !backend.native() && !jcode {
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
            (Scope::Default, Mode::Edit) => ui.open_dialog("default-edit"),
            (Scope::Default, Mode::Yolo) => ui.open_dialog("default-yolo"),
            (Scope::Session, Mode::Edit) => ui.open_dialog("edit"),
            (Scope::Session, Mode::Yolo) => ui.open_dialog("yolo"),
            (Scope::Default, _) => self.set_default_mode(mode),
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
        if ui
            .alert_dialog("default-edit", l.t("default_edit_ask"))
            .description(l.t("default_edit_help"))
            .cancel(l.t("cancel"))
            .confirm(l.t("set_default_permission"))
            .confirmed()
        {
            self.set_default_mode(Mode::Edit);
        }
        if ui
            .alert_dialog("default-yolo", l.t("default_yolo_ask"))
            .description(l.t("default_yolo_help"))
            .cancel(l.t("cancel"))
            .confirm(l.t("set_default_permission"))
            .danger()
            .confirmed()
        {
            self.set_default_mode(Mode::Yolo);
        }
    }
}
