use super::*;
use crate::{I, Ui};
use cpui::{Align, FileDialog, Side};

#[derive(Default)]
pub struct Editor {
    agent: Agent,
    path: String,
    model: String,
    args: String,
    enabled: bool,
    delivery: bool,
    import: bool,
    error: &'static str,
    version: String,
    check: Option<Receiver<String>>,
}

impl Editor {
    fn new(deck: &Deck, agent: Agent) -> Self {
        let settings = &deck.data.agents;
        Self {
            agent,
            path: settings
                .paths
                .get(&agent)
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            model: settings.models.get(&agent).cloned().unwrap_or_default(),
            enabled: !settings.disabled.contains(&agent),
            delivery: deck.profile(agent).delivery,
            import: settings.import.contains(&agent),
            args: serde_json::to_string(&settings.args).unwrap_or_default(),
            ..Default::default()
        }
    }
    fn apply(&self, deck: &mut Deck, default: bool) -> Result<(), &'static str> {
        let a = self.agent;
        let path = PathBuf::from(self.path.trim().trim_matches('"'));
        let mut next = deck.data.agents.clone();
        if !a.native() {
            if path.as_os_str().is_empty() {
                next.paths.remove(&a);
            } else if valid(&path) {
                next.paths.insert(a, path);
            } else {
                return Err("agent_bad_path");
            }
            let args = if a == Agent::Acp {
                serde_json::from_str::<Vec<String>>(&self.args).map_err(|_| "agent_bad_args")?
            } else {
                vec![]
            };
            if a == Agent::Acp {
                next.args = args
            }
            let model = self.model.trim();
            if model.starts_with('-') || model.contains(char::is_control) {
                return Err("agent_bad_model");
            }
            next.models.insert(a, model.into());
            if self.import {
                next.import.insert(a);
            } else {
                next.import.remove(&a);
            }
            if self.enabled {
                next.disabled.remove(&a);
            } else {
                next.disabled.insert(a);
            }
        }
        if !a.native() {
            let mut profile = deck.profile(a);
            profile.delivery = self.delivery;
            next.profiles.insert(a, profile);
        }
        if default {
            let path = next.paths.get(&a).or_else(|| deck.agents.detected.get(&a));
            if !a.native() && (!self.enabled || !path.is_some_and(|p| valid(p))) {
                return Err("agent_unavailable");
            }
            next.default = a;
        } else if next.disabled.contains(&next.default) {
            next.default = Agent::CodeWhale
        }
        let changed = next.default != deck.data.agents.default;
        if next.paths.get(&a) != deck.data.agents.paths.get(&a)
            || next.args != deck.data.agents.args
        {
            deck.agents.models.remove(&a);
        }
        let old_profile = deck.profile(a);
        let native_mcp = a == Agent::Jcode && old_profile.delivery != self.delivery;
        if native_mcp && controls::write_jcode(&old_profile, &next.profiles[&a]).is_err() {
            return Err("multi_conflict");
        }
        let old = std::mem::replace(&mut deck.data.agents, next);
        if !deck.save_preferences() {
            if native_mcp {
                let _ = controls::write_jcode(&deck.data.agents.profiles[&a], &old_profile);
            }
            deck.data.agents = old;
            return Err("agent_save_error");
        }
        if old.import != deck.data.agents.import || old.disabled != deck.data.agents.disabled {
            deck.syncing = None;
            deck.sync_history();
        }
        if changed && deck.selected.is_none() && deck.agents.draft.is_none() {
            deck.data.model.clear();
            deck.mode_override = None;
            deck.effort = None
        }
        Ok(())
    }
}
fn valid(p: &Path) -> bool {
    p.is_absolute()
        && p.is_file()
        && (!cfg!(windows)
            || p.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
}

impl Deck {
    pub fn agent_available(&self, a: Agent) -> bool {
        valid(self.agent_path(a)) && !self.data.agents.disabled.contains(&a)
    }
    pub fn edit_agent(&mut self, a: Agent) {
        self.agents.editor = Some(Editor::new(self, a))
    }
    pub fn agent_picker(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        let current = self.agent();
        let locked = self.selected.is_some();
        let trigger = ui
            .button(if w < 590. {
                current.short()
            } else {
                current.name()
            })
            .small()
            .ghost()
            .icon_end(I::ChevronDown)
            .tooltip(if locked {
                l.t("agent_bound")
            } else {
                l.t("agents")
            })
            .response();
        ui.dropdown_menu(&trigger)
            .align(Align::Start)
            .children(|ui| {
                if locked {
                    ui.text(l.t("agent_fork")).text_size(12).muted();
                }
                for a in Agent::ALL {
                    if self.data.agents.disabled.contains(&a)
                        || (a == Agent::Acp && !self.data.agents.paths.contains_key(&a))
                    {
                        continue;
                    }
                    let ready = valid(self.agent_path(a));
                    let name = if !ready {
                        format!("{}   ·  {}", a.name(), l.t("unavailable"))
                    } else {
                        a.name().into()
                    };
                    if ui
                        .menu_item(name)
                        .icon(if current == a { I::Check } else { I::Terminal })
                        .disabled(a == Agent::Acp && self.workspaces.temporary(&self.data.cwd))
                        .clicked()
                    {
                        if ready {
                            self.select_agent(a)
                        } else {
                            self.agent_settings(ui, a)
                        }
                    }
                }
                ui.menu_separator();
                if ui.menu_item(l.t("agents")).icon(I::Gear).clicked() {
                    self.agent_settings(ui, current)
                }
            });
    }
    pub fn agent_permission(&mut self, ui: &mut Ui<'_>, w: f32) {
        let l = self.data.lang;
        if let Some(i) = self.selected
            && !self.data.chats[i].live.acp.modes.is_empty()
        {
            let busy = self.current_run().is_some();
            let caps = &mut self.data.chats[i].live.acp;
            let current = caps.selected.as_ref().unwrap_or(&caps.current);
            let label = caps
                .modes
                .iter()
                .find(|(k, _)| k == current)
                .map_or(l.t("agent_managed"), |(_, name)| name.as_str());
            let trigger = ui
                .button(crate::short(label, if w < 600. { 8 } else { 18 }))
                .small()
                .ghost()
                .icon(I::ShieldCheck)
                .icon_end(I::ChevronDown)
                .tooltip(l.t("agent_managed_hint"))
                .disabled(busy)
                .response();
            let mut choice = None;
            ui.dropdown_menu(&trigger).children(|ui| {
                for (id, name) in &caps.modes {
                    if ui
                        .menu_item(name)
                        .icon(if current == id {
                            I::Check
                        } else {
                            I::ShieldCheck
                        })
                        .clicked()
                        && current != id
                    {
                        choice = Some(id.clone());
                    }
                }
            });
            if let Some(id) = choice {
                caps.pending = Some(id);
                ui.open_dialog("acp-mode");
            }
            if ui
                .alert_dialog("acp-mode", l.t("acp_mode_confirm"))
                .description(l.t("agent_managed_hint"))
                .cancel(l.t("cancel"))
                .confirm(l.t("apply"))
                .confirmed()
            {
                caps.selected = caps.pending.take();
            }
            return;
        }
        let trigger = ui
            .button(l.t("agent_managed"))
            .small()
            .ghost()
            .icon(I::ShieldCheck)
            .tooltip(l.t("agent_managed_hint"))
            .response();
        ui.popover(&trigger).side(Side::Top).w(252).children(|ui| {
            ui.text(l.t("agent_managed_hint")).w_fill().text_size(13);
        });
    }
    pub fn agents_panel(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let mut edit = self
            .agents
            .editor
            .take()
            .unwrap_or_else(|| Editor::new(self, self.agent()));
        if let Some(files) = ui.file_dialog_result("agent-file")
            && let Some(p) = files.first()
        {
            edit.path = p.display().to_string();
            edit.version.clear()
        }
        ui.row().w_fill().children(|ui| {
            ui.text(format!(
                "{} · {}",
                l.t("default"),
                self.data.agents.default.name()
            ))
            .font_medium();
            ui.spacer();
            if ui.button(l.t("refresh")).small().icon(I::Refresh).clicked() {
                self.agents.detect();
                edit.version.clear();
            }
        });
        ui.row().w_fill().gap(4).children(|ui| {
            for a in Agent::ALL {
                let b = ui.button(a.name()).small();
                if (if a == edit.agent {
                    b.primary()
                } else {
                    b.ghost()
                })
                .clicked()
                {
                    edit = Editor::new(self, a)
                }
            }
        });
        let a = edit.agent;
        let detected = self.agents.detected.get(&a).cloned().unwrap_or_default();
        let path = if a.native() {
            self.data.exe.clone()
        } else if edit.path.trim().is_empty() {
            detected.clone()
        } else {
            PathBuf::from(edit.path.trim().trim_matches('"'))
        };
        let available = valid(&path);
        let theme = ui.theme();
        ui.column()
            .w_fill()
            .p(14)
            .gap(10)
            .rounded(10)
            .bg(theme.muted)
            .children(|ui| {
                ui.row().w_fill().gap(9).children(|ui| {
                    ui.text(a.name()).font_semibold();
                    ui.text(l.t(if available {
                        "agent_found"
                    } else {
                        "unavailable"
                    }))
                    .text_size(12)
                    .muted();
                    ui.spacer();
                    if !a.native() {
                        ui.switch(&mut edit.enabled, "")
                            .aria_label(l.t("agent_enable"));
                    }
                });
                if a.native() {
                    ui.text(self.data.exe.display().to_string())
                        .text_size(13)
                        .selectable()
                        .w_fill();
                    if ui.button(l.t("prefs_executable")).small().clicked() {
                        self.engine_settings(ui);
                        edit = Editor::new(self, a);
                    }
                } else {
                    ui.text(l.t("agent_path")).text_size(13);
                    ui.row().w_fill().gap(6).children(|ui| {
                        if ui
                            .text_input(&mut edit.path)
                            .placeholder(detected.display().to_string())
                            .aria_label(l.t("binary"))
                            .w_fill()
                            .response()
                            .changed()
                        {
                            edit.version.clear()
                        }
                        if ui.button(l.t("browse")).small().clicked() {
                            ui.show_file_dialog(
                                "agent-file",
                                FileDialog::open_file().title(l.t("binary")),
                            )
                        }
                    });
                    if a != Agent::Acp {
                        ui.checkbox(&mut edit.import, l.t("multi_import"));
                    }
                    ui.checkbox(
                        &mut edit.delivery,
                        l.t(if a == Agent::Jcode {
                            "multi_jcode_delivery"
                        } else {
                            "multi_delivery"
                        }),
                    );
                    if a == Agent::Acp {
                        ui.text(l.t("agent_args")).text_size(13).w_fill();
                        ui.text_input(&mut edit.args)
                            .aria_label(l.t("agent_args"))
                            .w_fill();
                    }
                    ui.text_input(&mut edit.model)
                        .placeholder(l.t("agent_default_model"))
                        .aria_label(l.t("model"))
                        .w_fill();
                    if a == Agent::Acp {
                        ui.text(l.t("agent_managed_hint")).w_fill().text_size(13);
                    }
                    if let Some(rx) = &edit.check
                        && let Ok(result) = rx.try_recv()
                    {
                        edit.version = result;
                        edit.check = None;
                    }
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui
                            .button(l.t("agent_check"))
                            .small()
                            .disabled(!available || edit.check.is_some())
                            .clicked()
                        {
                            let (tx, rx) = std::sync::mpsc::channel();
                            edit.check = Some(rx);
                            let wake = ui.waker();
                            std::thread::spawn(move || {
                                let result =
                                    version(&path).unwrap_or_else(|| l.t("unavailable").into());
                                let _ = tx.send(result);
                                wake.wake();
                            });
                        }
                        ui.text(if edit.check.is_some() {
                            l.t("checking")
                        } else {
                            &edit.version
                        })
                        .text_size(12)
                        .w_fill()
                        .truncate();
                    });
                }
                ui.row().w_fill().gap(7).children(|ui| {
                    if !a.native() && ui.button(l.t("save")).small().clicked() {
                        edit.error = edit.apply(self, false).err().unwrap_or("agent_saved");
                    }
                    ui.spacer();
                    if ui
                        .button(l.t("agent_default"))
                        .small()
                        .primary()
                        .disabled(!available || !edit.enabled)
                        .clicked()
                    {
                        edit.error = edit.apply(self, true).err().unwrap_or("agent_saved")
                    }
                });
                if !edit.error.is_empty() {
                    ui.text(l.t(edit.error))
                        .text_size(13)
                        .text_color(if edit.error == "agent_saved" {
                            theme.success
                        } else {
                            theme.danger
                        })
                        .w_fill();
                }
            });
        ui.text(l.t("agent_help")).text_size(13).muted().w_fill();
        self.agents.editor = Some(edit);
    }
}
fn version(exe: &Path) -> Option<String> {
    use std::{io::Read, process::Stdio, thread, time::Duration};
    let mut cmd = crate::engine::command(exe);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = crate::engine::TurnProcess::spawn(cmd).ok()?;
    for _ in 0..80 {
        if let Ok(Some(status)) = process.child.try_wait() {
            if !status.success() {
                return None;
            }
            let mut text = String::new();
            process
                .child
                .stdout
                .take()?
                .take(2048)
                .read_to_string(&mut text)
                .ok()?;
            return Some(crate::short(text.lines().next()?, 90));
        }
        thread::sleep(Duration::from_millis(100))
    }
    let _ = process.interrupt();
    let _ = process.child.wait();
    None
}
