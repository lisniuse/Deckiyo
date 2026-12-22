use super::*;
use engine::{Event, Job};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};

fn start_fake(app: &mut Deck, title: &str) -> (Sender<Event>, Arc<AtomicBool>) {
    let (job, tx, stop) = Job::simulated();
    let mut chat = state::Chat {
        local_pin: false,
        live: Default::default(),
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        title: title.into(),
        session: None,
        agent: Default::default(),
        external: false,
        stamp: 1,
        turns: vec![state::Turn {
            prompt: title.into(),
            model: "deepseek-flash".into(),
            ..Default::default()
        }],
    };
    chat.live.run = Some(state::RunningTurn::new(job, None));
    app.data.chats.insert(0, chat);
    app.selected = Some(0);
    (tx, stop)
}
#[test]
fn completed_file_only_reply_is_not_an_interrupted_turn_on_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.file = Some(root.path().to_owned());
    let (tx, _) = start_fake(&mut app, "Export");
    tx.send(Event::Tool(activity::Tool::start(
        "id".into(),
        "present".into(),
        serde_json::json!({"files":["report.md"]}),
    )))
    .unwrap();
    tx.send(Event::Tool(activity::Tool {
        id: "id".into(),
        status: activity::Status::Success,
        ..Default::default()
    }))
    .unwrap();
    tx.send(Event::Session("12345678".into())).unwrap();
    tx.send(Event::End(false)).unwrap();
    app.poll();
    let turn = &app.data.chats[0].turns[0];
    assert!(turn.error.is_empty() && turn.completed_ms.is_some());
    let mut restored = Deck::new();
    restored.start_local_history(root.path().join("history.json"));
    restored.finish_local_history();
    assert!(restored.data.chats[0].turns[0].error.is_empty());
}

#[test]
fn parallel_navigation_and_independent_streams() {
    let mut app = Deck::new();
    let root = tempfile::tempdir().unwrap();
    app.file = Some(root.path().to_owned());
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.data.cwd = "PilotDeck".into();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
        for _ in 0..4 {
            ctx.frame(canvas, app);
        }
    };
    let (a, stop_a) = start_fake(&mut app, "检查会话恢复逻辑");
    app.data.chats[0].turns[0].mode = Mode::Edit;
    a.send(Event::Text("正在检查会话恢复。".into())).unwrap();
    draw(&mut ctx, &mut canvas, &mut app);
    app.draft = "再检查一下异常退出的情况。".into();
    ctx.input.push_shortcut(Shortcut::command('n'));
    draw(&mut ctx, &mut canvas, &mut app);
    assert!(app.selected.is_none() && app.current_run().is_none() && app.any_running());
    assert_eq!(app.mode(), Mode::Read);
    assert!(app.draft.is_empty());
    let (b, stop_b) = start_fake(&mut app, "整理本周代码变更");
    app.draft = "把涉及客户端的部分单独列出来。".into();
    b.send(Event::Text(
        "我会按模块归纳本周的变更，并标出需要回归测试的部分。".into(),
    ))
    .unwrap();
    a.send(Event::Thinking("thinking A".into())).unwrap();
    a.send(Event::Tool(activity::Tool {
        name: "read".into(),
        target: "src/history.rs".into(),
        status: activity::Status::Running,
        ..Default::default()
    }))
    .unwrap();
    a.send(Event::Usage(23, 4)).unwrap();
    b.send(Event::Usage(87, 9)).unwrap();
    draw(&mut ctx, &mut canvas, &mut app);
    preview(&canvas, "parallel");
    assert_eq!(app.data.chats[1].turns[0].usage, Some((23, 4)));
    assert_eq!(app.data.chats[0].turns[0].usage, Some((87, 9)));
    assert!(app.data.chats[0].turns[0].activity.thinking.is_empty());
    assert_eq!(app.data.chats[1].turns[0].tools, ["read"]);
    assert!(app.data.chats[0].turns[0].tools.is_empty());
    ctx.input.push_shortcut(Shortcut::command('k'));
    draw(&mut ctx, &mut canvas, &mut app);
    ctx.input.text = "恢复逻辑".into();
    draw(&mut ctx, &mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
    draw(&mut ctx, &mut canvas, &mut app);
    assert_eq!(app.selected, Some(1));
    assert_eq!(app.draft, "再检查一下异常退出的情况。");
    assert_eq!(app.mode(), Mode::Edit);
    app.send();
    assert_eq!(app.data.chats[1].turns.len(), 1);
    click_control(&mut ctx, &mut canvas, &mut app, "stop");
    assert!(stop_a.load(Ordering::Acquire));
    assert!(!stop_b.load(Ordering::Acquire));
    b.send(Event::Session("chat-b".into())).unwrap();
    b.send(Event::Text(" B".into())).unwrap();
    b.send(Event::End(false)).unwrap();
    draw(&mut ctx, &mut canvas, &mut app);
    assert!(app.data.chats[0].live.unread);
    assert!(app.current_run().is_some());
    assert_eq!(app.selected, Some(1));
    assert_eq!(app.draft, "再检查一下异常退出的情况。");
    click(&mut ctx, &mut canvas, &mut app, 116., 425.);
    assert_eq!(app.selected, Some(0));
    assert_eq!(app.draft, "把涉及客户端的部分单独列出来。");
    assert!(!app.data.chats[0].live.unread);
    a.send(Event::End(true)).unwrap();
    app.poll();
    assert!(!app.any_running());
    assert_eq!(app.data.chats[1].turns[0].error, Lang::Zh.t("cancelled"));
    assert!(app.data.chats[0].turns[0].answer.ends_with(" B"));
    assert_eq!(app.data.chats[0].session.as_deref(), Some("chat-b"));
    let saved = std::fs::read_to_string(root.path().join("history.json")).unwrap();
    assert!(!saved.contains("再检查一下异常退出") && !saved.contains("把涉及客户端"));
    let restored: Vec<state::Chat> = serde_json::from_str(&saved).unwrap();
    assert_eq!(restored.len(), 2);
    assert!(restored.iter().all(|c| c.live.run.is_none()));
}
#[test]
fn settings_stay_usable_while_a_chat_streams() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.file = Some(tmp.path().into());
    app.data.cwd = tmp.path().into();
    app.data.exe = tmp.path().join("fixture-codewhale");
    app.version = "0.10.5".into();
    app.data.lang = Lang::Zh;
    let mut theme = theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
        for _ in 0..4 {
            ctx.frame(canvas, app);
        }
    };
    let (tx, stop) = start_fake(&mut app, "active");
    app.draft = "follow-up".into();
    app.data.chats[0].turns[0].mode = Mode::Edit;
    draw(&mut ctx, &mut canvas, &mut app);
    click_control(&mut ctx, &mut canvas, &mut app, "settings");
    tx.send(Event::Text("streaming".into())).unwrap();
    click_control(&mut ctx, &mut canvas, &mut app, "notify_sound");
    assert!(app.data.completion_sound);
    assert_eq!(app.data.chats[0].turns[0].answer, "streaming");
    // Change the default in the dialog without altering the active turn.
    click_control(&mut ctx, &mut canvas, &mut app, "agents");
    click_control(&mut ctx, &mut canvas, &mut app, "default_permission");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_chat");
    assert_eq!(app.data.default_mode, Mode::Chat);
    assert_eq!(app.mode(), Mode::Edit);
    assert!(!app.can_replace_runtime());
    assert_eq!(app.draft, "follow-up");
    assert!(!stop.load(Ordering::Acquire));
    click_control(&mut ctx, &mut canvas, &mut app, "manage");
    assert_eq!(app.hub.page, "routes");
    assert!(app.current_run().is_some());
    assert_eq!(app.draft, "follow-up");
    assert!(!stop.load(Ordering::Acquire));
}

#[test]
fn settings_shortcut_and_engine_link_work_during_background_chat() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.file = Some(tmp.path().into());
    app.data.cwd = tmp.path().into();
    app.data.exe = tmp.path().join("fixture-codewhale");
    app.version = "0.10.5".into();
    let (tx, stop) = start_fake(&mut app, "background");
    app.switch(None);
    app.draft = "next chat".into();
    let mut theme = theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let mut draw = |ctx: &mut Context, app: &mut Deck| {
        for _ in 0..4 {
            ctx.frame(&mut canvas, app);
        }
    };
    draw(&mut ctx, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    draw(&mut ctx, &mut app);
    assert_eq!(app.edit_exe, app.data.exe.to_string_lossy());
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    draw(&mut ctx, &mut app);
    click(&mut ctx, &mut canvas, &mut app, 121., 754.);
    ctx.frame(&mut canvas, &mut app);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "prefs_executable");
    let save_disabled = |ctx: &mut Context| {
        ctx.accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| {
                node.role() == cpui::accesskit::Role::Button
                    && node.label() == Some(Lang::En.t("save"))
            })
            .expect("CodeWhale path save button")
            .1
            .is_disabled()
    };
    app.edit_exe = tmp.path().join("new-exe").display().to_string();
    ctx.frame(&mut canvas, &mut app);
    assert!(save_disabled(&mut ctx));
    assert!(!stop.load(Ordering::Acquire));
    tx.send(Event::Text("done".into())).unwrap();
    tx.send(Event::Session("background-id".into())).unwrap();
    tx.send(Event::End(false)).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(!save_disabled(&mut ctx));
    assert!(app.can_replace_runtime());
    assert_eq!(app.data.chats[0].turns[0].answer, "done");
    assert_eq!(app.selected, None);
    assert_eq!(app.draft, "next chat");
}

#[test]
fn parallel_background_recall_and_shutdown() {
    let mut app = Deck::new();
    let root = tempfile::tempdir().unwrap();
    app.file = Some(root.path().to_owned());
    let (a, _) = start_fake(&mut app, "recover this");
    app.draft = "also keep this".into();
    app.data.chats[0].live.run.as_mut().unwrap().recalling = true;
    app.change_workspace("second".into());
    assert!(app.draft.is_empty());
    let (b, stop_b) = start_fake(&mut app, "other");
    app.draft = "new text".into();
    a.send(Event::End(true)).unwrap();
    app.poll();
    assert_eq!(app.selected, Some(0));
    assert_eq!(app.draft, "new text");
    assert!(
        !std::fs::read_to_string(root.path().join("history.json"))
            .unwrap()
            .contains("recover this")
    );
    app.switch(Some(1));
    assert_eq!(app.draft, "recover this\n\nalso keep this");
    app.switch(None);
    let (c, stop_c) = start_fake(&mut app, "third");
    app.data.close_action = tray::CloseAction::Exit;
    assert!(!app.request_window_close());
    assert!(stop_b.load(Ordering::Acquire) && stop_c.load(Ordering::Acquire));
    c.send(Event::End(true)).unwrap();
    app.poll();
    assert!(app.any_running());
    b.send(Event::End(true)).unwrap();
    app.poll();
    assert!(!app.any_running());
}

#[test]
#[ignore = "requires a loopback model fixture with two overlapping requests"]
fn cli_parallel() {
    assert!(
        std::env::var("PILOTDECK_STUB")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let mut app = Deck::new();
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    app.data.cwd = std::env::var_os("PILOTDECK_WORK").unwrap().into();
    assert!(app.data.cwd.join("isolated-parallel").is_file());
    app.file = Some(app.data.cwd.join("pilot"));
    app.models.push("deepseek-flash".into());
    app.draft = "parallel alpha".into();
    app.send();
    app.switch(None);
    app.draft = "parallel beta".into();
    app.send();
    assert_eq!(app.data.chats.len(), 2);
    assert!(app.data.chats.iter().all(|c| c.live.run.is_some()));
    app.switch(Some(1));
    app.draft = "stay here".into();
    let mut finished_first = None;
    let wait = |app: &mut Deck, first: &mut Option<String>| {
        for _ in 0..900 {
            app.poll();
            if first.is_none()
                && let Some(chat) = app.data.chats.iter().find(|c| c.live.run.is_none())
            {
                *first = Some(chat.title.clone());
            }
            if !app.any_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        for c in &app.data.chats {
            let turn = c.turns.last().unwrap();
            assert!(turn.error.is_empty(), "{}: {}", c.title, turn.error);
        }
        assert!(!app.any_running());
    };
    wait(&mut app, &mut finished_first);
    assert!(app.data.cwd.join("overlapped").exists());
    assert_eq!(finished_first.as_deref(), Some("parallel beta"));
    assert_eq!(app.draft, "stay here");
    assert_eq!(app.selected, Some(1));
    for (i, name) in ["beta", "alpha"].iter().enumerate() {
        assert_eq!(app.data.chats[i].turns[0].answer, format!("reply {name}"));
    }
    let session = app.data.chats[1].session.clone();
    assert!(session.is_some() && session != app.data.chats[0].session);
    app.draft = "follow alpha".into();
    app.send();
    wait(&mut app, &mut finished_first);
    assert_eq!(app.data.chats[0].session, session);
    assert_eq!(app.data.chats[0].turns[1].answer, "reply follow");
}

#[test]
fn effort_follows_each_chat_across_background_capture_reload_and_reset() {
    use effort::Effort;
    let mut app = Deck::new();
    let root = tempfile::tempdir().unwrap();
    app.file = Some(root.path().to_owned());
    app.configured_effort = Some(Effort::Auto);
    let (a, _) = start_fake(&mut app, "A");
    app.set_effort(Some(Effort::Medium));
    app.switch(None);
    assert_eq!(app.effort, None);
    let (b, _) = start_fake(&mut app, "B");
    app.set_effort(Some(Effort::Low));
    for (tx, id) in [(a, "alpha"), (b, "beta")] {
        tx.send(Event::Session(id.into())).unwrap();
        tx.send(Event::End(false)).unwrap();
    }
    app.poll();
    assert_eq!(app.effort, Some(Effort::Low));
    app.switch(Some(1));
    assert_eq!(app.effort, Some(Effort::Medium));
    let load = || -> state::Store {
        serde_json::from_slice(&std::fs::read(root.path().join("config.json")).unwrap()).unwrap()
    };
    let mut reopened = Deck::new();
    reopened.file = app.file.clone();
    reopened.data = load();
    reopened.data.chats =
        serde_json::from_slice(&std::fs::read(root.path().join("history.json")).unwrap()).unwrap();
    reopened.switch(Some(1));
    assert_eq!(reopened.effort, Some(Effort::Medium));
    reopened.set_effort(Some(Effort::Auto));
    assert_eq!(load().session_efforts["alpha"], Effort::Auto);
    reopened.switch(Some(0));
    assert_eq!(reopened.effort, Some(Effort::Low));
    reopened.switch(Some(1));
    reopened.set_effort(None);
    assert!(!load().session_efforts.contains_key("alpha"));
    assert_eq!(load().session_efforts["beta"], Effort::Low);
    reopened.switch(Some(0));
    reopened.switch(Some(1));
    assert_eq!(reopened.effort, None);
}

#[test]
fn pin_survives_session_capture_and_reordering() {
    let mut app = Deck::new();
    let (a, _) = start_fake(&mut app, "A");
    app.toggle_pin(0);
    let (b, _) = start_fake(&mut app, "B");
    app.data.chats[1].stamp = 42;
    assert_eq!(app.timeline(), vec![1, 0]);
    for (tx, id) in [(a, "alpha"), (b, "beta")] {
        tx.send(Event::Session(id.into())).unwrap();
        tx.send(Event::End(false)).unwrap();
    }
    app.poll();
    app.merge_history(vec![]);
    assert_eq!(app.data.chats[0].title, "A");
    assert_eq!(app.data.pinned_sessions.len(), 1);
    assert!(app.data.pinned_sessions.contains("alpha"));
    app.toggle_pin(0);
    assert!(app.data.pinned_sessions.is_empty() && !app.data.chats[0].local_pin);
}

#[test]
fn compacting_is_transient_and_does_not_open_the_live_heading() {
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    app.data.cwd = "PilotDeck".into();
    app.version = "0.10.5".into();
    let (tx, _) = start_fake(&mut app, "检查会话恢复逻辑");
    let mut ctx = Context::new(chrome::chosen(&app.data, true).skin());
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
        for _ in 0..5 {
            ctx.frame(canvas, app);
        }
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| [n.label(), n.value()].contains(&Some(Lang::Zh.t("compacting"))))
    };
    tx.send(Event::Thinking("sample".into())).unwrap();
    assert!(!draw(&mut ctx, &mut canvas, &mut app));
    click_control(&mut ctx, &mut canvas, &mut app, "thoughts");
    assert!(app.data.chats[0].turns[0].activity.parts[0].open);
    click_control(&mut ctx, &mut canvas, &mut app, "thoughts");
    tx.send(Event::Compacting(true)).unwrap();
    assert!(draw(&mut ctx, &mut canvas, &mut app));
    preview(&canvas, "compacting");
    assert!(!app.data.chats[0].turns[0].activity.parts[0].open);
    tx.send(Event::Compacting(false)).unwrap();
    tx.send(Event::Text("已完成检查。".into())).unwrap();
    assert!(!draw(&mut ctx, &mut canvas, &mut app));
    assert_eq!(app.data.chats[0].turns[0].answer, "已完成检查。");
}

#[test]
fn thoughts_have_no_preview_and_only_open_on_click() {
    let mut app = Deck::new();
    app.data.cwd = "PilotDeck".into();
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    let (tx, _) = start_fake(&mut app, "Review");
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = Context::new(skin);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let visible = |ctx: &mut Context| {
        ctx.accessibility().nodes.into_iter().any(|(_, n)| {
            [n.label(), n.value()]
                .into_iter()
                .flatten()
                .any(|s| s.contains("sample"))
        })
    };
    for chunk in ["sample".into(), "line\n".repeat(80)] {
        tx.send(Event::Thinking(chunk)).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(!app.data.chats[0].turns[0].activity.parts[0].open);
        assert!(!visible(&mut ctx));
    }
    click_control(&mut ctx, &mut canvas, &mut app, "thoughts");
    tx.send(Event::Thinking("more".into())).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(app.data.chats[0].turns[0].activity.parts[0].open);
    assert!(visible(&mut ctx));
    click_control(&mut ctx, &mut canvas, &mut app, "thoughts");
    tx.send(Event::Thinking("still hidden".into())).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(!app.data.chats[0].turns[0].activity.parts[0].open);
}

#[test]
fn interleaved_activity_keeps_independent_folds() {
    use activity::{Status, Stream::*, Tool};
    let mut app = Deck::new();
    let root = tempfile::tempdir().unwrap();
    app.file = Some(root.path().to_owned());
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    app.data.cwd = "PilotDeck".into();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 930., 1.).unwrap();
    let (tx, _stop) = start_fake(&mut app, "检查会话恢复逻辑，确认重启后消息顺序是否正确。");
    let call = |id: &str, cmd: &str| {
        Event::Tool(Tool::start(
            id.into(),
            "bash".into(),
            serde_json::json!({"command":cmd}),
        ))
    };
    let result = |id: &str| {
        Event::Tool(Tool {
            id: id.into(),
            status: Status::Success,
            output: "ok".into(),
            ..Default::default()
        })
    };
    for event in [
        Event::Text("我会先检查".into()),
        Event::Text("消息的保存和读取顺序，再跑一次恢复测试。".into()),
        call("a", "rg -n messages src/history.rs"),
        call("b", "rg -n activity src/state.rs"),
        result("b"),
        Event::Thinking("检查工具结果回传较晚时，界面是否仍按调用开始的顺序排列。".into()),
        Event::Text(
            "\n\n历史文件保留了消息顺序。接下来检查界面恢复后是否把连续调用分到了同一组。".into(),
        ),
        call("c", "cargo test --release import_filters_and_merges"),
        result("a"),
        result("c"),
        Event::Thinking("\n\n核对恢复后的两组调用数量和最终回复。".into()),
        Event::Text(
            "\n\n**恢复测试通过。** 两组命令分别保留在对应的进度说明下方，回复只显示一次。".into(),
        ),
        Event::Session("abcd1234".into()),
    ] {
        tx.send(event).unwrap();
    }
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let turn = &app.data.chats[0].turns[0];
    let parts = &turn.activity.parts;
    assert_eq!(
        parts.iter().map(|p| p.stream).collect::<Vec<_>>(),
        [Text, Tools, Thought, Text, Tools, Thought, Text]
    );
    assert_eq!(parts[1].range, 0..2);
    assert_eq!(parts[4].range, 2..3);
    assert_eq!(turn.activity.tools[0].output, "ok");
    assert!(!turn.answer.contains("核对"));
    assert!(!serde_json::to_string(turn).unwrap().contains("核对"));
    preview(&canvas, "timeline");
    tx.send(Event::End(false)).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let turn = &app.data.chats[0].turns[0];
    assert!(!turn.activity.process_open && turn.duration_ms.is_some());
    app.data.chats[0].turns[0].duration_ms = Some(406_000);
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    let turn = &app.data.chats[0].turns[0];
    let saved: state::Turn = serde_json::from_slice(&serde_json::to_vec(turn).unwrap()).unwrap();
    assert_eq!(saved.duration_ms, turn.duration_ms);
    let label = activity::duration_label(turn.duration_ms, Lang::Zh);
    let shown = |ctx: &mut Context| {
        ctx.accessibility()
            .nodes
            .into_iter()
            .any(|(_, n)| n.label() == Some(Lang::Zh.t("commands_ran_one")))
    };
    assert!(!shown(&mut ctx));
    preview(&canvas, "timedone");
    click_named(&mut ctx, &mut canvas, &mut app, &label);
    assert!(shown(&mut ctx));
    click_control(&mut ctx, &mut canvas, &mut app, "commands_ran_one");
    let parts = &app.data.chats[0].turns[0].activity.parts;
    assert!(!parts[1].open && parts[4].open);
    assert!(!parts[2].open && !parts[5].open);
    ctx.input.pointer = None;
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "timelineopen");
    click_control(&mut ctx, &mut canvas, &mut app, "thoughts");
    let parts = &app.data.chats[0].turns[0].activity.parts;
    assert_ne!(parts[2].open, parts[5].open);
    assert!(parts[4].open);
    click_named(&mut ctx, &mut canvas, &mut app, &label);
    assert!(!shown(&mut ctx));
    click_named(&mut ctx, &mut canvas, &mut app, &label);
    assert!(app.data.chats[0].turns[0].activity.parts[4].open);
}

#[test]
fn checkpoint_error_keeps_reply_and_diagnostic_without_resending() {
    let mut app = Deck::new();
    let root = tempfile::tempdir().unwrap();
    app.file = Some(root.path().to_owned());
    app.data.cwd = "PilotDeck".into();
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    let (tx, _) = start_fake(&mut app, "检查项目文件");
    let err = "Failed to reconcile thread source accounting: session cost has no exact legacy/source decomposition";
    tx.send(Event::Text("检查已完成。".into())).unwrap();
    tx.send(Event::Error(err.into())).unwrap();
    tx.send(Event::End(false)).unwrap();
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = Context::new(skin);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut app);
    }
    let visible = |ctx: &mut Context, s: &str| {
        ctx.accessibility().nodes.iter().any(|(_, n)| {
            [n.label(), n.value()]
                .into_iter()
                .flatten()
                .any(|text| text.contains(s))
        })
    };
    preview(&canvas, "costwarning");
    assert!(app.data.chats[0].turns[0].accounting_failed());
    assert!(visible(&mut ctx, "分项费用"));
    assert!(!visible(&mut ctx, "source accounting"));
    click_control(&mut ctx, &mut canvas, &mut app, "error_details");
    assert!(visible(&mut ctx, "source accounting"));
    assert!(!app.any_running());
    let saved: Vec<state::Chat> =
        serde_json::from_slice(&std::fs::read(root.path().join("history.json")).unwrap()).unwrap();
    assert_eq!(saved[0].turns.len(), 1);
    assert_eq!(saved[0].turns[0].answer, "检查已完成。");
    assert_eq!(saved[0].turns[0].error, err);
}
