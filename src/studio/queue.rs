use super::*;
use crate::effort::Effort;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Options {
    model: String,
    mode: Mode,
    effort: Option<Effort>,
    provider: ProviderBinding,
    #[serde(default)]
    native_route: String,
}
pub(crate) struct Queued {
    pub text: String,
    pub files: Vec<Attachment>,
    opts: Options,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Journal(Vec<Record>);
#[derive(Serialize, Deserialize)]
struct Record {
    agent: Agent,
    cwd: PathBuf,
    key: Option<String>,
    draft: Draft,
    items: Vec<(Options, Draft)>,
    uncertain: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Draft {
    text: String,
    files: Vec<Sent>,
}
impl Draft {
    fn from(a: &Deck, text: &str, files: &[Attachment]) -> std::io::Result<Self> {
        let mut result = Self {
            text: text.into(),
            files: vec![],
        };
        for file in files {
            result.files.push(file.sent(&a.uploads, true)?);
        }
        Ok(result)
    }
    fn load(&self, a: &mut Deck) -> (String, Vec<Attachment>) {
        let files = self
            .files
            .iter()
            .filter_map(|s| s.recall(&mut a.uploads, a.data.lang))
            .collect::<Vec<_>>();
        if files.len() != self.files.len() {
            a.notice = a.data.lang.t("rewind_missing_attachment").into();
        }
        (self.text.clone(), files)
    }
}
fn identity(c: &Chat) -> String {
    c.session.clone().unwrap_or_else(|| {
        format!(
            "local-{}-{}",
            c.stamp,
            history::fingerprint(c.turns.first().map_or("", |t| &t.prompt))
        )
    })
}
impl Deck {
    pub(crate) fn drafts_changed(&mut self) {
        self.studio.dirty = Some(Instant::now());
    }
    pub(crate) fn load_drafts(&mut self) {
        let Some(dir) = &self.file else { return };
        match state::read(dir.join("drafts.json")) {
            Ok(j) => self.studio.saved = j,
            Err(_) => {
                self.notice = self.data.lang.t("bad_load").into();
                self.studio.drafts_ready = false;
                return;
            }
        }
        self.studio.drafts_ready = true;
        self.restore_inputs();
    }
    pub(crate) fn restore_inputs(&mut self) {
        self.attach_saved(true);
    }
    pub(crate) fn attach_saved(&mut self, include_new: bool) {
        if !self.studio.drafts_ready {
            return;
        }
        let journal = std::mem::take(&mut self.studio.saved);
        for rec in &journal.0 {
            if self.workspaces.temporary(&rec.cwd) {
                continue;
            }
            if let Some(key) = &rec.key {
                let Some(i) =
                    self.data.chats.iter().position(|c| {
                        c.agent == rec.agent && c.cwd == rec.cwd && identity(c) == *key
                    })
                else {
                    continue;
                };
                if self.data.chats[i].live.flow.started {
                    continue;
                }
                let draft = rec.draft.load(self);
                let items = rec
                    .items
                    .iter()
                    .map(|(opts, d)| {
                        let (text, files) = d.load(self);
                        Queued {
                            text,
                            files,
                            opts: opts.clone(),
                        }
                    })
                    .collect::<Vec<_>>();
                let live = &mut self.data.chats[i].live;
                live.flow.started = true;
                live.flow.failed = rec.uncertain.clone();
                live.flow.paused = !items.is_empty();
                live.flow.queue = items;
                if self.selected == Some(i) {
                    if self.draft.is_empty() && self.files.is_empty() {
                        (self.draft, self.files) = draft;
                    }
                } else {
                    (live.draft, live.files) = draft;
                }
            } else if include_new {
                let key = (rec.agent, rec.cwd.clone());
                if self.new_drafts.contains_key(&key) {
                    continue;
                }
                let draft = rec.draft.load(self);
                if !self.layout.restoring_split()
                    && self.selected.is_none()
                    && self.agent() == rec.agent
                    && self.data.cwd == rec.cwd
                {
                    if self.draft.is_empty() && self.files.is_empty() {
                        (self.draft, self.files) = draft;
                    }
                } else {
                    self.new_drafts.insert(key, draft);
                }
            }
        }
        self.studio.saved = journal;
    }
    pub(crate) fn flush_drafts(&mut self) {
        if !self.studio.drafts_ready || self.file.is_none() {
            return;
        }
        if self.local_history.is_some() {
            self.drafts_changed();
            return;
        }
        self.studio.dirty = None;
        let mut next = Journal::default();
        let result = (|| -> std::io::Result<()> {
            for (i, c) in self.data.chats.iter().enumerate() {
                if self.workspaces.temporary(&c.cwd) {
                    continue;
                }
                let (text, files) = if Some(i) == self.selected {
                    (&self.draft, &self.files)
                } else {
                    (&c.live.draft, &c.live.files)
                };
                let flow = &c.live.flow;
                let uncertain = flow.inject.clone().or_else(|| flow.failed.clone());
                if text.is_empty()
                    && files.is_empty()
                    && flow.queue.is_empty()
                    && uncertain.is_none()
                {
                    continue;
                }
                let items = flow
                    .queue
                    .iter()
                    .map(|q| Ok((q.opts.clone(), Draft::from(self, &q.text, &q.files)?)))
                    .collect::<std::io::Result<_>>()?;
                next.0.push(Record {
                    agent: c.agent,
                    cwd: c.cwd.clone(),
                    key: Some(identity(c)),
                    draft: Draft::from(self, text, files)?,
                    items,
                    uncertain,
                });
            }
            let mut push =
                |agent, cwd: &Path, text: &str, files: &[Attachment]| -> std::io::Result<()> {
                    if !(self.workspaces.temporary(cwd) || text.is_empty() && files.is_empty()) {
                        next.0.push(Record {
                            agent,
                            cwd: cwd.into(),
                            key: None,
                            draft: Draft::from(self, text, files)?,
                            items: vec![],
                            uncertain: None,
                        });
                    }
                    Ok(())
                };
            if self.selected.is_none() {
                push(self.agent(), &self.data.cwd, &self.draft, &self.files)?;
            }
            for ((agent, cwd), (text, files)) in &self.new_drafts {
                push(*agent, cwd, text, files)?;
            }
            let dest = self.file.as_ref().unwrap().join("drafts.json");
            if dest.exists() || !next.0.is_empty() {
                state::write(dest, &next)?;
            }
            Ok(())
        })();
        let retired = if result.is_ok() {
            std::mem::replace(&mut self.studio.saved, next)
        } else {
            self.notice = self.data.lang.t("save_fail").into();
            next
        };
        for rec in retired.0 {
            for file in rec
                .draft
                .files
                .into_iter()
                .chain(rec.items.into_iter().flat_map(|(_, d)| d.files))
            {
                file.forget(&self.uploads);
            }
        }
    }
    pub(crate) fn enqueue(&mut self, steer: bool) {
        let Some(i) = self.selected else { return };
        let l = self.data.lang;
        if self.draft.trim().is_empty() && self.files.is_empty() {
            if steer {
                self.steer_first(i);
            }
            return;
        }
        if steer {
            if self.files.is_empty() && self.try_steer(i, self.draft.clone()) {
                self.draft.clear();
                self.flush_drafts();
            } else {
                self.notice = l.t("desk_inject_hint").into();
            }
            return;
        }
        let agent = self.agent();
        let opts = Options {
            model: self.data.model.clone(),
            native_route: if agent.native() {
                self.routes.active.clone()
            } else {
                String::new()
            },
            effort: self.effort,
            mode: self.mode(),
            provider: self.provider_for_request(
                agent,
                if agent == Agent::Jcode {
                    &self.data.chats[i].provider
                } else {
                    ""
                },
            ),
        };
        let (text, files) = self.take_draft();
        let flow = &mut self.data.chats[i].live.flow;
        let item = Queued { text, files, opts };
        if let Some(pos) = flow.queue_edit.take() {
            flow.queue.insert(pos.min(flow.queue.len()), item);
        } else {
            flow.queue.push(item);
        }
        if self.data.chats[i].live.run.is_none() {
            self.data.chats[i].live.flow.paused = true;
        }
        self.focus = true;
        self.flush_drafts();
    }
    fn try_steer(&mut self, i: usize, text: String) -> bool {
        let live = &mut self.data.chats[i].live;
        if !live.flow.ready
            || live.flow.failed.is_some()
            || live.flow.inject.is_some()
            || text.trim().is_empty()
        {
            return false;
        }
        if let Some(run) = &live.run
            && !run.job.stopping()
            && run.questions.is_empty()
            && !run.compacting
            && run
                .job
                .replies
                .send(crate::questions::Reply::Steer(text.clone()))
                .is_ok()
        {
            live.flow.inject = Some(text);
            return true;
        }
        false
    }
    fn steer_first(&mut self, i: usize) {
        let Some(q) = self.data.chats[i].live.flow.queue.first() else {
            return;
        };
        if q.files.is_empty() && self.try_steer(i, q.text.clone()) {
            self.data.chats[i].live.flow.queue.remove(0);
            self.flush_drafts();
        } else {
            self.notice = self.data.lang.t("desk_inject_hint").into();
        }
    }
    pub(crate) fn advance_queue(&mut self) {
        if self.desktop.exiting
            || self.agents.pending_origin.is_some()
            || self.history_action.is_some()
            || self.rewind.applying()
            || self.studio.worker.as_ref().is_some_and(|w| w.mutating)
        {
            return;
        }
        let Some(i) = self.data.chats.iter().position(|c| {
            c.live.flow.armed
                && !c.live.flow.paused
                && c.live.run.is_none()
                && !c.live.flow.queue.is_empty()
        }) else {
            return;
        };
        let c = &self.data.chats[i];
        if self.maintenance_busy(&c.cwd) {
            return;
        }
        let item = &c.live.flow.queue[0];
        let route = if c.agent == Agent::Jcode {
            &c.provider
        } else {
            ""
        };
        if (c.agent.native() && item.opts.native_route != self.routes.active)
            || c.live.flow.failed.is_some()
            || c.live.next_model.is_some()
            || c.live.flow.queue_edit.is_some()
            || self.provider_switch(i, &item.opts.model)
            || self.binding_at(c.agent, route, &c.cwd) != item.opts.provider
            || (!c.agent.native() && !self.chat_origin_matches(i, &item.opts.provider))
            || item.files.iter().any(|f| !f.source().is_file())
        {
            self.data.chats[i].live.flow.paused = true;
            self.notice = self.data.lang.t("desk_check").into();
            return;
        }
        // Bind the send to the queued chat even when the user is elsewhere.
        // Restore the foreground editor and its mode without crossing drafts.
        let old = self.selected.replace(i);
        let draft = self.take_draft();
        let previous = (
            self.data.cwd.clone(),
            self.data.model.clone(),
            self.effort,
            self.mode_override,
            self.agents.draft,
            self.focus,
            self.end,
        );
        let chat = &mut self.data.chats[i];
        let q = chat.live.flow.queue.remove(0);
        chat.live.flow.armed = false;
        self.data.cwd = chat.cwd.clone();
        self.draft = q.text.clone();
        self.files = q.files.clone();
        self.data.model = q.opts.model.clone();
        self.effort = q.opts.effort;
        self.mode_override = Some(q.opts.mode);
        let live = chat.live.id;
        self.send();
        let sent = self.data.chats[0].live.id == live && self.data.chats[0].live.run.is_some();
        if sent {
            let sent = self.data.chats.remove(0);
            self.data.chats.insert(i, sent);
        } else {
            let flow = &mut self.data.chats[i].live.flow;
            flow.queue.insert(0, q);
            flow.paused = true;
            self.agents.pending_origin = None;
            self.agents.show_origin = false;
        }
        self.selected = old;
        (self.draft, self.files) = draft;
        (
            self.data.cwd,
            self.data.model,
            self.effort,
            self.mode_override,
            self.agents.draft,
            self.focus,
            self.end,
        ) = previous;
        if sent && old == Some(i) {
            self.end = true;
        }
        self.flush_drafts();
        self.save_preferences();
    }
    pub(super) fn queue_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let Some(i) = self.selected else {
            ui.text(l.t("desk_choose")).muted();
            return;
        };
        let agent = self.data.chats[i].agent;
        let flow = &mut self.data.chats[i].live.flow;
        if flow.queue_edit.is_some() && ui.button(l.t("desk_stop_edit")).ghost().clicked() {
            flow.queue_edit = None;
        }
        if let Some(failed) = &flow.failed {
            let body = failed.clone();
            let color = ui.theme().danger;
            ui.text(l.t("desk_unconfirmed")).text_color(color).w_fill();
            ui.text(&body).w_fill().selectable();
            ui.row().gap(6).children(|ui| {
                if ui.button(l.t("rewind_edit")).outline().clicked() {
                    flow.failed = None;
                    self.studio.dirty = Some(Instant::now());
                    self.draft = format!("{body}\n\n{}", self.draft);
                    ui.close_dialog(ID);
                }
                if ui.button(l.t("delete")).ghost().clicked() {
                    flow.failed = None;
                    self.studio.dirty = Some(Instant::now());
                }
            });
        }
        if flow.queue.is_empty() {
            ui.text(l.t("desk_emptyq")).muted().w_fill();
            return;
        }
        let mut action = None;
        ui.row().gap(6).children(|ui| {
            if ui
                .button(l.t(if flow.paused {
                    "desk_resume"
                } else {
                    "desk_pause"
                }))
                .outline()
                .clicked()
            {
                flow.paused = !flow.paused;
                flow.armed = !flow.paused;
            }
            if ui
                .button(l.t("desk_merge"))
                .outline()
                .disabled(flow.queue.len() < 2)
                .clicked()
            {
                if flow.queue.iter().all(|q| q.opts == flow.queue[0].opts) {
                    self.studio.dirty = Some(Instant::now());
                    let rest = flow.queue.split_off(1);
                    for q in rest {
                        flow.queue[0].text.push_str("\n\n");
                        flow.queue[0].text.push_str(&q.text);
                        flow.queue[0].files.extend(q.files);
                    }
                } else {
                    self.notice = l.t("desk_check").into();
                }
            }
            if ui
                .button(l.t("desk_inject"))
                .disabled(!flow.ready || !flow.queue[0].files.is_empty())
                .outline()
                .clicked()
            {
                action = Some((0, 4));
            }
        });
        ui.text(l.t("desk_queue_help"))
            .w_fill()
            .muted()
            .text_size(12);
        let mut dropped = None;
        for (pos, q) in flow.queue.iter().enumerate() {
            ui.key(pos, |ui| {
                let theme = ui.theme();
                let (_, row) = ui
                    .row()
                    .rounded(9)
                    .p(9)
                    .border(1, theme.border)
                    .bg(crate::chrome::panel_fill(theme))
                    .w_fill()
                    .gap(6)
                    .items_center()
                    .children_with_response(|ui| {
                        let handle = ui
                            .button(format!("{:02}", pos + 1))
                            .ghost()
                            .small()
                            .icon(I::Menu)
                            .tooltip(l.t("desk_drag"))
                            .response();
                        if handle.hovered() {
                            ui.set_cursor(cpui::CursorIcon::Grab);
                        }
                        if handle.pressed() && flow.dragging.is_none() {
                            flow.dragging = Some(pos);
                        }

                        ui.text(state::short(&q.text, 140)).w_fill().selectable();
                        if pos > 0 && icon(ui, I::ChevronUp, l.t("desk_up")) {
                            action = Some((pos, 0));
                        }
                        if pos + 1 < flow.queue.len() && icon(ui, I::ChevronDown, l.t("desk_down"))
                        {
                            action = Some((pos, 1));
                        }
                        if icon(ui, I::Edit, l.t("rewind_edit")) {
                            action = Some((pos, 2));
                        }
                        if icon(ui, I::Trash, l.t("delete")) {
                            action = Some((pos, 3));
                        }
                    });
                if let Some(start) = flow.dragging
                    && let Some((_, y)) = ui.pointer()
                    && y >= row.rect().y
                    && y <= row.rect().y + row.rect().h
                {
                    if ui.input().released {
                        dropped = Some((start, pos));
                    } else if pos != start {
                        let tint = ui.theme().accent;
                        ui.row().w_fill().h(2).bg(tint);
                    }
                }
                ui.text(format!(
                    "{}  ·  {}   {} {}",
                    q.opts.mode.label_for(agent, l),
                    q.opts.model,
                    q.files.len(),
                    l.t("desk_files")
                ))
                .text_size(12)
                .muted();
                line(ui);
            });
        }
        if !ui.input().down {
            flow.dragging = None;
        }
        if let Some((from, to)) = dropped
            && from < flow.queue.len()
            && from != to
        {
            let q = flow.queue.remove(from);
            flow.queue.insert(to, q);
            self.flush_drafts();
            return;
        }
        if let Some((pos, kind)) = action {
            match kind {
                0 => flow.queue.swap(pos, pos - 1),
                1 => flow.queue.swap(pos, pos + 1),
                2 => {
                    if !self.draft.is_empty() || !self.files.is_empty() {
                        self.notice = l.t("desk_clear").into();
                        return;
                    }
                    let q = flow.queue.remove(pos);
                    flow.paused = true;
                    flow.queue_edit = Some(pos);
                    self.draft = q.text;
                    self.files = q.files;
                    self.focus = true;
                    ui.close_dialog(ID);
                }
                3 => {
                    flow.queue.remove(pos);
                }
                _ => self.steer_first(i),
            }
            self.flush_drafts();
        }
    }
}
