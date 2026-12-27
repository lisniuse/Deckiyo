//! Run the same explicit one-token request as CodeWhale's provider diagnostic.
//! The full report contains private diagnostics. Keep only the verdict and duration.
use super::*;
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use toml_edit::DocumentMut;

const UNVERIFIED: &str = "route_test_unverified";
const FAILED: &str = "route_test_error";
const LAUNCH: &str = "route_test_launch";
const TIMEOUT: &str = "route_test_timeout";
const OK: &str = "route_test_ok";
const LIMIT: Duration = Duration::from_secs(30);

fn verdict(report: &str, id: &str, model: &str) -> &'static str {
    let Some((_, tail)) = report.split_once("API Connectivity:") else {
        return UNVERIFIED;
    };
    let check = tail
        .split("Search Provider Reachability:")
        .next()
        .unwrap_or_default();
    let field = |name: &str| {
        check
            .lines()
            .find_map(|s| s.trim().trim_start_matches('·').trim().strip_prefix(name))
            .and_then(|s| s.split_whitespace().next())
    };
    if field("provider:") != Some(id) || field("model:") != Some(model) {
        return UNVERIFIED;
    }
    if check
        .lines()
        .any(|s| s.trim() == "✓ API connection successful")
    {
        return if id == "ds4" {
            "route_test_catalog"
        } else {
            OK
        };
    }
    let message = check.to_ascii_lowercase();
    if message.contains("not checked") {
        "route_test_skipped"
    } else if message.contains("no answer in time") || message.contains("timed out") {
        TIMEOUT
    } else if message.contains("invalid api key")
        || message.contains("key lacks permissions")
        || message.contains("missing api key")
        || message.contains("unauthorized")
        || message.contains("forbidden")
    {
        "route_test_auth"
    } else if message.contains("dns resolution failed")
        || message.contains("connection failed. check firewall")
    {
        "route_test_network"
    } else if message.contains("api connection failed") {
        FAILED
    } else {
        UNVERIFIED
    }
}

fn run(
    exe: &Path,
    path: &Path,
    p: &Provider,
    model: &str,
    stop: &AtomicBool,
) -> Result<&'static str, &'static str> {
    if !valid_id(&p.id)
        || model.is_empty()
        || model.starts_with('-')
        || model.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err("route_invalid");
    }
    let start = Instant::now();
    let mut locate = codewhale_command(exe);
    locate.args(["--no-project-config", "config", "path"]);
    let (ok, location) = capture(locate, stop, start)?;
    if !ok || !path.is_absolute() || path.is_symlink() || Path::new(location.trim()) != path {
        return Err("route_conflict");
    }
    let mut config = match fs::read_to_string(path) {
        Ok(text) => text.parse::<DocumentMut>().map_err(|_| LAUNCH)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DocumentMut::new(),
        Err(_) => return Err(LAUNCH),
    };
    if p.fingerprint(&config) != p.revision {
        return Err("route_conflict");
    }
    // The doctor --provider flag rejects named custom gateways. Select the
    // provider on a private copy, never activating it in the user's profile.
    config["provider"] = toml_edit::value(&p.id);
    let dir = tempfile::Builder::new()
        .prefix(".pilotdeck-check-")
        .tempdir_in(path.parent().ok_or(LAUNCH)?)
        .map_err(|_| LAUNCH)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).map_err(|_| LAUNCH)?;
    }
    let staged = dir.path().join("config.toml");
    fs::write(&staged, config.to_string()).map_err(|_| LAUNCH)?;
    if stop.load(Ordering::Acquire) {
        return Err(UNVERIFIED);
    }
    let mut cmd = codewhale_command(exe);
    cmd.current_dir(dir.path())
        .arg("--no-project-config")
        .arg("--config")
        .arg(&staged)
        .env_remove("CODEWHALE_PROVIDER")
        .env_remove("DEEPSEEK_PROVIDER")
        .args([
            "--model",
            model,
            "doctor",
            "--full",
            "--probe-api",
            "--probe-local",
        ]);
    let (success, report) = capture(cmd, stop, start)?;
    let outcome = verdict(&report, &p.id, model);
    if !success && matches!(outcome, OK | UNVERIFIED | "route_test_catalog") {
        return Err(LAUNCH);
    }
    Ok(outcome)
}

fn capture(
    mut cmd: std::process::Command,
    stop: &AtomicBool,
    start: Instant,
) -> Result<(bool, String), &'static str> {
    if stop.load(Ordering::Acquire) || start.elapsed() >= LIMIT {
        return Err(TIMEOUT);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut process = engine::TurnProcess::spawn(cmd).map_err(|_| LAUNCH)?;
    #[cfg(windows)]
    process.kill_with_owner();
    let pipe = process.child.stdout.take().ok_or(LAUNCH)?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut report = String::new();
        if pipe
            .take(2 * 1024 * 1024)
            .read_to_string(&mut report)
            .is_ok()
        {
            let _ = tx.send(report);
        }
    });
    loop {
        if stop.load(Ordering::Acquire) || start.elapsed() >= LIMIT {
            let _ = process.interrupt();
            let _ = process.child.wait();
            return Err(TIMEOUT);
        }
        match process.child.try_wait() {
            Ok(Some(status)) => {
                let text = rx
                    .recv_timeout(LIMIT.saturating_sub(start.elapsed()))
                    .map_err(|_| LAUNCH)?;
                return Ok((status.success(), text));
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(_) => {
                let _ = process.interrupt();
                let _ = process.child.wait();
                return Err(LAUNCH);
            }
        }
    }
}

struct Running {
    stop: Arc<AtomicBool>,
    rx: Receiver<(&'static str, Duration)>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(super) struct Test {
    current: Option<Running>,
    result: Option<(&'static str, Duration)>,
    model: String,
}
impl Test {
    pub(super) fn running(&self) -> bool {
        self.current.is_some()
    }
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(super) fn poll(&mut self, ui: &mut Ui<'_>) {
        if let Some(current) = &self.current {
            match current.rx.try_recv() {
                Ok(result) => {
                    self.current = None;
                    self.result = Some(result);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.current = None;
                    self.result = Some((LAUNCH, Duration::ZERO));
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(80))
                }
            }
        }
    }
}

impl Routes {
    pub(super) fn can_test(&self) -> bool {
        self.idx
            .and_then(|i| self.items.get(i))
            .is_some_and(|saved| {
                !self.form.advanced_changed
                    && self.secret.is_empty()
                    && self.form.revision == saved.revision
                    && self.form.id == saved.id
                    && (!saved.custom || !saved.url.is_empty())
                    && self.form.url == saved.url
                    && self.form.selected_wire == saved.selected_wire
                    && self.loading.is_none()
                    && self.saving.is_none()
            })
    }
    pub(super) fn run_test(&mut self, exe: &Path, model: String) {
        if !self.can_test() || self.test.running() {
            return;
        }
        let Some(index) = self.idx else {
            return;
        };
        let provider = self.items[index].clone();
        let exe = exe.to_owned();
        let config = self.path.clone();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        self.test = Test {
            current: Some(Running { rx, stop }),
            result: None,
            model: model.clone(),
        };
        thread::spawn(move || {
            let start = Instant::now();
            let key = run(&exe, &config, &provider, model.trim(), &flag).unwrap_or_else(|key| key);
            let _ = tx.send((key, start.elapsed()));
        });
    }
    pub(super) fn test_controls(&mut self, ui: &mut Ui<'_>, exe: &Path, l: Lang) {
        let t = ui.theme();
        let can_test = self.can_test();
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            if self.test.running() {
                ui.spinner().size(15);
                ui.text(format!("{} {}", l.t("route_testing"), self.test.model))
                    .text_size(13)
                    .truncate()
                    .w_fill();
                if ui
                    .button(l.t("route_test_cancel"))
                    .small()
                    .outline()
                    .clicked()
                {
                    self.test.reset();
                }
            } else {
                if let Some((key, elapsed)) = self.test.result {
                    let color = match key {
                        OK => t.success,
                        "route_test_skipped" | "route_test_catalog" | UNVERIFIED => t.warning,
                        _ => t.danger,
                    };
                    ui.column().gap(2).w_fill().children(|ui| {
                        ui.text(l.t(key)).text_color(color).text_size(13).w_fill();
                        ui.text(format!(
                            "{} {}  ·  {}",
                            elapsed.as_millis(),
                            l.t("route_test_ms"),
                            self.test.model
                        ))
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate();
                    });
                } else {
                    ui.text(l.t(if can_test {
                        "route_test_note"
                    } else {
                        "route_test_save"
                    }))
                    .text_size(12)
                    .muted()
                    .w_fill();
                }
                if ui
                    .button(l.t("route_test"))
                    .icon(I::Play)
                    .outline()
                    .tooltip(l.t("route_test_note"))
                    .disabled(!can_test || self.form.model.trim().is_empty())
                    .clicked()
                {
                    self.run_test(exe, self.form.model.clone());
                    ui.request_repaint();
                }
            }
        });
    }
}

#[cfg(test)]
impl Test {
    pub(super) fn successful(&self) -> bool {
        let (key, _) = self.result.unwrap();
        assert!(matches!(key, OK | FAILED | "route_test_auth"), "{key}");
        key == OK
    }
}

#[test]
fn requires_exact_target_and_positive_result() {
    let check = |msg: &str| {
        verdict(
            &format!(
                "API Connectivity:\n · provider: test (configured)\n · model: first (resolved)\n{msg}\nSearch Provider Reachability:\n✓ API connection successful"
            ),
            "test",
            "first",
        )
    };
    assert_eq!(check("✓ API connection successful"), OK);
    assert_eq!(check("✗ API connection failed"), FAILED);
    assert_eq!(
        check("✗ API connection failed. Invalid API key"),
        "route_test_auth"
    );
    assert_eq!(check("✗ API check got no answer in time"), TIMEOUT);
    assert_eq!(
        check("Live OAuth connectivity not checked"),
        "route_test_skipped"
    );
    assert_eq!(check(""), UNVERIFIED);
    assert_eq!(
        verdict(
            "API Connectivity:\n · provider: other\n · model: first\n✓ API connection successful",
            "test",
            "first"
        ),
        UNVERIFIED
    );
}
