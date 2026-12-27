use super::*;
use crate::engine::Request;
use chrono::{DateTime, Local};
use sha2::{Digest, Sha256};

const DIALOG: &str = "quota-confirm";
const MAX_LATE: i64 = 24 * 60 * 60;
const MAX_FUTURE: i64 = 31 * MAX_LATE;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub(crate) struct QuotaWait {
    at: i64,
    approval: String,
}

pub(super) fn when(at: i64, l: Lang) -> Option<String> {
    let time = DateTime::from_timestamp(at, 0)?.with_timezone(&Local);
    Some(time.format(l.t("relay_reset_format")).to_string())
}

fn approval(app: &Deck, i: usize) -> Result<QuotaWait, &'static str> {
    let invalid = "relay_wait_changed";
    let c = app.data.chats.get(i).ok_or(invalid)?;
    let t = c.turns.last().ok_or(invalid)?;
    let id = c.session.as_ref().ok_or(invalid)?;
    let at = t.trace.reset_time().ok_or(invalid)?;
    let flow = &c.live.flow;
    if !app.data.allow_quota_wait
        || app.file.is_none()
        || app.desktop.exiting
        || c.external
        || c.live.run.is_some()
        || c.live.next_model.is_some()
        || t.imported
        || t.trace.inherited
        || app.workspaces.temporary(&c.cwd)
        || !matches!(c.agent, Agent::Codex | Agent::Claude)
        || !app.agent_available(c.agent)
        || c.agent.raw(id).is_none()
        || t.error.is_empty()
        || crate::conversation::cancelled(t)
        || Failure::get(t) != Failure::Quota
        || t.model.starts_with('-')
        || t.model.contains(char::is_control)
        || app
            .data
            .agents
            .session_models
            .get(id)
            .is_some_and(|m| m != &t.model)
        || app.data.hidden.contains(id)
        || app.data.task_sessions.contains(id)
        || app
            .data
            .agents
            .routines
            .iter()
            .any(|task| task.bound_to(id))
        || flow.failed.is_some()
        || flow.editing()
        || flow.inject.is_some()
        || app
            .data
            .chats
            .iter()
            .any(|other| other.live.id != c.live.id && other.session == c.session)
    {
        return Err(invalid);
    }
    let binding = app.binding_at(c.agent, "", &c.cwd);
    if !app.chat_origin_matches(i, &binding) {
        return Err("origin_changed");
    }
    app.validate_provider_binding(c.agent, &c.cwd, &binding)?;
    let real = fs::canonicalize(&c.cwd).map_err(|_| invalid)?;
    let cli = app.agent_path(c.agent);
    let meta = fs::metadata(cli).map_err(|_| invalid)?;
    let executable = fs::canonicalize(cli).map_err(|_| invalid)?;
    let modified = meta
        .modified()
        .map_err(|_| invalid)?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid)?
        .as_nanos();
    // A waiting entry contains only a timestamp and a fingerprint. Rebind neither
    // the session nor the provider after restart, a settings change or a rewind.
    let stamp = serde_json::to_vec(&(
        id,
        real,
        executable,
        meta.len(),
        modified,
        at,
        c.turns.len(),
        c.stamp,
        (&t.prompt, &t.answer, &t.error, &t.model, t.mode),
        &binding,
        app.profile(c.agent),
        app.data.session_efforts.get(id),
        app.data.lang.t("relay_auto_prompt"),
    ))
    .map_err(|_| invalid)?;
    Ok(QuotaWait {
        at,
        approval: format!("{:x}", Sha256::digest(stamp)),
    })
}

impl Deck {
    pub(crate) fn set_quota_wait_enabled(&mut self, enabled: bool) {
        if self.data.allow_quota_wait == enabled {
            return;
        }
        self.data.allow_quota_wait = enabled;
        // A queued approval is a one-shot grant. Never resurrect it when re-enabling.
        self.data.quota_waits.clear();
        self.studio.quota_confirm = None;
        self.studio.quota_wake = None;
        if !self.save_preferences() && enabled {
            self.data.allow_quota_wait = false;
        }
    }

    pub(crate) fn quota_waiting(&self, chat: &Chat) -> Option<i64> {
        if !self.data.allow_quota_wait {
            return None;
        }
        self.data
            .quota_waits
            .get(chat.session.as_ref()?)
            .map(|w| w.at)
    }

    pub(super) fn request_quota_wait(&mut self, ui: &mut Ui<'_>, i: usize) {
        let l = self.data.lang;
        match approval(self, i) {
            Ok(approved) if approved.at > Local::now().timestamp() => {
                self.studio.quota_confirm = Some((self.data.chats[i].live.id, approved));
                ui.open_dialog(DIALOG);
            }
            Ok(_) => self.notice = l.t("relay_reset_passed").into(),
            Err(key) => self.notice = l.t(key).into(),
        }
    }

    pub(crate) fn quota_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some((id, request)) = &self.studio.quota_confirm else {
            return;
        };
        let l = self.data.lang;
        let Some(i) = self.data.chats.iter().position(|c| c.live.id == *id) else {
            ui.close_dialog(DIALOG);
            self.studio.quota_confirm = None;
            return;
        };
        let c = &self.data.chats[i];
        let detail = l
            .t("relay_auto_info")
            .replace("{when}", &when(request.at, l).unwrap_or_default())
            .replace("{agent}", c.agent.name())
            .replace("{chat}", &state::short(&c.title, 52));
        if ui
            .alert_dialog(DIALOG, l.t("relay_wait"))
            .description(detail)
            .cancel(l.t("cancel"))
            .confirm(l.t("relay_auto_confirm"))
            .confirmed()
        {
            let (_, req) = self.studio.quota_confirm.take().unwrap();
            if let Err(key) = self.approve_quota_wait(i, req, Local::now().timestamp()) {
                self.notice = l.t(key).into();
            }
        } else if !ui.is_dialog_open(DIALOG) {
            self.studio.quota_confirm = None;
        }
    }

    fn approve_quota_wait(
        &mut self,
        i: usize,
        request: QuotaWait,
        now: i64,
    ) -> Result<(), &'static str> {
        if request.at <= now
            || request.at.saturating_sub(now) > MAX_FUTURE
            || approval(self, i)? != request
        {
            return Err("relay_wait_changed");
        }
        let session = self.data.chats[i].session.clone().unwrap();
        // Persist the transcript before granting permission. A failed write of
        // history.json must never leave an approval behind in config.json.
        self.data.quota_waits.remove(&session);
        if !self.try_save() {
            return Err("save_fail");
        }
        self.data.quota_waits.insert(session.clone(), request);
        if !self.save_preferences() {
            self.data.quota_waits.remove(&session);
            return Err("save_fail");
        }
        self.studio.quota_wake = None;
        Ok(())
    }

    pub(super) fn cancel_quota_wait(&mut self, i: usize) {
        if let Some(id) = &self.data.chats[i].session
            && self.data.quota_waits.remove(id).is_some()
        {
            self.save_preferences();
        }
    }

    pub(crate) fn tick_quota_waits(&mut self, wake: cpui::Waker) {
        if !self.data.allow_quota_wait
            || self.desktop.exiting
            || self.file.is_none()
            || self.data.quota_waits.is_empty()
        {
            return;
        }
        let instant = Instant::now();
        if self.studio.quota_wake.is_some_and(|w| w > instant) {
            return;
        }
        let now = Local::now().timestamp();
        if self.local_history.is_none()
            && self.history_action.is_none()
            && self.studio.quota_confirm.is_none()
            && !self.rewind.applying()
            && self.agents.pending_origin.is_none()
            && self.studio.handoff.is_none()
            && !self.studio.worker.as_ref().is_some_and(|w| w.mutating)
        {
            self.run_quota_wait(now);
        }
        if let Some(next) = self.data.quota_waits.values().map(|w| w.at).min() {
            let duration = Duration::from_secs(next.saturating_sub(now).clamp(1, 30) as u64);
            self.studio.quota_wake = Some(instant + duration);
            thread::spawn(move || {
                thread::sleep(duration);
                wake.wake()
            });
        }
    }

    fn run_quota_wait(&mut self, now: i64) {
        let Some(id) = self
            .data
            .quota_waits
            .iter()
            .find_map(|(id, w)| (w.at <= now).then(|| id.clone()))
        else {
            return;
        };
        let Some(i) = self
            .data
            .chats
            .iter()
            .position(|c| c.session.as_ref() == Some(&id))
        else {
            self.data.quota_waits.remove(&id);
            self.save_preferences();
            return;
        };
        let chat = &self.data.chats[i];
        if self.cli_installing(chat.agent)
            || self.rewind.busy(&chat.cwd)
            || self.maintenance_busy(&chat.cwd)
        {
            return;
        }
        let scheduled = self.data.quota_waits.remove(&id).unwrap();
        // Claim on durable storage *before* launching. Never replay a consumed
        // continuation after a crash or retry a failed continuation on its own.
        if !self.save_preferences() {
            return;
        }
        if now.saturating_sub(scheduled.at) > MAX_LATE || approval(self, i) != Ok(scheduled) {
            self.notice = self.data.lang.t("relay_wait_changed").into();
            self.data.chats[i].live.unread = true;
            return;
        }
        let chat = &self.data.chats[i];
        let binding = self.binding_at(chat.agent, "", &chat.cwd);
        let req = Request {
            exe: self.agent_path(chat.agent).into(),
            cwd: chat.cwd.clone(),
            model: chat.turns.last().unwrap().model.clone(),
            lang: self.data.lang,
            mode: Mode::Read,
            effort: self.data.session_efforts.get(&id).copied(),
            prompt: self.data.lang.t("relay_auto_prompt").into(),
            session: Some(id),
            provider: String::new(),
            extra_dirs: vec![],
            temporary: false,
        };
        let flow = &mut self.data.chats[i].live.flow;
        flow.reset();
        flow.paused |= !flow.queue.is_empty();
        self.start_unattended_turn(i, req, binding);
        if self.syncing.take().is_some() {
            self.refresh_pending = true;
        }
        self.search.invalidate();
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::tests::sample;
    use crate::tests::{click_control, preview};
    use cpui::{Context, Offscreen};

    fn fixture(dir: &Path, at: i64) -> Deck {
        let mut app = sample(dir);
        let exe = dir.join("fixture.exe");
        fs::write(&exe, []).unwrap();
        app.data.agents.paths.insert(Agent::Codex, exe);
        let origin = app.current_provider_binding(Agent::Codex);
        app.remember_chat_origin(0, origin);
        let t = &mut app.data.chats[0].turns[0];
        t.mode = Mode::Yolo;
        t.trace.plan.clear();
        t.error = "usage limit reached".into();
        t.trace.failure = Some(Failure::Quota);
        t.trace.blocked.insert("primary".into(), Some(at));
        app
    }

    #[test]
    fn disabling_quota_continuations_revokes_approved_requests_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path(), 200);
        let wait = approval(&app, 0).unwrap();
        app.approve_quota_wait(0, wait.clone(), 100).unwrap();
        app.set_quota_wait_enabled(false);
        assert_eq!(app.quota_waiting(&app.data.chats[0]), None);
        assert!(approval(&app, 0).is_err());
        assert!(app.approve_quota_wait(0, wait, 100).is_err());
        let saved: state::Store =
            state::read(app.file.as_ref().unwrap().join("config.json")).unwrap();
        assert!(!saved.allow_quota_wait && saved.quota_waits.is_empty());
        app.set_quota_wait_enabled(true);
        assert!(approval(&app, 0).is_ok());
        app.run_quota_wait(201);
        assert!(!app.any_running());
    }

    #[test]
    fn failed_history_save_does_not_commit_a_future_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path(), 200);
        let profile = app.file.clone().unwrap();
        let wait = approval(&app, 0).unwrap();
        fs::create_dir(profile.join("history.json")).unwrap();
        assert!(app.approve_quota_wait(0, wait, 100).is_err());
        let saved: state::Store = state::read(profile.join("config.json")).unwrap();
        assert!(app.data.quota_waits.is_empty() && saved.quota_waits.is_empty());
    }

    #[test]
    fn a_wait_is_opt_in_is_bound_and_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path(), 200);
        let wait = approval(&app, 0).unwrap();
        app.run_quota_wait(200);
        assert!(!app.any_running());
        assert!(app.approve_quota_wait(0, wait.clone(), 200).is_err());
        app.approve_quota_wait(0, wait.clone(), 100).unwrap();
        assert_eq!(app.quota_waiting(&app.data.chats[0]), Some(200));
        app.cancel_quota_wait(0);
        assert!(app.data.quota_waits.is_empty());
        app.run_quota_wait(201);
        assert!(!app.any_running());
        app.approve_quota_wait(0, wait, 155).unwrap();
        app.data.chats[0].turns[0].prompt = "Different goal".into();
        app.run_quota_wait(200);
        assert!(!app.any_running());
        assert!(app.data.quota_waits.is_empty());
        assert_eq!(app.notice, Lang::Zh.t("relay_wait_changed"));
    }

    #[test]
    fn reboot_consumes_one_wait_before_read_only_dispatch_without_touching_drafts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path(), 200);
        let wait = approval(&app, 0).unwrap();
        app.approve_quota_wait(0, wait, 100).unwrap();
        let profile = app.file.clone().unwrap();
        drop(app);
        let mut app = Deck::new();
        app.file = Some(profile.clone());
        app.data = state::read(profile.join("config.json")).unwrap();
        app.start_local_history(profile.join("history.json"));
        app.finish_local_history();
        assert_eq!(app.quota_waiting(&app.data.chats[0]), Some(200));
        app.draft = "Working elsewhere".into();
        app.data.chats[0].live.draft = "Do not send".into();
        app.run_quota_wait(199);
        assert!(!app.any_running());
        app.run_quota_wait(200);
        assert!(app.any_running());
        let stored: state::Store = state::read(profile.join("config.json")).unwrap();
        assert!(stored.quota_waits.is_empty());
        assert_eq!(app.selected, None);
        assert_eq!(app.draft, "Working elsewhere");
        assert_eq!(app.data.chats[0].live.draft, "Do not send");
        assert_eq!(app.data.chats[0].turns.len(), 2);
        let t = app.data.chats[0].turns.last().unwrap();
        assert_eq!(t.mode, Mode::Read);
        assert_eq!(t.prompt, Lang::Zh.t("relay_auto_prompt"));
        let end = Instant::now() + Duration::from_secs(5);
        while app.any_running() && Instant::now() < end {
            app.poll();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.any_running());
        app.run_quota_wait(201);
        assert_eq!(app.data.chats[0].turns.len(), 2);
    }

    #[test]
    fn a_one_message_choice_does_not_change_the_session_or_queue() {
        use crate::effort::Effort;
        for agent in [Agent::Codex, Agent::Claude] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = fixture(dir.path(), 200);
            let id = agent.key("00000000-1234-4000-8000-123456789012");
            app.data.chats[0].agent = agent;
            app.data.chats[0].session = Some(id.clone());
            app.data
                .agents
                .paths
                .insert(agent, dir.path().join("fixture.exe"));
            app.switch(Some(0));
            let origin = app.current_provider_binding(agent);
            app.remember_chat_origin(0, origin);
            app.set_effort(Some(Effort::High));
            let before = app.agent_model().to_owned();
            let preferences = app.data.agents.session_models.clone();
            app.draft = "unfinished reply".into();
            app.choose_next_model("alternate".into());
            assert!(approval(&app, 0).is_err());
            assert_eq!(app.agent_model(), "alternate");
            assert_eq!(app.effort, None);
            app.set_effort(Some(Effort::Low));
            assert_eq!(app.data.session_efforts.get(&id), Some(&Effort::High));
            app.switch(None);
            app.switch(Some(0));
            assert_eq!(app.effort, Some(Effort::Low));
            assert_eq!(app.agent_model(), "alternate");
            app.revert_next_model();
            assert_eq!(app.effort, Some(Effort::High));
            assert_eq!(app.agent_model(), before);
            assert_eq!(app.draft, "unfinished reply");
            app.choose_next_model("alternate".into());
            app.send();
            assert!(app.any_running(), "{}", app.notice);
            assert_eq!(app.data.chats[0].turns.last().unwrap().model, "alternate");
            assert_eq!(
                app.data.chats[0]
                    .turns
                    .last()
                    .unwrap()
                    .resume_model
                    .as_ref(),
                Some(&before)
            );
            assert_eq!(app.agent_model(), before);
            assert_eq!(app.data.agents.session_models, preferences);
            assert_eq!(app.effort, Some(Effort::High));
            let end = Instant::now() + Duration::from_secs(5);
            while app.any_running() && Instant::now() < end {
                app.poll();
                thread::sleep(Duration::from_millis(5));
            }
            assert!(!app.any_running());
            app.switch(None);
            app.switch(Some(0));
            assert_eq!(app.agent_model(), before);
            assert_eq!(app.effort, Some(Effort::High));
        }
    }

    #[test]
    fn late_or_changed_wait_never_calls_the_provider() {
        for case in [
            "late",
            "new model",
            "edited executable",
            "other failure",
            "bad storage",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = fixture(dir.path(), 200);
            let wait = approval(&app, 0).unwrap();
            app.approve_quota_wait(0, wait, 100).unwrap();
            let id = app.data.chats[0].session.clone().unwrap();
            let mut now = 201;
            match case {
                "late" => now += MAX_LATE,
                "new model" => {
                    app.data.agents.session_models.insert(id, "Other".into());
                }
                "edited executable" => {
                    fs::write(app.agent_path(Agent::Codex), b"new version").unwrap()
                }
                "other failure" => app.data.chats[0].turns[0].error = "invalid api key".into(),
                "bad storage" => app.file = Some(app.agent_path(Agent::Codex).to_owned()),
                _ => unreachable!(),
            }
            app.run_quota_wait(now);
            assert!(!app.any_running(), "{case}");
            assert!(app.data.quota_waits.is_empty());
        }
    }

    #[test]
    fn quota_card_needs_confirmation_and_offers_cancellation() {
        for (l, tag) in [(Lang::En, "en"), (Lang::Zh, "zh")] {
            let dir = tempfile::tempdir().unwrap();
            let mut app = fixture(dir.path(), Local::now().timestamp() + 5420);
            app.data.lang = l;
            if l == Lang::En {
                let chat = &mut app.data.chats[0];
                chat.title = "Review keyboard navigation".into();
                chat.turns[0].prompt = "Review keyboard navigation".into();
                chat.turns[0].answer = "The menu needs an Escape handler.".into();
            }
            let mut theme = crate::theme(false);
            theme.motion = 0.;
            let mut ctx = Context::new(theme);
            let mut canvas = Offscreen::new(1100., 810., 1.).unwrap();
            for _ in 0..5 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, &format!("quota-{tag}"));
            click_control(&mut ctx, &mut canvas, &mut app, "relay_wait");
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            assert!(app.data.quota_waits.is_empty());
            assert!(app.studio.quota_confirm.is_some(), "{}", app.notice);
            preview(&canvas, &format!("quota-confirm-{tag}"));
            click_control(&mut ctx, &mut canvas, &mut app, "relay_auto_confirm");
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            assert_eq!(app.data.quota_waits.len(), 1);
            click_control(&mut ctx, &mut canvas, &mut app, "relay_cancel_wait");
            assert!(app.data.quota_waits.is_empty());
            assert!(!app.any_running());
        }
    }
}
