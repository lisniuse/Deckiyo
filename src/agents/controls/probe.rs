//! Explicit, non-persistent model diagnostics. Never render or store backend
//! output, which can include credential values or raw request headers.
use super::*;
use std::{
    process::Command,
    sync::{Arc, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Probe {
    index: Option<usize>,
    handshake: bool,
    model: String,
    pending: Option<Pending>,
    outcome: Option<(&'static str, u128)>,
    private: bool,
    checks: BTreeMap<(usize, String, bool), &'static str>,
}

struct Pending {
    stop: Arc<AtomicBool>,
    rx: Receiver<(&'static str, u128)>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Probe {
    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn confirm(&mut self, index: usize, model: String) {
        self.dismiss();
        self.index = Some(index);
        self.model = model;
    }

    pub(super) fn handshake(&mut self) {
        self.confirm(0, String::new());
        self.handshake = true;
    }
    pub(super) fn dismiss(&mut self) {
        self.index = None;
        self.handshake = false;
        self.pending = None;
        self.outcome = None;
        self.model.clear();
    }

    pub(super) fn checked_models(
        &self,
        index: usize,
        private: bool,
    ) -> impl Iterator<Item = String> + '_ {
        self.checks
            .keys()
            .filter(move |(i, m, p)| *i == index && *p == private && !m.is_empty())
            .map(|(_, m, _)| m.clone())
    }
    pub(super) fn status(&self, index: usize, id: &str, private: bool) -> &'static str {
        self.checks
            .get(&(index, id.to_owned(), private))
            .copied()
            .unwrap_or("mb_unverified")
    }

    fn complete(&mut self, key: &'static str, ms: u128) {
        self.outcome = Some((key, ms));
        self.pending = None;
        if let Some(index) = self.index
            && !self.handshake
        {
            let status = match key {
                "route_test_ok" => "mb_verified",
                "route_test_unverified" | "mb_alias" | "mb_test_action" => "mb_unverified",
                "mb_acp_ok" | "mb_acp_error" => return,
                "route_test_network" | "route_test_timeout" | "mb_test_limit" => "mb_unverified",
                _ => "mb_unavailable",
            };
            self.checks
                .insert((index, self.model.clone(), self.private), status);
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(p) = &self.pending {
            match p.rx.try_recv() {
                Ok((key, ms)) => self.complete(key, ms),
                Err(mpsc::TryRecvError::Disconnected) => self.complete("mb_test_failed", 0),
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    pub(super) fn render(
        &mut self,
        ui: &mut Ui<'_>,
        deck: &Deck,
        a: Agent,
        index: usize,
        entry: &Entry,
    ) {
        if self.index != Some(index) {
            return;
        }
        let l = deck.data.lang;
        self.poll();
        if self.running() {
            let cancel = ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(l.t("route_testing")).w_fill().text_size(13);
                ui.button(l.t("route_test_cancel"))
                    .small()
                    .ghost()
                    .clicked()
            });
            if cancel {
                self.dismiss()
            }
            ui.request_repaint_after(Duration::from_millis(80));
            return;
        }
        let handshake = a == Agent::Acp || self.handshake;
        let target = if handshake || self.model.is_empty() {
            a.name().to_owned()
        } else {
            format!("{} · {}", a.name(), self.model)
        };
        let private = a == Agent::Jcode && deck.workspaces.temporary(&deck.data.cwd);
        if self.outcome.is_some() && self.private != private {
            self.dismiss();
            return;
        }
        if let Some((key, ms)) = self.outcome {
            ui.text(format!(
                "{target} · {} · {ms} {}",
                l.t(key),
                l.t("route_test_ms")
            ))
            .text_size(13)
            .w_fill();
            return;
        }
        if !deck.agent_available(a) {
            ui.text(l.t("agent_unavailable")).text_size(13).w_fill();
        } else if matches!(a, Agent::Claude | Agent::Codex)
            && !entry.value.is_empty()
            && !credentials::has_env(&entry.extra)
        {
            ui.text(l.t("multi_no_key")).text_size(13).w_fill();
        } else {
            if !handshake && (a.builtin_acp() || a == Agent::Pi) && index == 0 {
                let models = deck.test_models(a);
                if models.is_empty() {
                    ui.text_input(&mut self.model)
                        .placeholder(l.t("agent_default_model"))
                        .aria_label(l.t("mb_test_model"))
                        .w_fill();
                } else {
                    let mut choices = vec![(String::new(), l.t("auto").to_owned())];
                    choices.extend(models.iter().map(|m| (m.clone(), m.clone())));
                    if !self.model.is_empty() && !models.contains(&self.model) {
                        choices.push((self.model.clone(), self.model.clone()));
                    }
                    let items = choices
                        .iter()
                        .map(|(v, t)| (v.as_str(), t.as_str()))
                        .collect::<Vec<_>>();
                    let mut selected = self.model.as_str();
                    ui.select(&mut selected, &items)
                        .aria_label(l.t("mb_test_model"))
                        .w_fill();
                    if selected != self.model {
                        self.model = selected.to_owned();
                    }
                }
            } else if !handshake && entry.models.len() > 1 {
                providers::choose_model(ui, l.t("mb_test_model"), &mut self.model, &entry.models);
            } else {
                ui.text(target).text_size(13).w_fill().truncate();
            }
            let note = if handshake {
                "mb_acp_note"
            } else {
                "mb_test_note"
            };
            ui.text(l.t(note)).text_size(13).w_fill();
            let (run, cancel) = ui.row().gap(6).children(|ui| {
                (
                    ui.button(l.t("mb_test")).small().primary().clicked(),
                    ui.button(l.t("cancel")).small().ghost().clicked(),
                )
            });
            if run {
                let mut preset = (index != 0).then(|| entry.clone());
                if let Some(p) = &mut preset {
                    p.enabled = true
                }
                let launch = Launch {
                    agent: a,
                    images: vec![],
                    acp_mode: None,
                    args: deck.data.agents.args.clone(),
                    profile: Profile {
                        providers: preset.into_iter().collect(),
                        limits: deck.profile(a).limits,
                        diagnostic: true,
                        ..Default::default()
                    },
                };
                let exe = deck.agent_path(a).to_owned();
                let model = self.model.clone();
                self.private = private;
                let stop = Arc::new(AtomicBool::new(false));
                let (tx, rx) = mpsc::channel();
                self.pending = Some(Pending {
                    stop: stop.clone(),
                    rx,
                });
                let wake = ui.waker();
                std::thread::spawn(move || {
                    let started = Instant::now();
                    let result = diagnose(launch, exe, model, private, handshake, &stop);
                    let _ = tx.send((result, started.elapsed().as_millis()));
                    wake.wake();
                });
                ui.request_repaint();
            } else if cancel {
                self.dismiss()
            }
            return;
        }
        if ui.button(l.t("cancel")).small().ghost().clicked() {
            self.dismiss()
        }
    }
}

pub(in crate::agents) fn classify(raw: &str) -> &'static str {
    let text = raw.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if has(&[
        "401",
        "403",
        "unauthorized",
        "invalid api key",
        "authentication",
        "missing provider key",
    ]) {
        "route_test_auth"
    } else if has(&["429", "quota", "rate limit", "insufficient balance"]) {
        "mb_test_limit"
    } else if has(&["timeout", "timed out"]) {
        "route_test_timeout"
    } else if has(&[
        "connection refused",
        "connection reset",
        "dns",
        "network",
        "certificate",
        "unreachable",
    ]) {
        "route_test_network"
    } else {
        "route_test_error"
    }
}

#[cfg(test)]
pub(in crate::agents) fn local_model_check(exe: &Path, agent: Agent, model: &str) -> &'static str {
    assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
    let launch = Launch {
        agent,
        images: vec![],
        args: vec![],
        acp_mode: None,
        profile: Profile {
            diagnostic: true,
            ..Default::default()
        },
    };
    check(
        launch,
        exe.to_owned(),
        model.into(),
        false,
        &AtomicBool::new(false),
    )
}
#[cfg(test)]
fn check(
    launch: Launch,
    exe: PathBuf,
    model: String,
    private: bool,
    stop: &AtomicBool,
) -> &'static str {
    let handshake = launch.agent == Agent::Acp;
    diagnose(launch, exe, model, private, handshake, stop)
}
fn diagnose(
    launch: Launch,
    exe: PathBuf,
    model: String,
    private: bool,
    handshake: bool,
    stop: &AtomicBool,
) -> &'static str {
    let Ok(dir) = tempfile::Builder::new().prefix("deckiyo-check-").tempdir() else {
        return "mb_test_failed";
    };
    if !model.is_empty() && !crate::routes::valid_model_id(&model) {
        return "route_models_invalid";
    }
    let a = launch.agent;
    if a.native() {
        return "mb_test_failed";
    }
    let expected = model.clone();
    let req = Request {
        exe,
        cwd: dir.path().into(),
        model,
        temporary: private || matches!(a, Agent::Claude | Agent::Codex | Agent::Pi | Agent::Muse),
        extra_dirs: vec![],
        lang: Lang::En,
        effort: None,
        session: None,
        provider: String::new(),
        mode: if matches!(a, Agent::Jcode | Agent::Pi) {
            Mode::Chat
        } else {
            Mode::Read
        },
        prompt: "Reply with OK only. Do not use tools.".into(),
    };
    let (_, input) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let context = Context {
                capture: None,
                req: &req,
                launch: &launch,
                tx: &tx,
                stop,
                input: &input,
                wake: None,
            };
            if handshake {
                Channel::run(context, Handshake)
            } else {
                super::super::run(context)
            }
        });
        let start = Instant::now();
        let mut response = false;
        let mut resolved_alias = false;
        let mut launched = false;
        loop {
            if stop.load(Ordering::Acquire) {
                return "route_test_unverified";
            }
            if start.elapsed() >= Duration::from_secs(if a.builtin_acp() { 100 } else { 45 }) {
                stop.store(true, Ordering::Release);
                return "route_test_timeout";
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Text(text)) => response |= !text.trim().is_empty(),
                Ok(Event::Child(_)) => launched = true,
                Ok(Event::ActualModel(id)) if !expected.is_empty() && !id.is_empty() => {
                    resolved_alias |= id != expected;
                }
                Ok(Event::Questions(_) | Event::Tool(_)) => {
                    stop.store(true, Ordering::Release);
                    return "mb_test_action";
                }
                Ok(Event::Error(error)) => {
                    stop.store(true, Ordering::Release);
                    return classify(&error);
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) if !worker.is_finished() => {}
                Err(_) => break,
            }
        }
        match worker.join() {
            Ok(Ok(false)) if handshake => "mb_acp_ok",
            Ok(Ok(false)) if response && resolved_alias => "mb_alias",
            Ok(Ok(false)) if response => "route_test_ok",
            Ok(Ok(_)) => "route_test_unverified",
            Ok(Err(_)) if launched && handshake => "mb_acp_error",
            Ok(Err(message)) if message == Lang::En.t("mb_test_action") => "mb_test_action",
            Ok(Err(message)) if launched => classify(&message),
            Ok(Err(message)) => [
                "jc_private_profile",
                "jc_private_unknown",
                "jc_private_key",
                "jc_profile_header",
                "multi_no_key",
            ]
            .into_iter()
            .find(|k| Lang::En.t(k) == message)
            .unwrap_or("mb_test_failed"),
            _ => "mb_test_failed",
        }
    })
}

// Generic ACP has no portable tool-free or ephemeral prompt mode. Only
// negotiate the protocol and exit before creating a session.
pub(in crate::agents) struct Handshake;
impl Protocol for Handshake {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        if c.launch.agent.builtin_acp() {
            builtin_acp::configure(cmd, c.launch.agent, Mode::Read);
        } else {
            cmd.args(&c.launch.args);
        }
        Ok(())
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        ch.rpc(1,"initialize",json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"Deckiyo","version":env!("CARGO_PKG_VERSION")}}))
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        if !v["method"].is_null() {
            if !v["id"].is_null() {
                return ch.unsupported(v);
            }
        } else if v["id"] == 1 {
            if v["result"]["protocolVersion"] != 1 {
                return Err(ch.error());
            }
            ch.done = true;
        }
        Ok(())
    }
    fn reply(&mut self, ch: &mut Channel<'_>, _: &V, _: &[V]) -> Result<(), String> {
        Err(ch.error())
    }
    fn cancel(&self) -> Option<V> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_categories_never_include_raw_cli_output() {
        for (raw, key) in [
            ("401 Unauthorized: private-token", "route_test_auth"),
            ("429 quota exhausted", "mb_test_limit"),
            (
                "network error https://private.example",
                "route_test_network",
            ),
            ("request timed out", "route_test_timeout"),
            ("unknown private response", "route_test_error"),
        ] {
            assert_eq!(classify(raw), key)
        }
    }

    #[test]
    fn results_are_per_preset_and_per_model_and_do_not_confirm_aliases() {
        let mut probe = Probe::default();
        probe.confirm(1, "alpha".into());
        probe.complete("route_test_ok", 120);
        probe.confirm(1, "beta".into());
        probe.complete("route_test_auth", 240);
        probe.dismiss();
        assert_eq!(probe.status(1, "alpha", false), "mb_verified");
        assert_eq!(probe.status(1, "alpha", true), "mb_unverified");
        assert_eq!(probe.status(1, "beta", false), "mb_unavailable");
        assert_eq!(probe.status(2, "alpha", false), "mb_unverified");
        probe.confirm(1, "alpha".into());
        probe.complete("mb_alias", 240);
        assert_eq!(probe.status(1, "alpha", false), "mb_unverified");
    }

    #[test]
    fn confirmation_is_inert_and_dropping_a_test_requests_cancellation() {
        let mut probe = Probe::default();
        probe.confirm(1, "demo".into());
        assert!(!probe.running());
        let stop = Arc::new(AtomicBool::new(false));
        probe.pending = Some(Pending {
            stop: stop.clone(),
            rx: mpsc::channel().1,
        });
        assert!(probe.running());
        drop(probe);
        assert!(stop.load(Ordering::Acquire));
    }

    #[test]
    #[ignore = "requires the isolated CLI and loopback provider in scripts/test-agents.py"]
    fn diagnostic_loopback() {
        assert_eq!(env::var("DECKIYO_ISOLATED").unwrap(), "1");
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        assert!(cwd.join(".deckiyo-loopback").exists());
        let base = env::var("ANTHROPIC_BASE_URL").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        assert_eq!(env::var("ANTHROPIC_API_KEY").unwrap(), "offline-test");
        let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
        let python = PathBuf::from(env::var_os("TEST_PYTHON").unwrap());
        for (version, expected) in [(1, "mb_acp_ok"), (2, "mb_acp_error")] {
            let sample = r#"import json, sys
req = json.loads(sys.stdin.readline())
assert req["method"] == "initialize" and req["params"]["protocolVersion"] == 1
print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"protocolVersion":int(sys.argv[1])}}),flush=True)
"#;
            let handshake = Launch {
                agent: Agent::Acp,
                images: vec![],
                acp_mode: None,
                args: vec![
                    "-I".into(),
                    "-S".into(),
                    "-c".into(),
                    sample.into(),
                    version.to_string(),
                ],
                profile: Profile {
                    diagnostic: true,
                    ..Default::default()
                },
            };
            assert_eq!(
                check(
                    handshake,
                    python.clone(),
                    String::new(),
                    false,
                    &AtomicBool::new(false)
                ),
                expected
            );
        }
        let (agent, model, value) = match env::var("TEST_AGENT").unwrap().as_str() {
            "codex" => (Agent::Codex, "gpt-5.4", format!("{base}/v1")),
            "claude" => (Agent::Claude, "claude-sonnet-4-5", base),
            "jcode" => (Agent::Jcode, "claude-opus-4-6", "anthropic-api".into()),
            _ => panic!("unsupported backend"),
        };
        let p = Entry {
            name: "test".into(),
            value,
            extra: "ANTHROPIC_API_KEY".into(),
            enabled: true,
            model: model.into(),
            ..Default::default()
        };
        let launch = Launch {
            agent,
            images: vec![],
            args: vec![],
            acp_mode: None,
            profile: Profile {
                providers: vec![p],
                limits: serde_json::from_value(json!({
                    "tokens": 8192, "retries": 0, "stream_retries": 1, "backoff": 4
                }))
                .unwrap(),
                diagnostic: true,
                ..Default::default()
            },
        };
        if agent == Agent::Jcode {
            for (route, id, private) in [
                ("profile:studio", model, true),
                ("profile:studio", model, false),
                ("profile:gateway", "test-model", true),
            ] {
                let mut profile = launch.profile.clone();
                profile.providers[0].value = route.into();
                profile.providers[0].model = id.into();
                assert_eq!(
                    check(
                        Launch {
                            agent,
                            images: vec![],
                            args: vec![],
                            acp_mode: None,
                            profile
                        },
                        exe.clone(),
                        id.into(),
                        private,
                        &AtomicBool::new(false)
                    ),
                    "route_test_ok",
                    "{route}, temporary={private}"
                );
            }
            super::super::super::picker::check_private_profile(&exe, &cwd);
        }
        assert_eq!(
            check(launch, exe, model.into(), false, &AtomicBool::new(false)),
            "route_test_ok"
        );
    }
}
