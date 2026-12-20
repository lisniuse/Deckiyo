use crate::{Deck, I, Lang, Ui};
use cpui::{Align, CursorIcon, Key, Rect, Side, Sizing};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(usize)]
pub enum Effort {
    Auto,
    Off,
    Low,
    Medium,
    High,
    Max,
}

impl Effort {
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Off,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Max,
    ];
    pub fn flag(self) -> &'static str {
        ["auto", "off", "low", "medium", "high", "max"][self as usize]
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.flag() == s)
    }
    fn label(self, l: Lang) -> &'static str {
        l.t([
            "effort_auto",
            "effort_off",
            "effort_low",
            "effort_medium",
            "effort_high",
            "effort_max",
        ][self as usize])
    }
}

impl Deck {
    pub(crate) fn set_effort(&mut self, value: Option<Effort>) {
        self.effort = value;
        let Some(i) = self.selected else { return };
        let chat = &mut self.data.chats[i];
        chat.live.effort = value;
        let Some(id) = chat.session.as_ref() else {
            return;
        };
        if self.workspaces.temporary(&chat.cwd) {
            return;
        }
        if let Some(level) = value {
            self.data.session_efforts.insert(id.clone(), level);
        } else {
            self.data.session_efforts.remove(id);
        }
        if self.file.is_some() {
            self.save_preferences();
        }
    }

    fn effort_provider(&self) -> &str {
        self.selected
            .map(|i| self.data.chats[i].provider.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.routes.active)
    }

    fn effort_description(&self, level: Option<Effort>) -> &'static str {
        let l = self.data.lang;
        if level == Some(Effort::Medium)
            && self.version == "0.10.5"
            && self.effort_provider().eq_ignore_ascii_case("deepseek")
        {
            l.t("effort_deepseek_medium")
        } else {
            level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"))
        }
    }

    fn model_menu(&mut self, ui: &mut Ui<'_>, model: &cpui::Response) {
        let l = self.data.lang;
        let provider = self.effort_provider().to_owned();
        let mut manage = false;
        ui.dropdown_menu(model)
            .side(Side::Top)
            .align(Align::Center)
            .children(|ui| {
                if ui
                    .menu_item(l.t(if self.selected.is_some() {
                        "original_model"
                    } else {
                        "default_model"
                    }))
                    .icon(if self.data.model.is_empty() {
                        I::Check
                    } else {
                        I::Cube
                    })
                    .clicked()
                {
                    self.data.model.clear();
                }
                for id in self.routes.options(&provider, &self.models) {
                    if ui
                        .menu_item(id)
                        .icon(if self.data.model == *id {
                            I::Check
                        } else {
                            I::Cube
                        })
                        .clicked()
                    {
                        self.data.model = id.clone();
                    }
                }
                ui.menu_separator();
                if ui
                    .menu_item(l.t("effort_reset"))
                    .icon(I::RotateCcw)
                    .clicked()
                {
                    self.set_effort(None);
                }
                manage = ui.menu_item(l.t("routes")).icon(I::Gear).clicked();
            });
        if manage {
            ui.close_popover();
            self.open_routes(ui);
        }
    }

    pub fn effort_picker(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        let level = self
            .current_run()
            .map_or(self.effort.or(self.configured_effort), |run| run.effort);
        let label = level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"));
        let description = self.effort_description(level);
        let name = self.model().to_owned();
        let max = if w < 600. {
            16
        } else if w < 690. {
            22
        } else {
            30
        };
        let short = crate::short(&name, max);
        let mut theme = ui.theme();
        theme.radius = 14.;
        theme.font_size_sm = 13.;
        theme.control_height_sm = 28.;
        let trigger = ui.with_theme(theme, |ui| {
            let title = if level.is_none() && name == l.t("default_model") {
                short
            } else {
                format!("{short}  {label}")
            };
            ui.button(title)
                .small()
                .ghost()
                .disabled(self.current_run().is_some())
                .tooltip(format!(
                    "{} · {name}\n{} · {description}",
                    l.t("model"),
                    l.t("reasoning_effort")
                ))
                .response()
        });
        theme.spacing = 6.;
        theme.radius_lg = 16.;
        ui.with_theme(theme, |ui| {
            ui.popover(&trigger)
                .side(Side::Top)
                .align(Align::End)
                .w(258)
                .children(|ui| {
                    ui.column().w_fill().gap(7).children(|ui| {
                        ui.column().w_fill().items_center().children(|ui| {
                            ui.text(description)
                                .font_semibold()
                                .text_size(15)
                                .text_color(theme.ring);
                            let model = ui
                                .button(crate::short(&name, 24))
                                .small()
                                .icon_end(I::ChevronRight)
                                .ghost()
                                .tooltip(format!("{} · {name}", l.t("session_model")))
                                .response();
                            self.model_menu(ui, &model);
                        });
                        ui.row().w_fill().gap(8).children(|ui| {
                            self.effort_track(ui, level);
                            let active = level == Some(Effort::Auto);
                            let mut auto = theme;
                            auto.radius = 16.;
                            if active {
                                auto.secondary = theme.foreground;
                                auto.secondary_foreground = theme.background;
                            }
                            ui.with_theme(auto, |ui| {
                                if ui
                                    .button(l.t("effort_auto"))
                                    .icon(I::Infinity)
                                    .small()
                                    .icon_only()
                                    .tooltip(l.t("effort_auto"))
                                    .clicked()
                                {
                                    self.set_effort(Some(Effort::Auto));
                                    ui.request_repaint();
                                }
                            });
                        });
                    });
                });
        });
    }

    fn effort_track(&mut self, ui: &mut Ui<'_>, level: Option<Effort>) {
        let l = self.data.lang;
        let t = ui.theme();
        let index = level.filter(|v| *v != Effort::Auto).map(|e| e as usize - 1);
        let text = level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"));
        let slider = ui
            .canvas(Sizing::FILL, 30.)
            .aria_role(cpui::accesskit::Role::Slider)
            .aria_label(l.t("reasoning_effort"))
            .aria_value(text)
            .aria_range(index.map_or(0., |i| i as f64 + 1.), 0., 5.)
            .keys(&[
                Key::Left,
                Key::Right,
                Key::Home,
                Key::End,
                Key::Up,
                Key::Down,
            ])
            .rounded(15.)
            .track_pointer()
            .paint(|p| {
                let (w, h) = p.size();
                let step = (w - 28.) / 4.;
                let cy = h / 2.;
                let x = |i: usize| 14. + step * i as f32;
                p.rounded(
                    Rect::new(0., cy - 11., w, 22.),
                    11.,
                    t.background.mix(t.foreground, 0.13),
                );
                if let Some(i) = index {
                    p.rounded(Rect::new(0., cy - 11., x(i) + 10., 22.), 11., t.accent);
                }
                for i in 0..5 {
                    let dot = if index.is_some_and(|n| i < n) {
                        t.accent_foreground.alpha(0.6)
                    } else {
                        t.muted_foreground.alpha(0.68)
                    };
                    p.rounded(Rect::new(x(i) - 2., cy - 2., 4., 4.), 2., dot);
                }
                if let Some(i) = index {
                    p.rounded(
                        Rect::new(x(i) - 14., cy - 13., 28., 28.),
                        14.,
                        t.shadow.alpha(0.24),
                    );
                    p.rounded(
                        Rect::new(x(i) - 13., cy - 13., 26., 26.),
                        13.,
                        t.accent_foreground,
                    );
                }
            });
        let at = |x: f32| {
            (((x - slider.rect().x - 14.) * 4. / (slider.rect().w - 28.).max(1.)).round() as usize)
                .min(4)
                + 1
        };
        if slider.hovered() || slider.pressed() {
            ui.set_cursor(CursorIcon::Pointer);
            if let Some((x, _)) = ui.pointer() {
                ui.tooltip(&slider, self.effort_description(Some(Effort::ALL[at(x)])));
            }
        }
        let n = level.unwrap_or(Effort::Auto) as usize;
        let choice = if (slider.pressed() || slider.clicked())
            && let Some((x, _)) = ui.pointer()
        {
            Some(at(x))
        } else if ui.key_pressed_on(&slider, Key::Left) || ui.key_pressed_on(&slider, Key::Down) {
            Some(n.saturating_sub(1))
        } else if ui.key_pressed_on(&slider, Key::Right) || ui.key_pressed_on(&slider, Key::Up) {
            Some((n + 1).min(5))
        } else if ui.key_pressed_on(&slider, Key::Home) {
            Some(0)
        } else if ui.key_pressed_on(&slider, Key::End) {
            Some(5)
        } else {
            None
        };
        if let Some(n) = choice
            && self.effort != Some(Effort::ALL[n])
        {
            self.set_effort(Some(Effort::ALL[n]));
            ui.request_repaint();
        }
    }
}
