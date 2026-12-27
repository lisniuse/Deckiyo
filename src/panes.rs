//! Two independent conversations, with one keyboard and command target.
use super::*;
use crate::{agents::Agent, layout::Anchor};
use serde::{Deserialize, Serialize};

#[derive(Clone)]
struct Slot {
    id: Option<u64>,
    cwd: PathBuf,
    agent: Agent,
    anchor: Option<Anchor>,
    restore: bool,
    // Keep the unsent choice without carrying permission overrides to a new focus.
    choice: Choice,
}

#[derive(Clone, Default)]
struct Choice {
    model: String,
    effort: Option<crate::effort::Effort>,
    provider: String,
}
impl Slot {
    fn from_chat(c: &state::Chat, anchor: Option<Anchor>) -> Self {
        Self {
            id: Some(c.live.id),
            cwd: c.cwd.clone(),
            agent: c.agent,
            anchor,
            restore: anchor.is_some(),
            choice: Choice::default(),
        }
    }
    fn index(&self, deck: &Deck) -> Option<usize> {
        let id = self.id?;
        deck.data
            .chats
            .iter()
            .position(|c| c.live.id == id && c.agent == self.agent && c.cwd == self.cwd)
    }
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub(crate) struct Snapshot {
    session: Option<String>,
    // A new chat has no session yet. Draft text and files stay in drafts.json.
    new_chat: Option<(Agent, PathBuf)>,
    anchor: Option<Anchor>,
    expanded: Vec<usize>,
    second: bool,
    stacked: bool,
    ratio: f32,
}
pub(crate) struct Panes {
    peer: Option<Slot>,
    closed: Vec<Slot>,
    second: bool,
    stacked: bool,
    ratio: f32,
    expanding: Vec<usize>,
    compact: bool,
}
impl Default for Panes {
    fn default() -> Self {
        Self {
            peer: None,
            closed: vec![],
            second: false,
            stacked: false,
            ratio: 0.5,
            expanding: vec![],
            compact: false,
        }
    }
}
impl Panes {
    pub(crate) fn peer(&self) -> Option<u64> {
        self.peer.as_ref()?.id
    }
    pub fn compact(&self) -> bool {
        self.compact
    }
    pub fn open(&self) -> bool {
        self.peer.is_some()
    }
    pub(crate) fn track(&mut self, ui: &mut Ui<'_>, area: &Response, chat: &state::Chat) {
        if let Some(p) = &mut self.peer
            && p.id == Some(chat.live.id)
        {
            if p.restore {
                if !chat.live.needs_details
                    && let Some(anchor) = p.anchor
                {
                    anchor.apply(ui, area, chat.turns.len());
                    p.restore = false;
                    ui.request_repaint();
                }
            } else if let Some(a) = Anchor::read(ui, area) {
                p.anchor = Some(a);
            }
        }
    }
    fn remember(&mut self, slot: Slot) {
        if let Some(id) = slot.id {
            self.closed.retain(|c| c.id != Some(id));
            if self.closed.len() >= 20 {
                self.closed.remove(0);
            }
            self.closed.push(slot);
        }
    }
}
impl Deck {
    fn here(&self) -> Slot {
        if let Some(c) = self.selected.and_then(|i| self.data.chats.get(i)) {
            let anchor = self
                .layout
                .reading
                .filter(|(id, _)| *id == c.live.id)
                .map(|(_, a)| a);
            let mut slot = Slot::from_chat(c, anchor);
            if c.agent.native() || c.session.is_none() || self.workspaces.temporary(&c.cwd) {
                slot.choice.model.clone_from(&self.data.model);
            }
            slot
        } else {
            Slot {
                id: None,
                cwd: self.data.cwd.clone(),
                agent: self.agent(),
                anchor: None,
                restore: false,
                choice: Choice {
                    model: self.data.model.clone(),
                    effort: self.effort,
                    provider: self.agents.draft_provider.clone(),
                },
            }
        }
    }
    pub(crate) fn other_chat(&self) -> Option<usize> {
        self.panes.peer.as_ref()?.index(self)
    }
    pub(crate) fn split_snapshot(&self) -> Option<Snapshot> {
        let slot = self.panes.peer.as_ref()?;
        let c = slot.index(self).map(|i| &self.data.chats[i]);
        if self.workspaces.temporary(&slot.cwd)
            || self.workspaces.temporary(&self.data.cwd)
            || slot.id.is_some() && c.is_none_or(|c| c.live.draft_only || c.session.is_none())
            || self.selected.is_some_and(|i| {
                self.data.chats[i].live.draft_only || self.data.chats[i].session.is_none()
            })
        {
            return None;
        }
        let new_chat = if slot.id.is_none() {
            Some((slot.agent, slot.cwd.clone()))
        } else if self.selected.is_none() {
            Some((self.agent(), self.data.cwd.clone()))
        } else {
            None
        };
        Some(Snapshot {
            session: c.and_then(|c| c.session.clone()),
            new_chat,
            anchor: slot.anchor,
            expanded: c
                .into_iter()
                .flat_map(|c| c.turns.iter())
                .enumerate()
                .filter_map(|(idx, t)| t.activity.process_open.then_some(idx))
                .collect(),
            second: self.panes.second,
            stacked: self.panes.stacked,
            ratio: self.panes.ratio,
        })
    }
    pub(crate) fn restore_split(&mut self, saved: Snapshot) {
        let blank = saved
            .new_chat
            .filter(|(_, cwd)| cwd.is_dir() && !self.workspaces.temporary(cwd));
        let peer = if let Some(session) = saved.session {
            if self.data.hidden.contains(&session) {
                return;
            }
            let Some((i, c)) = self.data.chats.iter().enumerate().find(|(_, c)| {
                c.session.as_ref() == Some(&session)
                    && !self.workspaces.temporary(&c.cwd)
                    && !c.live.draft_only
            }) else {
                return;
            };
            if self.selected == Some(i) {
                return;
            }
            if self.selected.is_none() {
                let Some((agent, cwd)) = blank else {
                    // The active session is no longer available. Keep the remaining chat.
                    self.switch(Some(i));
                    return;
                };
                self.data.cwd = cwd;
                self.agents.draft = Some(agent);
            }
            Slot::from_chat(c, saved.anchor)
        } else if let Some((agent, cwd)) = blank
            && self.selected.is_some()
        {
            Slot {
                id: None,
                agent,
                cwd,
                anchor: None,
                restore: false,
                choice: Choice::default(),
            }
        } else {
            return;
        };
        self.panes.peer = Some(peer);
        self.panes.stacked = saved.stacked;
        self.panes.second = saved.second;
        self.panes.ratio = saved.ratio.clamp(0.15, 0.85);
        self.panes.expanding = saved.expanded;
    }
    pub(crate) fn before_switch_pane(&mut self, i: usize) -> Option<(Option<Anchor>, String)> {
        let target = self.data.chats.get(i)?.live.id;
        if self.panes.peer() != Some(target) {
            return None;
        }
        let old = self.here();
        let peer = self.panes.peer.replace(old)?;
        self.panes.second = !self.panes.second;
        self.panes.expanding.clear();
        Some((peer.anchor, peer.choice.model))
    }
    fn swap_panes(&mut self) {
        if let Some(i) = self.other_chat() {
            self.switch(Some(i));
        } else if let Some(new) = self.panes.peer.clone()
            && new.id.is_none()
            && self.selected.is_some()
        {
            let old = self.here();
            self.switch(None);
            self.stash_draft();
            self.data.cwd = new.cwd;
            self.agents.draft = Some(new.agent);
            self.data.model = new.choice.model;
            self.agents.draft_provider = new.choice.provider;
            self.effort = new.choice.effort;
            (self.draft, self.files) = self.take_new_draft();
            self.panes.peer = Some(old);
            self.panes.second = !self.panes.second;
        }
        self.focus = true;
        self.focused = false;
    }
    pub(crate) fn split_with(&mut self, i: usize, stacked: bool) {
        self.hub.page = "";
        if self.panes.open() && (self.selected == Some(i) || self.other_chat() == Some(i)) {
            self.panes.stacked = stacked;
            return;
        }
        if let Some(old) = self.panes.peer.take() {
            self.panes.remember(old);
        }
        self.panes.expanding.clear();
        self.panes.stacked = stacked;
        self.panes.ratio = 0.5;
        self.panes.second = false;
        if self.selected == Some(i) {
            // Keep the current chat on the first side and start a fresh draft opposite it.
            self.panes.peer = Some(self.here());
            self.panes.second = true;
            self.switch(None);
        } else {
            let new = Slot::from_chat(&self.data.chats[i], None);
            if self.selected.is_none() {
                let old = self.here();
                self.switch(Some(i));
                self.panes.peer = Some(old);
                self.panes.second = true;
            } else {
                self.panes.peer = Some(new);
                self.layout.jump = self.layout.reading;
            }
        }
    }
    fn close_peer(&mut self) {
        if let Some(p) = self.panes.peer.take() {
            self.panes.remember(p);
        }
        self.panes.expanding.clear();
        self.panes.second = false;
        if let Some(i) = self.selected
            && let Some((id, anchor)) = self.layout.reading
            && self.data.chats[i].live.id == id
        {
            self.layout.jump = Some((id, anchor));
        }
    }
    pub(crate) fn close_current(&mut self) {
        if self.panes.open() {
            self.swap_panes();
            self.close_peer();
        } else if self.selected.is_some() {
            self.panes.remember(self.here());
            self.switch(None);
        }
    }
    pub(crate) fn reopen_chat(&mut self) {
        while let Some(p) = self.panes.closed.pop() {
            let Some(i) = p.index(self) else { continue };
            if self.selected == Some(i) {
                continue;
            }
            self.switch(Some(i));
            self.layout.jump = p.anchor.map(|a| (self.data.chats[i].live.id, a));
            self.focus = true;
            return;
        }
        self.notice = self.data.lang.t("no_closed_chats").into();
    }
    pub(crate) fn split_menu(&mut self, ui: &mut Ui<'_>) {
        if !self.hub.page.is_empty()
            || (self.selected.is_none() && !self.panes.open() && self.panes.closed.is_empty())
        {
            return;
        }
        let l = self.data.lang;
        let btn = ui
            .button(l.t("pane_menu"))
            .icon(I::SplitView)
            .icon_only()
            .ghost()
            .tooltip(l.t("pane_menu"))
            .response();
        ui.dropdown_menu(&btn)
            .align(cpui::Align::End)
            .children(|ui| {
                for (stacked, key) in [(false, "pane_sides"), (true, "pane_stack")] {
                    if ui
                        .menu_item(l.t(key))
                        .icon(I::SplitView)
                        .disabled(self.selected.is_none() && !self.panes.open())
                        .clicked()
                    {
                        if self.panes.open() {
                            self.panes.stacked = stacked;
                        } else if let Some(i) = self.selected {
                            self.split_with(i, stacked)
                        }
                    }
                }
                if self.panes.open()
                    && ui
                        .menu_item(l.t("pane_focus"))
                        .icon(I::ArrowRight)
                        .clicked()
                {
                    self.swap_panes();
                }
                ui.menu_separator();
                if ui
                    .menu_item(l.t("pane_close"))
                    .icon(I::Close)
                    .disabled(self.selected.is_none() && !self.panes.open())
                    .clicked()
                {
                    self.close_current();
                }
                if ui
                    .menu_item(l.t("reopen_chat"))
                    .icon(I::History)
                    .disabled(self.panes.closed.is_empty())
                    .clicked()
                {
                    self.reopen_chat();
                }
            });
    }
    fn resting_composer(&mut self, ui: &mut Ui<'_>, i: Option<usize>, w: f32, h: f32) -> bool {
        let Some(p) = &self.panes.peer else {
            return false;
        };
        let l = self.data.lang;
        let t = ui.theme();
        let c = i.map(|i| &self.data.chats[i]);
        let draft = c.map(|c| (&c.live.draft, &c.live.files)).or_else(|| {
            self.new_drafts
                .get(&(p.agent, p.cwd.clone()))
                .map(|(s, f)| (s, f))
        });
        let prompt = draft
            .filter(|d| !d.0.is_empty())
            .map(|d| d.0.as_str())
            .unwrap_or(l.t("pane_compose"));
        let text = c
            .and_then(|c| c.live.run.as_ref())
            .and_then(|r| r.questions.first())
            .map_or(prompt, |q| q.status(l));
        let (_, r) = ui
            .column()
            .w(w)
            .h(if h >= 700. {
                136.
            } else if h >= 410. {
                92.
            } else {
                69.
            })
            .rounded(15)
            .border(1, t.border_strong)
            .bg(t.surface)
            .hover(|s| s.border(1, t.ring))
            .px(14)
            .py(10)
            .gap(4)
            .children_with_response(|ui| {
                ui.text(text)
                    .w_fill()
                    .line_clamp(if h < 460. {
                        1
                    } else if h < 700. {
                        2
                    } else {
                        3
                    })
                    .text_color(if draft.is_some_and(|d| !d.0.is_empty()) {
                        t.foreground
                    } else {
                        t.muted_foreground
                    })
                    .text_size(14);
                ui.spacer();
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    ui.image(p.agent.icon(t.is_dark())).size(15, 15);
                    ui.text(p.agent.name()).text_size(12).muted();
                    if let Some(d) = draft
                        && !d.1.is_empty()
                    {
                        ui.icon(I::Paperclip).size(13);
                        ui.text(d.1.len().to_string()).text_size(12);
                    }
                    ui.spacer();
                    if let Some(turn) = c.and_then(|c| c.turns.last()) {
                        ui.text(short(&turn.model, 18))
                            .text_size(12)
                            .truncate()
                            .muted();
                    }
                    ui.icon(I::Edit).size(14).text_color(t.muted_foreground);
                });
            });
        ui.tooltip(&r, l.t("pane_focus"));
        hit(ui, r)
    }
    fn pane(
        &mut self,
        ui: &mut Ui<'_>,
        second: bool,
        width: f32,
        height: f32,
        action: &mut Option<PaneAction>,
    ) {
        let active = second == self.panes.second;
        let index = if active {
            self.selected
        } else {
            self.other_chat()
        };
        let Some(peer) = self.panes.peer.as_ref() else {
            return;
        };
        let agent = if active { self.agent() } else { peer.agent };
        let l = self.data.lang;
        let title = index
            .and_then(|i| self.data.chats.get(i))
            .map_or(l.t("new"), |c| &c.title)
            .to_owned();
        let w = (width - 48.).clamp(235., 738.);
        let h = (height - 38.).max(130.);
        let t = ui.theme();
        let (_, panel) = ui
            .column()
            .fill()
            .items_center()
            .overflow_hidden()
            .children_with_response(|ui| {
                let (close, head) = ui
                    .row()
                    .w_fill()
                    .h(35)
                    .pl(14)
                    .pr(4)
                    .gap(8)
                    .items_center()
                    .bg(if active {
                        crate::chrome::selected(t)
                    } else {
                        t.muted
                    })
                    .children_with_response(|ui| {
                        ui.image(agent.icon(t.is_dark())).size(16, 16);
                        ui.text(&title)
                            .w_fill()
                            .font_medium()
                            .text_size(13)
                            .truncate()
                            .text_color(if active { t.ring } else { t.foreground });
                        if !active && icon(ui, I::ArrowRight, l.t("pane_focus")) {
                            *action = Some(PaneAction::Activate)
                        }
                        icon(ui, I::Close, l.t("pane_close"))
                    });
                ui.tooltip(&head, &title);
                if close {
                    *action = Some(if active {
                        PaneAction::Close
                    } else {
                        PaneAction::Hide
                    })
                } else if !active && hit(ui, head) {
                    *action = Some(PaneAction::Activate)
                }
                if let Some(i) = index {
                    let id = self.data.chats[i].live.id;
                    if active {
                        self.mark_schedule_seen(i);
                        self.data.chats[i].live.unread = false;
                    }
                    ui.key(("conversation", id), |ui| {
                        ui.column()
                            .fill()
                            .items_center()
                            .children(|ui| self.conversation_at(ui, w, h, i, active))
                    });
                } else {
                    ui.column()
                        .w_fill()
                        .h_fill()
                        .items_center()
                        .justify_center()
                        .gap(8)
                        .children(|ui| {
                            if h > 360. {
                                ui.image(&self.welcome_art).size(140, 54);
                            }
                            if h > 275. {
                                ui.text(l.t("welcome")).font_semibold().text_size(20);
                            }
                            if active {
                                self.composer(ui, w, true);
                            }
                        });
                }
                if !active {
                    ui.column().w(w).pt(6).pb(15).children(|ui| {
                        if self.resting_composer(ui, index, w, h) {
                            *action = Some(PaneAction::Activate)
                        }
                    });
                }
            });
        // Let controls inside the other pane finish a click before moving focus.
        // Switching on mouse-down can redirect mouse-up to an unrelated control.
        if !active && self.panes.second != second && panel.clicked() && action.is_none() {
            *action = Some(PaneAction::Activate);
        }
        if !active && panel.hovered() && !ui.dropped_files().is_empty() {
            let files: Vec<_> = ui
                .dropped_files()
                .iter()
                .filter(|p| p.is_file())
                .cloned()
                .collect();
            if !files.is_empty() {
                *action = Some(PaneAction::Attach(files));
            }
        }
    }
    pub(crate) fn split_view(&mut self, ui: &mut Ui<'_>, width: f32, height: f32) {
        if let Some(id) = self.panes.peer()
            && let Some(chat) = self.data.chats.iter_mut().find(|c| c.live.id == id)
            && !chat.live.needs_details
        {
            for idx in std::mem::take(&mut self.panes.expanding) {
                if let Some(t) = chat.turns.get_mut(idx) {
                    t.activity.process_open = true;
                }
            }
        }
        let stacked = self.panes.stacked || width < 802.;
        let span = if stacked { height } else { width } - 5.;
        let min = (if stacked { 320_f32 } else { 396. }).min(span * 0.5);
        let mut size = (span * self.panes.ratio).clamp(min, span - min);
        let first = size;
        let second = span - size;
        let mut action = None;
        let resize = ui
            .resizable(&mut size)
            .min(min)
            .max(span - min)
            .min_rest(min);
        let resize = if stacked { resize.vertical() } else { resize };
        resize
            .first(|ui| {
                self.panes.compact = !stacked && first < 525.;
                self.pane(
                    ui,
                    false,
                    if stacked { width } else { first },
                    if stacked { first } else { height },
                    &mut action,
                )
            })
            .second(|ui| {
                self.panes.compact = !stacked && second < 525.;
                self.pane(
                    ui,
                    true,
                    if stacked { width } else { second },
                    if stacked { second } else { height },
                    &mut action,
                )
            });
        self.panes.compact = false;
        if size != first && span > 0. {
            self.panes.ratio = (size / span).clamp(0.15, 0.85);
        }
        match action {
            Some(PaneAction::Activate) => self.swap_panes(),
            Some(PaneAction::Close) => self.close_current(),
            Some(PaneAction::Hide) => self.close_peer(),
            Some(PaneAction::Attach(files)) => {
                self.swap_panes();
                self.attach_paths(files);
            }
            None => return,
        }
        ui.request_repaint();
    }
    pub(crate) fn check_peer(&mut self) {
        if self.panes.open()
            && match self.panes.peer() {
                Some(_) => self.other_chat().is_none_or(|i| self.selected == Some(i)),
                None => self.selected.is_none(),
            }
        {
            self.close_peer();
        }
    }
}
enum PaneAction {
    Activate,
    Close,
    Hide,
    Attach(Vec<PathBuf>),
}

#[cfg(test)]
mod tests;
