//! Restore the main window and reading position, never execution authority.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Anchor {
    row: usize,
    within: f32,
    bottom: bool,
}
impl Anchor {
    pub fn read(ui: &Ui<'_>, area: &Response) -> Option<Self> {
        let metrics = ui.scroll_metrics(area)?;
        let (row, within) = ui.top_row(area);
        Some(Self {
            row,
            within,
            bottom: metrics.offset >= metrics.max_offset() - 1.,
        })
    }
    pub fn apply(self, ui: &mut Ui<'_>, area: &Response, count: usize) {
        if self.bottom {
            ui.scroll_to_end(area);
        } else if count > 0 {
            ui.set_top_row(area, self.row.min(count - 1), self.within.max(0.));
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    size: Option<(f32, f32)>,
    position: Option<(f32, f32)>,
    maximized: bool,
    collapsed: bool,
    sidebar: Option<Anchor>,
    session: Option<String>,
    page: String,
    chat: Option<Anchor>,
    expanded: Vec<usize>,
    split: Option<crate::panes::Snapshot>,
}
#[derive(Default)]
pub(crate) struct Layout {
    saved: Saved,
    pub(crate) pending: bool,
    checked_screen: bool,
    pub(crate) sidebar_pending: bool,
    pub(crate) sidebar: Option<Anchor>,
    pub(crate) reading: Option<(u64, Anchor)>,
    pub(crate) jump: Option<(u64, Anchor)>,
    expand: Option<(u64, Vec<usize>)>,
}

impl Layout {
    pub(crate) fn restoring_split(&self) -> bool {
        self.pending && self.saved.split.is_some()
    }
    pub(crate) fn options(&self, mut options: Options) -> Options {
        if let Some((w, h)) = self.saved.size {
            options = options.size(w.clamp(740., 16384.), h.clamp(550., 16384.));
        }
        if let Some((x, y)) = self.saved.position {
            options = options.position(x, y);
        }
        options.maximized(self.saved.maximized)
    }
}

impl Deck {
    pub(crate) fn read_layout(&mut self, dir: &std::path::Path) {
        let Ok(saved) = state::read::<Saved>(dir.join("window.json")) else {
            return;
        };
        self.collapsed = saved.collapsed;
        self.layout.sidebar = saved.sidebar;
        self.layout.sidebar_pending = saved.sidebar.is_some();
        self.layout.pending =
            saved.session.is_some() || saved.split.is_some() || !saved.page.is_empty();
        self.layout.saved = saved;
    }
    pub(crate) fn save_layout(&mut self) {
        let Some(dir) = &self.file else { return };
        let split = self.split_snapshot();
        let layout = &mut self.layout;
        let saved = &mut layout.saved;
        saved.collapsed = self.collapsed;
        saved.sidebar = layout.sidebar;
        if !layout.pending {
            let chat = self
                .selected
                .and_then(|i| self.data.chats.get(i))
                .filter(|c| !self.workspaces.temporary(&c.cwd) && !c.live.draft_only);
            saved.session = chat.and_then(|c| c.session.clone());
            saved.chat = chat.and_then(|c| {
                layout
                    .reading
                    .filter(|(id, _)| *id == c.live.id)
                    .map(|(_, a)| a)
            });
            saved.expanded.clear();
            if let Some(chat) = chat {
                saved.expanded.extend(
                    chat.turns
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| t.activity.process_open.then_some(i)),
                );
            }
            saved.page = self.hub.page.to_owned();
            saved.split = split;
        }
        if let Err(e) = state::write(dir.join("window.json"), saved) {
            self.notice = format!("{} {e}", self.data.lang.t("save_fail"));
        }
    }
    pub(crate) fn track_window(&mut self, ui: &mut Ui<'_>) {
        let pos = ui.window_position();
        let (w, h) = ui.window_size();
        if self.desktop.hidden
            || w < 740.
            || h < 550.
            || pos.is_some_and(|(x, y)| x <= -30000. && y <= -30000.)
        {
            return;
        }
        let saved = &mut self.layout.saved;
        saved.maximized = ui.window_maximized();
        if saved.maximized {
            return;
        }
        if !self.layout.checked_screen && !ui.monitors().is_empty() {
            self.layout.checked_screen = true;
            if let Some((x, y)) = pos
                && !ui.monitors().iter().any(|m| {
                    let a = m.work_area;
                    x + w > a.x + 96.
                        && x < a.x + a.w - 96.
                        && y >= a.y - 24.
                        && y < a.y + a.h - 40.
                })
                && let Some(screen) = ui
                    .monitors()
                    .iter()
                    .find(|m| m.primary)
                    .or_else(|| ui.monitors().first())
            {
                let a = screen.work_area;
                let w = w.min(a.w).max(740.);
                let h = h.min(a.h).max(550.);
                let x = a.x + ((a.w - w) * 0.5).max(0.);
                let y = a.y + ((a.h - h) * 0.5).max(0.);
                ui.set_window_size(w, h);
                ui.set_window_position(x, y);
                saved.position = Some((x, y));
                saved.size = Some((w, h));
                return;
            }
        }
        saved.size = Some((w, h));
        if pos.is_some() {
            saved.position = pos;
        }
    }
    pub(crate) fn restore_layout(&mut self, ui: &mut Ui<'_>) {
        if self.layout.pending {
            if self.selected.is_some()
                || !self.hub.page.is_empty()
                || !self.draft.is_empty()
                || !self.files.is_empty()
            {
                self.layout.pending = false;
                return;
            }
            if self.local_history.is_some() || self.syncing.is_some() {
                return;
            }
            self.layout.pending = false;
            if let Some(session) = self.layout.saved.session.as_deref()
                && !self.data.hidden.iter().any(|id| id == session)
                && let Some(i) = self.data.chats.iter().position(|c| {
                    c.session.as_deref() == Some(session) && !self.workspaces.temporary(&c.cwd)
                })
            {
                let key = history::identity(&self.data.chats[i].cwd);
                let closed = self.data.closed_folders.contains(&key);
                self.switch(Some(i));
                if closed {
                    self.data.closed_folders.insert(key);
                }
                let live = self.data.chats[i].live.id;
                self.layout.expand = Some((live, std::mem::take(&mut self.layout.saved.expanded)));
                self.layout.jump = self.layout.saved.chat.map(|a| (live, a));
                self.focus = false;
                ui.request_repaint();
            }
            if let Some(split) = self.layout.saved.split.take() {
                self.restore_split(split);
                if self.selected.is_none() && self.draft.is_empty() && self.files.is_empty() {
                    (self.draft, self.files) = self.take_new_draft();
                }
            }
            match self.layout.saved.page.as_str() {
                "skills" => self.action(ui, "skills"),
                "mcp" => self.action(ui, "mcp"),
                "schedules" => self.action(ui, "schedules"),
                "config" if self.data.exe.is_file() => self.action(ui, "config"),
                "routes" if self.data.exe.is_file() => self.open_routes(ui),
                _ => {}
            }
        }
        if let Some((id, _)) = &self.layout.expand
            && let Some(chat) = self.selected.and_then(|i| self.data.chats.get_mut(i))
            && chat.live.id == *id
            && !chat.live.needs_details
            && let Some((_, expanded)) = self.layout.expand.take()
        {
            for i in expanded {
                if let Some(turn) = chat.turns.get_mut(i) {
                    turn.activity.process_open = true;
                }
            }
        }
    }
}
