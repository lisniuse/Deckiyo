use super::*;
use crate::{I, Ui, preferences};
pub(super) const ID: &str = "rewind";
const RECOVERY: &str = "rewind-review";

fn divider(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.row().w_fill().h(1).bg(t.border);
}

impl Deck {
    pub(crate) fn rewind_dialog(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        if std::mem::take(&mut self.rewind.show_recovery) {
            ui.open_dialog(RECOVERY);
        }
        if self.rewind.unresolved
            && ui
                .alert_dialog(RECOVERY, l.t("rewind_review"))
                .description(l.t("rewind_uncertain"))
                .cancel(l.t("cancel"))
                .confirm(l.t("rewind_ack"))
                .confirmed()
        {
            if self.clear_rewind_record() {
                self.rewind.unresolved = false;
                self.refresh_pending = true;
                self.notice.clear();
            } else {
                self.notice = l.t("rewind_journal").into();
            }
        }
        if let Some((live, index)) = self.rewind.stopped.take()
            && self
                .selected
                .is_some_and(|i| self.data.chats[i].live.id == live)
            && self.hub.page.is_empty()
        {
            self.begin_rewind(index, true, ui);
        }
        let applying = self.rewind.applying();
        let Some(r) = self.rewind.review.as_mut() else {
            if ui.is_dialog_open(ID) {
                ui.close_dialog(ID);
            }
            return;
        };
        if !ui.is_dialog_open(ID) && applying {
            ui.open_dialog(ID);
        }
        let (ww, wh) = ui.window_size();
        let w = (ww - 40.).min(536.);
        let rows = r.plan.as_ref().map_or(0, |p| p.paths.len().min(5));
        let h = (wh - 42.).min(if rows == 0 {
            if l == Lang::En { 444. } else { 410. }
        } else {
            let base = if r.confirm {
                372.
            } else if l == Lang::En {
                468.
            } else {
                442.
            };
            base + rows as f32 * 30.
        });
        let mut cancel = false;
        let mut submit = false;
        preferences::panel(ui, ID, w, h, |ui| {
            let t = ui.theme();
            ui.row().w_fill().h(56).px(20).gap(10).children(|ui| {
                ui.icon(if r.editing { I::Edit } else { I::RotateCcw })
                    .size(19)
                    .text_color(t.accent);
                ui.text(l.t(if r.confirm {
                    "rewind_confirm"
                } else if r.single_turn {
                    "turn_restore"
                } else if r.editing {
                    "rewind_edit"
                } else {
                    "rewind_title"
                }))
                .font_semibold()
                .text_size(16);
                ui.spacer();
                if let Some(p) = &r.plan {
                    ui.text(p.input.target.agent.name()).muted().text_size(12);
                }
            });
            divider(ui);
            ui.scroll().fill().px(20).py(16).gap(13).children(|ui| {
                ui.column()
                    .w_fill()
                    .rounded(9)
                    .bg(crate::chrome::panel_fill(t))
                    .border(1, t.border)
                    .px(14)
                    .py(11)
                    .gap(5)
                    .children(|ui| {
                        ui.text(&r.prompt)
                            .w_fill()
                            .truncate()
                            .font_medium()
                            .tooltip(&r.prompt);
                        ui.text(
                            l.t(if r.single_turn {
                                "turn_restore_help"
                            } else if r.scope.chat() {
                                "rewind_count"
                            } else {
                                "rewind_count_files"
                            })
                            .replace("{n}", &r.count.to_string()),
                        )
                        .text_size(12)
                        .muted()
                        .w_fill();
                    });
                if !r.error.is_empty() {
                    ui.text(&r.error).w_fill().text_color(t.danger);
                    return;
                }
                let Some(p) = &r.plan else {
                    ui.row().gap(10).children(|ui| {
                        ui.spinner().size(16);
                        ui.text(l.t(if applying {
                            "rewind_applying"
                        } else {
                            "rewind_checking"
                        }))
                        .muted();
                    });
                    return;
                };
                if r.confirm {
                    ui.text(l.t("rewind_warn"))
                        .text_color(t.danger)
                        .font_medium()
                        .w_fill();
                } else if !r.single_turn {
                    let can_restore = !p.paths.is_empty() && p.unavailable.is_none();
                    ui.row().w_fill().gap(6).children(|ui| {
                        for (scope, key) in [
                            (Scope::Conversation, "rewind_chat"),
                            (Scope::Both, "rewind_both"),
                            (Scope::Files, "rewind_files"),
                        ] {
                            if r.editing && scope == Scope::Files {
                                continue;
                            }
                            let b = ui
                                .button(l.t(key))
                                .w_fill()
                                .disabled(scope.files() && !can_restore);
                            if (if r.scope == scope {
                                b.primary()
                            } else {
                                b.outline()
                            })
                            .clicked()
                            {
                                r.scope = scope;
                            }
                        }
                    });
                    if r.scope.chat() {
                        if r.bound {
                            ui.text(l.t("rewind_bound")).w_fill().font_medium();
                        } else {
                            ui.checkbox(&mut r.preserve, l.t("rewind_preserve"));
                        }
                        let help = match p.method {
                            Method::Fresh => "rewind_fresh",
                            Method::Claude(_) => "rewind_claude",
                            _ if p.portable(r.preserve) => {
                                if p.input.portable {
                                    "rewind_portable"
                                } else {
                                    "rewind_large"
                                }
                            }
                            Method::Whale(_) | Method::OpenCode | Method::Pi => {
                                "rewind_native_branch"
                            }
                            Method::Codex if r.preserve => "rewind_native_branch",
                            _ => "rewind_native",
                        };
                        ui.text(l.t(help)).w_fill().text_size(13).muted();
                        if !r.preserve
                            && help != "rewind_native"
                            && p.input.target.session.is_some()
                        {
                            ui.text(l.t("rewind_hidden")).w_fill().text_size(12).muted();
                        }
                    }
                }
                divider(ui);
                if p.paths.is_empty() {
                    ui.text(p.unavailable.as_deref().unwrap_or(l.t("rewind_no_files")))
                        .w_fill()
                        .text_size(13)
                        .muted();
                } else {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(
                            l.t("rewind_paths")
                                .replace("{n}", &p.paths.len().to_string()),
                        )
                        .font_semibold();
                    });
                    ui.text(l.t(if r.scope.files() {
                        "rewind_limited"
                    } else {
                        "rewind_untouched"
                    }))
                    .muted()
                    .text_size(12)
                    .w_fill();
                    ui.text(p.input.target.cwd.to_string_lossy())
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .selectable();
                    for path in &p.paths {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.icon(I::File).size(15).text_color(t.muted_foreground);
                            ui.text(path.to_string_lossy())
                                .text_size(13)
                                .w_fill()
                                .selectable();
                        });
                    }
                }
            });
            divider(ui);
            ui.row().w_fill().h(60).px(18).gap(8).children(|ui| {
                ui.spacer();
                if ui
                    .button(l.t(if r.confirm { "rewind_back" } else { "cancel" }))
                    .ghost()
                    .disabled(applying)
                    .clicked()
                {
                    if r.confirm {
                        r.confirm = false;
                    } else {
                        cancel = true;
                    }
                }
                let disabled = r.plan.as_ref().is_none_or(|p| {
                    r.scope.chat() && p.portable(r.preserve) && !p.input.portable
                        || r.scope.files() && (p.paths.is_empty() || p.unavailable.is_some())
                });
                let b = ui
                    .button(l.t(if r.confirm {
                        "rewind_restore"
                    } else if r.scope.files() {
                        "rewind_next"
                    } else if r.editing {
                        "rewind_start_edit"
                    } else {
                        "rewind_apply"
                    }))
                    .disabled(disabled);
                if (if r.confirm { b.danger() } else { b.primary() }).clicked() {
                    if r.scope.files() && !r.confirm {
                        r.confirm = true;
                    } else {
                        submit = true;
                    }
                }
            });
        });
        if (cancel || !ui.is_dialog_open(ID)) && !applying {
            if let Some(p) = self.rewind.pending.take() {
                p.stop.store(true, Ordering::Release);
            }
            self.rewind.review = None;
            ui.close_dialog(ID);
        } else if submit {
            self.submit_rewind();
        }
    }
}
