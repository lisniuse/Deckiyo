//! Mark only actual scheduler turns. User follow-ups, manually matching
//! prompts and copied branch history must never become task results.
use super::*;
use crate::manage::run_history::{self, Occurrence, Row};
use std::cmp::Reverse;

impl Routine {
    pub(super) fn occurrence(&mut self, started: i64, source: Source) -> Option<Occurrence> {
        if self.group.is_empty() {
            let mut seed = [0u8; 16];
            getrandom::fill(&mut seed).ok()?;
            self.group = format!("{:032x}", u128::from_le_bytes(seed));
        }
        Some(Occurrence {
            group: self.group.clone(),
            started,
            source,
        })
    }
    fn entries(&self, chats: &[Chat]) -> Vec<Row<(usize, usize)>> {
        if self.group.is_empty() {
            return vec![];
        }
        let mut entries = vec![];
        for (i, chat) in chats
            .iter()
            .enumerate()
            .filter(|(_, c)| c.agent == self.agent && c.cwd == self.folder)
        {
            for (idx, turn) in chat.turns.iter().enumerate().rev() {
                let Some(mark) = &turn.trace.scheduled else {
                    continue;
                };
                if mark.group != self.group || turn.trace.inherited {
                    continue;
                }
                let status = if idx + 1 == chat.turns.len() && chat.live.run.is_some() {
                    "task_running"
                } else if crate::conversation::cancelled(turn) {
                    "cancelled"
                } else if !turn.error.is_empty() {
                    "task_failed"
                } else if turn.completed_ms.is_some() {
                    "task_completed"
                } else {
                    "runs_interrupted"
                };
                entries.push(Row {
                    key: format!("{}-{}-{idx}", chat.live.id, mark.started),
                    at: Some(mark.started),
                    status,
                    source: Some(match mark.source {
                        Source::Manual => "runs_manual",
                        Source::Scheduled => "runs_scheduled",
                        Source::CatchUp(_) => "runs_catch_up",
                    }),
                    data: (i, idx),
                })
            }
        }
        entries
    }
}

impl Deck {
    pub(super) fn routine_history(&mut self, ui: &mut Ui<'_>, i: usize) {
        let l = self.data.lang;
        let task = &self.data.agents.routines[i];
        let t = ui.theme();
        let mut back = false;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            back = crate::icon(ui, I::ArrowLeft, l.t("manage_back"));
            ui.text(l.t("task_runs")).font_semibold().text_size(16);
            ui.text(&task.label)
                .w_fill()
                .truncate()
                .muted()
                .tooltip(&task.label);
        });
        if back {
            self.agents.scheduler.history = None;
            return;
        }
        let entries = task.entries(&self.data.chats);
        let mut open = None;
        if entries.is_empty() && task.last > 0 {
            crate::studio::parts::card(ui, |ui| {
                ui.text(format!(
                    "{} · {}",
                    l.t("multi_last"),
                    run_history::label(l, task.last.checked_mul(1000))
                ))
                .w_fill()
                .font_medium();
                if task.failed {
                    ui.text(l.t("task_failed")).text_color(t.danger);
                }
                ui.text(l.t(if task.group.is_empty() {
                    "runs_legacy"
                } else {
                    "task_result_missing"
                }))
                .text_size(13)
                .muted()
                .w_fill();
                if let Some(idx) = task.position(&self.data.chats)
                    && ui
                        .button(l.t("task_follow"))
                        .icon(I::MessageCircle)
                        .small()
                        .clicked()
                {
                    open = Some((idx, None));
                }
            });
        } else {
            ui.key(("routine-entries", &task.group), |ui| {
                run_history::timeline(ui, l, entries, |ui, &(idx, n)| {
                    let turn = &self.data.chats[idx].turns[n];
                    if let Some(Occurrence {
                        source: Source::CatchUp(slot),
                        ..
                    }) = &turn.trace.scheduled
                    {
                        ui.text(
                            l.t("runs_original_time")
                                .replace("{time}", &run_history::label(l, slot.checked_mul(1000))),
                        )
                        .text_size(12)
                        .muted()
                        .w_fill();
                    }
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        if ui
                            .button(l.t("task_follow"))
                            .icon(I::MessageCircle)
                            .small()
                            .clicked()
                        {
                            open = Some((idx, Some(n)));
                        }
                        ui.text(&turn.model)
                            .w_fill()
                            .muted()
                            .text_size(12)
                            .truncate();
                        if let Some(ms) = turn.duration_ms {
                            ui.text(
                                l.t("turn_duration")
                                    .replace("{time}", &crate::activity::duration_text(ms, l)),
                            )
                            .muted()
                            .text_size(12);
                        }
                    });
                    if !turn.error.is_empty() {
                        ui.text(&turn.error)
                            .w_fill()
                            .text_size(13)
                            .text_color(t.danger)
                            .selectable();
                    }
                    if !turn.answer.is_empty() {
                        crate::markdown_view::draw(ui, &turn.answer, l);
                    }
                })
            });
        }
        if let Some((idx, turn)) = open {
            self.agents.scheduler.history = None;
            self.switch(Some(idx));
            if let Some(n) = turn {
                self.data.chats[idx].live.jump = Some(n);
                self.end = false;
            }
        }
    }

    pub(crate) fn schedule_rows(&self, a: Agent) -> Vec<usize> {
        if a.native() {
            return vec![];
        }
        let tasks = &self.data.agents.routines;
        let mut rows = tasks
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (r.agent == a && (r.last > 0 || !r.group.is_empty())).then_some(i))
            .collect::<Vec<_>>();
        rows.sort_by_key(|&i| Reverse(tasks[i].last));
        rows
    }

    // Only group standalone scheduled chats. Follow-ups and pinned items
    // remain reachable through the standard sidebar.
    pub(crate) fn archived_run(&self, chat: &Chat, tasks: &[usize]) -> bool {
        let [only] = chat.turns.as_slice() else {
            return false;
        };
        let Some(mark) = &only.trace.scheduled else {
            return false;
        };
        !only.trace.inherited
            && !mark.group.is_empty()
            && tasks.iter().any(|&idx| {
                let r = &self.data.agents.routines[idx];
                r.group == mark.group && r.agent == chat.agent && r.folder == chat.cwd
            })
    }

    pub(crate) fn routine_row(&self, ui: &mut Ui<'_>, idx: usize) -> Option<bool> {
        let r = &self.data.agents.routines[idx];
        let t = ui.theme();
        let l = self.data.lang;
        let key = if r.live.is_some() {
            "task_running"
        } else if r.failed {
            "task_failed"
        } else {
            "multi_last"
        };
        let label = if r.last > 0 {
            format!(
                "{}\n{} · {}",
                r.label,
                l.t(key),
                run_history::label(l, r.last.checked_mul(1000))
            )
        } else {
            r.label.clone()
        };
        let unread = r
            .position(&self.data.chats)
            .is_some_and(|i| self.data.chats[i].live.unread);
        let mut hit = None;
        ui.key(("schedule-local", idx), |ui| {
            ui.row().w_fill().gap(3).children(|ui| {
                ui.row().w_fill().children(|ui| {
                    if ui
                        .button("")
                        .w_fill()
                        .ghost()
                        .aria_label(&r.label)
                        .tooltip(&label)
                        .clicked()
                    {
                        hit = Some(false)
                    }
                    ui.row()
                        .absolute()
                        .inset(0)
                        .px(7)
                        .gap(7)
                        .items_center()
                        .children(|ui| {
                            if r.live.is_some() {
                                ui.spinner().size(13);
                            } else if r.failed {
                                ui.icon(I::Error).size(14).text_color(t.danger);
                            } else {
                                ui.icon(I::Clock).size(14).text_color(if r.enabled {
                                    t.ring
                                } else {
                                    t.muted_foreground
                                });
                            }
                            ui.text(&r.label).w_fill().truncate().text_size(13);
                            if unread {
                                ui.row().size(7, 7).rounded(4).bg(t.ring);
                            }
                        });
                });
                if crate::icon(ui, I::History, l.t("task_runs")) {
                    hit = Some(true)
                }
            });
        });
        hit
    }

    pub(crate) fn visit_routine(&mut self, idx: usize, history: bool) {
        let Some(r) = self
            .data
            .agents
            .routines
            .get(idx)
            .filter(|r| r.agent == self.agent())
        else {
            return;
        };
        if !history && let Some(pos) = r.position(&self.data.chats) {
            let turn = self.data.chats[pos].turns.iter().rposition(|t| {
                !t.trace.inherited
                    && t.trace
                        .scheduled
                        .as_ref()
                        .is_some_and(|s| !r.group.is_empty() && s.group == r.group)
            });
            self.switch(Some(pos));
            if let Some(n) = turn {
                self.data.chats[pos].live.jump = Some(n);
                self.end = false;
            }
            return;
        }
        self.local_schedule_page(r.agent, None);
        self.agents.scheduler.history = Some(idx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_control, click_named, preview};

    const WHEN: i64 = 1_797_814_800_000;
    fn task(agent: Agent) -> Routine {
        Routine {
            agent,
            label: "Daily project notes".into(),
            folder: "Atlas".into(),
            prompt: "Summarize changes".into(),
            last: WHEN / 1000,
            session: Some(agent.key("current")),
            ..Default::default()
        }
    }
    fn scheduled(r: &mut Routine, at: i64, source: Source) -> Turn {
        let mut t = Turn {
            prompt: r.prompt.clone(),
            model: "demo/coder".into(),
            answer: "The export now includes the project name.".into(),
            duration_ms: Some(23_500),
            completed_ms: Some(at + 23_500),
            ..Default::default()
        };
        t.trace.scheduled = r.occurrence(at, source);
        t
    }
    fn chat(r: &Routine, id: &str, turns: Vec<Turn>) -> Chat {
        Chat {
            agent: r.agent,
            cwd: r.folder.clone(),
            title: r.label.clone(),
            session: Some(r.agent.key(id)),
            local_pin: false,
            external: false,
            stamp: WHEN as u64,
            provider: String::new(),
            live: Default::default(),
            turns,
        }
    }

    #[test]
    fn local_groups_survive_restart_but_reject_copies_and_unrelated_chats() {
        let mut a = task(Agent::Pi);
        let mut b = task(Agent::Pi);
        let before = scheduled(&mut a, WHEN - 50000, Source::Scheduled);
        let mut failed = scheduled(&mut a, WHEN, Source::Manual);
        failed.error = "Model unavailable".into();
        let other = scheduled(&mut b, WHEN, Source::Manual);
        let manual = Turn {
            prompt: a.prompt.clone(),
            answer: before.answer.clone(),
            ..Default::default()
        };
        let mut inherited = before.clone();
        inherited.trace.inherited = true;
        let mut swapped = chat(&a, "foreign", vec![before.clone()]);
        swapped.agent = Agent::Claude;
        let mut moved = chat(&a, "moved", vec![before.clone()]);
        moved.cwd = "Elsewhere".into();
        let fixed = chat(
            &a,
            "current",
            vec![before, manual, other, inherited, failed],
        );
        let saved = serde_json::to_vec(&(a.clone(), vec![fixed, swapped, moved])).unwrap();
        let (mut restored, chats): (Routine, Vec<Chat>) = serde_json::from_slice(&saved).unwrap();
        assert_eq!(
            restored
                .entries(&chats)
                .iter()
                .map(|r| (r.data, r.status))
                .collect::<Vec<_>>(),
            vec![((0, 4), "task_failed"), ((0, 0), "task_completed")]
        );
        assert_eq!(b.entries(&chats).len(), 1);
        let mut editor = task(a.agent);
        editor.bind(&restored, &a.folder);
        assert_eq!(editor.group, restored.group);
        restored.agent = Agent::Codex;
        restored.bind(&a, &a.folder);
        assert!(restored.group.is_empty() && restored.session.is_none());
        assert!(restored.entries(&chats).is_empty());
    }

    #[test]
    fn local_history_opens_an_older_independent_chat_without_scheduling() {
        let mut a = Deck::new();
        let mut r = task(Agent::Acp);
        let second = scheduled(&mut r, WHEN, Source::CatchUp(WHEN / 1000 - 120));
        let first = scheduled(&mut r, WHEN - 86_400_000, Source::Scheduled);
        a.data.cwd = r.folder.clone();
        a.data.chats = vec![
            chat(&r, "current", vec![second]),
            chat(&r, "earlier", vec![first]),
        ];
        a.data.agents.routines = vec![r, task(Agent::Codex)];
        a.selected = Some(0);
        assert_eq!(a.schedule_rows(Agent::Acp), vec![0]);
        assert_eq!(a.schedule_rows(Agent::Codex), vec![1]);
        assert!(a.schedule_rows(Agent::CodeWhale).is_empty());
        assert!(a.archived_run(&a.data.chats[1], &[0]));
        let l = a.data.lang;
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = cpui::Context::new(theme);
        let mut canvas = cpui::Offscreen::new(1140., 852., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut a);
        }
        click_control(&mut ctx, &mut canvas, &mut a, "task_runs");
        assert_eq!(a.agents.scheduler.history, Some(0));
        let label = |ms| {
            format!(
                "{} · {}",
                run_history::label(l, Some(ms)),
                l.t("task_completed")
            )
        };
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        let older = label(WHEN - 86_400_000);
        assert!(
            !ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(&older))
        );
        click_named(
            &mut ctx,
            &mut canvas,
            &mut a,
            &l.t("runs_earlier").replace("{n}", "1"),
        );
        click_named(&mut ctx, &mut canvas, &mut a, &older);
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        preview(&canvas, "local-scheduled-history");
        click_named(&mut ctx, &mut canvas, &mut a, &label(WHEN));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        click_control(&mut ctx, &mut canvas, &mut a, "task_follow");
        assert_eq!(a.selected, Some(1));
        assert!(a.hub.page.is_empty());
        assert!(!a.any_running());
        assert_eq!(a.data.agents.routines[0].last, WHEN / 1000);
        assert!(a.data.agents.routines[0].bound_to(&Agent::Acp.key("current")));
    }
}
