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
                .button(current.label(l))
                .icon(current.symbol())
                .icon_end(I::ChevronDown)
                .disabled(scope == Scope::Session && self.current_run().is_some())
                .tooltip(current.hint(l));
            match scope {
                Scope::Default => button.outline().w(190).response(),
                Scope::Session => button.ghost().response(),
            }
        });
        let mut selected = None;
        ui.dropdown_menu(&trigger).children(|ui| {
            for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
                if mode == Mode::Yolo {
                    ui.menu_separator();
                }
                let item = ui.menu_item(mode.label(l));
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
                    .tooltip(mode.hint(l))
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
            .description(l.t("edit_hint"))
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
                l.t("yolo_hint")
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
