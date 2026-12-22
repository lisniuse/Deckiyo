use super::*;

use std::time::Duration;

#[test]
fn old_history_defaults_to_codewhale_and_agent_ids_are_isolated() {
    let old: crate::state::Chat = serde_json::from_value(serde_json::json!({
        "title":"old","cwd":"workspace","session":"12345678","turns":[]
    }))
    .unwrap();
    assert_eq!(old.agent, Agent::CodeWhale);
    for a in Agent::ALL {
        let k = a.key("12345678");
        assert_eq!(a.raw(&k), Some("12345678"));
        for other in Agent::ALL {
            if a != other {
                assert_eq!(other.raw(&k), None)
            }
        }
    }
    assert!(Agent::Codex.raw("deckiyo:CX:--test").is_none());
}
#[test]
fn switching_keeps_the_bound_agent_and_does_not_transfer_privileges() {
    let mut app = Deck::new();
    app.data.default_mode = Mode::Yolo;
    app.data.chats.push(
        serde_json::from_value(serde_json::json!({
            "title":"test","cwd":app.data.cwd,"session":"deckiyo:CC:abc","agent":"claude","turns":[]
        }))
        .unwrap(),
    );
    app.switch(Some(0));
    assert_eq!(app.agent(), Agent::Claude);
    assert_eq!(app.mode(), Mode::Read);
    app.draft = "private".into();
    app.data.model = "opus".into();
    app.mode_override = Some(Mode::Edit);
    app.select_agent(Agent::Codex);
    assert!(app.selected.is_none() && app.draft.is_empty() && app.data.model.is_empty());
    assert_eq!(app.agent(), Agent::Codex);
    assert_eq!(app.mode(), Mode::Read);
    app.switch(Some(0));
    assert_eq!(app.agent(), Agent::Claude);
    assert_eq!(app.draft, "private");
}
#[test]
fn backend_selection_controls() {
    use crate::tests::{click_named, preview};
    use cpui::{Context, Offscreen};
    let mut app = Deck::new();
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    app.data.lang = Lang::Zh;
    app.version = "0.10.6".into();
    let exe = std::env::current_exe().unwrap();
    app.data.exe = exe.clone();
    for a in [Agent::Codex, Agent::Claude, Agent::Jcode] {
        app.data.agents.paths.insert(a, exe.clone());
    }
    ctx.frame(&mut canvas, &mut app);
    click_named(&mut ctx, &mut canvas, &mut app, "CodeWhale");
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "backend-menu");
    let rect = ctx
        .accessibility()
        .nodes
        .into_iter()
        .find_map(|(_, n)| {
            (n.label() == Some("Codex CLI") && n.role() == cpui::accesskit::Role::MenuItem)
                .then(|| n.bounds())
                .flatten()
        })
        .unwrap();
    crate::tests::click(
        &mut ctx,
        &mut canvas,
        &mut app,
        ((rect.x0 + rect.x1) / 2.) as f32,
        ((rect.y0 + rect.y1) / 2.) as f32,
    );
    assert_eq!(app.agent(), Agent::Codex);
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "backend-codex");
    ctx.input.push_shortcut(crate::Shortcut::command(','));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "agents");
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "backend-settings");
    assert!(
        ctx.accessibility()
            .nodes
            .into_iter()
            .any(|(_, n)| n.label() == Some(Lang::Zh.t("agent_default")))
    );
}

#[test]
#[ignore = "Requires an isolated CLI and a loopback model fixture"]
fn cli_loopback() {
    assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
    let agent: Agent =
        serde_json::from_value(serde_json::Value::String(env::var("TEST_AGENT").unwrap())).unwrap();
    let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
    assert!(cwd.join(".deckiyo-loopback").is_file());
    if agent == Agent::Jcode && env::var_os("DECKIYO_TEST_MCP").is_some() {
        let root = history::home(agent).unwrap();
        assert_eq!(root.parent(), cwd.parent());
        let file = root.join("mcp.json");
        std::fs::write(
            &file,
            r#"{"servers":{"keep":{"command":"noop","enabled":false}}}"#,
        )
        .unwrap();
        controls::write_jcode(
            &Default::default(),
            &controls::Profile {
                delivery: true,
                ..Default::default()
            },
        )
        .unwrap();
        let j: serde_json::Value = crate::state::read(file).unwrap();
        assert_eq!(j["servers"]["keep"]["command"], "noop");
        assert_eq!(j["servers"]["deckiyo_present"]["enabled"], true);
    }
    let mut session = None;
    let exe = PathBuf::from(env::var_os("TEST_AGENT_EXE").unwrap());
    picker::check_catalog(agent, &exe, &cwd);
    // Both a fresh chat and a resumed chat must use the selected provider,
    // even if the profile's default points at an unrelated local service.
    let fixture = (agent == Agent::Jcode).then(|| {
        let root = history::home(agent).unwrap();
        assert_eq!(root.parent(), cwd.parent());
        let file = root.join("config.toml");
        let previous = std::fs::read(&file).unwrap();
        std::fs::write(
            &file,
            r#"[provider]
default_provider="basalt"
default_model="fixture-model"
[providers.basalt]
type="openai-compatible"
base_url="http://127.0.0.1:1/v1"
auth="none"
requires_api_key=false
models=[{id="fixture-model",context_window=16384}]
"#,
        )
        .unwrap();
        (file, previous)
    });
    for i in 0..2 {
        let mut app = Deck::new();
        app.data.cwd = cwd.clone();
        app.data.agents.paths.insert(agent, exe.clone());
        app.file = Some(cwd.clone());
        app.data.default_mode = Mode::Yolo;
        let mut local = app.profile(agent);
        local.instructions = "fixture-guidance".into();
        local.skills.push(controls::Entry {
            name: "sample".into(),
            value: "fixture-skill".into(),
            enabled: true,
            ..Default::default()
        });
        if matches!(agent, Agent::Claude | Agent::Codex) {
            let base = env::var("ANTHROPIC_BASE_URL").unwrap();
            assert!(base.starts_with("http://127.0.0.1:"));
            local.providers.push(controls::Entry {
                name: "fixture".into(),
                value: if agent == Agent::Codex {
                    format!("{base}/v1")
                } else {
                    base
                },
                extra: "ANTHROPIC_API_KEY".into(),
                enabled: true,
                ..Default::default()
            });
        }
        app.data.agents.profiles.insert(agent, local);
        if i == 0 {
            app.select_agent(agent);
        } else {
            // Restore the same origin data as a real client restart.
            let saved: crate::state::Store = crate::state::read(cwd.join("config.json")).unwrap();
            app.data.agents.session_origins = saved.agents.session_origins;
            app.start_local_history(cwd.join("history.json"));
            app.finish_local_history();
            assert_eq!(app.data.chats.len(), 1);
            app.switch(Some(0));
            assert_eq!(app.agent(), agent);
            if env::var_os("DECKIYO_TEST_MCP").is_some() {
                app.sync_history();
                let started = std::time::Instant::now();
                loop {
                    app.poll();
                    let chat = &app.data.chats[0];
                    if app.syncing.is_none() && !chat.live.needs_details {
                        break;
                    }
                    assert!(started.elapsed() < Duration::from_secs(10));
                    std::thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(app.data.chats.len(), 1);
                let tools = &app.data.chats[0].turns[0].activity.tools;
                assert!(
                    tools.iter().any(|tool| tool.output.contains("demo.txt")),
                    "{tools:?}"
                );
            }
        }
        assert_eq!(app.mode(), Mode::Read);
        if agent == Agent::Jcode && i == 0 {
            app.choose_agent_model("claude-opus-4-6".into(), "anthropic-api".into());
            app.set_effort(Some(crate::effort::Effort::High));
            if env::var_os("DECKIYO_TEST_MCP").is_some() {
                app.mode_override = Some(Mode::Yolo);
            }
        }
        if agent == Agent::Jcode {
            assert_eq!(app.jcode_send_provider().unwrap(), "anthropic-api");
        }
        app.draft = format!("local-test-{i}");
        app.send();
        assert!(app.any_running(), "{}", app.notice);
        let start = std::time::Instant::now();
        while app.any_running() {
            app.poll();
            if let Some(run) = app
                .data
                .chats
                .first_mut()
                .and_then(|chat| chat.live.run.as_mut())
                && let Some(q) = run.questions.first_mut()
                && !q.sending
            {
                assert!(env::var_os("DECKIYO_TEST_MCP").is_some());
                assert!(
                    format!("{q:?}").contains("deckiyo_present"),
                    "unexpected request"
                );
                q.sending = true;
                run.job.replies.send(Reply::Answers{id:q.id.clone(),body:serde_json::json!({"answers":[{"kind":"choice","id":"permission","value":Lang::En.t("agent_allow")}]})}).unwrap();
            }
            assert!(start.elapsed() < Duration::from_secs(35));
            std::thread::sleep(Duration::from_millis(15));
        }
        let chat = &app.data.chats[0];
        assert_eq!(chat.turns.len(), i + 1);
        let t = chat.turns.last().unwrap();
        assert!(t.error.is_empty(), "{}", t.error);
        assert_eq!(t.answer.trim(), "local-ok");
        if i == 0 && env::var_os("DECKIYO_TEST_MCP").is_some() {
            assert_eq!(
                t.delivered,
                vec![PathBuf::from("demo.txt")],
                "{:?}",
                t.activity.tools
            )
        }
        assert!(chat.session.is_some());
        if i == 1 {
            assert_eq!(chat.session, session)
        }
        session = chat.session.clone();
    }
    if let Some((file, previous)) = fixture {
        std::fs::write(file, previous).unwrap();
    }
    let mut imported = Deck::new();
    imported.data.agents.import.insert(agent);
    imported.sync_history();
    let start = std::time::Instant::now();
    while imported.syncing.is_some() {
        imported.poll();
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let native = imported
        .data
        .chats
        .iter()
        .find(|c| c.session == session)
        .expect("missing imported chat");
    assert!(native.external);
    assert_eq!(native.turns.len(), 2);
    assert_eq!(native.turns[0].prompt, "local-test-0");
    assert_eq!(native.turns[1].answer.trim(), "local-ok");
    if env::var_os("DECKIYO_TEST_MCP").is_some() {
        assert_eq!(native.turns[0].tools.len(), 1);
        let idx = imported
            .data
            .chats
            .iter()
            .position(|c| c.session == session)
            .unwrap();
        imported.switch(Some(idx));
        while imported.data.chats[idx].live.needs_details {
            imported.poll();
            assert!(start.elapsed() < Duration::from_secs(15));
            std::thread::sleep(Duration::from_millis(10));
        }
        let tools = &imported.data.chats[idx].turns[0].activity.tools;
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].status, crate::activity::Status::Success);
        assert!(
            tools[0].input.contains("demo.txt") && tools[0].output.contains("demo.txt"),
            "{tools:?}"
        );
    }
    let mut temp = Deck::new();
    temp.file = Some(cwd.clone());
    temp.data.cwd = cwd.clone();
    temp.workspaces = crate::workspaces::Workspaces::recover(&cwd, None);
    temp.data.agents.default = agent;
    temp.data.agents.paths.insert(agent, exe.clone());
    temp.fresh_workspace(true);
    assert_eq!(temp.agent(), agent);
    let temp_dir = temp.data.cwd.clone();
    assert!(temp.workspaces.temporary(&temp_dir));
    let modes = if agent == Agent::Jcode {
        [Mode::Chat, Mode::Edit]
    } else {
        [Mode::Edit, Mode::Yolo]
    };
    for mode in modes {
        temp.mode_override = Some(mode);
        if agent != Agent::Jcode {
            temp.set_effort(Some(crate::effort::Effort::High));
        }
        temp.draft = "temporary-only".into();
        temp.send();
        wait_for_turn(&mut temp);
        assert_eq!(temp.data.chats.len(), 1);
    }
    let disk = std::fs::read_to_string(cwd.join("history.json")).unwrap();
    assert!(!disk.contains("temporary-only"));
    drop(temp);
    assert!(!temp_dir.exists());
    let mut reload = Deck::new();
    reload.data.agents.import.insert(agent);
    reload.sync_history();
    let start = std::time::Instant::now();
    while reload.syncing.is_some() {
        reload.poll();
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !reload
            .data
            .chats
            .iter()
            .any(|c| c.cwd == temp_dir
                || c.turns.iter().any(|t| t.prompt.contains("temporary-only")))
    );
    routine::test_schedule(&cwd, agent, exe);
}
pub(super) fn wait_for_turn(app: &mut Deck) {
    let start = std::time::Instant::now();
    assert!(app.any_running(), "{}", app.notice);
    while app.any_running() {
        app.poll();
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(20))
    }
    let t = app.data.chats.last().unwrap().turns.last().unwrap();
    assert!(t.error.is_empty(), "{}", t.error);
    assert_eq!(t.answer.trim(), "local-ok");
}

#[test]
fn backend_settings_and_paths_survive_restart() {
    let mut s = crate::state::Store::default();
    s.agents.default = Agent::Codex;
    s.agents.paths.insert(Agent::Codex, PathBuf::from("sample"));
    s.agents.disabled.insert(Agent::Claude);
    s.agents.args = vec!["--stdio".into()];
    let t: crate::state::Store = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
    assert_eq!(t.agents.default, Agent::Codex);
    assert_eq!(t.agents.paths[&Agent::Codex], PathBuf::from("sample"));
    assert!(t.agents.disabled.contains(&Agent::Claude));
    assert_eq!(t.agents.args, vec!["--stdio"]);
}

#[test]
#[ignore = "Check installed native agent paths without sending a prompt"]
fn discover_installed() {
    for a in [Agent::Codex, Agent::Claude, Agent::Jcode] {
        let path = a.discover();
        assert!(path.is_file(), "{}", a.name());
        println!("{}: {}", a.name(), path.display());
    }
}

#[test]
fn multi_backend_pages_render_and_edit_independently() {
    use crate::tests::{click_control, preview};
    let mut deck = Deck::new();
    deck.data.lang = Lang::Zh;
    deck.data.cwd = PathBuf::from("Deckiyo");
    deck.select_agent(Agent::Codex);
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = cpui::Context::new(theme);
    let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    for page in ["skills", "config", "mcp", "schedules"] {
        deck.backend_page(page);
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut deck);
        }
        click_control(&mut ctx, &mut canvas, &mut deck, "multi_add");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut deck);
        }
        preview(&canvas, &format!("agents-{page}"));
        assert!(
            ctx.accessibility()
                .nodes
                .into_iter()
                .any(|(_, n)| n.label() == Some(Lang::Zh.t("cancel"))),
            "{page}"
        );
        assert!(deck.data.agents.profiles.is_empty());
        assert!(deck.data.agents.routines.is_empty());
    }
}

#[test]
fn delivery_rejects_forged_tool_result() {
    use crate::activity::{Activity, Status, Tool};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("demo.txt"), "ok").unwrap();
    let mut a = Activity::default();
    a.append(Tool {
        id: "t".into(),
        name: "deckiyo_present".into(),
        input: r#"{"files":["demo.txt"]}"#.into(),
        ..Default::default()
    });
    for (id, output, count) in [
        ("wrong", r#"{"deckiyo_present":["demo.txt"]}"#, 0),
        ("t", r#"{"deckiyo_present":["../demo.txt"]}"#, 0),
        ("t", r#"{"deckiyo_present":["demo.txt"]}"#, 1),
    ] {
        let mut tool = Tool {
            id: id.into(),
            output: output.into(),
            status: Status::Success,
            ..Default::default()
        };
        bridge::complete(&mut tool, &a, dir.path());
        assert_eq!(tool.presented.len(), count);
    }
}
