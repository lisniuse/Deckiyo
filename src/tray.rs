//! Native system tray and the close-window policy. Explicit Quit bypasses that policy.
use crate::{Deck, Lang};
use cpui::{AppControl, Bitmap, Ui, Waker, Window};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloseAction {
    #[default]
    Ask,
    Tray,
    Exit,
}

enum Action {
    Show,
    Hide,
    Quit,
}

struct Tray {
    _icon: TrayIcon,
    show: MenuItem,
    hide: MenuItem,
    quit: MenuItem,
    lang: Lang,
    actions: Receiver<Action>,
}

#[cfg(target_os = "linux")]
fn has_tray_host() -> bool {
    let Ok(conn) = zbus::blocking::Connection::session() else {
        return false;
    };
    let Ok(proxy) = zbus::blocking::Proxy::new(
        &conn,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
    ) else {
        return false;
    };
    proxy
        .get_property::<bool>("IsStatusNotifierHostRegistered")
        .unwrap_or(false)
}

impl Tray {
    fn build(logo: &Bitmap, l: Lang, wake: Waker) -> Option<Self> {
        #[cfg(target_os = "linux")]
        if !has_tray_host() {
            return None;
        }
        let (w, h) = logo.size();
        let logo = Icon::from_rgba(logo.rgba().to_vec(), w, h).ok()?;
        let show = MenuItem::with_id("show", l.t("tray_show"), true, None);
        let hide = MenuItem::with_id("hide", l.t("close_tray"), true, None);
        let quit = MenuItem::with_id("quit", l.t("tray_quit"), true, None);
        let menu =
            Menu::with_items(&[&show, &hide, &PredefinedMenuItem::separator(), &quit]).ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip("Deckiyo")
            .with_icon(logo)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()
            .ok()?;
        let (tx, actions) = mpsc::channel();
        let dispatch = move |action| {
            if tx.send(action).is_ok() {
                wake.wake();
            }
        };
        let menu_dispatch = dispatch.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e| match e.id.0.as_str() {
            "show" => menu_dispatch(Action::Show),
            "hide" => menu_dispatch(Action::Hide),
            "quit" => menu_dispatch(Action::Quit),
            _ => {}
        })));
        TrayIconEvent::set_event_handler(Some(move |event| {
            if !cfg!(target_os = "macos")
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
                dispatch(Action::Show);
            }
        }));
        Some(Self {
            _icon: icon,
            show,
            hide,
            quit,
            lang: l,
            actions,
        })
    }
    fn refresh(&mut self, l: Lang, hidden: bool) {
        if self.lang != l {
            self.show.set_text(l.t("tray_show"));
            self.hide.set_text(l.t("close_tray"));
            self.quit.set_text(l.t("tray_quit"));
            self.lang = l;
        }
        if self.hide.is_enabled() == hidden {
            self.hide.set_enabled(!hidden);
        }
    }
}

#[derive(Default)]
pub struct Desktop {
    pub instance: Option<crate::instance::Instance>,
    tray: Option<Tray>,
    pub waker: Option<Waker>,
    pub hidden: bool,
    pub exiting: bool,
    pending: Option<CloseAction>,
    remember: bool,
    warn_quit: bool,
}

impl Deck {
    pub fn set_close_action(&mut self, action: CloseAction) {
        let previous = std::mem::replace(&mut self.data.close_action, action);
        if !self.save_preferences() {
            self.data.close_action = previous;
        }
    }
    fn exit_app(&mut self) {
        self.flush_drafts();
        if !self.desktop.exiting {
            self.save_layout();
        }
        self.desktop.exiting = true;
        for run in self.data.chats.iter().filter_map(|c| c.live.run.as_ref()) {
            run.job.cancel();
        }
    }
    pub(crate) fn finish_quit_check(&mut self, idle: bool) {
        if idle {
            self.exit_app();
        } else {
            self.desktop.warn_quit = true;
            self.desktop.pending = Some(CloseAction::Ask);
            self.notifications.show_main = true;
        }
    }
    fn guarded_exit(&mut self) {
        if self.schedules_busy() {
            self.finish_quit_check(false);
        } else if !self.desktop.exiting
            && self.runtime_status().0 == "runtime_connected"
            && let Some(wake) = self.desktop.waker.clone()
        {
            self.check_runtime(crate::manage::RuntimeChange::Quit, wake);
        } else {
            self.exit_app();
        }
    }
    pub fn request_window_close(&mut self) -> bool {
        if self.desktop.hidden
            || self.desktop.exiting
            || self.data.close_action == CloseAction::Exit
        {
            self.guarded_exit();
            return self.desktop.exiting && !self.any_running();
        }
        self.desktop.pending = Some(self.data.close_action);
        false
    }
    pub fn desktop_update(&mut self, app: &mut AppControl<'_>) {
        if self.desktop.waker.is_none() {
            self.desktop.waker = Some(app.waker());
            self.desktop.tray = Tray::build(&self.logo, self.data.lang, app.waker());
        }
        self.tick_app_updates(app.waker());
        self.tick_cli_updates(app.waker());
        let minimized = app.is_window_minimized(Window::MAIN);
        if minimized || self.desktop.hidden {
            self.notifications.focused = false;
        }
        if minimized || self.desktop.hidden || self.desktop.exiting {
            self.poll();
        }
        self.manage_tick(app.waker());
        self.update_banner(app);
        let activation = self
            .desktop
            .instance
            .as_ref()
            .and_then(|instance| instance.activation(app.waker()));
        let token = activation.as_ref().and_then(|a| a.activation_token());
        let mut intent = (app.reopened()
            | std::mem::take(&mut self.notifications.show_main)
            | activation.is_some())
        .then_some(Action::Show);
        if let Some(tray) = &self.desktop.tray {
            for action in tray.actions.try_iter() {
                intent = Some(action);
                if matches!(intent, Some(Action::Quit)) {
                    break;
                }
            }
        }
        match intent {
            Some(Action::Quit) => self.guarded_exit(),
            Some(Action::Show) => {
                self.desktop.hidden = false;
                if !self.desktop.warn_quit {
                    self.desktop.pending = None;
                }
                if app.windows().contains(&Window::MAIN) {
                    app.focus_window_with_token(Window::MAIN, token);
                } else {
                    app.open_window(Window::MAIN, crate::window_options(self));
                    if token.is_some() {
                        app.focus_window_with_token(Window::MAIN, token);
                    }
                }
            }
            Some(Action::Hide) if !self.desktop.hidden => {
                self.desktop.pending = Some(CloseAction::Tray);
                app.focus_window(Window::MAIN);
            }
            _ => {}
        }
        if (self.desktop.exiting && !self.any_running())
            || (app.windows().is_empty() && !self.desktop.hidden)
        {
            app.quit();
        }
    }
    pub fn close_dialog(&mut self, ui: &mut Ui<'_>) {
        use CloseAction::*;
        let l = self.data.lang;
        if let Some(tray) = &mut self.desktop.tray {
            tray.refresh(l, self.desktop.hidden);
        }
        let available = self.desktop.tray.is_some() || cfg!(test);
        let mut choice = None;
        match self.desktop.pending.take() {
            Some(Tray) if available => choice = Some(Tray),
            Some(_) if !ui.is_dialog_open("close-pilotdeck") => {
                self.desktop.remember = false;
                ui.open_dialog("close-pilotdeck");
            }
            _ => {}
        }
        if ui.is_dialog_open("close-pilotdeck") {
            ui.dialog("close-pilotdeck")
                .title(l.t("close_heading"))
                .children(|ui| {
                    let active = self.any_running();
                    let guarded = self.desktop.warn_quit || self.schedules_busy();
                    ui.text(l.t(if guarded {
                        "task_quit_warning"
                    } else if !available {
                        "tray_unavailable"
                    } else if active {
                        "close_active"
                    } else {
                        "close_help"
                    }))
                    .w_fill()
                    .line_height(22)
                    .muted();
                    if self.workspaces.has_temporary() {
                        ui.text(l.t("temporary_note"))
                            .text_size(13)
                            .w_fill()
                            .muted();
                    }
                    if !guarded {
                        ui.checkbox(&mut self.desktop.remember, l.t("close_remember"));
                    }
                    ui.row().w_fill().gap(8).pt(6).children(|ui| {
                        if ui.button(l.t("cancel")).ghost().clicked() {
                            ui.close_dialog("close-pilotdeck");
                        }
                        ui.spacer();
                        if ui
                            .button(l.t(if guarded {
                                "task_exit_now"
                            } else {
                                "close_exit"
                            }))
                            .clicked()
                        {
                            choice = Some(Exit);
                        }
                        if ui
                            .button(l.t("close_tray"))
                            .primary()
                            .disabled(!available)
                            .clicked()
                        {
                            choice = Some(Tray);
                        }
                    });
                });
        }
        if !ui.is_dialog_open("close-pilotdeck") && choice.is_none() {
            self.desktop.warn_quit = false;
        }
        if let Some(action) = choice {
            let confirmed = std::mem::take(&mut self.desktop.warn_quit) || self.schedules_busy();
            if ui.is_dialog_open("close-pilotdeck") {
                if self.desktop.remember && !confirmed {
                    self.set_close_action(action);
                }
                ui.close_dialog("close-pilotdeck");
            }
            match action {
                Tray => {
                    self.save_layout();
                    self.desktop.hidden = true;
                    if let Some(tray) = &mut self.desktop.tray {
                        tray.refresh(l, true);
                    }
                    // Wayland cannot hide a mapped surface. Retain the Deck and
                    // reopen just the native window on the next activation.
                    if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some() {
                        ui.close_window();
                    } else {
                        ui.hide_window();
                    }
                }
                Exit => {
                    if confirmed {
                        self.exit_app();
                    } else {
                        self.guarded_exit();
                    }
                    if self.desktop.exiting && !self.any_running() {
                        ui.quit();
                    }
                }
                Ask => unreachable!(),
            }
        }
    }
}
