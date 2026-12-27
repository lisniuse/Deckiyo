use super::*;
use crate::engine;
use source::Origin;
use std::{fs, path::Path};

fn put(p: &Path, bytes: &[u8]) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, bytes).unwrap();
}

fn package(root: &Path, name: &str, executable: &str) -> PathBuf {
    let modules = root.join(if cfg!(windows) {
        "node_modules"
    } else {
        "lib/node_modules"
    });
    put(
        &root.join(if cfg!(windows) {
            "node.exe"
        } else {
            "bin/node"
        }),
        &[],
    );
    put(
        &modules.join("npm/package.json"),
        br#"{"name":"npm","version":"12.0.0"}"#,
    );
    put(&modules.join("npm/bin/npm-cli.js"), &[]);
    let dir = modules.join(name);
    put(
        &dir.join("package.json"),
        format!(r#"{{"name":"{name}","version":"1.0.0"}}"#).as_bytes(),
    );
    let installed = dir
        .join("bin")
        .join(format!("{executable}{}", env::consts::EXE_SUFFIX));
    put(&installed, &[]);
    if cfg!(windows) && executable == "pi" {
        put(&dir.join("dist/cli.js"), &[]);
        put(&root.join("pi.cmd"), &[]);
        root.join("pi.cmd")
    } else {
        installed
    }
}

#[test]
fn npm_requires_verified_location_and_installed_package_and_compatible_version() {
    for (a, name, exe) in [
        (Agent::Codex, "@openai/codex", "codex"),
        (Agent::Claude, "@anthropic-ai/claude-code", "claude"),
        (Agent::OpenCode, "@opencode/cli", "opencode"),
        (Agent::OpenCode, "opencode-ai", "opencode"),
        (Agent::Pi, "@earendil-works/pi-coding-agent", "pi"),
        (Agent::Pi, "@mariozechner/pi-coding-agent", "pi"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = package(dir.path(), name, exe);
        let origin = source::detect(a, &path);
        assert!(matches!(origin, Origin::Npm(_)), "{a:?}: {origin:?}");
        assert!(origin.grant(a, &path, &Version::new(2, 0, 0)).is_none());
        let mut slot = Slot {
            release: releases::Releases::fixture(
                a,
                &path,
                Version::new(1, 0, 0),
                Version::new(1, 1, 0),
            ),
            ..Default::default()
        };
        let grant = slot.bind(a, &path).unwrap();
        assert_eq!(grant.source, name);
        assert!(grant.pinned());
        assert_eq!(grant.root, dir.path().canonicalize().unwrap());
        let request = slot.update(&grant).unwrap();
        assert_eq!(request.target, Version::new(1, 1, 0));
        let plugin = path
            .parent()
            .unwrap()
            .join(format!("foreign{}", env::consts::EXE_SUFFIX));
        put(&plugin, &[]);
        assert!(matches!(source::detect(a, &plugin), Origin::Managed(_)));
        let modules = dir.path().join(if cfg!(windows) {
            "node_modules"
        } else {
            "lib/node_modules"
        });
        put(
            &modules.join(name).join("package.json"),
            br#"{"name":"some-other-product","version":"1.0.0"}"#,
        );
        assert!(matches!(source::detect(a, &path), Origin::Managed(_)));
        slot.refresh(a, &dir.path().join("another-binary"));
        assert!(slot.release.versions().is_none());
    }
    for target in ["1.0.0", "0.9.9", "1.1.0-beta.1", "1.1.0+private", "2.0.0"] {
        assert!(!allowed(
            Agent::Codex,
            &Version::new(1, 0, 0),
            &Version::parse(target).unwrap()
        ));
    }
}

#[test]
fn independent_update_policies_are_opt_in_and_bind_the_path() {
    let mut app = Deck::new();
    let dir = tempfile::tempdir().unwrap();
    app.file = Some(dir.path().into());
    let exe = package(dir.path(), "@openai/codex", "codex");
    assert!(app.data.agents.cli_updates.is_empty());
    let a = Agent::Codex;
    let grant = source::detect(a, &exe)
        .grant(a, &exe, &Version::new(1, 0, 0))
        .unwrap();
    let policy = Policy {
        path: exe.clone(),
        install: Some(grant.clone()),
    };
    assert!(app.cli_policy(a, Some(policy)));
    assert_eq!(app.data.agents.cli_updates.len(), 1);
    let stored: crate::state::Store =
        serde_json::from_slice(&fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(stored.agents.cli_updates[&a].install.as_ref(), Some(&grant));
    assert!(app.cli_policy(a, None));
    assert!(app.data.agents.cli_updates.is_empty());
    let persisted: crate::state::Store =
        serde_json::from_slice(&fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert!(persisted.agents.cli_updates.is_empty());
}

#[test]
fn active_cli_and_installation_are_mutually_exclusive_even_through_alias() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("shared");
    put(&exe, &[]);
    let active = Lease::using(Agent::Acp, &exe).unwrap();
    assert!(Lease::claim(Agent::Pi, &exe, true).is_none());
    drop(active);
    let updating = Lease::claim(Agent::Acp, &exe, true).unwrap();
    assert!(Lease::using(Agent::Pi, &exe).is_none());
    drop(updating);
    assert!(Lease::using(Agent::Pi, &exe).is_some());
}

#[test]
#[ignore = "Compiles an isolated mock provider and updater with rustc; no network, provider or package manager"]
fn isolated_cli_lifecycle() {
    let demo = tempfile::tempdir().unwrap();
    let base = demo.path();
    let mock = base.join(format!("fixture{}", env::consts::EXE_SUFFIX));
    let status = engine::command(Path::new("rustc"))
        .args(["--edition=2024", "scripts/fixtures/cli-lifecycle.rs", "-o"])
        .arg(&mock)
        .status()
        .unwrap();
    assert!(status.success());
    let path = package(base, "@openai/codex", "codex");
    let node = base.join(if cfg!(windows) {
        "node.exe"
    } else {
        "bin/node"
    });
    fs::copy(&mock, &node).unwrap();
    fs::copy(&mock, &path).unwrap();
    put(&base.join(".fixture"), b"synthetic");
    let a = Agent::Codex;
    let local = Version::new(1, 0, 0);
    let grant = source::detect(a, &path).grant(a, &path, &local).unwrap();
    let mut request = RequestUpdate {
        grant,
        local,
        target: Version::new(2, 0, 0),
    };
    assert_eq!(source::install(a, &request, true), Err("cli_changed"));
    request.target = Version::new(1, 1, 0);
    // Drive the same scheduler as the tray. A live CLI delays installation;
    // cancellation and a changed selection must not leave a stale worker.
    let mut app = Deck::new();
    app.file = Some(base.join("profile"));
    app.data.agents.paths.insert(a, path.clone());
    app.data.agents.cli_updates.insert(
        a,
        Policy {
            path: path.clone(),
            install: Some(request.grant.clone()),
        },
    );
    let queue = |app: &mut Deck| {
        app.agents.cli_updates.slots.insert(
            a,
            Slot {
                release: releases::Releases::fixture(
                    a,
                    &path,
                    request.local.clone(),
                    request.target.clone(),
                ),
                next: Some(Instant::now() + DAY),
                automatic: true,
                ..Default::default()
            },
        );
    };
    let wake = Waker::new(|| {});
    let lease = Lease::using(a, &path).unwrap();
    queue(&mut app);
    app.tick_cli_updates(wake.clone());
    assert!(!app.cli_updating());
    assert!(app.agents.cli_updates.slots[&a].pending.is_some());
    app.data.agents.paths.insert(a, base.join("alternate"));
    app.tick_cli_updates(wake.clone());
    assert!(app.agents.cli_updates.slots[&a].pending.is_none());
    app.data.agents.paths.insert(a, path.clone());
    queue(&mut app);
    drop(lease);
    app.tick_cli_updates(wake.clone());
    assert!(app.cli_installing(a));
    assert!(!app.agent_available(a));
    assert!(app.any_running());
    // Closing waits for confirmation but must not start another feed request.
    app.desktop.exiting = true;
    let start = Instant::now();
    while app.cli_updating() && start.elapsed() < Duration::from_secs(30) {
        thread::sleep(Duration::from_millis(10));
        app.tick_cli_updates(wake.clone());
    }
    assert!(!app.cli_updating());
    assert_eq!(app.agents.cli_updates.slots[&a].note, Some("cli_installed"));
    assert_eq!(releases::version(a, &path), Some(request.target.clone()));
    assert_eq!(source::install(a, &request, true), Err("cli_changed"));

    let muse = base.join(format!("muse{}", env::consts::EXE_SUFFIX));
    fs::copy(&mock, &muse).unwrap();
    let options = builtin_acp::history::options(Agent::Muse, &muse, base, "", "").unwrap();
    assert_eq!(options.model, "fixture/code");
    assert_eq!(options.models, ["fixture/code"]);
    assert_eq!(options.levels, ["low", "medium", "ultra"]);
    let probe = tempfile::tempdir().unwrap();
    for (resume, compact, diagnostic) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let mut launch = Deck::new().agent_launch(Agent::Muse, vec![]);
        launch.profile.compact = compact;
        launch.profile.diagnostic = diagnostic;
        let req = Request {
            exe: muse.clone(),
            cwd: if diagnostic {
                probe.path().into()
            } else {
                base.into()
            },
            lang: Lang::En,
            model: "fixture/code".into(),
            provider: String::new(),
            prompt: if diagnostic {
                "Reply with OK only. Do not use tools."
            } else {
                "demo"
            }
            .into(),
            session: resume.then(|| Agent::Muse.key("fixture-chat")),
            effort: (!diagnostic).then_some(crate::effort::Effort::Ultra),
            temporary: diagnostic,
            extra_dirs: vec![],
            mode: Mode::Read,
        };
        let (tx, rx) = mpsc::channel();
        let (_reply, input) = mpsc::channel();
        let context = Context {
            req: &req,
            launch: &launch,
            capture: None,
            tx: &tx,
            stop: &AtomicBool::new(false),
            input: &input,
            wake: None,
        };
        assert_eq!(run(context), Ok(false));
        let events = rx.try_iter().collect::<Vec<_>>();
        if compact {
            assert!(events.iter().any(|e| matches!(e, Event::Compacting(false))));
        } else {
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e,Event::Text(t) if t=="fixture reply"))
            );
        }
    }
}

#[test]
fn confirmation_is_required_and_cancel_drops_the_pending_install() {
    use cpui::{Context, Offscreen, accesskit::Role};
    struct Page(Deck);
    impl crate::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column().w_fill().px(16).py(8).children(|ui| {
                self.0.cli_update_panel(ui, Agent::Codex);
            });
        }
    }
    for (lang, dark) in [(Lang::Zh, false), (Lang::En, true)] {
        let dir = tempfile::tempdir().unwrap();
        let mut page = Page(Deck::new());
        page.0.file = Some(dir.path().into());
        page.0.data.lang = lang;
        let a = Agent::Codex;
        let exe = package(dir.path(), "@openai/codex", "codex");
        page.0.data.agents.paths.insert(a, exe.clone());
        page.0.agents.cli_updates.slots.insert(
            a,
            Slot {
                release: releases::Releases::fixture(
                    a,
                    &exe,
                    Version::new(1, 0, 0),
                    Version::new(1, 1, 0),
                ),
                ..Default::default()
            },
        );
        let mut theme = crate::chrome::chosen(&page.0.data, dark).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(534., 498., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut page);
        }
        let mut click = |page: &mut Page, role: Role, key: &'static str, preview: Option<&str>| {
            let title = lang.t(key);
            let bounds = ctx
                .accessibility()
                .nodes
                .into_iter()
                .filter(|(_, n)| n.role() == role && n.label() == Some(title))
                .find_map(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("missing control {title}"));
            for phase in 0..4 {
                ctx.input.pointer = Some((
                    ((bounds.x0 + bounds.x1) / 2.) as f32,
                    ((bounds.y0 + bounds.y1) / 2.) as f32,
                ));
                ctx.input.down = phase == 1;
                ctx.input.pressed = phase == 1;
                ctx.input.released = phase == 2;
                ctx.frame(&mut canvas, page);
            }
            if let Some(name) = preview {
                crate::tests::preview(
                    &canvas,
                    &format!("cli-{name}-{}", if dark { "en" } else { "zh" }),
                );
            }
        };
        click(&mut page, Role::Switch, "cli_daily", Some("daily"));
        assert!(page.0.data.agents.cli_updates[&a].install.is_none());
        click(&mut page, Role::Switch, "cli_auto_install", Some("confirm"));
        assert!(page.0.data.agents.cli_updates[&a].install.is_none());
        click(&mut page, Role::Button, "cli_confirm", Some("queued"));
        assert!(page.0.data.agents.cli_updates[&a].install.is_some());
        assert!(page.0.agents.cli_updates.slots[&a].pending.is_some());
        click(&mut page, Role::Button, "cancel", None);
        assert!(page.0.agents.cli_updates.slots[&a].pending.is_none());
        click(&mut page, Role::Switch, "cli_auto_install", None);
        assert!(page.0.data.agents.cli_updates[&a].install.is_none());
        click(&mut page, Role::Switch, "cli_daily", None);
        assert!(!page.0.data.agents.cli_updates.contains_key(&a));
    }
}

#[test]
fn unpinned_and_managed_clis_cannot_inherit_automatic_approval() {
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp
        .path()
        .join(format!("fixture{}", env::consts::EXE_SUFFIX));
    put(&exe, b"fixture");
    let version = Version::new(1, 0, 1);
    for a in [Agent::CodeWhale, Agent::Jcode, Agent::Acp] {
        let origin = source::detect(a, &exe);
        assert!(origin.grant(a, &exe, &version).is_none());
    }
    for (agent, name, pinned) in [
        (Agent::CodeWhale, "update", false),
        (Agent::Jcode, "update", false),
        (Agent::Claude, "update", false),
        (Agent::Antigravity, "update", false),
        (Agent::Codex, "update", false),
        (Agent::Muse, "muse-stable", false),
        (Agent::OpenCode, "upgrade", true),
        (Agent::OpenCode, "update", false),
        (Agent::Codex, "@anthropic-ai/claude-code", false),
    ] {
        let grant = Grant {
            agent,
            path: exe.clone(),
            root: exe.clone(),
            source: name.into(),
            major: 1,
        };
        let saved = Policy {
            path: exe.clone(),
            install: Some(grant.clone()),
        };
        assert_eq!(saved.automatic().is_some(), pinned);
        if pinned {
            continue;
        }
        let mut app = Deck::new();
        app.file = Some(tmp.path().into());
        app.data.agents.paths.insert(agent, exe.clone());
        app.data.agents.cli_updates.insert(agent, saved);
        let request = RequestUpdate {
            grant,
            local: version.clone(),
            target: Version::new(1, 1, 0),
        };
        assert_eq!(source::install(agent, &request, true), Err("cli_changed"));
        if matches!(agent, Agent::CodeWhale | Agent::Jcode) {
            continue;
        }
        app.agents.cli_updates.slots.insert(
            agent,
            Slot {
                next: Some(Instant::now() + DAY),
                automatic: true,
                pending: Some(request),
                ..Default::default()
            },
        );
        app.tick_cli_updates(Waker::new(|| {}));
        assert!(app.agents.cli_updates.slots[&agent].pending.is_none());
        assert!(!app.cli_updating());
    }
}

#[test]
fn manual_vendor_confirmation_warns_that_the_target_may_change() {
    use cpui::{Context, Offscreen};
    struct Page(Deck);
    impl crate::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            ui.column()
                .w_fill()
                .children(|ui| self.0.cli_update_panel(ui, Agent::Claude));
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let exe = tmp
        .path()
        .join(format!("claude{}", env::consts::EXE_SUFFIX));
    put(&exe, b"fixture");
    let a = Agent::Claude;
    for lang in [Lang::En, Lang::Zh] {
        let mut page = Page(Deck::new());
        page.0.data.lang = lang;
        page.0.data.agents.paths.insert(a, exe.clone());
        let local = Version::new(2, 0, 0);
        let other = Version::new(2, 0, 1);
        let origin = Origin::Native {
            path: exe.clone(),
            verb: "update",
        };
        let grant = origin.grant(a, &exe, &local).unwrap();
        assert!(!grant.pinned());
        page.0.data.agents.cli_updates.insert(
            a,
            Policy {
                path: exe.clone(),
                install: Some(grant.clone()),
            },
        );
        page.0.agents.cli_updates.slots.insert(
            a,
            Slot {
                release: releases::Releases::fixture(a, &exe, local.clone(), other.clone()),
                origin: Some((exe.clone(), origin)),
                confirmation: Some(Confirmation::Install(RequestUpdate {
                    grant,
                    local,
                    target: other,
                })),
                ..Default::default()
            },
        );
        let mut ctx = Context::new(crate::theme(false));
        let mut canvas = Offscreen::new(960., 900., 1.).unwrap();
        ctx.frame(&mut canvas, &mut page);
        let nodes = ctx.accessibility().nodes;
        let seen = |text: &str| {
            nodes
                .iter()
                .any(|(_, n)| n.label() == Some(text) || n.value() == Some(text))
        };
        assert!(!seen(lang.t("cli_auto_install")));
        assert!(seen(lang.t("cli_native_confirm")));
        assert!(seen(lang.t("cli_manual_only")));
        assert!(seen(lang.t("cli_confirm")));
        assert!(!page.0.cli_updating());
    }
}

#[test]
fn tray_collects_codewhale_checks_without_starting_an_installer() {
    let mut app = Deck::new();
    let a = Agent::CodeWhale;
    let tmp = tempfile::tempdir().unwrap();
    app.file = Some(tmp.path().into());
    app.data.exe = tmp.path().join("fake-codewhale");
    app.version = "0.10.6".into();
    app.data.agents.cli_updates.insert(
        a,
        Policy {
            path: app.data.exe.clone(),
            install: None,
        },
    );
    app.agents.cli_updates.slots.insert(
        a,
        Slot {
            next: Some(Instant::now() + DAY),
            automatic: true,
            ..Default::default()
        },
    );
    let (tx, rx) = mpsc::channel();
    app.updates = crate::updates::Updates::Checking(rx);
    tx.send(Some(Version::new(0, 10, 7))).unwrap();
    app.tick_cli_updates(Waker::new(|| {}));
    assert!(matches!(app.updates, crate::updates::Updates::Available(_)));
    assert!(app.notice.contains("0.10.7"));
    assert!(!app.cli_updating());
    assert!(!app.agents.cli_updates.slots[&a].automatic);
}
