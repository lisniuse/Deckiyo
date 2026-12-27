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
    Minimal,
    Xhigh,
    Ultra,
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
        [
            "auto", "off", "low", "medium", "high", "max", "minimal", "xhigh", "ultra",
        ][self as usize]
    }
    pub(crate) fn agent_parse(s: &str) -> Option<Self> {
        match s {
            "none" => Some(Self::Off),
            "minimal" => Some(Self::Minimal),
            "xhigh" => Some(Self::Xhigh),
            "ultra" => Some(Self::Ultra),
            _ => Self::parse(s).filter(|e| *e != Self::Auto),
        }
    }
    pub(crate) fn agent_flag(self) -> &'static str {
        if self == Self::Off {
            "none"
        } else {
            self.flag()
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.flag() == s)
    }
    pub(crate) fn label(self, l: Lang) -> &'static str {
        l.t([
            "effort_auto",
            "effort_off",
            "effort_low",
            "effort_medium",
            "effort_high",
            "effort_max",
            "effort_minimal",
            "effort_xhigh",
            "effort_ultra",
        ][self as usize])
    }
}

impl Deck {
    pub(crate) fn set_effort(&mut self, value: Option<Effort>) {
        self.effort = value;
        let Some(i) = self.selected else { return };
        let chat = &mut self.data.chats[i];
        if let Some(once) = &mut chat.live.next_model {
            once.effort = value;
            return;
        }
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
        if self.agent().native()
            && level == Some(Effort::Medium)
            && self.version == "0.10.5"
            && self.effort_provider().eq_ignore_ascii_case("deepseek")
        {
            l.t("effort_deepseek_medium")
        } else {
            level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"))
        }
    }

    pub(crate) fn model_menu(&mut self, ui: &mut Ui<'_>, model: &cpui::Response) {
        let l = self.data.lang;
        let provider = self.effort_provider().to_owned();
        let mut manage = false;
        ui.dropdown_menu(model)
            .side(Side::Top)
            .align(Align::Center)
            .children(|ui| {
                if self.routes.authenticated(&provider) {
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
                } else {
                    ui.text(l.t("no_authorized_models"))
                        .text_size(12)
                        .muted()
                        .w(224);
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
        let external = !self.agent().native();
        let (levels, default) = if external {
            self.poll_agent_models(ui);
            self.picker_levels()
        } else {
            (Effort::ALL[1..].to_vec(), self.configured_effort)
        };
        let level = self.current_run().map_or(self.effort.or(default), |run| {
            run.effort.or(if external { default } else { None })
        });
        let label = level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"));
        let description = self.effort_description(level);
        let name = if external {
            self.picker_name()
        } else {
            self.model()
        }
        .to_owned();
        let max = if w < 410. {
            7
        } else if w < 600. {
            if external { 10 } else { 16 }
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
                            if external {
                                self.picker_menu(ui, &model);
                            } else {
                                self.model_menu(ui, &model);
                            }
                            if external && levels.is_empty() {
                                ui.text(self.picker_status()).text_size(12).muted().w_fill();
                                if self.effort.is_some()
                                    && ui.button(l.t("effort_reset")).small().ghost().clicked()
                                {
                                    self.set_effort(None);
                                }
                            }
                        });
                        if levels.is_empty() {
                            return;
                        }
                        ui.row().w_fill().gap(8).children(|ui| {
                            self.effort_track(ui, level, &levels);
                            if external && default.is_none() && self.effort.is_none() {
                                return;
                            }
                            let reset = if external {
                                default
                            } else {
                                Some(Effort::Auto)
                            };
                            let caption = l.t(if external {
                                "effort_reset"
                            } else {
                                "effort_auto"
                            });
                            let active = level == reset;
                            let mut auto = theme;
                            auto.radius = 16.;
                            if active {
                                auto.secondary = theme.foreground;
                                auto.secondary_foreground = theme.background;
                            }
                            ui.with_theme(auto, |ui| {
                                if ui
                                    .button(caption)
                                    .icon(I::Infinity)
                                    .small()
                                    .icon_only()
                                    .tooltip(caption)
                                    .clicked()
                                {
                                    self.set_effort(reset);
                                    ui.request_repaint();
                                }
                            });
                        });
                    });
                });
        });
    }

    fn effort_track(&mut self, ui: &mut Ui<'_>, level: Option<Effort>, levels: &[Effort]) {
        let l = self.data.lang;
        let t = ui.theme();
        let index = level.and_then(|v| levels.iter().position(|e| *e == v));
        let count = levels.len();
        let steps = count.saturating_sub(1).max(1) as f32;
        let text = level.map(|e| e.label(l)).unwrap_or(l.t("effort_default"));
        let slider = ui
            .canvas(Sizing::FILL, 30.)
            .aria_role(cpui::accesskit::Role::Slider)
            .aria_label(l.t("reasoning_effort"))
            .aria_value(text)
            .aria_range(index.map_or(0., |i| i as f64 + 1.), 0., count as f64)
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
                let step = (w - 28.) / steps;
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
                for i in 0..count {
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
            (((x - slider.rect().x - 14.) * steps / (slider.rect().w - 28.).max(1.)).round()
                as usize)
                .min(count - 1)
                + 1
        };
        if slider.hovered() || slider.pressed() {
            ui.set_cursor(CursorIcon::Pointer);
            if let Some((x, _)) = ui.pointer() {
                ui.tooltip(&slider, self.effort_description(Some(levels[at(x) - 1])));
            }
        }
        let first = usize::from(!self.agent().native());
        let n = index.map_or(0, |i| i + 1);
        let choice = if (slider.pressed() || slider.clicked())
            && let Some((x, _)) = ui.pointer()
        {
            Some(at(x))
        } else if ui.key_pressed_on(&slider, Key::Left) || ui.key_pressed_on(&slider, Key::Down) {
            Some(n.saturating_sub(1).max(first))
        } else if ui.key_pressed_on(&slider, Key::Right) || ui.key_pressed_on(&slider, Key::Up) {
            Some((n + 1).min(count))
        } else if ui.key_pressed_on(&slider, Key::Home) {
            Some(first)
        } else if ui.key_pressed_on(&slider, Key::End) {
            Some(count)
        } else {
            None
        };
        if let Some(n) = choice
            && let chosen = if n == 0 { Effort::Auto } else { levels[n - 1] }
            && self.effort != Some(chosen)
        {
            self.set_effort(Some(chosen));
            ui.request_repaint();
        }
    }
}
