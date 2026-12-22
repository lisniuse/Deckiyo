//! The output ceiling is a per-process override. Retry settings live in
//! CodeWhale's shared config and may also be edited outside PilotDeck.
use super::*;
use std::{
    fs,
    io::Write,
    num::NonZeroU32,
    path::Path,
    sync::mpsc::{self, Receiver},
    thread,
};
use toml_edit::{DocumentMut, Item, Table, Value};

type Result<T> = std::result::Result<T, &'static str>;
const TABLE: &str = "reasoning_only";
const ENABLED: &str = "on_output_limit";
const COUNT: &str = "max_reprompts";
const DEFAULT_RETRIES: u32 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Retry {
    enabled: Option<bool>,
    count: Option<u32>,
}
fn read(path: &Path) -> Result<(Option<String>, DocumentMut, Retry)> {
    if !path.is_absolute() || path.is_symlink() || path.file_name() != Some("config.toml".as_ref())
    {
        return Err("toml_failed");
    }
    let raw = match fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err("toml_failed"),
    };
    let doc = raw
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| "toml_failed")?;
    let mut retry = Retry::default();
    if let Some(item) = doc.get(TABLE) {
        let table = item.as_table_like().ok_or("toml_failed")?;
        if let Some(value) = table.get(ENABLED) {
            retry.enabled = Some(value.as_bool().ok_or("toml_failed")?);
        }
        if let Some(value) = table.get(COUNT) {
            retry.count = Some(
                value
                    .as_integer()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("toml_failed")?,
            );
        }
    }
    Ok((raw, doc, retry))
}

fn write_retry(path: &Path, expected: Retry, next: Retry) -> Result<()> {
    let (before, mut doc, current) = read(path)?;
    if expected != current {
        return Err("route_conflict");
    }
    if current == next {
        return Ok(());
    }
    if !doc.contains_key(TABLE) {
        doc[TABLE] = Item::Table(Table::new());
    }
    let table = doc[TABLE].as_table_like_mut().ok_or("toml_failed")?;
    for (key, value) in [
        (ENABLED, next.enabled.map(Value::from)),
        (COUNT, next.count.map(|n| Value::from(i64::from(n)))),
    ] {
        if let Some(mut value) = value {
            if let Some(old) = table.get(key).and_then(Item::as_value) {
                *value.decor_mut() = old.decor().clone();
            }
            table.insert(key, Item::Value(value));
        } else {
            table.remove(key);
        }
    }
    let parent = path.parent().ok_or("toml_failed")?;
    fs::create_dir_all(parent).map_err(|_| "toml_failed")?;
    let mut out = tempfile::NamedTempFile::new_in(parent).map_err(|_| "toml_failed")?;
    out.write_all(doc.to_string().as_bytes())
        .and_then(|_| out.as_file().sync_all())
        .map_err(|_| "toml_failed")?;
    if read(path)?.0 != before {
        return Err("route_conflict");
    }
    if before.is_some() {
        out.persist(path).map_err(|_| "toml_failed")?;
    } else {
        out.persist_noclobber(path).map_err(|_| "toml_failed")?;
    }
    Ok(())
}

struct Source {
    path: PathBuf,
    saved: Retry,
}
pub(super) struct Form {
    exe: PathBuf,
    loading: Option<Receiver<Result<Source>>>,
    source: Option<Source>,
    cap: String,
    enabled: bool,
    count: String,
    reset: bool,
    error: Option<&'static str>,
    checking: Option<Receiver<std::time::Instant>>,
}
impl Form {
    fn new(s: &state::Store) -> Self {
        Self {
            exe: s.exe.clone(),
            loading: None,
            source: None,
            cap: s
                .max_output_tokens
                .map(|n| n.to_string())
                .unwrap_or_default(),
            enabled: false,
            count: DEFAULT_RETRIES.to_string(),
            reset: false,
            error: None,
            checking: None,
        }
    }
    fn load(s: &state::Store, wake: cpui::Waker) -> Self {
        let mut form = Self::new(s);
        let exe = form.exe.clone();
        let (tx, rx) = mpsc::channel();
        form.loading = Some(rx);
        thread::spawn(move || {
            let _ = tx.send((|| {
                if !exe.is_file() {
                    return Err("output_unavailable");
                }
                let path = routes::config_path(&exe).ok_or("output_unavailable")?;
                let saved = read(&path)?.2;
                Ok(Source { path, saved })
            })());
            wake.wake();
        });
        form
    }
    fn loaded(&mut self, source: Source) {
        self.count = source.saved.count.unwrap_or(DEFAULT_RETRIES).to_string();
        self.enabled = source.saved.enabled.unwrap_or(false);
        self.source = Some(source);
    }
    fn values(&self) -> Result<(Option<NonZeroU32>, Retry)> {
        let cap = match self.cap.trim() {
            "" => Some(state::DEFAULT_OUTPUT_TOKENS),
            text => Some(text.parse::<NonZeroU32>().map_err(|_| "output_invalid")?),
        };
        let count = self
            .count
            .trim()
            .parse::<u32>()
            .map_err(|_| "output_retry_invalid")?;
        let mut retry = if self.reset {
            Retry::default()
        } else {
            self.source.as_ref().map(|s| s.saved).unwrap_or_default()
        };
        if self.enabled != retry.enabled.unwrap_or(false) {
            retry.enabled = Some(self.enabled);
        }
        if count != retry.count.unwrap_or(DEFAULT_RETRIES) {
            retry.count = Some(count);
        }
        Ok((cap, retry))
    }
    fn apply(&mut self, app: &mut Deck) -> Result<()> {
        let (cap, retry) = self.values()?;
        let old = app.data.max_output_tokens;
        let changed = old != cap;
        if changed {
            app.data.max_output_tokens = cap;
            if !app.save_preferences() {
                app.data.max_output_tokens = old;
                return Err("save_fail");
            }
        }
        if let Some(source) = &mut self.source
            && source.saved != retry
        {
            if let Err(e) = write_retry(&source.path, source.saved, retry) {
                if changed {
                    app.data.max_output_tokens = old;
                    if !app.save_preferences() {
                        return Err("save_fail");
                    }
                }
                return Err(e);
            }
            source.saved = retry;
        }
        self.cap = cap.unwrap_or(state::DEFAULT_OUTPUT_TOKENS).to_string();
        self.reset = false;
        app.output_changed();
        Ok(())
    }
}

impl Deck {
    pub(super) fn output_controls(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let mut form = self
            .prefs
            .output
            .take()
            .filter(|f| f.exe == self.data.exe)
            .unwrap_or_else(|| Form::load(&self.data, ui.waker()));
        if let Some(rx) = &form.loading {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    form.loading = None;
                    match result.unwrap_or(Err("output_unavailable")) {
                        Ok(source) => form.loaded(source),
                        Err(key) => form.error = Some(key),
                    }
                }
            }
        }
        if let Some(rx) = &form.checking {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    form.checking = None;
                    // A check finished while another page was shown may now be stale.
                    if result.is_ok_and(|at| at.elapsed() < Duration::from_secs(2))
                        && ui.is_dialog_open("prefs")
                        && self.can_restart_for_output()
                    {
                        self.restart_for_output(ui.waker());
                    } else {
                        form.error = Some("output_busy");
                    }
                }
            }
        }
        let checking = form.checking.is_some();
        field(ui, l.t("output_limit"), l.t("output_limit_help"), |ui| {
            if ui
                .text_input(&mut form.cap)
                .w(112)
                .placeholder(state::DEFAULT_OUTPUT_TOKENS.to_string())
                .clearable()
                .aria_label(l.t("output_limit"))
                .disabled(checking)
                .changed()
            {
                form.error = None;
            }
        });
        line(ui);
        if form.loading.is_some() {
            ui.row().w_fill().h(44).gap(8).children(|ui| {
                ui.spinner().size(14);
                ui.text(l.t("loading")).muted();
            });
        } else if form.source.is_some() {
            field(ui, l.t("output_retry"), l.t("output_retry_help"), |ui| {
                if ui
                    .switch(&mut form.enabled, "")
                    .aria_label(l.t("output_retry"))
                    .disabled(checking)
                    .changed()
                {
                    form.error = None;
                }
            });
            line(ui);
            field(
                ui,
                l.t("output_retries"),
                l.t("output_retries_help"),
                |ui| {
                    if ui
                        .text_input(&mut form.count)
                        .w(80)
                        .aria_label(l.t("output_retries"))
                        .disabled(checking)
                        .changed()
                    {
                        form.error = None;
                    }
                },
            );
            line(ui);
        }
        let values = form.values();
        let dirty = values.is_ok_and(|(n, r)| {
            n != self.data.max_output_tokens || form.source.as_ref().is_some_and(|s| s.saved != r)
        });
        let t = ui.theme();
        ui.column().w_fill().py(8).gap(7).children(|ui| {
            let unavailable =
                (form.source.is_none() && form.loading.is_none()).then_some("output_unavailable");
            if let Some(key) = values.err().or(form.error).or(unavailable) {
                ui.text(l.t(key))
                    .w_fill()
                    .text_size(12)
                    .text_color(t.danger);
            } else if form.enabled && form.count.trim().parse::<u32>() == Ok(0) {
                ui.text(l.t("output_zero"))
                    .w_fill()
                    .text_size(12)
                    .text_color(t.warning);
            }
            ui.row().w_fill().gap(6).children(|ui| {
                if ui
                    .button(l.t("reset"))
                    .ghost()
                    .disabled(checking || form.loading.is_some())
                    .clicked()
                {
                    form.reset = true;
                    form.cap = state::DEFAULT_OUTPUT_TOKENS.to_string();
                    form.enabled = false;
                    form.count = DEFAULT_RETRIES.to_string();
                    form.error = None;
                }
                if !checking && form.loading.is_none() && icon(ui, I::Refresh, l.t("refresh")) {
                    form = Form::load(&self.data, ui.waker());
                }
                ui.spacer();
                if ui
                    .button(l.t("output_save"))
                    .primary()
                    .disabled(!dirty || checking || form.loading.is_some())
                    .clicked()
                {
                    match form.apply(self) {
                        Ok(()) => {
                            form.error = None;
                            ui.toast(l.t(if self.output_pending() {
                                "output_pending"
                            } else {
                                "saved"
                            }));
                        }
                        Err(key) => form.error = Some(key),
                    }
                }
            });
            if self.output_pending() {
                line(ui);
                let idle = self.can_restart_for_output();
                field(
                    ui,
                    l.t("output_pending"),
                    l.t(if idle {
                        "output_restart_help"
                    } else {
                        "output_busy"
                    }),
                    |ui| {
                        if checking {
                            ui.spinner().size(15);
                        } else if ui
                            .button(l.t("output_restart"))
                            .icon(I::Refresh)
                            .disabled(!idle || dirty)
                            .clicked()
                            && let Some(api) = self.chat_api()
                        {
                            let (tx, rx) = mpsc::channel();
                            form.error = None;
                            form.checking = Some(rx);
                            let wake = ui.waker();
                            thread::spawn(move || {
                                if api.scheduler_idle() {
                                    let _ = tx.send(std::time::Instant::now());
                                }
                                drop(tx);
                                wake.wake();
                            });
                        }
                    },
                );
            }
        });
        self.prefs.output = Some(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_control, preview};

    impl Deck {
        pub(crate) fn preview_output_settings(&mut self, path: PathBuf) {
            let mut form = Form::new(&self.data);
            form.loaded(Source {
                path,
                saved: Retry::default(),
            });
            form.cap = "131072".into();
            form.enabled = true;
            form.count = "1".into();
            self.prefs.output = Some(form);
        }
    }

    #[test]
    fn saves_output_from_settings_and_resets_without_touching_other_keys() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("config.toml");
        fs::write(
            &file,
            "# keep\nmodel = 'demo'\n[reasoning_only]\nreprompt_message = 'keep me'\n",
        )
        .unwrap();
        let mut app = Deck::new();
        app.file = Some(temp.path().join("pilot"));
        fs::create_dir(app.file.as_ref().unwrap()).unwrap();
        app.data.cwd = "PilotDeck".into();
        app.data.lang = Lang::Zh;
        app.version = "0.10.5".into();
        app.data.exe = "codewhale".into();
        let mut t = theme(false);
        t.motion = 0.;
        let mut ctx = cpui::Context::new(t);
        let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        let mut form = Form::new(&app.data);
        form.loaded(Source {
            path: file.clone(),
            saved: Retry::default(),
        });
        form.cap = "131072".into();
        form.count = "1".into();
        app.prefs.output = Some(form);
        app.prefs.query = app.data.lang.t("output_group").into();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "output_retry");
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "outputzh");
        click_control(&mut ctx, &mut canvas, &mut app, "output_save");
        let stored = || {
            serde_json::from_slice::<state::Store>(
                &fs::read(temp.path().join("pilot/config.json")).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(stored().max_output_tokens, NonZeroU32::new(131072));
        assert_eq!(
            read(&file).unwrap().2,
            Retry {
                enabled: Some(true),
                count: Some(1)
            }
        );
        app.data.lang = Lang::En;
        app.prefs.query = "max_reprompts".into();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "outputen");
        click_control(&mut ctx, &mut canvas, &mut app, "reset");
        click_control(&mut ctx, &mut canvas, &mut app, "output_save");
        assert_eq!(stored().max_output_tokens, NonZeroU32::new(524288));
        assert_eq!(read(&file).unwrap().2, Retry::default());
        let text = fs::read_to_string(file).unwrap();
        assert!(
            text.contains("# keep")
                && text.contains("reprompt_message = 'keep me'")
                && text.contains("model = 'demo'")
        );
    }

    #[test]
    fn validates_inputs_and_preserves_concurrent_changes() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("config.toml");
        let mut app = Deck::new();
        app.file = Some(temp.path().to_owned());
        let mut form = Form::new(&app.data);
        form.loaded(Source {
            path: file.clone(),
            saved: Retry::default(),
        });
        assert_eq!(form.cap, "524288");
        form.cap.clear();
        assert_eq!(form.values().unwrap().0, Some(state::DEFAULT_OUTPUT_TOKENS));
        for invalid in ["0", "-1", "abc", "3.5", "4294967296"] {
            form.cap = invalid.into();
            assert_eq!(form.values(), Err("output_invalid"));
        }
        form.cap = "8192".into();
        form.count = "-1".into();
        assert_eq!(form.values(), Err("output_retry_invalid"));
        form.count = "0".into();
        assert_eq!(form.values().unwrap().1.count, Some(0));
        fs::write(&file, "[reasoning_only]\nmax_reprompts = 4 # external\n").unwrap();
        assert_eq!(form.apply(&mut app), Err("route_conflict"));
        assert_eq!(
            app.data.max_output_tokens,
            Some(state::DEFAULT_OUTPUT_TOKENS)
        );
        let saved: state::Store =
            serde_json::from_slice(&fs::read(temp.path().join("config.json")).unwrap()).unwrap();
        assert_eq!(saved.max_output_tokens, Some(state::DEFAULT_OUTPUT_TOKENS));
        let prior = read(&file).unwrap().2;
        assert_eq!(prior.count, Some(4));
        write_retry(
            &file,
            prior,
            Retry {
                enabled: Some(true),
                count: Some(0),
            },
        )
        .unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("0 # external"));
        fs::write(&file, "[reasoning_only]\nmax_reprompts = 'x'\n").unwrap();
        assert!(read(&file).is_err());
    }

    #[test]
    #[ignore = "requires isolated scripts/test-questions.py --output"]
    fn native_output() {
        let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
        assert!(root.join("isolated-questions").is_file());
        assert_eq!(crate::history::home().unwrap(), root.join("state"));
        assert!(
            std::env::var("PILOTDECK_STUB")
                .unwrap()
                .starts_with("http://127.0.0.1:")
        );
        let mut app = Deck::new();
        app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
        app.file = Some(root.join("pilot"));
        fs::create_dir(root.join("pilot")).unwrap();
        app.data.cwd = root.join("project");
        app.routes.active = "deepseek".into();
        let wake = cpui::Waker::new(|| {});
        let ready = |app: &mut Deck| {
            for _ in 0..400 {
                app.manage_tick(wake.clone());
                if let Some(api) = app.chat_api() {
                    assert!(api.scheduler_idle());
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("service not ready");
        };
        ready(&mut app);
        let mut form = Form::load(&app.data, wake.clone());
        let source = form
            .loading
            .take()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap();
        assert_eq!(source.path, root.join("state/config.toml"));
        form.loaded(source);
        for (cap, enabled, prompt) in [
            ("131072", true, "output-retry"),
            ("8192", false, "output-stop"),
        ] {
            form.cap = cap.into();
            form.count = "1".into();
            form.enabled = enabled;
            form.apply(&mut app).unwrap();
            assert!(app.can_restart_for_output());
            app.restart_for_output(wake.clone());
            ready(&mut app);
            assert!(!app.output_pending());
            app.switch(None);
            app.set_effort(Some(crate::effort::Effort::Medium));
            app.draft = prompt.into();
            app.send();
            app.output_changed();
            assert!(!app.can_restart_for_output());
            for _ in 0..600 {
                app.poll();
                if !app.any_running() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(!app.any_running());
            let turn = &app.data.chats[0].turns[0];
            if enabled {
                assert_eq!(turn.answer, "recovered", "{}", turn.error);
                app.switch(None);
                app.switch(Some(0));
                assert_eq!(app.effort, Some(crate::effort::Effort::Medium));
                app.set_effort(Some(crate::effort::Effort::Low));
                app.switch(None);
                app.switch(Some(0));
                app.draft = "resume-low".into();
                app.send();
                for _ in 0..600 {
                    app.poll();
                    if !app.any_running() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                assert!(!app.any_running());
                assert_eq!(app.data.chats[0].turns.last().unwrap().answer, "resumed");
            } else {
                assert!(turn.error.contains("output limit"), "{}", turn.error);
            }
        }
    }
}
