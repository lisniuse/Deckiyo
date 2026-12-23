// All launch checks here are dry runs using a non-executable placeholder.
// No real agent, credentials, or profiles are needed.
use super::*;
use crate::history::HistoryAction;
use controls::{Entry, Profile};

fn fixture(a: Agent) -> (tempfile::TempDir, Deck, Routine) {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fixture.exe");
    std::fs::write(&exe, []).unwrap();
    let mut app = Deck::new();
    app.file = Some(dir.path().into());
    app.data.cwd = dir.path().into();
    app.data.agents.paths.insert(a, exe);
    let task = Routine {
        agent: a,
        folder: dir.path().into(),
        prompt: "Fixture".into(),
        label: "Fixture".into(),
        time: "09:00".into(),
        repeat: Repeat::Once,
        binding: Some(app.current_provider_binding(a)),
        ..Default::default()
    };
    (dir, app, task)
}

fn result_chat(r: &Routine) -> Chat {
    Chat {
        agent: r.agent,
        cwd: r.folder.clone(),
        session: Some(r.agent.key("fixture-id")),
        title: r.label.clone(),
        live: Default::default(),
        local_pin: false,
        external: false,
        provider: String::new(),
        stamp: 1,
        turns: vec![Turn::default()],
    }
}

#[test]
fn changed_or_deleted_presets_block_runs_until_explicitly_rebound() {
    let a = Agent::Jcode;
    let (dir, mut app, mut task) = fixture(a);
    let preset = Entry {
        name: "Fixture A".into(),
        value: "profile:local".into(),
        model: "sample-small".into(),
        models: vec!["sample-small".into(), "sample-medium".into()],
        enabled: true,
        ..Default::default()
    };
    app.data.agents.profiles.insert(
        a,
        Profile {
            providers: vec![preset.clone()],
            ..Default::default()
        },
    );
    app.rebind_local_task(&mut task);
    task.rebind = false;
    assert_eq!(app.plan_local_run(&task).unwrap().provider, "profile:local");
    task.model = "removed".into();
    assert_eq!(app.local_binding(&task), Err("local_model_changed"));
    task.model = preset.model.clone();
    task.session = Some(a.key("old"));
    let mut changed = preset.clone();
    changed.value = "profile:other".into();
    for providers in [
        vec![],
        vec![Entry {
            enabled: false,
            ..preset.clone()
        }],
        vec![changed.clone()],
        vec![Entry {
            name: "Fixture B".into(),
            ..changed.clone()
        }],
    ] {
        app.data.agents.profiles.get_mut(&a).unwrap().providers = providers;
        assert!(matches!(
            app.plan_local_run(&task),
            Err(MissedReason::Provider)
        ));
    }
    let mut edit = task.clone();
    app.rebind_local_task(&mut edit);
    edit.bind(&task, dir.path());
    let rebound = app.plan_local_run(&edit).unwrap();
    assert_eq!(rebound.provider, "profile:other");
    assert!(rebound.session.is_none() && rebound.chat.is_none());
    assert_eq!(task.session, Some(a.key("old")));
    let mut model_change = edit.clone();
    edit.session = Some(a.key("other"));
    model_change.model = "sample-medium".into();
    model_change.bind(&edit, dir.path());
    assert!(model_change.session.is_none());
}

#[test]
fn scheduled_chat_cannot_silently_follow_a_manual_provider_or_model_change() {
    let a = Agent::Jcode;
    let (dir, mut app, mut task) = fixture(a);
    let chat = result_chat(&task);
    task.session.clone_from(&chat.session);
    app.data.chats.push(chat);
    app.remember_chat_origin(0, task.binding.clone().unwrap());
    assert_eq!(app.plan_local_run(&task).unwrap().chat, Some(0));
    app.data.chats[0].provider = "another-account".into();
    assert_eq!(app.local_binding(&task), Err("local_chat_changed"));
    app.data.chats[0].provider.clear();
    app.data
        .agents
        .session_models
        .insert(task.session.clone().unwrap(), "other".into());
    assert_eq!(app.local_binding(&task), Err("local_chat_changed"));
    let mut edit = task.clone();
    app.rebind_local_task(&mut edit);
    edit.bind(&task, dir.path());
    assert!(app.plan_local_run(&edit).unwrap().session.is_none());
}

#[test]
fn modal_does_not_suspend_scheduling_and_unbound_legacy_task_never_runs() {
    let (dir, mut app, mut legacy) = fixture(Agent::Claude);
    let mut value = serde_json::to_value(&legacy).unwrap();
    value.as_object_mut().unwrap().remove("binding");
    legacy = serde_json::from_value(value).unwrap();
    legacy.enabled = true;
    legacy.next = Local::now().timestamp();
    let due = legacy.next;
    let mut edit = legacy.clone();
    app.data.chats.push(result_chat(&legacy));
    app.history_action = Some(HistoryAction::Delete(0));
    app.data.agents.routines.push(legacy);
    app.agents.scheduler.started = Some(due - 1);
    app.tick_local_tasks(cpui::Waker::new(|| {}));
    assert!(matches!(app.history_action, Some(HistoryAction::Delete(0))));
    assert!(!app.any_running());
    let expected = Some(Missed {
        at: due,
        reason: MissedReason::Provider,
    });
    let saved: crate::state::Store = crate::state::read(dir.path().join("config.json")).unwrap();
    let task = &saved.agents.routines[0];
    assert!(!task.enabled);
    assert_eq!(task.missed, expected);
    assert_eq!(app.local_binding(task), Err("local_unbound"));
    app.rebind_local_task(&mut edit);
    edit.bind(task, dir.path());
    assert!(
        !edit.enabled,
        "an editor opened before the slot must not re-arm it"
    );
    assert_eq!(edit.missed, expected);
    assert!(app.plan_local_run(&edit).is_ok());
}

#[test]
fn late_and_overlapping_intervals_keep_one_actionable_occurrence() {
    let (_dir, mut app, mut r) = fixture(Agent::Codex);
    let now = Local::now();
    r.enabled = true;
    r.repeat = Repeat::Interval;
    r.time = "2".into();
    r.next = now.timestamp() - 60;
    let due = r.next;
    app.data.agents.routines.push(r);
    app.run_due_tasks(now, due - 1);
    let r = &mut app.data.agents.routines[0];
    assert_eq!(
        r.missed,
        Some(Missed {
            at: due,
            reason: MissedReason::Late
        })
    );
    assert!(r.enabled && r.next > now.timestamp());
    let next = r.next;
    r.live = Some(7);
    app.run_due_tasks(Local.timestamp_opt(next, 0).unwrap(), due - 1);
    let r = &app.data.agents.routines[0];
    assert_eq!(
        r.missed,
        Some(Missed {
            at: next,
            reason: MissedReason::Busy
        })
    );
    assert!(r.enabled && r.next > next);
    assert!(!app.any_running());
}

#[test]
fn acp_without_load_session_retains_previous_result_but_sends_no_session_id() {
    for supported in [true, false] {
        let (_dir, mut app, mut task) = fixture(Agent::Acp);
        let mut chat = result_chat(&task);
        chat.live.acp.load_session = Some(supported);
        task.live = Some(chat.live.id);
        assert!(task.observe_turn(&chat));
        app.data.chats.push(chat);
        app.remember_chat_origin(0, task.binding.clone().unwrap());
        let restored: Routine =
            serde_json::from_value(serde_json::to_value(&task).unwrap()).unwrap();
        assert_eq!(restored.position(&app.data.chats), Some(0));
        let run = app.plan_local_run(&restored).unwrap();
        assert_eq!(run.session.is_some(), supported);
        assert_eq!(run.chat.is_some(), supported);
        assert_eq!(restored.fresh_chat(), !supported);
    }
}

#[test]
fn editing_a_legacy_task_requires_confirmation_and_skipping_a_miss_persists() {
    use crate::tests::click_control;
    for lang in [Lang::En, Lang::Zh] {
        let (dir, mut app, mut r) = fixture(Agent::Claude);
        r.binding = None;
        r.session = Some(r.agent.key("old"));
        r.missed = Some(Missed {
            at: Local::now().timestamp(),
            reason: MissedReason::Late,
        });
        app.data.lang = lang;
        app.select_agent(r.agent);
        app.data.agents.routines.push(r);
        app.backend_page("schedules");
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = cpui::Context::new(theme);
        let mut canvas = cpui::Offscreen::new(1150., 820., 1.).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "multi_edit");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "local_rebind");
        assert!(app.data.agents.routines[0].binding.is_none());
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "save");
        assert!(app.data.agents.routines[0].binding.is_some());
        assert!(app.data.agents.routines[0].session.is_none());
        assert!(app.data.agents.routines[0].missed.is_some());
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "task_skip_slot");
        let saved: crate::state::Store =
            crate::state::read(dir.path().join("config.json")).unwrap();
        assert!(saved.agents.routines[0].missed.is_none());
        assert!(!saved.agents.routines[0].enabled);
        assert!(!app.any_running());
    }
}

// A real subprocess speaking just enough ACP to reject any attempt at
// session/load. Tests run from an isolated folder with no network or account.
#[test]
fn stateless_acp_child() {
    use serde_json::{Value, json};
    use std::io::Write;
    if !Path::new(".deckiyo-stateless-acp-test").is_file() {
        return;
    }
    let id = format!("fixture-{}", std::process::id());
    for method in ["initialize", "session/new", "session/prompt"] {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        let req: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(req["method"], method);
        let result = match method {
            "initialize" => json!({"protocolVersion":1,"agentCapabilities":{"loadSession":false}}),
            "session/new" => json!({"sessionId":id}),
            _ => {
                assert_eq!(req["params"]["sessionId"], id);
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":id,"update":{
                        "sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"local-ok"}
                    }}})
                );
                json!({"stopReason":"end_turn"})
            }
        };
        println!(
            "\n{}",
            json!({"jsonrpc":"2.0","id":req["id"],"result":result})
        );
        std::io::stdout().flush().unwrap();
    }
}
#[test]
fn stateless_acp_runs_twice_and_keeps_both_results() {
    let (dir, mut app, mut task) = fixture(Agent::Acp);
    std::fs::write(dir.path().join(".deckiyo-stateless-acp-test"), []).unwrap();
    app.data
        .agents
        .paths
        .insert(Agent::Acp, std::env::current_exe().unwrap());
    app.data.agents.args = [
        "--exact",
        "agents::routine::tests::stateless_acp_child",
        "--nocapture",
    ]
    .map(str::to_owned)
    .into();
    task.binding = Some(app.current_provider_binding(Agent::Acp));
    task.enabled = true;
    task.next = Local::now().timestamp();
    app.agents.scheduler.started = Some(task.next);
    app.data.agents.routines.push(task);
    // A modal must not prevent the initial occurrence.
    app.history_action = Some(HistoryAction::Delete(0));
    let wake = cpui::Waker::new(|| {});
    app.tick_local_tasks(wake.clone());
    super::super::tests::wait_for_turn(&mut app);
    app.tick_local_tasks(wake.clone());
    assert!(app.data.agents.routines[0].fresh_chat());
    app.history_action = None;
    app.run_local(0);
    super::super::tests::wait_for_turn(&mut app);
    app.tick_local_tasks(wake);
    assert_eq!(app.data.chats.len(), 2);
    assert!(
        app.data
            .chats
            .iter()
            .all(|c| c.turns.len() == 1 && c.turns[0].answer == "local-ok")
    );
    assert_eq!(
        app.data.agents.routines[0].position(&app.data.chats),
        Some(1)
    );
}

#[test]
fn scheduled_approval_policy_and_source_are_scoped_for_new_backends() {
    for a in [Agent::Antigravity, Agent::OpenCode] {
        let (_dir, mut deck, mut task) = fixture(a);
        task.model = "one/small".into();
        let mut chat = result_chat(&task);
        chat.turns[0].model = "one/small".into();
        task.session = chat.session.clone();
        deck.data.chats.push(chat);
        deck.remember_chat_origin(0, task.binding.clone().unwrap());
        assert!(deck.plan_local_run(&task).is_ok());
        if a == Agent::OpenCode {
            deck.data.chats[0].turns[0].model = "other/large".into();
            assert_eq!(deck.local_binding(&task), Err("local_chat_changed"));
        }
        deck.data.agents.paths.insert(a, PathBuf::from("other"));
        assert_eq!(deck.local_binding(&task), Err("origin_changed"));
    }
}
