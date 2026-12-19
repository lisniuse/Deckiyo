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
