//! Non-activating completion banners for background windows.
use super::*;
use cpui::{AppControl, Window};
use std::{collections::VecDeque, time::Instant};

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Chat(u64, Option<String>),
    Schedule(Option<manage::delivery::Target>),
    Approval,
    Test,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    target: Target,
    preview: String,
}
fn excerpt(text: &str) -> String {
    short(
        &attachments::display(text)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        130,
    )
}
impl Completion {
    pub fn chat(id: u64, session: Option<String>, prompt: &str) -> Self {
        Self {
            target: Target::Chat(id, session),
            preview: excerpt(prompt),
        }
    }
    pub fn scheduled(id: Option<manage::delivery::Target>, prompt: &str) -> Self {
        Self {
            target: Target::Schedule(id),
            preview: excerpt(prompt),
        }
    }
    pub fn approval(name: &str) -> Self {
        Self {
            target: Target::Approval,
            preview: excerpt(name),
        }
    }
    pub fn test() -> Self {
        Self {
            target: Target::Test,
            preview: String::new(),
        }
    }
    fn draw(&self, ui: &mut Ui<'_>, logo: &cpui::Bitmap, l: Lang) -> (bool, bool) {
        let t = ui.theme();
        let mut close = false;
        let (_, card) = ui
            .row()
            .fill()
            .px(14)
            .gap(11)
            .bg(t.surface)
            .border(1, t.border)
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                ui.image(logo).size(32, 32);
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text("Deckiyo").font_semibold().text_size(13);
                    if !self.preview.is_empty() {
                        ui.text(&self.preview)
                            .w_fill()
                            .text_size(14)
                            .line_height(20)
                            .line_clamp(2);
                    }
                    ui.text(l.t(if self.target == Target::Approval {
                        "task_approval_title"
                    } else if matches!(self.target, Target::Schedule(_)) {
                        "schedule_done"
                    } else {
                        "task_done"
                    }))
                    .text_size(12)
                    .muted();
                });
                close = icon(ui, I::Close, l.t("close"));
            });
        (hit(ui, card) && !close, close)
    }
}
#[derive(Default)]
pub struct Notifications {
    pending: VecDeque<Completion>,
    active: Option<Completion>,
    navigate: Option<Target>,
    until: Option<Instant>,
    pub show_main: bool,
    pub focused: bool,
    bounds: Option<cpui::Rect>,
}
pub fn window() -> Window {
    Window::named("completion")
}

impl Deck {
    pub fn notify_complete(&mut self, notice: Completion) {
        if self.desktop.exiting
            || (self.notifications.focused && !self.desktop.hidden && notice.target != Target::Test)
        {
            return;
        }
        if self.data.completion_sound && !cfg!(test) {
            std::thread::spawn(sound);
        }
        if self.data.completion_banner {
            self.notifications.pending.push_back(notice);
            if let Some(wake) = &self.desktop.waker {
                wake.wake();
            }
        }
    }
    pub fn update_banner(&mut self, app: &mut AppControl<'_>) {
        let n = &mut self.notifications;
        if n.focused && !self.desktop.hidden {
            n.pending.retain(|item| item.target == Target::Test);
            if n.active
                .as_ref()
                .is_some_and(|item| item.target != Target::Test)
            {
                n.active = None;
                n.until = None;
                if app.windows().contains(&window()) {
                    app.close_window(window());
                }
            }
        }
        if n.active.is_none()
            && !app.windows().contains(&window())
            && let Some(item) = n.pending.pop_front()
        {
            n.active = Some(item);
            n.until = Some(Instant::now() + Duration::from_secs(7));
            let mut opts = Options::new("Deckiyo")
                .size(372, 116)
                .resizable(false)
                .decorations(false)
                .always_on_top(true)
                .focused(false)
                .skip_taskbar(true)
                .themes(
                    chrome::chosen(&self.data, false).skin(),
                    chrome::chosen(&self.data, true).skin(),
                )
                .appearance(appearance(self.data.dark))
                .icon(self.logo.clone());
            if let Some(b) = n.bounds {
                opts = opts.position(b.x + b.w - 390., b.y + b.h - 136.);
            }
            app.open_window(window(), opts);
        }
    }
    fn jump_to_completion(&mut self, ui: &mut Ui<'_>, target: Target) {
        ui.focus_window();
        if target == Target::Test {
            return;
        }
        let (live, session) = match &target {
            Target::Chat(id, session) => (Some(*id), session.as_deref()),
            Target::Approval => {
                self.show_task_requests();
                return;
            }
            Target::Schedule(_) => (None, None),
            Target::Test => return,
        };
        let mut index = self.data.chats.iter().position(|chat| {
            Some(chat.live.id) == live || (session.is_some() && chat.session.as_deref() == session)
        });
        if index.is_none()
            && let Some(id) = session
            && let Some(chat) = self.scheduled_chat(id)
        {
            self.data.chats.push(chat);
            index = Some(self.data.chats.len() - 1);
            self.search.invalidate();
        }
        if index.is_none() && live.is_some() {
            ui.toast(self.data.lang.t("notification_missing"));
            return;
        }
        for id in [
            "prefs",
            "licenses",
            "directory",
            "find",
            "rename-chat",
            "delete",
            "edit",
            "yolo",
            "default-edit",
            "default-yolo",
            "engine-report",
            "close-pilotdeck",
            "route-save",
            "route-clear",
            "route-discard",
            "apply-native",
            "manage-confirm",
            "attachment-preview",
        ] {
            if ui.is_dialog_open(id) {
                ui.close_dialog(id);
            }
        }
        self.history_action = None;
        if let Target::Schedule(Some(link)) = target {
            self.open_scheduled(ui, link);
        } else if let Some(i) = index {
            if self.selected != Some(i) {
                self.switch(Some(i));
            }
            self.hub.page = "";
            self.data.chats[i].live.unread = false;
            self.end = true;
            self.focus = true;
        } else {
            self.open_manage(ui, "schedules");
        }
    }
    pub fn banner(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.window() != window() {
            self.notifications.focused = ui.window_focused() && !self.desktop.hidden;
            if let Some(monitor) = ui.window_monitor() {
                self.notifications.bounds = Some(monitor.work_area);
            }
            if let Some(target) = self.notifications.navigate.take() {
                self.jump_to_completion(ui, target);
            }
            return false;
        }
        let n = &mut self.notifications;
        let remaining = n
            .until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        if remaining.is_zero() || n.active.is_none() {
            n.active = None;
            ui.close_window();
            return true;
        }
        ui.request_repaint_after(remaining.min(Duration::from_millis(400)));
        let active = n.active.as_ref().unwrap();
        let (open, close) = active.draw(ui, &self.logo, self.data.lang);
        if open {
            n.navigate = Some(active.target.clone());
            n.show_main = true;
        }
        if open || close {
            n.active = None;
            ui.close_window();
            if let Some(w) = &self.desktop.waker {
                w.wake();
            }
        }
        true
    }
}
#[cfg(windows)]
fn sound() {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBeep(kind: u32) -> i32;
    }
    // SAFETY: MB_ICONINFORMATION is a documented value and no pointers are passed.
    unsafe {
        MessageBeep(0x40);
    }
}
#[cfg(target_os = "macos")]
fn sound() {
    let _ = Command::new("/usr/bin/afplay")
        .arg("/System/Library/Sounds/Glass.aiff")
        .status();
}
#[cfg(target_os = "linux")]
fn sound() {
    for (program, args) in [
        ("canberra-gtk-play", &["-i", "complete"][..]),
        (
            "pw-play",
            &["/usr/share/sounds/freedesktop/stereo/complete.oga"][..],
        ),
        (
            "paplay",
            &["/usr/share/sounds/freedesktop/stereo/complete.oga"][..],
        ),
    ] {
        if Command::new(program)
            .args(args)
            .status()
            .is_ok_and(|s| s.success())
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{Context, Offscreen};
    #[test]
    fn notification_preferences() {
        let mut app = Deck::new();
        let dir = tempfile::tempdir().unwrap();
        app.file = Some(dir.path().into());
        app.data.lang = Lang::Zh;
        assert!(app.data.completion_banner && !app.data.completion_sound);
        let mut theme = theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "notify_sound");
        crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "notify_banner");
        let saved: state::Store =
            serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap())
                .unwrap();
        assert!(!saved.completion_banner && saved.completion_sound);
        let chat = Completion::chat(91, None, "Hello   there");
        app.notifications.focused = true;
        app.notify_complete(chat.clone());
        assert!(app.notifications.pending.is_empty());
        app.data.completion_banner = true;
        app.notify_complete(chat.clone());
        assert!(app.notifications.pending.is_empty());
        app.desktop.hidden = true;
        app.notify_complete(Completion::scheduled(None, "Task"));
        app.notify_complete(chat);
        assert_eq!(
            app.notifications.pending.pop_front().unwrap().preview,
            "Task"
        );
        assert_eq!(
            app.notifications.pending.pop_front().unwrap().preview,
            "Hello there"
        );
        app.desktop.exiting = true;
        app.notify_complete(Completion::test());
        assert!(app.notifications.pending.is_empty());
    }

    #[test]
    fn click_follows_the_completed_chat_after_reorder() {
        use crate::state::{Chat, Turn};
        let mut app = Deck::new();
        app.data.lang = Lang::Zh;
        app.version = "0.10.5".into();
        let mut ctx = Context::new(theme(false));
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        for n in 0..2 {
            app.data.chats.push(Chat {
                local_pin: false,
                live: Default::default(),
                stamp: n,
                provider: String::new(),
                agent: Default::default(),
                external: false,
                title: n.to_string(),
                session: Some(n.to_string()),
                cwd: "Deckiyo".into(),
                turns: vec![Turn::default()],
            });
        }
        let completed = Completion::chat(
            app.data.chats[0].live.id,
            Some("0".into()),
            "帮我检查当前项目的编译结果，并整理需要修改的地方。",
        );
        struct Card(Deck, Completion);
        impl App for Card {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.1.draw(ui, &self.0.logo, Lang::Zh).0 {
                    self.0.notifications.navigate = Some(self.1.target.clone());
                }
            }
        }
        let mut card = Card(app, completed);
        let mut small = Offscreen::new(372., 116., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut small, &mut card);
        }
        crate::tests::preview(&small, "completionbanner");
        for phase in 0..4 {
            ctx.input.pointer = Some((175., 64.));
            ctx.input.down = phase == 1;
            ctx.input.pressed = phase == 1;
            ctx.input.released = phase == 2;
            ctx.frame(&mut small, &mut card);
        }
        let mut app = card.0;
        app.data.chats.reverse();
        app.switch(Some(0));
        app.draft = "keep".into();
        let mut ctx = Context::new(theme(false));
        ctx.frame(&mut canvas, &mut app);
        assert_eq!(app.selected, Some(1));
        assert_eq!(app.data.chats[0].live.draft, "keep");

        let target = manage::delivery::Target::from_run(&serde_json::json!({
            "id":"run","automation_id":"schedule","thread_id":"thr_fixture",
            "status":"completed","turn_id":"turn"
        }))
        .unwrap();
        app.center.loaded_runs.insert("run".into(), "1".into());
        app.notifications.navigate = Some(Completion::scheduled(Some(target), "report").target);
        ctx.frame(&mut canvas, &mut app);
        assert_eq!(app.selected, Some(0));
        assert_eq!(app.draft, "keep");
        assert!(app.hub.page.is_empty());
    }
}
