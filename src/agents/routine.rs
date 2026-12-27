mod archive;
use super::*;
use crate::manage::run_history::Source;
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

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
enum MissedReason {
    Late,
    Busy,
    Setup,
    Provider,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
struct Missed {
    at: i64,
    reason: MissedReason,
}

impl MissedReason {
    fn message(self) -> &'static str {
        match self {
            Self::Late => "local_missed_late",
            Self::Busy => "local_missed_busy",
            Self::Setup => "multi_task_blocked",
            Self::Provider => "local_missed_source",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Routine {
    #[serde(skip_serializing_if = "String::is_empty")]
    group: String,
    pub agent: Agent,
    label: String,
    folder: PathBuf,
    prompt: String,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    binding: Option<ProviderBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missed: Option<Missed>,
    acp_fresh: bool,
    #[serde(skip)]
    rebind: bool,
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
    pub(crate) fn bound_to(&self, session: &str) -> bool {
        self.session.as_deref() == Some(session)
    }
    fn bind(&mut self, previous: &Self, folder: &Path) {
        self.live = None;
        // An editor can stay open across a scheduled run. Preserve the current
        // occurrence and never silently arm an already consumed one-shot again.
        self.missed = previous.missed;
        self.group = if self.agent == previous.agent && previous.folder == folder {
            previous.group.clone()
        } else {
            String::new()
        };
        if previous.repeat == Repeat::Once && previous.next != self.next && !previous.enabled {
            self.enabled = false;
        }
        if !std::mem::take(&mut self.rebind)
            && self.agent == previous.agent
            && previous.folder == folder
            && self.binding == previous.binding
            && self.model == previous.model
        {
            self.acp_fresh = previous.acp_fresh;
            self.session.clone_from(&previous.session);
            self.last = previous.last;
            self.failed = previous.failed;
        } else {
            self.session = None;
            self.acp_fresh = false;
            self.last = 0;
            self.failed = false;
        }
    }
    fn fresh_chat(&self) -> bool {
        self.agent.managed_acp() && self.acp_fresh
    }

    fn observe_turn(&mut self, chat: &Chat) -> bool {
        let before = (self.session.as_deref(), self.acp_fresh);
        if self.agent.managed_acp()
            && let Some(load) = chat.live.acp.load_session
        {
            self.acp_fresh = !load;
        }
        let mut changed = before != (chat.session.as_deref(), self.acp_fresh);
        if self.session != chat.session {
            self.session.clone_from(&chat.session);
        }
        if chat.live.run.is_none() {
            self.live = None;
            self.failed = chat.turns.last().is_none_or(|t| !t.error.is_empty());
            changed = true;
        }
        changed
    }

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
                && match self.live {
                    Some(id) => id == c.live.id,
                    None => self.session.is_some() && self.session == c.session,
                }
        })
    }
}
/// Schedule fields with the same semantics in both schedulers. Credentials,
/// tool approvals, CLI model names and session IDs never cross this boundary.
pub(crate) struct ScheduleDraft {
    pub label: String,
    pub prompt: String,
    pub folder: PathBuf,
    pub time: String,
    pub weekdays: bool,
    pub copy: bool,
}

#[derive(Default)]
pub struct Scheduler {
    pub(crate) backend: Agent,
    pub(crate) copy: bool,
    pub edit: Option<(usize, Routine, String)>,
    pub(crate) confirm: Option<usize>,
    pub(crate) history: Option<usize>,
    wake: Option<Instant>,
    started: Option<i64>,
}
struct LocalRun {
    binding: ProviderBinding,
    provider: String,
    session: Option<String>,
    chat: Option<usize>,
}
fn fmt(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}
impl Deck {
    pub(crate) fn schedule_picker(
        ui: &mut Ui<'_>,
        l: Lang,
        settings: &Settings,
        current: Agent,
        disabled: bool,
    ) -> Option<Agent> {
        let dark = ui.theme().is_dark();
        let button = ui
            .button(current.name())
            .icon(current.icon(dark))
            .icon_end(I::ChevronDown)
            .small()
            .outline()
            .disabled(disabled)
            .tooltip(l.t("schedule_backend"))
            .aria_label(l.t("schedule_backend"))
            .response();
        let mut next = None;
        ui.dropdown_menu(&button).children(|ui| {
            ui.menu_label(l.t("schedule_backend"));
            for agent in Agent::ALL {
                let existing = settings.routines.iter().any(|r| r.agent == agent);
                if !existing
                    && !agent.native()
                    && (settings.disabled.contains(&agent)
                        || (agent == Agent::Acp && !settings.paths.contains_key(&agent)))
                {
                    continue;
                }
                if agent.menu_item(ui, agent.name(), current, false) {
                    next = Some(agent);
                }
            }
        });
        next
    }

    fn task_default_model(&self, agent: Agent) -> String {
        self.data
            .agents
            .profiles
            .get(&agent)
            .and_then(controls::Profile::active)
            .filter(|p| !p.model.is_empty())
            .map(|p| p.model.clone())
            .or_else(|| self.data.agents.models.get(&agent).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn local_schedule_page(&mut self, agent: Agent, draft: Option<ScheduleDraft>) {
        debug_assert!(!agent.native());
        self.backend_page("schedules");
        self.agents.scheduler.backend = agent;
        if let Some(d) = draft {
            self.agents.scheduler.copy = d.copy;
            self.agents.scheduler.edit = Some((
                usize::MAX,
                Routine {
                    agent,
                    label: d.label,
                    prompt: d.prompt,
                    time: d.time,
                    model: self.task_default_model(agent),
                    binding: Some(self.current_provider_binding(agent)),
                    repeat: if d.weekdays {
                        Repeat::Weekdays
                    } else {
                        Repeat::Daily
                    },
                    ..Default::default()
                },
                d.folder.display().to_string(),
            ));
        }
    }

    pub(super) fn choose_local_schedule_backend(&mut self, ui: &mut Ui<'_>, agent: Agent) {
        let l = self.data.lang;
        let scheduler = &self.agents.scheduler;
        if let Some((idx, _, _)) = &scheduler.edit
            && let Some(task) = self.data.agents.routines.get(*idx)
            && (task.live.is_some()
                || task
                    .position(&self.data.chats)
                    .is_some_and(|i| self.data.chats[i].live.run.is_some()))
        {
            ui.toast(l.t("task_busy"));
            return;
        }
        if agent.native() {
            let draft = if let Some((i, r, path)) = &scheduler.edit {
                let folder = PathBuf::from(path.trim());
                if !matches!(r.repeat, Repeat::Daily | Repeat::Weekdays)
                    || !folder.is_absolute()
                    || !folder.is_dir()
                    || self.workspaces.temporary(&folder)
                {
                    ui.toast(l.t("schedule_transfer_limit"));
                    return;
                }
                Some(ScheduleDraft {
                    label: r.label.clone(),
                    folder,
                    prompt: r.prompt.clone(),
                    time: r.time.clone(),
                    weekdays: r.repeat == Repeat::Weekdays,
                    copy: scheduler.copy || *i != usize::MAX,
                })
            } else {
                None
            };
            self.native_schedule_page(ui, draft);
        } else {
            let model = self.task_default_model(agent);
            let binding = self.current_provider_binding(agent);
            let scheduler = &mut self.agents.scheduler;
            scheduler.confirm = None;
            scheduler.history = None;
            scheduler.backend = agent;
            if let Some((_, r, _)) = &mut scheduler.edit
                && r.agent != agent
            {
                r.agent = agent;
                r.model = model;
                r.binding = Some(binding);
                r.rebind = true;
            }
        }
    }

    fn local_binding(&self, task: &Routine) -> Result<(), &'static str> {
        let binding = task.binding.as_ref().ok_or("local_unbound")?;
        self.validate_provider_binding(task.agent, &task.folder, binding)?;
        let preset = self
            .data
            .agents
            .profiles
            .get(&task.agent)
            .and_then(controls::Profile::active);
        if let Some(entry) = preset
            && (!entry.models.is_empty() || !entry.model.is_empty())
            && !entry.models.contains(&task.model)
            && task.model != entry.model
        {
            return Err("local_model_changed");
        }
        if !task.rebind
            && !task.fresh_chat()
            && let Some(session) = &task.session
            && !self.data.hidden.contains(session)
        {
            // Never resume a session ID without its matching local conversation.
            let idx = task
                .position(&self.data.chats)
                .ok_or("local_chat_changed")?;
            let chat = &self.data.chats[idx];
            if self.provider_switch(idx, &task.model)
                || !self.chat_origin_matches(idx, binding)
                || (task.agent == Agent::Jcode
                    && !chat.provider.is_empty()
                    && preset.is_none_or(|p| p.value != chat.provider))
                || self
                    .data
                    .agents
                    .session_models
                    .get(session)
                    .is_some_and(|model| model != &task.model)
                || (task.agent == Agent::Jcode
                    && self
                        .data
                        .agents
                        .session_providers
                        .get(session)
                        .is_some_and(|route| {
                            !route.is_empty() && preset.is_none_or(|p| &p.value != route)
                        }))
            {
                return Err("local_chat_changed");
            }
        }
        Ok(())
    }

    fn plan_local_run(&self, task: &Routine) -> Result<LocalRun, MissedReason> {
        let agent = task.agent;
        if task.live.is_some()
            || self.cli_installing(agent)
            || self.rewind.busy(&task.folder)
            || self.maintenance_busy(&task.folder)
        {
            return Err(MissedReason::Busy);
        }
        if agent.native()
            || !self.agent_available(agent)
            || !task.folder.is_absolute()
            || !task.folder.is_dir()
            || self.workspaces.temporary(&task.folder)
            || task.prompt.trim().is_empty()
            || (!task.model.is_empty() && !crate::routes::valid_model_id(&task.model))
        {
            return Err(MissedReason::Setup);
        }
        self.local_binding(task)
            .map_err(|_| MissedReason::Provider)?;
        let binding = task.binding.clone().ok_or(MissedReason::Provider)?;
        // Keep the last result accessible from the task card, even when ACP
        // requires a separate chat (or the user removed the previous one).
        let session = task
            .session
            .clone()
            .filter(|s| !task.fresh_chat() && !self.data.hidden.contains(s));
        let chat = session
            .as_ref()
            .and_then(|_| task.position(&self.data.chats));
        if chat.is_some_and(|idx| self.data.chats[idx].live.run.is_some()) {
            return Err(MissedReason::Busy);
        }
        let provider = if agent == Agent::Jcode {
            self.data
                .agents
                .profiles
                .get(&agent)
                .and_then(controls::Profile::active)
                .map(|p| p.value.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        Ok(LocalRun {
            binding,
            provider,
            session,
            chat,
        })
    }

    pub(crate) fn tick_local_tasks(&mut self, wake: cpui::Waker) {
        let started = *self
            .agents
            .scheduler
            .started
            .get_or_insert_with(|| Local::now().timestamp());
        // A local run appends to the chat list or resumes in place. Both keep
        // the indices held by an open rename/delete dialog valid.
        if self.desktop.exiting || self.file.is_none() || self.local_history.is_some() {
            return;
        }
        let mut changed = false;
        for task in &mut self.data.agents.routines {
            if task.live.is_some() {
                let Some(i) = task.position(&self.data.chats) else {
                    task.live = None;
                    continue;
                };
                changed |= task.observe_turn(&self.data.chats[i]);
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
        self.run_due_tasks(Local::now(), started);
    }

    fn run_due_tasks(&mut self, now: DateTime<Local>, started: i64) {
        for i in 0..self.data.agents.routines.len() {
            let task = &self.data.agents.routines[i];
            if !task.enabled || task.next > now.timestamp() {
                continue;
            }
            let at = task.next;
            let plan = if at < started || now.timestamp().saturating_sub(at) >= 60 {
                Err(MissedReason::Late)
            } else {
                self.plan_local_run(task)
            };
            let next = if task.repeat == Repeat::Once {
                None
            } else {
                task.next_run(now)
            };
            let task = &mut self.data.agents.routines[i];
            task.enabled = next.is_some();
            task.next = next.unwrap_or_default();
            if let Err(reason) = &plan {
                // Coalesce missed intervals. Only the user can spend a model
                // request to catch up. Never replay a backlog on startup.
                task.missed = Some(Missed {
                    at,
                    reason: *reason,
                });
            }
            // Reserve the occurrence on disk before the first model request.
            if !self.save_preferences() {
                let task = &mut self.data.agents.routines[i];
                task.enabled = false;
                task.missed = Some(Missed {
                    at,
                    reason: MissedReason::Setup,
                });
                continue;
            }
            if let Ok(plan) = plan {
                self.start_local_run(i, plan, Source::Scheduled);
            }
        }
    }

    fn run_local(&mut self, i: usize) {
        let Ok(plan) = self.plan_local_run(&self.data.agents.routines[i]) else {
            self.notice = self.data.lang.t("multi_task_blocked").into();
            return;
        };
        let source = self.data.agents.routines[i]
            .missed
            .map_or(Source::Manual, |m| Source::CatchUp(m.at));
        if let Some(missed) = self.data.agents.routines[i].missed.take()
            && !self.save_preferences()
        {
            self.data.agents.routines[i].missed = Some(missed);
            return;
        }
        self.start_local_run(i, plan, source);
    }

    fn start_local_run(&mut self, i: usize, plan: LocalRun, source: Source) {
        let when = Local::now();
        let scheduled = self.data.agents.routines[i].occurrence(when.timestamp_millis(), source);
        let r = self.data.agents.routines[i].clone();
        let agent = r.agent;
        let req = Request {
            exe: self.agent_path(agent).to_owned(),
            cwd: r.folder.clone(),
            model: r.model.clone(),
            session: plan.session.clone(),
            lang: self.data.lang,
            mode: Mode::Read,
            effort: None,
            prompt: r.prompt.clone(),
            extra_dirs: vec![],
            temporary: false,
            provider: plan.provider.clone(),
        };
        let idx = plan.chat.unwrap_or_else(|| {
            self.data.chats.push(Chat {
                agent,
                cwd: r.folder,
                session: plan.session.clone(),
                title: r.label,
                live: Default::default(),
                local_pin: false,
                external: false,
                provider: plan.provider,
                stamp: 0,
                turns: vec![],
            });
            self.data.chats.len() - 1
        });
        let id = self.start_unattended_turn(idx, req, plan.binding);
        if let Some(turn) = self.data.chats[idx].turns.last_mut() {
            turn.trace.scheduled = scheduled;
        }
        let target = &mut self.data.agents.routines[i];
        target.session = plan.session;
        target.live = Some(id);
        target.last = when.timestamp();
        target.failed = false;
        if self.syncing.take().is_some() {
            self.refresh_pending = true
        }
        self.search.invalidate();
        self.save();
    }
    pub(crate) fn start_unattended_turn(
        &mut self,
        idx: usize,
        req: Request,
        binding: ProviderBinding,
    ) -> u64 {
        let agent = self.data.chats[idx].agent;
        let (prompt, model, effort) = (req.prompt.clone(), req.model.clone(), req.effort);
        let mut launch = self.agent_launch(agent, vec![]);
        launch.profile.unattended = true;
        let job = Job::start(
            req,
            launch,
            None,
            None,
            self.desktop.waker.clone(),
            None,
            self.file.clone(),
        );
        let chat = &mut self.data.chats[idx];
        chat.stamp = crate::history::now();
        chat.external = false;
        chat.live.run = Some(RunningTurn::new(job, effort));
        chat.turns.push(Turn {
            prompt,
            model,
            mode: Mode::Read,
            ..Default::default()
        });
        let id = chat.live.id;
        self.remember_chat_origin(idx, binding);
        id
    }
    fn local_source_label(&self, task: &Routine) -> String {
        let l = self.data.lang;
        let Some(binding) = &task.binding else {
            return String::new();
        };
        let model = if task.model.is_empty() {
            l.t("default_model")
        } else {
            task.model.as_str()
        };
        format!(
            "{} · {} · {}",
            l.t("local_saved_source"),
            self.provider_binding_label(binding),
            model
        )
    }

    fn rebind_local_task(&self, r: &mut Routine) {
        r.model = self.task_default_model(r.agent);
        r.binding = Some(self.binding_at(r.agent, "", &r.folder));
        r.rebind = true;
    }

    fn local_task_model_editor(&self, ui: &mut Ui<'_>, r: &mut Routine) {
        let l = self.data.lang;
        let a = r.agent;
        let warning = ui.theme().warning;
        if let Some(binding) = &r.binding {
            ui.text(format!(
                "{} · {}",
                l.t("local_saved_source"),
                self.provider_binding_label(binding)
            ))
            .text_size(13)
            .w_fill();
        }
        let binding_status = self.local_binding(r);
        if let Err(key) = binding_status {
            ui.text(l.t(key)).text_size(13).text_color(warning).w_fill();
            ui.text(l.t("local_source_help"))
                .muted()
                .text_size(12)
                .w_fill();
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let current = self.binding_at(a, "", &r.folder);
                let label = format!(
                    "{} · {}",
                    l.t("local_current_source"),
                    self.provider_binding_label(&current)
                );
                ui.text(label).w_fill().text_size(13);
                if ui.button(l.t("local_rebind")).small().outline().clicked() {
                    self.rebind_local_task(r);
                }
            });
        }
        let mut models = self
            .data
            .agents
            .profiles
            .get(&a)
            .and_then(controls::Profile::active)
            .map(controls::Entry::model_ids)
            .unwrap_or_default();
        let discovered = (a.builtin_acp() || a == Agent::Pi) && models.is_empty();
        if discovered {
            models = self.discovered_models(a, &r.folder).to_vec();
            if !models.is_empty() {
                models.insert(0, String::new());
                if !models.contains(&r.model) {
                    models.push(r.model.clone())
                }
            }
        }
        if matches!(binding_status, Ok(()) | Err("local_model_changed")) {
            if models.is_empty() {
                ui.text_input(&mut r.model)
                    .aria_label(l.t("model"))
                    .placeholder(l.t("agent_default_model"))
                    .w_fill();
            } else {
                let choices = models
                    .iter()
                    .map(|s| {
                        (
                            s.as_str(),
                            if s.is_empty() {
                                l.t("auto")
                            } else {
                                s.as_str()
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                let mut selected = r.model.as_str();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(l.t("model")).text_size(13);
                    ui.select(&mut selected, &choices)
                        .aria_label(l.t("model"))
                        .w_fill();
                });
                if selected != r.model {
                    r.model = selected.to_string();
                }
            }
        }
    }

    pub(super) fn routines_ui(&mut self, ui: &mut Ui<'_>, a: Agent) {
        if let Some(i) = self.agents.scheduler.history {
            if self
                .data
                .agents
                .routines
                .get(i)
                .is_some_and(|r| r.agent == a)
            {
                self.routine_history(ui, i);
                return;
            }
            self.agents.scheduler.history = None;
        }
        let l = self.data.lang;
        ui.text(l.t("multi_local_help"))
            .w_fill()
            .muted()
            .text_size(13);
        if a == Agent::Muse {
            ui.text(l.t("muse_task")).w_fill().text_size(13);
        } else if a == Agent::Pi {
            ui.text(l.t("pi_read")).w_fill().text_size(13);
        } else if a == Agent::Jcode {
            ui.text(l.t("jc_read")).w_fill().text_size(13);
        } else if a.builtin_acp() {
            ui.text(l.t("backend_plan_task"))
                .text_size(13)
                .muted()
                .w_fill();
        } else if a == Agent::Acp {
            ui.text(l.t("agent_managed_hint")).w_fill().text_size(13);
            ui.text(l.t("local_acp_scope"))
                .w_fill()
                .text_size(13)
                .muted();
        }
        if !self.agent_available(a) {
            ui.text(l.t("agent_unavailable")).w_fill().text_size(13);
        }
        if let Some((idx, mut r, mut path)) = self
            .agents
            .scheduler
            .edit
            .take()
            .filter(|(_, r, _)| r.agent == a)
        {
            let changed_backend = self
                .data
                .agents
                .routines
                .get(idx)
                .is_some_and(|old| old.agent != a);
            let copy = self.agents.scheduler.copy;
            if copy || changed_backend {
                let warning = ui.theme().warning;
                ui.text(l.t(if copy {
                    "schedule_copy"
                } else {
                    "schedule_rebind"
                }))
                .text_size(13)
                .w_fill()
                .text_color(warning);
            }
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
            if a.builtin_acp()
                && Path::new(path.trim()).is_absolute()
                && (idx == usize::MAX || changed_backend || Path::new(path.trim()) != r.folder)
            {
                if r.folder != Path::new(path.trim()) && idx != usize::MAX {
                    r.rebind = true;
                }
                r.folder = PathBuf::from(path.trim());
                r.binding = Some(self.binding_at(a, "", &r.folder));
            }
            let old_model = r.model.clone();
            self.local_task_model_editor(ui, &mut r);
            if r.model != old_model && r.session.is_some() {
                r.rebind = true;
            }
            if let Some(current) = self.data.agents.routines.get(idx)
                && !changed_backend
                && (r.rebind
                    || current.model != r.model
                    || current.folder != Path::new(path.trim()))
            {
                ui.text(l.t("local_new_chat")).text_size(13).w_fill();
            }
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
                let pending_once = !r.enabled && r.repeat == Repeat::Once && r.missed.is_some();
                ui.switch(&mut r.enabled, l.t("multi_enabled"))
                    .disabled(copy || pending_once);
            });
            let available = self.agent_available(a) && self.local_binding(&r).is_ok();
            let mut save = false;
            let mut cancel = false;
            ui.row().gap(8).children(|ui| {
                save = ui
                    .button(l.t("save"))
                    .primary()
                    .disabled(!available)
                    .clicked();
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
                    && (r.model.is_empty() || crate::routes::valid_model_id(&r.model))
                {
                    if let Some(current) = self.data.agents.routines.get(idx) {
                        if current.live.is_some()
                            || current
                                .position(&self.data.chats)
                                .is_some_and(|i| self.data.chats[i].live.run.is_some())
                        {
                            ui.toast(l.t("multi_task_blocked"));
                            self.agents.scheduler.edit = Some((idx, r, path));
                            return;
                        }
                        r.bind(current, &folder);
                    }
                    if copy {
                        r.enabled = false;
                    }
                    r.rebind = false;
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
            let model = self.task_default_model(a);
            self.agents.scheduler.copy = false;
            self.agents.scheduler.edit = Some((
                usize::MAX,
                Routine {
                    agent: a,
                    binding: Some(self.current_provider_binding(a)),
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
        let available = self.agent_available(a);
        for i in 0..self.data.agents.routines.len() {
            let r = &self.data.agents.routines[i];
            if r.agent != a {
                continue;
            }
            let source = self.local_source_label(r);
            let binding_error = self.local_binding(r).err();
            let blocked = !available || binding_error.is_some();
            let r = &mut self.data.agents.routines[i];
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
                            ui.image(a.icon(theme.is_dark())).size(16, 16).alt(a.name());
                            ui.text(&r.label).font_semibold().w_fill().truncate();
                            if busy {
                                ui.spinner().size(14);
                            }
                            if crate::icon(ui, I::History, l.t("task_runs")) {
                                self.agents.scheduler.history = Some(i);
                                self.agents.scheduler.confirm = None;
                            }
                            let cannot_enable = !r.enabled
                                && (blocked || (r.repeat == Repeat::Once && r.missed.is_some()));
                            if ui
                                .switch(&mut r.enabled, "")
                                .disabled(cannot_enable)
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
                        if !source.is_empty() {
                            ui.text(source).text_size(12).muted().w_fill();
                        }
                        if let Some(key) = binding_error {
                            ui.text(l.t(key))
                                .text_size(13)
                                .text_color(theme.warning)
                                .w_fill();
                        }
                        if r.fresh_chat() {
                            ui.text(l.t("local_acp_fresh"))
                                .text_size(12)
                                .muted()
                                .w_fill();
                        }
                        ui.text(crate::short(&r.prompt, 160)).w_fill();
                        if let Some(missed) = r.missed {
                            ui.text(format!(
                                "{}  {}  ·  {}",
                                l.t("task_owed"),
                                fmt(missed.at),
                                l.t(missed.reason.message())
                            ))
                            .text_color(theme.warning)
                            .text_size(13)
                            .w_fill();
                        }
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
                            let owed = r.missed.is_some();
                            if ui
                                .button(l.t(if owed { "task_catch_up" } else { "multi_run" }))
                                .small()
                                .disabled(busy || blocked)
                                .tooltip(l.t(if owed {
                                    "task_catch_hint"
                                } else {
                                    "task_run_hint"
                                }))
                                .clicked()
                            {
                                run = Some(i)
                            }
                            if owed
                                && ui
                                    .button(l.t("task_skip_slot"))
                                    .small()
                                    .ghost()
                                    .tooltip(l.t("task_skip_hint"))
                                    .clicked()
                            {
                                r.missed = None;
                                update = true;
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
mod tests;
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
        binding: Some(app.current_provider_binding(agent)),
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
    assert_eq!(
        app.data.agents.routines[0].missed.unwrap().reason,
        MissedReason::Late
    );
}

#[test]
fn switching_backend_rotates_the_task_session_and_keeps_history() {
    let folder = std::env::current_dir().unwrap();
    let previous = Routine {
        folder: folder.clone(),
        agent: Agent::Claude,
        session: Some(Agent::Claude.key("task-0")),
        last: 99,
        failed: true,
        time: "09:00".into(),
        prompt: "daily summary".into(),
        ..Default::default()
    };
    let mut draft = previous.clone();
    draft.bind(&previous, &folder);
    assert_eq!(draft.session, previous.session);
    draft.agent = Agent::Codex;
    draft.bind(&previous, &folder);
    assert!(draft.session.is_none() && draft.live.is_none());
    assert_eq!(draft.last, 0);
    assert!(!draft.failed);
    assert_eq!(draft.time, previous.time);
    assert_eq!(draft.prompt, previous.prompt);
    assert!(previous.session.is_some());
}
