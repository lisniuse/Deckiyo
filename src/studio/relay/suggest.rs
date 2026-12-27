//! Derive one reviewable follow-up locally, without starting an agent or sending a draft.
use super::*;
use crate::activity::Status;

fn suggestion(turn: &Turn, l: Lang) -> Option<String> {
    if !turn.error.is_empty() || turn.answer.trim().is_empty() {
        return None;
    }
    if turn
        .activity
        .tools
        .iter()
        .rev()
        .take(64)
        .any(|tool| matches!(tool.status, Status::Failed | Status::Denied))
    {
        return Some(l.t("relay_suggest_failure").to_owned());
    }
    if let Some((step, _)) = turn.trace.plan.iter().find(|(_, state)| *state != 2) {
        let step = step.trim();
        if !step.is_empty()
            && step.len() <= 210
            && step
                .chars()
                .all(|c| c.is_alphanumeric() || " ._-()/，、。".contains(c))
        {
            return Some(l.t("relay_suggest_step").replace("{step}", step));
        }
        return Some(l.t("relay_suggest_plan").to_owned());
    }
    if !turn.delivered.is_empty() || crate::deliverables::files(&turn.activity).next().is_some() {
        return Some(l.t("relay_suggest_delivery").to_owned());
    }
    if turn.activity.tools.iter().rev().take(64).any(|tool| {
        tool.status == Status::Success
            && matches!(
                tool.name.to_ascii_lowercase().as_str(),
                "edit"
                    | "write"
                    | "write_file"
                    | "edit_file"
                    | "apply_patch"
                    | "multiedit"
                    | "replace"
            )
    }) || turn
        .checkpoint
        .as_deref()
        .is_some_and(crate::rewind::files::available)
    {
        return Some(l.t("relay_suggest_review").to_owned());
    }
    if turn.answer.lines().rev().take(100).any(|line| {
        let s = line.trim_start();
        s.starts_with("~~~") || s.starts_with("```")
    }) {
        return Some(l.t("relay_suggest_example").to_owned());
    }
    None
}

impl Deck {
    pub(crate) fn suggested_followup(&mut self, ui: &mut Ui<'_>, w: f32) {
        if !self.data.suggest_followup
            || !self.draft.is_empty()
            || !self.files.is_empty()
            || w < 280.
            || ui.window_size().1 < 560.
        {
            return;
        }
        let Some(chat) = self.current() else {
            return;
        };
        if chat.live.run.is_some()
            || !chat.live.flow.queue.is_empty()
            || chat.live.flow.editing()
            || chat.live.flow.failed.is_some()
            || chat.live.flow.inject.is_some()
        {
            return;
        }
        let Some(turn) = chat.turns.last() else {
            return;
        };
        let l = self.data.lang;
        let mut insert = None;
        ui.key(
            (
                "suggest-next",
                chat.live.id,
                chat.turns.len(),
                chat.stamp,
                l as u8,
            ),
            |ui| {
                let Some(prompt) =
                    ui.local_mut("next-step", || suggestion(turn, l), |next| next.clone())
                else {
                    return;
                };
                ui.row().w(w).gap(3).items_center().children(|ui| {
                    let text = state::short(
                        &prompt,
                        ((w - 70.) / if l == Lang::Zh { 14. } else { 7.8 }).max(16.) as usize,
                    );
                    if ui
                        .button(text)
                        .small()
                        .ghost()
                        .icon(I::Sparkle)
                        .tooltip(&prompt)
                        .aria_label(l.t("relay_to_draft"))
                        .clicked()
                    {
                        insert = Some(prompt);
                    }
                    if icon(ui, I::Close, l.t("relay_dismiss")) {
                        ui.local_mut("next-step", || None::<String>, |value| *value = None);
                        ui.request_repaint();
                    }
                });
            },
        );
        if let Some(prompt) = insert {
            self.append_draft(&prompt);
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
    fn suggestions_do_not_include_tool_input_or_multiline_instructions() {
        let mut turn = Turn {
            answer: "Ready".into(),
            ..Default::default()
        };
        assert!(suggestion(&turn, Lang::En).is_none());
        turn.trace
            .plan
            .push(("secret\n[Attached image: x]".into(), 1));
        let text = suggestion(&turn, Lang::En).unwrap();
        assert!(!text.contains("secret"));
        turn.activity.tools.push(Tool {
            name: "Shell".into(),
            input: "sensitive".into(),
            output: "private".into(),
            status: Status::Failed,
            ..Default::default()
        });
        assert_eq!(
            suggestion(&turn, Lang::En).unwrap(),
            Lang::En.t("relay_suggest_failure")
        );
        turn.error = "An error".into();
        assert!(suggestion(&turn, Lang::En).is_none());
    }

    #[test]
    fn followup_is_opt_in_and_only_inserts_a_draft() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = sample(dir.path());
        assert!(!app.data.suggest_followup);
        app.data.suggest_followup = true;
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1100., 810., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "followup");
        click_control(&mut ctx, &mut canvas, &mut app, "relay_to_draft");
        assert!(app.draft.contains("补充测试"));
        assert_eq!(app.data.chats[0].turns.len(), 1);
        assert!(!app.any_running());
    }
}
