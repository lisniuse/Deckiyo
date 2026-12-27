//! Per-backend update policies and one shared installer. Only explicit consent
//! to a particular program and distribution enables unattended installation.
mod launcher;
mod source;
#[cfg(test)]
mod tests;
use super::*;
use crate::{I, Ui, preferences::field};
use cpui::Waker;
use semver::Version;
pub(super) use source::stable;
use std::{
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Policy {
    path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    install: Option<Grant>,
}
impl Policy {
    fn automatic(&self) -> Option<&Grant> {
        self.install.as_ref().filter(|g| g.pinned())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Grant {
    agent: Agent,
    path: PathBuf,
    root: PathBuf,
    source: String,
    major: u64,
}

#[derive(Clone, Eq, PartialEq)]
struct RequestUpdate {
    grant: Grant,
    local: Version,
    target: Version,
}

pub(super) fn compare(a: Agent, local: &Version, target: &Version) -> std::cmp::Ordering {
    if a == Agent::Muse {
        muse::compare(local, target)
    } else {
        local.cmp_precedence(target)
    }
}
fn allowed(a: Agent, local: &Version, target: &Version) -> bool {
    if a == Agent::Muse {
        return local.major == target.major
            && muse::build(&local.to_string()).is_some()
            && muse::build(&target.to_string()).is_some()
            && compare(a, local, target).is_lt();
    }
    target > local
        && local.major == target.major
        && local.pre.is_empty()
        && target.pre.is_empty()
        && local.build.is_empty()
        && target.build.is_empty()
}

// A tray update and background history/model workers can otherwise both
// observe "idle" before either has spawned its CLI. Exclude aliases as well.
static BUSY: Mutex<Vec<(Agent, PathBuf, bool)>> = Mutex::new(Vec::new());
pub(super) struct Lease(Agent, PathBuf);
impl Lease {
    pub(super) fn using(a: Agent, path: &Path) -> Option<Self> {
        Self::claim(a, path, false)
    }
    fn claim(a: Agent, path: &Path, exclusive: bool) -> Option<Self> {
        let key = path.canonicalize().unwrap_or_else(|_| path.into());
        let mut state = BUSY.lock().ok()?;
        if state
            .iter()
            .any(|(owner, exe, active)| (*owner == a || exe == &key) && (*active || exclusive))
        {
            return None;
        }
        state.push((a, key.clone(), exclusive));
        Some(Self(a, key))
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut state) = BUSY.lock()
            && let Some(pos) = state
                .iter()
                .position(|(a, path, _)| *a == self.0 && *path == self.1)
        {
            state.swap_remove(pos);
        }
    }
}

enum Confirmation {
    Auto(Grant),
    Install(RequestUpdate),
}

#[derive(Default)]
struct Slot {
    release: releases::Releases,
    origin: Option<(PathBuf, source::Origin)>,
    next: Option<Instant>,
    confirmation: Option<Confirmation>,
    pending: Option<RequestUpdate>,
    automatic: bool,
    note: Option<&'static str>,
}
impl Slot {
    fn reset(&mut self) {
        self.confirmation = None;
        self.note = None;
        self.pending = None;
        self.origin = None;
        self.automatic = false;
    }
    fn refresh(&mut self, a: Agent, path: &Path) {
        if self.origin.as_ref().is_some_and(|(old, _)| old != path) {
            *self = Self::default();
        }
        self.release.poll(a, path);
    }
    fn bind(&mut self, a: Agent, path: &Path) -> Option<Grant> {
        if self.origin.is_none() {
            self.origin = Some((path.into(), source::detect(a, path)));
        }
        if self.release.checking() {
            return None;
        }
        self.origin
            .as_ref()?
            .1
            .grant(a, path, self.release.versions()?.0)
    }
    fn update(&self, grant: &Grant) -> Option<RequestUpdate> {
        let (local, target) = self.release.versions()?;
        allowed(grant.agent, local, target).then(|| RequestUpdate {
            grant: grant.clone(),
            local: local.clone(),
            target: target.clone(),
        })
    }
}

struct Job {
    agent: Agent,
    rx: Receiver<Result<Version, &'static str>>,
    task: Option<thread::JoinHandle<()>>,
}
impl Drop for Job {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}
#[derive(Default)]
pub(super) struct Service {
    slots: BTreeMap<Agent, Slot>,
    job: Option<Job>,
    wake: Option<Instant>,
    retry: Option<Instant>,
}

impl Deck {
    pub(crate) fn cli_installing(&self, a: Agent) -> bool {
        self.agents
            .cli_updates
            .job
            .as_ref()
            .is_some_and(|job| job.agent == a)
    }
    pub(crate) fn cli_updating(&self) -> bool {
        self.agents.cli_updates.job.is_some()
    }
    pub(super) fn clear_cli_release(&mut self, a: Agent) {
        self.agents.cli_updates.slots.remove(&a);
    }
    fn cli_policy(&mut self, a: Agent, value: Option<Policy>) -> bool {
        let old = self.data.agents.cli_updates.remove(&a);
        if let Some(v) = value {
            self.data.agents.cli_updates.insert(a, v);
        }
        if self.save_preferences() {
            return true;
        }
        self.data.agents.cli_updates.remove(&a);
        if let Some(old) = old {
            self.data.agents.cli_updates.insert(a, old);
        }
        false
    }

    pub(crate) fn cli_update_panel(&mut self, ui: &mut Ui<'_>, a: Agent) {
        if a == Agent::Acp {
            return;
        }
        let path = self.agent_path(a).to_owned();
        let mut slot = self.agents.cli_updates.slots.remove(&a).unwrap_or_default();
        let l = self.data.lang;
        let installing = self.cli_installing(a);
        slot.refresh(a, &path);
        if installing {
            ui.row()
                .w_fill()
                .items_center()
                .gap(8)
                .py(8)
                .children(|ui| {
                    ui.spinner().size(16);
                    ui.text(l.t("cli_installing")).w_fill().text_size(13);
                });
        } else if !a.native() && slot.release.draw(ui, a, &path, l) {
            slot.reset();
            slot.next = Some(Instant::now() + DAY);
        }
        if !installing && a.valid_path(&path) {
            let grant = slot.bind(a, &path);
            let update = grant.as_ref().and_then(|g| slot.update(g));
            let policy = self.data.agents.cli_updates.get(&a).cloned();
            let mut check = policy.as_ref().is_some_and(|p| p.path == path);
            let approved = policy
                .as_ref()
                .filter(|p| p.path == path)
                .and_then(Policy::automatic);
            let automatic = approved.is_some() && approved == grant.as_ref();
            let pinned = grant.as_ref().is_some_and(Grant::pinned);
            let mut source = slot
                .origin
                .as_ref()
                .map_or("cli_managed_custom", |(_, s)| s.label());
            if grant.is_none()
                && slot.release.versions().is_some()
                && matches!(source, "cli_via_npm" | "cli_via_vendor")
            {
                source = "cli_managed_custom";
            }
            field(ui, l.t("cli_daily"), l.t(source), |ui| {
                if ui
                    .switch(&mut check, "")
                    .aria_label(l.t("cli_daily"))
                    .changed()
                    && self.cli_policy(
                        a,
                        check.then(|| Policy {
                            path: path.clone(),
                            ..Default::default()
                        }),
                    )
                {
                    slot.reset();
                    slot.next = None;
                    ui.request_repaint();
                }
            });
            if check && !a.native() && (pinned || approved.is_some()) {
                let mut enabled = approved.is_some();
                field(
                    ui,
                    l.t("cli_auto_install"),
                    l.t(if approved.is_some() && !automatic {
                        "cli_changed"
                    } else {
                        "cli_auto_hint"
                    }),
                    |ui| {
                        if ui
                            .switch(&mut enabled, "")
                            .aria_label(l.t("cli_auto_install"))
                            .changed()
                        {
                            if enabled {
                                slot.confirmation =
                                    grant.clone().filter(Grant::pinned).map(Confirmation::Auto);
                            } else if self.cli_policy(
                                a,
                                Some(Policy {
                                    path: path.clone(),
                                    ..Default::default()
                                }),
                            ) {
                                slot.reset();
                            }
                            ui.request_repaint();
                        }
                    },
                );
            }
            if grant.is_some() && !pinned {
                ui.text(l.t("cli_manual_only"))
                    .text_size(12)
                    .w_fill()
                    .muted();
            }
            if let Some(note) = slot.note {
                ui.text(l.t(note)).text_size(12).w_fill().muted();
            }
            if slot.pending.is_some() {
                ui.row().w_fill().items_center().gap(6).children(|ui| {
                    ui.text(l.t("cli_wait_idle")).muted().text_size(12).w_fill();
                    if ui.button(l.t("cancel")).small().ghost().clicked() {
                        slot.pending = None;
                        slot.automatic = false;
                    }
                });
            } else if let Some(request) = &update
                && slot.confirmation.is_none()
            {
                if ui
                    .button(if pinned {
                        format!("{}  v{}", l.t("cli_install"), request.target)
                    } else {
                        l.t("cli_vendor_update").to_owned()
                    })
                    .icon(I::Download)
                    .small()
                    .outline()
                    .clicked()
                {
                    slot.confirmation = Some(Confirmation::Install(request.clone()));
                }
            } else if slot
                .release
                .versions()
                .is_some_and(|(v, t)| t.major > v.major)
            {
                ui.text(l.t("cli_major")).muted().w_fill().text_size(12);
            }
            if let Some(confirmation) = slot.confirmation.take() {
                let auto = matches!(confirmation, Confirmation::Auto(_));
                let mut keep = true;
                ui.column().w_fill().gap(6).py(8).children(|ui| {
                    let caption = if auto {
                        l.t("cli_auto_confirm").replace("{agent}", a.name())
                    } else {
                        l.t(if pinned {
                            "cli_install_confirm"
                        } else {
                            "cli_vendor_caption"
                        })
                        .replace("{agent}", a.name())
                        .replace(
                            "{version}",
                            &update
                                .as_ref()
                                .map(|r| r.target.to_string())
                                .unwrap_or_default(),
                        )
                    };
                    ui.text(caption).text_size(13).font_medium().w_fill();
                    ui.text(path.display().to_string())
                        .w_fill()
                        .muted()
                        .text_size(12)
                        .selectable();
                    ui.text(l.t(if a == Agent::Muse {
                        "cli_muse_confirm"
                    } else if source == "cli_via_npm" {
                        "cli_npm_confirm"
                    } else if pinned {
                        "cli_opencode_confirm"
                    } else {
                        "cli_native_confirm"
                    }))
                    .w_fill()
                    .text_size(12);
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        if ui.button(l.t("cli_confirm")).primary().small().clicked() {
                            match &confirmation {
                                Confirmation::Auto(g)
                                    if check && pinned && Some(g) == grant.as_ref() =>
                                {
                                    if self.cli_policy(
                                        a,
                                        Some(Policy {
                                            path: path.clone(),
                                            install: Some(g.clone()),
                                        }),
                                    ) {
                                        slot.automatic = true;
                                        slot.pending = update.clone();
                                    }
                                }
                                Confirmation::Install(r) if Some(r) == update.as_ref() => {
                                    slot.pending = update.clone();
                                    slot.automatic = false;
                                }
                                _ => {
                                    slot.note = Some("cli_changed");
                                }
                            }
                            keep = false;
                            ui.request_repaint();
                        }
                        if ui.button(l.t("cancel")).small().ghost().clicked() {
                            keep = false;
                        }
                    });
                });
                if keep {
                    slot.confirmation = Some(confirmation);
                }
            }
        }
        self.agents.cli_updates.slots.insert(a, slot);
    }

    fn finish_cli_update(&mut self, wake: Waker) {
        let Some(job) = self.agents.cli_updates.job.as_ref() else {
            return;
        };
        let a = job.agent;
        let result = match job.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("cli_install_failed"),
        };
        self.agents.cli_updates.job = None;
        let label = match result {
            Ok(_) => {
                if !self.desktop.exiting {
                    self.agents.detect();
                    self.agents.picker = Default::default();
                }
                "cli_installed"
            }
            Err(reason) => reason,
        };
        let path = self.agent_path(a).to_owned();
        let slot = self.agents.cli_updates.slots.entry(a).or_default();
        slot.reset();
        slot.note = Some(label);
        slot.next = Some(Instant::now() + DAY);
        self.notice = format!("{} · {}", a.name(), self.data.lang.t(label));
        if result.is_ok() && !self.desktop.exiting {
            slot.release.check(wake, a, &path);
        }
    }

    pub(crate) fn tick_cli_updates(&mut self, wake: Waker) {
        // A hidden window does not render the update settings panel.
        self.updates.collect();
        self.finish_cli_update(wake.clone());
        if self.desktop.exiting || self.file.is_none() || self.cli_updating() {
            return;
        }
        let now = Instant::now();
        if self.data.agents.cli_updates.is_empty()
            && self
                .agents
                .cli_updates
                .slots
                .values()
                .all(|s| s.pending.is_none())
        {
            return;
        }
        let mut next = now + DAY;
        let mut waiting = false;
        for a in Agent::ALL {
            if a == Agent::Acp {
                continue;
            }
            let policy = self.data.agents.cli_updates.get(&a);
            if policy.is_none()
                && self
                    .agents
                    .cli_updates
                    .slots
                    .get(&a)
                    .is_none_or(|s| s.pending.is_none())
            {
                continue;
            }
            let path = self.agent_path(a).to_owned();
            let disabled = self.data.agents.disabled.contains(&a);
            let slot = self.agents.cli_updates.slots.entry(a).or_default();
            slot.refresh(a, &path);
            if disabled {
                slot.reset();
                continue;
            }
            if policy.is_some_and(|p| p.path != path) {
                slot.reset();
                slot.note = Some("cli_changed");
                continue;
            }
            if policy.is_some()
                && slot.next.is_none_or(|due| now >= due)
                && !slot.release.checking()
                && slot.pending.is_none()
            {
                slot.next = Some(now + DAY);
                slot.reset();
                if a.valid_path(&path) {
                    if a.native() {
                        if !matches!(self.updates, crate::updates::Updates::Checking(_)) {
                            slot.automatic = true;
                            self.updates.start(path.clone(), wake.clone());
                        }
                    } else {
                        slot.automatic = true;
                        slot.release.check(wake.clone(), a, &path);
                    }
                }
            }
            if let Some(due) = slot.next {
                next = next.min(due);
            }
            if a.native() {
                if slot.automatic && !matches!(self.updates, crate::updates::Updates::Checking(_)) {
                    slot.automatic = false;
                    if self.notice.is_empty()
                        && let crate::updates::Updates::Available(target) = &self.updates
                        && let Ok(local) = Version::parse(self.version.trim_start_matches('v'))
                        && compare(a, &local, target).is_lt()
                    {
                        self.notice = format!(
                            "{} · {} v{target}",
                            a.name(),
                            self.data.lang.t("update_available")
                        );
                    }
                }
                continue;
            }
            if slot.release.checking() {
                continue;
            }
            if slot.automatic && slot.pending.is_none() {
                slot.automatic = false;
                if self.notice.is_empty()
                    && let Some((local, target)) = slot.release.versions()
                    && compare(a, local, target).is_lt()
                    && policy.is_some_and(|p| p.automatic().is_none())
                {
                    self.notice = format!(
                        "{} · {} v{target}",
                        a.name(),
                        self.data.lang.t("update_available")
                    );
                }
                if let Some(grant) = policy.and_then(Policy::automatic) {
                    if slot.bind(a, &path).as_ref() == Some(grant) {
                        slot.pending = slot.update(grant);
                        slot.automatic = slot.pending.is_some();
                    } else if slot.release.versions().is_some() {
                        slot.note = Some("cli_changed");
                    }
                }
            }
            let Some(request) = slot.pending.as_ref() else {
                continue;
            };
            if slot.automatic && policy.and_then(Policy::automatic) != Some(&request.grant)
                || request.grant.path != path
            {
                slot.reset();
                continue;
            }
            if self
                .data
                .chats
                .iter()
                .any(|c| c.agent == a && c.live.run.is_some())
                || self.rewind.applying()
                || self.studio.working()
                || self.syncing.is_some()
                || self.details.is_some()
            {
                waiting = true;
                continue;
            }
            let Some(lock) = Lease::claim(a, &path, true) else {
                waiting = true;
                continue;
            };
            let request = slot.pending.take().unwrap();
            let automatic = std::mem::take(&mut slot.automatic);
            let (tx, rx) = mpsc::channel();
            let task = thread::spawn(move || {
                let result = source::install(a, &request, automatic);
                drop(lock);
                let _ = tx.send(result);
                wake.wake();
            });
            self.agents.cli_updates.job = Some(Job {
                agent: a,
                rx,
                task: Some(task),
            });
            return;
        }
        let service = &mut self.agents.cli_updates;
        if waiting && service.retry.is_none_or(|due| due <= now) {
            service.retry = Some(now + Duration::from_secs(5));
            let timer = wake.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(5));
                timer.wake();
            });
        }
        if service.wake.is_none_or(|due| due <= now || next < due) && next > now {
            service.wake = Some(next);
            thread::spawn(move || {
                thread::sleep(next.saturating_duration_since(Instant::now()));
                wake.wake();
            });
        }
    }
}
