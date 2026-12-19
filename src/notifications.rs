//! A small, non-activating CPUI desktop banner, also available in tray mode.
use super::*;
use cpui::{AppControl, Window};
use std::time::Instant;

#[derive(Default)]
pub struct Notifications {
    pending: Option<&'static str>,
    text: &'static str,
    until: Option<Instant>,
    pub show_main: bool,
    bounds: Option<cpui::Rect>,
}

pub fn window() -> Window {
    Window::named("completion")
}
impl Deck {
    pub fn notify_complete(&mut self, scheduled: bool) {
        if self.desktop.exiting {
            return;
        }
        if self.data.completion_sound && !cfg!(test) {
            std::thread::spawn(sound);
        }
        if self.data.completion_banner {
            self.notifications.pending = Some(if scheduled {
                "schedule_done"
            } else {
                "task_done"
            });
            // Hidden windows poll in desktop_update, immediately before
            // update_banner. Only a visible frame needs another wakeup.
            if !self.desktop.hidden
                && let Some(wake) = &self.desktop.waker
            {
                wake.wake();
            }
        }
    }
    pub fn update_banner(&mut self, app: &mut AppControl<'_>) {
        let n = &mut self.notifications;
        if let Some(key) = n.pending.take() {
            n.text = self.data.lang.t(key);
            n.until = Some(Instant::now() + Duration::from_secs(6));
            let mut opts = Options::new("PilotDeck")
                .size(330, 88)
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
                opts = opts.position(b.x + b.w - 348., b.y + b.h - 108.);
            }
            if !app.windows().contains(&window()) {
                app.open_window(window(), opts);
            }
        }
    }
    pub fn banner(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.window() != window() {
            if let Some(monitor) = ui.window_monitor() {
                self.notifications.bounds = Some(monitor.work_area);
            }
            return false;
        }
        let n = &mut self.notifications;
        let remaining = n
            .until
            .map(|until| until.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        if remaining.is_zero() {
            ui.close_window();
            return true;
        }
        ui.request_repaint_after(remaining.min(Duration::from_millis(500)));
        let t = ui.theme();
        ui.row()
            .fill()
            .px(15)
            .gap(12)
            .bg(t.surface)
            .border(1, t.border)
            .children(|ui| {
                ui.image(&self.logo).size(34, 34);
                let (_, open) = ui.column().w_fill().gap(6).children_with_response(|ui| {
                    ui.text("PilotDeck").font_semibold();
                    ui.text(n.text).text_size(13).w_fill().muted();
                });
                if hit(ui, open) {
                    n.show_main = true;
                    ui.close_window();
                }
                if icon(ui, I::Close, self.data.lang.t("close")) {
                    ui.close_window();
                }
            });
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
        app.notify_complete(false);
        assert!(app.notifications.pending.is_none());
        app.data.completion_banner = true;
        app.desktop.hidden = true;
        app.notify_complete(true);
        assert_eq!(app.notifications.pending.take(), Some("schedule_done"));
        app.notify_complete(false);
        assert_eq!(app.notifications.pending.take(), Some("task_done"));
        app.desktop.exiting = true;
        app.notify_complete(false);
        assert!(app.notifications.pending.is_none());
    }
}
