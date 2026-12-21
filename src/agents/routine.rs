use super::*;
use crate::{
    I, Ui,
    engine::Job,
    state::{Chat, RunningTurn, Turn},
};
use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
enum Repeat {
    #[default]
    Daily,
    Weekdays,
    Interval,
    Once,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Routine {
    pub agent: Agent,
    label: String,
    folder: PathBuf,
    prompt: String,
    model: String,
    repeat: Repeat,
    time: String,
    enabled: bool,
    next: i64,
    last: i64,
    session: Option<String>,
    #[serde(skip)]
    live: Option<u64>,
    failed: bool,
}
impl Routine {
    fn next_run(&self, now: DateTime<Local>) -> Option<i64> {
        if self.repeat == Repeat::Interval {
            let minutes = self
                .time
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|n| (1..=525600).contains(n))?;
            return Some(now.timestamp() + minutes * 60);
        }
        let time = NaiveTime::parse_from_str(self.time.trim(), "%H:%M").ok()?;
        (0..9)
            .filter_map(|offset| {
                let day = now
                    .date_naive()
                    .checked_add_days(chrono::Days::new(offset))?;
                if self.repeat == Repeat::Weekdays && day.weekday().number_from_monday() > 5 {
                    return None;
                }
                Local
                    .from_local_datetime(&day.and_time(time))
                    .earliest()
                    .filter(|d| *d > now)
                    .map(|d| d.timestamp())
            })
            .next()
    }
    fn position(&self, chats: &[Chat]) -> Option<usize> {
        chats.iter().position(|c| {
            c.agent == self.agent
                && c.cwd == self.folder
                && (self.live == Some(c.live.id)
                    || (self.session.is_some() && self.session == c.session))
        })
    }
}
#[derive(Default)]
pub struct Scheduler {
    pub edit: Option<(usize, Routine, String)>,
    pub(super) confirm: Option<usize>,
    wake: Option<Instant>,
    started: Option<i64>,
}
fn fmt(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
impl Deck {
    pub(crate) fn tick_local_tasks(&mut self, wake: cpui::Waker) {
        let started = *self
            .agents
            .scheduler
            .started
            .get_or_insert_with(|| Local::now().timestamp());
        if self.desktop.exiting
            || self.file.is_none()
            || self.local_history.is_some()
            || self.history_action.is_some()
        {
            return;
        }
        let mut changed = false;
        for task in &mut self.data.agents.routines {
            if task.live.is_some() {
                let Some(i) = task.position(&self.data.chats) else {
                    task.live = None;
                    continue;
                };
                let chat = &self.data.chats[i];
                if task.session != chat.session {
                    task.session = chat.session.clone();
                    changed = true
                }
                if chat.live.run.is_none() {
                    task.live = None;
                    task.failed = chat.turns.last().is_none_or(|t| !t.error.is_empty());
                    changed = true;
                }
            }
        }
        if changed {
            self.save_preferences();
        }
        if !self.data.agents.routines.iter().any(|r| r.enabled) {
            return;
        }
        if self
            .agents
            .scheduler
            .wake
            .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        self.agents.scheduler.wake = Some(Instant::now());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            wake.wake()
        });
        let now = Local::now();
        for i in 0..self.data.agents.routines.len() {
            let task = &self.data.agents.routines[i];
            if !task.enabled || task.next > now.timestamp() {
                continue;
            }
            let launch =
                task.next >= started && now.timestamp() - task.next < 60 && task.live.is_none();
            let mut next = task.next_run(now).unwrap_or_default();
            if task.repeat == Repeat::Once {
                next = 0
            }
            let task = &mut self.data.agents.routines[i];
            task.enabled = next != 0;
            task.next = next;
            if !self.save_preferences() {
                self.data.agents.routines[i].enabled = false;
                continue;
            }
            if launch {
                self.run_local(i)
            }
        }
    }
    fn run_local(&mut self, i: usize) {
        if self.data.agents.routines[i]
            .session
            .as_ref()
            .is_some_and(|s| self.data.hidden.contains(s))
        {
            self.data.agents.routines[i].session = None;
        }
        let r = self.data.agents.routines[i].clone();
        let agent = r.agent;
        let idx = r.position(&self.data.chats);
        if agent.native()
            || !self.agent_available(agent)
            || !r.folder.is_absolute()
            || !r.folder.is_dir()
            || self.workspaces.temporary(&r.folder)
            || r.prompt.trim().is_empty()
            || r.live.is_some()
            || idx.is_some_and(|n| self.data.chats[n].live.run.is_some())
            || r.model.starts_with('-')
            || r.model.contains(char::is_control)
        {
            self.notice = self.data.lang.t("multi_task_blocked").into();
            self.data.agents.routines[i].failed = true;
            self.save_preferences();
            return;
        }
        let req = Request {
            exe: self.agent_path(agent).to_owned(),
            cwd: r.folder.clone(),
            model: r.model.clone(),
            session: r.session.clone(),
            lang: self.data.lang,
            mode: Mode::Read,
            effort: None,
            prompt: r.prompt.clone(),
            extra_dirs: vec![],
            temporary: false,
            provider: String::new(),
        };
        let job = Job::start(
            req,
            self.agent_launch(agent, vec![]),
            None,
            None,
            self.desktop.waker.clone(),
        );
        let idx = idx.unwrap_or_else(|| {
            self.data.chats.push(Chat {
                agent,
                cwd: r.folder,
                session: r.session,
                title: r.label,
                live: Default::default(),
                local_pin: false,
                external: false,
                provider: String::new(),
                stamp: 0,
                turns: vec![],
            });
            self.data.chats.len() - 1
        });
        let chat = &mut self.data.chats[idx];
        chat.stamp = crate::history::now();
        chat.external = false;
        chat.live.run = Some(RunningTurn::new(job, None));
        chat.turns.push(Turn {
            prompt: r.prompt,
            model: r.model,
            mode: Mode::Read,
            ..Default::default()
        });
        let target = &mut self.data.agents.routines[i];
        target.live = Some(chat.live.id);
        target.last = Local::now().timestamp();
        target.failed = false;
        if self.syncing.take().is_some() {
            self.refresh_pending = true
        }
        self.search.invalidate();
        self.save();
    }
    pub(super) fn routines_ui(&mut self, ui: &mut Ui<'_>, a: Agent) {
        let l = self.data.lang;
        ui.text(l.t("multi_local_help"))
            .w_fill()
            .muted()
            .text_size(13);
        if a == Agent::Jcode {
            ui.text(l.t("jc_read")).w_fill().text_size(13);
        } else if a == Agent::Acp {
            ui.text(l.t("agent_managed_hint")).w_fill().text_size(13);
        }
        if let Some((idx, mut r, mut path)) = self
            .agents
            .scheduler
            .edit
            .take()
            .filter(|(_, r, _)| r.agent == a)
        {
            if let Some(files) = ui.file_dialog_result("local-folder")
                && let Some(folder) = files.first()
            {
                path = folder.display().to_string()
            }
            ui.text_input(&mut r.label)
                .placeholder(l.t("multi_name"))
                .w_fill();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text_input(&mut path)
                    .placeholder(l.t("workspace"))
                    .w_fill();
                if ui.button(l.t("browse")).icon(I::FolderOpen).clicked() {
                    ui.show_file_dialog(
                        "local-folder",
                        cpui::FileDialog::open_folder().title(l.t("workspace")),
                    )
                }
            });
            ui.textarea(&mut r.prompt)
                .multiline(4)
                .placeholder(l.t("agent_prompt"))
                .w_fill();
            ui.text_input(&mut r.model)
                .placeholder(l.t("agent_default_model"))
                .w_fill();
            ui.row().w_fill().gap(9).children(|ui| {
                ui.select(
                    &mut r.repeat,
                    &[
                        (Repeat::Daily, l.t("multi_daily")),
                        (Repeat::Weekdays, l.t("multi_weekdays")),
                        (Repeat::Interval, l.t("multi_interval")),
                        (Repeat::Once, l.t("multi_once")),
                    ],
                )
                .w(165);
                ui.text(l.t(if r.repeat == Repeat::Interval {
                    "multi_minutes"
                } else {
                    "multi_time"
                }));
                ui.text_input(&mut r.time).w(106);
                ui.spacer();
                ui.switch(&mut r.enabled, l.t("multi_enabled"));
            });
            let mut save = false;
            let mut cancel = false;
            ui.row().gap(8).children(|ui| {
                save = ui.button(l.t("save")).primary().clicked();
                cancel = ui.button(l.t("cancel")).ghost().clicked()
            });
            if cancel {
                return;
            }
            if save {
                let folder = PathBuf::from(path.trim());
                if let Some(ts) = r.next_run(Local::now())
                    && folder.is_absolute()
                    && folder.is_dir()
                    && !self.workspaces.temporary(&folder)
                    && !r.label.trim().is_empty()
                    && !r.prompt.trim().is_empty()
                    && !r.model.starts_with('-')
                    && !r.model.contains(char::is_control)
                {
                    if let Some(current) = self.data.agents.routines.get(idx) {
                        if current.live.is_some() {
                            self.notice = l.t("multi_task_blocked").into();
                            return;
                        }
                        r.session = current.session.clone();
                        r.last = current.last;
                        r.failed = current.failed;
                    }
                    if folder != r.folder {
                        r.session = None
                    }
                    r.folder = folder;
                    r.next = ts;
                    let old = self.data.agents.routines.clone();
                    if idx < old.len() {
                        self.data.agents.routines[idx] = r
                    } else {
                        self.data.agents.routines.push(r)
                    }
                    if !self.save_preferences() {
                        self.data.agents.routines = old
                    }
                    return;
                }
                ui.text(l.t("multi_invalid")).w_fill();
            }
            self.agents.scheduler.edit = Some((idx, r, path));
            return;
        }
        if ui
            .button(l.t("multi_add"))
            .icon(I::Plus)
            .primary()
            .clicked()
        {
            let folder = if self.workspaces.temporary(&self.data.cwd) {
                self.workspaces.previous.clone()
            } else {
                self.data.cwd.clone()
            };
            let model = self
                .profile(a)
                .active()
                .filter(|p| !p.model.is_empty())
                .map(|p| p.model.clone())
                .or_else(|| self.data.agents.models.get(&a).cloned())
                .unwrap_or_default();
            self.agents.scheduler.edit = Some((
                usize::MAX,
                Routine {
                    agent: a,
                    time: "09:00".into(),
                    enabled: true,
                    model,
                    ..Default::default()
                },
                folder.display().to_string(),
            ))
        }
        let mut remove = None;
        let mut run = None;
        let mut open = None;
        let mut update = false;
        let old = self.data.agents.routines.clone();
        let theme = ui.theme();
        for (i, r) in self
            .data
            .agents
            .routines
            .iter_mut()
            .enumerate()
            .filter(|(_, r)| r.agent == a)
        {
            let pos = r.position(&self.data.chats);
            let busy =
                r.live.is_some() || pos.is_some_and(|ix| self.data.chats[ix].live.run.is_some());
            ui.key(i, |ui| {
                ui.column()
                    .w_fill()
                    .p(13)
                    .gap(7)
                    .bg(theme.muted)
                    .rounded(10)
                    .children(|ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.text(&r.label).font_semibold().w_fill().truncate();
                            if busy {
                                ui.spinner().size(14);
                            }
                            if ui
                                .switch(&mut r.enabled, "")
                                .aria_label(l.t("multi_enabled"))
                                .changed()
                            {
                                if r.enabled {
                                    r.next = r.next_run(Local::now()).unwrap_or_default()
                                }
                                update = true
                            }
                        });
                        ui.text(r.folder.display().to_string())
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                        ui.text(crate::short(&r.prompt, 160)).w_fill();
                        if r.enabled {
                            ui.text(format!("{}  {}", l.t("multi_next"), fmt(r.next)))
                                .text_size(13);
                        }
                        if r.last > 0 {
                            ui.text(format!(
                                "{}  {}  {}",
                                l.t("multi_last"),
                                fmt(r.last),
                                if r.failed { l.t("multi_failed") } else { "" }
                            ))
                            .muted()
                            .text_size(12);
                        }
                        ui.row().gap(6).w_fill().children(|ui| {
                            if self.agents.scheduler.confirm == Some(i) {
                                if ui
                                    .button(l.t("multi_remove"))
                                    .danger()
                                    .disabled(busy)
                                    .clicked()
                                {
                                    remove = Some(i)
                                }
                                if ui.button(l.t("cancel")).ghost().clicked() {
                                    self.agents.scheduler.confirm = None
                                }
                                return;
                            }
                            if ui.button(l.t("multi_run")).small().disabled(busy).clicked() {
                                run = Some(i)
                            }
                            if ui
                                .button(l.t("jobs_chat"))
                                .small()
                                .disabled(pos.is_none())
                                .clicked()
                            {
                                open = pos
                            }
                            ui.spacer();
                            if ui
                                .button(l.t("multi_edit"))
                                .small()
                                .disabled(busy)
                                .clicked()
                            {
                                self.agents.scheduler.edit =
                                    Some((i, r.clone(), r.folder.display().to_string()))
                            }
                            if ui
                                .button(l.t("multi_delete"))
                                .small()
                                .disabled(busy)
                                .clicked()
                            {
                                self.agents.scheduler.confirm = Some(i)
                            }
                        });
                    })
            });
        }
        if let Some(i) = remove {
            self.data.agents.routines.remove(i);
            self.agents.scheduler.confirm = None;
            update = true
        }
        if update && !self.save_preferences() {
            self.data.agents.routines = old
        }
        if let Some(i) = run {
            self.run_local(i)
        }
        if let Some(i) = open {
            self.switch(Some(i))
        }
    }
}

#[cfg(test)]
pub(super) fn test_schedule(cwd: &Path, agent: Agent, exe: PathBuf) {
    let mut app = Deck::new();
    app.file = Some(cwd.into());
    app.data.cwd = cwd.into();
    app.draft = "unsent".into();
    app.data.agents.paths.insert(agent, exe);
    app.data.agents.routines.push(Routine {
        label: "local".into(),
        folder: cwd.into(),
        prompt: "scheduled".into(),
        agent,
        time: "09:00".into(),
        enabled: true,
        repeat: Repeat::Once,
        next: Local::now().timestamp(),
        ..Default::default()
    });
    let wake = cpui::Waker::new(|| {});
    app.agents.scheduler.started = Some(app.data.agents.routines[0].next);
    app.tick_local_tasks(wake.clone());
    assert!(!app.data.agents.routines[0].enabled);
    super::tests::wait_for_turn(&mut app);
    app.tick_local_tasks(wake.clone());
    let session = app.data.agents.routines[0].session.clone().unwrap();
    app.run_local(0);
    super::tests::wait_for_turn(&mut app);
    app.tick_local_tasks(wake);
    assert_eq!(
        app.data.agents.routines[0].session.as_deref(),
        Some(session.as_str())
    );
    assert_eq!(app.data.chats.len(), 1);
    assert_eq!(app.data.chats[0].turns.len(), 2);
    assert_eq!(app.draft, "unsent");
    assert!(app.selected.is_none());
}

#[test]
fn time_rules_and_no_offline_replay() {
    let friday = Local
        .with_ymd_and_hms(2026, 12, 18, 16, 0, 0)
        .earliest()
        .unwrap();
    let mut r = Routine {
        repeat: Repeat::Weekdays,
        time: "09:00".into(),
        ..Default::default()
    };
    assert_eq!(
        r.next_run(friday),
        Some(
            Local
                .with_ymd_and_hms(2026, 12, 21, 9, 0, 0)
                .earliest()
                .unwrap()
                .timestamp()
        )
    );
    r.repeat = Repeat::Interval;
    r.time = "15".into();
    assert_eq!(r.next_run(friday), Some(friday.timestamp() + 900));
    r.time = "0".into();
    assert!(r.next_run(friday).is_none());
    let mut app = Deck::new();
    let profile = tempfile::tempdir().unwrap();
    app.file = Some(profile.path().into());
    r.next = Local::now().timestamp() - 5;
    r.enabled = true;
    r.repeat = Repeat::Once;
    r.time = "12:00".into();
    app.data.agents.routines.push(r);
    app.tick_local_tasks(cpui::Waker::new(|| {}));
    assert!(!app.any_running());
    assert!(!app.data.agents.routines[0].enabled);
    assert!(!app.data.agents.routines[0].failed);
}
