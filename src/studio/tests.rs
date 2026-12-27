use super::*;
use crate::{
    engine::{Event, Job},
    state::{Live, RunningTurn},
    tests::{click_control, preview},
};
use cpui::{Context, Offscreen, Shortcut};
pub(super) fn sample(base: &Path) -> Deck {
    let mut a = Deck::new();
    let cwd = base.join("project");
    fs::create_dir_all(&cwd).unwrap();
    let dir = base.join("profile");
    fs::create_dir_all(&dir).unwrap();
    a.uploads = crate::workspaces::Uploads::load(&dir);
    a.file = Some(dir);
    a.version = "0.10.6".into();
    a.data.cwd = cwd.clone();
    a.data.lang = Lang::Zh;
    let mut t = Turn {
        prompt: "检查界面布局".into(),
        answer: "已完成主要布局。".into(),
        model: "Example".into(),
        usage: Some((14320, 495)),
        ..Default::default()
    };
    let mut flow = Flow::default();
    for signal in [
        Signal::Window(Some(22000), Some(32768), false),
        Signal::Cost(0.04),
        Signal::servers(&[json!({"name":"docs","status":"connected"})]),
        Signal::plan(
            &json!([{"step":"梳理组件","status":"completed"},{"step":"补充测试","status":"inProgress"}]),
        ),
    ] {
        flow.apply(&mut t, signal, Lang::En, &mut a.notice);
    }
    t.activity.tools.push(
        crate::background::task(
            "agent:a",
            "Layout review",
            Status::Success,
            "Found two changes",
        )
        .unwrap(),
    );
    a.data.chats.push(Chat {
        agent: Agent::Codex,
        cwd,
        session: Some(Agent::Codex.key("synthetic")),
        stamp: 1,
        provider: String::new(),
        title: "界面审查".into(),
        external: false,
        local_pin: false,
        live: Live {
            flow,
            ..Default::default()
        },
        turns: vec![t],
    });
    a.selected = Some(0);
    a.load_drafts();
    a
}
use crate::activity::Status;
#[test]
fn controls_open_without_leaking_private_fields() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "desk-inbox");
    for (key, p, tag) in [
        ("desk_context", Page::Context, "desk-context"),
        ("desk_stats", Page::Stats, "desk-stats"),
        ("desk_team", Page::Team, "desk-team"),
        ("desk_find", Page::Find, "desk-find"),
    ] {
        click_control(&mut ctx, &mut canvas, &mut a, key);
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        assert_eq!(a.studio.page, p);
        preview(&canvas, tag);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "desk_quote");
    assert!(a.draft.contains("> 已完成"));
    ctx.input.push_shortcut(Shortcut::command('f'));
    ctx.frame(&mut canvas, &mut a);
    assert!(a.data.chats[0].live.find.visible());
    let encoded = serde_json::to_string(&a.data.chats[0].turns[0].trace).unwrap();
    assert!(!encoded.contains("secret"));
}
#[test]
fn restart_restores_text_image_queue_but_does_not_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let img = cpui::ClipboardImage::from_png(include_bytes!("../../assets/deckiyo.png").to_vec())
        .unwrap();
    a.files
        .push(Attachment::screenshot(&mut a.uploads, img, Lang::Zh).unwrap());
    a.draft = "later".into();
    a.enqueue(false);
    a.draft = "unsent".into();
    a.flush_drafts();
    drop(a);
    let mut app = sample(dir.path());
    assert_eq!(app.draft, "unsent");
    app.poll();
    let flow = &app.data.chats[0].live.flow;
    assert!(flow.paused);
    assert_eq!(flow.queue[0].text, "later");
    assert!(flow.queue[0].files[0].source().is_file());
    assert!(app.current_run().is_none());
}
#[test]
fn unconfirmed_injection_is_held_and_failure_stops_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let (mut job, events, _) = Job::simulated();
    let (tx, rx) = mpsc::channel();
    job.replies = tx;
    a.data.chats[0].live.run = Some(RunningTurn::new(job, None));
    events.send(Signal::Ready.event()).unwrap();
    a.poll();
    a.draft = "queue me".into();
    a.enqueue(false);
    a.draft = "use this".into();
    a.enqueue(true);
    assert!(
        matches!(rx.try_recv().unwrap(),crate::questions::Reply::Steer(body) if body=="use this")
    );
    events.send(Event::Error("denied".into())).unwrap();
    events.send(Event::End(false)).unwrap();
    a.poll();
    let c = &a.data.chats[0];
    assert_eq!(c.live.flow.queue.len(), 1);
    assert!(c.live.flow.paused);
    assert_eq!(c.live.flow.failed.as_deref(), Some("use this"));
    assert!(c.live.run.is_none());
    assert!(c.turns[0].trace.steers.is_empty());
}
#[test]
fn explicit_side_question_keeps_parent_running_and_disallows_yolo_inheritance() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let (job, _events, _) = Job::simulated();
    a.data.chats[0].live.run = Some(RunningTurn::new(job, None));
    a.data.chats[0].turns.push(Turn {
        prompt: "still running".into(),
        ..Default::default()
    });
    a.mode_override = Some(Mode::Yolo);
    a.draft = "original draft".into();
    a.branch_chat(0, 0, "why?".into()).unwrap();
    assert_eq!(a.selected, Some(1));
    assert_eq!(a.draft, "why?");
    assert_eq!(a.mode_override, None);
    assert!(a.data.chats[0].live.run.is_some());
    assert_eq!(a.data.chats[0].live.draft, "original draft");
    let branch = &a.data.chats[1];
    assert_eq!(branch.turns.len(), 1);
    assert_eq!(
        branch.turns[0].continuation,
        Some(crate::rewind::Continuation::Context)
    );
    assert!(branch.turns[0].trace.parent.is_some());
}
#[test]
fn plans_are_structured_and_quota_is_not_fabricated() {
    let mut t = Turn::default();
    t.trace.observe(&Tool{name:"TodoWrite".into(),input:json!({"todos":[{"content":"one","status":"completed"},{"content":"two","status":"in_progress"}]}).to_string(),..Default::default()});
    assert_eq!(t.trace.plan, [("one".into(), 2), ("two".into(), 1)]);
    assert_eq!(
        Signal::quota(&V::Null),
        Signal::Quota(vec![], Default::default())
    );
    let Signal::Quota(rows, _) =
        Signal::quota(&json!({"primary":{"usedPercent":46,"windowDurationMins":300}}))
    else {
        unreachable!()
    };
    assert!(rows[0].contains("46.0%"));
}

#[test]
#[ignore = "uses only the isolated CLI loopback fixtures"]
fn runtime_controls() {
    use std::env;
    let mut a = Deck::new();
    let native = env::var_os("PILOTDECK_WORK").is_some();
    if native {
        let root = PathBuf::from(env::var_os("PILOTDECK_WORK").unwrap());
        assert!(root.join("isolated-questions").is_file());
        assert_eq!(history::home().unwrap(), root.join("state"));
        assert_eq!(env::var("DEEPSEEK_API_KEY").unwrap(), "local-test");
        assert!(
            env::var("DEEPSEEK_BASE_URL")
                .unwrap()
                .starts_with("http://127.0.0.1:")
        );
        a.data.cwd = root.join("project");
        a.data.exe = env::var_os("PILOTDECK_CLI").unwrap().into();
        a.routes.active = "deepseek".into();
    } else {
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        assert_eq!(env::var("TEST_AGENT").as_deref(), Ok("codex"));
        a.data.cwd = env::var_os("TEST_WORKSPACE").unwrap().into();
        assert!(a.data.cwd.join(".deckiyo-loopback").is_file());
        assert_eq!(
            crate::agents::history::home(Agent::Codex).unwrap().parent(),
            a.data.cwd.parent()
        );
        a.data
            .agents
            .paths
            .insert(Agent::Codex, env::var_os("TEST_AGENT_EXE").unwrap().into());
        a.data.agents.default = Agent::Codex;
    }
    let dir = tempfile::tempdir_in(a.data.cwd.parent().unwrap()).unwrap();
    a.file = Some(dir.path().into());
    a.load_drafts();
    let wait = |a: &mut Deck, predicate: fn(&Deck) -> bool| {
        for _ in 0..1500 {
            if native {
                a.manage_tick(cpui::Waker::new(|| {}));
            }
            a.poll();
            if predicate(a) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("Timed out waiting for loopback session. {}", a.notice)
    };
    if native {
        wait(&mut a, |a| a.chat_api().is_some());
    }
    a.draft = "first-studio".into();
    a.send();
    wait(&mut a, |a| {
        a.current().is_some_and(|c| c.live.flow.ready) || !a.any_running()
    });
    assert!(
        a.current().is_some_and(|c| c.live.flow.ready),
        "{}",
        a.notice
    );
    a.draft = "extra-studio".into();
    a.enqueue(true);
    a.draft = "queue-studio".into();
    a.enqueue(false);
    a.switch(None);
    a.draft = "independent draft".into();
    wait(&mut a, |a| !a.any_running());
    assert_eq!(a.draft, "independent draft");
    assert!(a.selected.is_none());
    let chat = &a.data.chats[0];
    assert_eq!(
        chat.turns[0].trace.steers,
        ["extra-studio"],
        "{} · {}",
        chat.turns[0].error,
        a.notice
    );
    assert_eq!(chat.turns.len(), 2, "{}", a.notice);
    assert_eq!(chat.turns[1].prompt, "queue-studio");
    assert_eq!(chat.turns[1].error, "");
    a.switch(Some(0));
    if native {
        a.measure(false);
        wait(&mut a, |a| !a.studio.working());
        assert!(a.studio.note.is_empty(), "{}", a.studio.note);
    }
    a.measure(true);
    assert!(a.studio.working(), "{}", a.studio.note);
    wait(&mut a, |a| !a.studio.working());
    assert_eq!(a.studio.note, a.data.lang.t("desk_compacted"));
}

#[test]
#[ignore = "requires two real CLIs and a loopback model in scripts/test-agents.py"]
fn parallel_team() {
    use std::env;
    assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
    assert_eq!(env::var("TEST_AGENT").as_deref(), Ok("codex"));
    assert_eq!(env::var("ANTHROPIC_API_KEY").as_deref(), Ok("offline-test"));
    assert!(
        env::var("ANTHROPIC_BASE_URL")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let dir = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
    assert!(dir.join(".deckiyo-loopback").is_file());
    for a in [Agent::Claude, Agent::Codex] {
        assert_eq!(
            crate::agents::history::home(a).unwrap().parent(),
            dir.parent()
        );
    }
    let tmp = tempfile::tempdir_in(&dir).unwrap();
    let mut a = sample(tmp.path());
    a.data
        .agents
        .paths
        .insert(Agent::Codex, env::var_os("TEST_AGENT_EXE").unwrap().into());
    a.data.agents.paths.insert(
        Agent::Claude,
        env::var_os("DECKIYO_TEST_CLAUDE_PEER").unwrap().into(),
    );
    let root = a.data.chats[0].live.id;
    a.draft = "private parent note".into();
    a.dispatch_team(
        0,
        BTreeMap::from([
            (Agent::Codex, "review layout".into()),
            (Agent::Claude, "check names".into()),
        ]),
    );
    assert_eq!(
        a.data.chats.iter().filter(|c| c.live.run.is_some()).count(),
        2,
        "{}",
        a.notice
    );
    assert_eq!(a.current().unwrap().live.id, root);
    assert_eq!(a.draft, "private parent note");
    for _ in 0..1600 {
        a.poll();
        if !a.any_running() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!a.any_running());
    assert_eq!(a.data.chats.len(), 3);
    for c in a.data.chats.iter().filter(|c| c.live.id != root) {
        let turn = &c.turns[0];
        assert_eq!(turn.mode, Mode::Read);
        assert_eq!(turn.error, "");
        assert!(turn.answer.contains("local-ok"));
        assert!(turn.trace.parent.as_ref().is_some_and(|link| link.team));
    }
}

#[test]
fn workspace_screenshots() {
    for (lang, tag) in [(Lang::En, "en"), (Lang::Zh, "zh")] {
        let dir = tempfile::tempdir().unwrap();
        let mut a = sample(dir.path());
        a.data.lang = lang;
        let c = &mut a.data.chats[0];
        let t = &mut c.turns[0];
        t.model = "gpt-5.4".into();
        t.trace.used = Some(15360);
        t.trace.limit = Some(32768);
        if lang == Lang::En {
            c.title = "Review keyboard controls".into();
            t.prompt = "Review keyboard navigation".into();
            t.answer = "The shortcut handlers are in place.".into();
            t.trace.plan = vec![
                ("Review keyboard shortcuts".into(), 2),
                ("Verify focus order".into(), 1),
                ("Run regression tests".into(), 0),
            ];
        } else {
            t.trace.plan = vec![
                ("梳理键盘快捷键".into(), 2),
                ("检查焦点切换顺序".into(), 1),
                ("运行回归测试".into(), 0),
            ];
        }
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
        click_control(&mut ctx, &mut canvas, &mut a, "desk_context");
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        preview(&canvas, &format!("workspace-{tag}"));
        assert_eq!(a.studio.page, Page::Context);
    }
}

#[test]
fn annotate_a_draft_image_without_writing_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let source = a.data.cwd.join("screenshot.png");
    let raw = include_bytes!("../../assets/deckiyo.png");
    fs::write(&source, raw).unwrap();
    a.attach_paths(vec![source.clone()]);
    let mut t = crate::theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "desk_annotate");
    for _ in 0..20 {
        ctx.frame(&mut canvas, &mut a);
        thread::sleep(Duration::from_millis(3));
    }
    crate::tests::click(&mut ctx, &mut canvas, &mut a, 580., 385.);
    preview(&canvas, "desk-mark");
    click_control(&mut ctx, &mut canvas, &mut a, "desk_apply_marks");
    assert!(a.draft.contains(a.data.lang.t("desk_marks")));
    assert_eq!(a.files.len(), 1);
    assert_ne!(a.files[0].source(), source);
    assert_eq!(fs::read(&source).unwrap(), raw);
}
#[test]
fn current_request_can_branch_without_copying_partial_output() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let (job, _events, _) = Job::simulated();
    a.data.chats[0].live.run = Some(RunningTurn::new(job, None));
    a.branch_chat(0, 0, "side".into()).unwrap();
    assert!(a.data.chats[0].live.run.is_some());
    assert_eq!(
        a.data.chats[1].turns[0].prompt,
        a.data.chats[0].turns[0].prompt
    );
    assert!(a.data.chats[1].turns[0].answer.is_empty());
}

#[test]
fn task_rows_keep_one_status_and_open_the_right_detail() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    a.data.dark = true;
    a.data.chats[0].cwd = PathBuf::from("Demo/workspace");
    a.data.chats[0].turns[0].activity.tools[0].ms = Some(4500);
    for (id, name, status) in [
        ("shell-1", "List project files", Status::Running),
        (
            "shell-2",
            "Check workspace configuration and run the regression suite",
            Status::Failed,
        ),
        ("shell-3", "Typecheck", Status::Success),
        ("shell-4", "Review modified files", Status::Unknown),
    ] {
        a.data.chats[0].turns[0]
            .activity
            .tools
            .push(crate::background::task(id, name, status, "fixture").unwrap());
    }
    let mut theme = crate::theme(true);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "studio-left");
    click_control(&mut ctx, &mut canvas, &mut a, "desk_completed");
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "studio-expanded");
    let text = format!(
        "{} · Typecheck · {}",
        a.data.chats[0].title,
        a.data.lang.t("desk_done")
    );
    crate::tests::click_named(&mut ctx, &mut canvas, &mut a, &text);
    assert_eq!(
        a.studio.selected_task,
        Some((a.data.chats[0].live.id, 0, 3))
    );
    click_control(&mut ctx, &mut canvas, &mut a, "desk_return");
    assert!(a.studio.selected_task.is_none());
}

#[test]
fn inbox_failure_details_and_recovery_are_explicit() {
    for (lang, dark, w, h, tag) in [
        (Lang::En, false, 740., 550., "narrow-en"),
        (Lang::Zh, true, 1180., 790., "attention-zh"),
        (Lang::En, false, 1180., 790., "attention-en"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut a = sample(dir.path());
        a.data.dark = dark;
        a.data.lang = lang;
        let c = &mut a.data.chats[0];
        a.data.cwd = PathBuf::from("Demo/Atlas");
        c.cwd = a.data.cwd.clone();
        c.agent = Agent::CodeWhale;
        c.session = None;
        if lang == Lang::En {
            c.title = "Keyboard navigation review".into();
        }
        let t = &mut c.turns[0];
        t.duration_ms = Some(47100);
        t.error = "Failed to reconcile thread source accounting: sample".into();
        for (id, label, status, ms) in [
            ("a", "Verify keyboard navigation", Status::Running, None),
            ("b", "Check contrast", Status::Failed, Some(1540)),
            ("c", "Audit labels", Status::Success, Some(3040)),
        ] {
            let label = if lang == Lang::Zh {
                match id {
                    "a" => "验证键盘导航",
                    "b" => "检查颜色对比度",
                    _ => "核对控件标签",
                }
            } else {
                label
            };
            let mut tool = crate::background::task(id, label, status, "test fixture").unwrap();
            tool.ms = ms;
            t.activity.tools.push(tool);
        }
        let mut theme = crate::theme(dark);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(w, h, 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        click_control(&mut ctx, &mut canvas, &mut a, "desk_title");
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        preview(&canvas, tag);
        click_control(&mut ctx, &mut canvas, &mut a, "error_details");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut a);
        }
        if dark {
            click_control(&mut ctx, &mut canvas, &mut a, "desk_retry_draft");
            assert!(a.draft.contains("检查界面布局"));
        } else {
            click_control(&mut ctx, &mut canvas, &mut a, "desk_mark_resolved");
            assert!(a.data.chats[0].turns[0].trace.dismissed);
            assert!(a.draft.is_empty());
        }
        assert!(a.current_run().is_none());
    }
}

#[test]
fn find_opens_nested_details_without_changing_manual_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = sample(dir.path());
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1100., 800., 1.).unwrap();
    let t = &mut app.data.chats[0].turns[0];
    t.activity = Default::default();
    t.activity.append(crate::activity::Tool {
        id: "t".into(),
        name: "shell".into(),
        input: "cargo test".into(),
        status: Status::Success,
        output: format!(
            "{}test workspace::restore ... ok\n{}",
            "line\n".repeat(60),
            "more\n".repeat(30)
        ),
        ..Default::default()
    });
    t.answer.clear();
    t.activity.text(&mut t.answer, "测试通过。");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    ctx.input.push_shortcut(Shortcut::command('f'));
    ctx.frame(&mut canvas, &mut app);
    app.data.chats[0].live.find.query = "restore".into();
    for _ in 0..12 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "find-tool");
    app.data.chats[0].live.find.query = "line".into();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    click_control(&mut ctx, &mut canvas, &mut app, "find_next");
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(!app.data.chats[0].turns[0].activity.process_open);
    assert!(!app.data.chats[0].turns[0].activity.tools[0].open);
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    ctx.frame(&mut canvas, &mut app);
    assert!(!app.data.chats[0].live.find.visible());
}

#[test]
fn selected_send_key_queues_once_and_plain_enter_can_insert_lines() {
    use crate::conversation::SendKey;
    use cpui::Key;
    for (key, send) in [
        (SendKey::Enter, Shortcut::new(Key::Enter)),
        (SendKey::Shift, Shortcut::new(Key::Enter).shift()),
        (SendKey::Command, Shortcut::command(Key::Enter)),
    ] {
        let d = tempfile::tempdir().unwrap();
        let mut a = sample(d.path());
        a.data.send_key = key;
        let (job, _tx, _) = Job::simulated();
        a.data.chats[0].live.run = Some(RunningTurn::new(job, None));
        a.draft = "First".into();
        a.focus = true;
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1100., 800., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut a);
        }
        if key != SendKey::Enter {
            ctx.input.push_shortcut(Shortcut::new(Key::Enter));
            ctx.frame(&mut canvas, &mut a);
            assert!(a.draft.contains('\n'));
        }
        ctx.input.push_shortcut(send);
        ctx.frame(&mut canvas, &mut a);
        assert!(a.draft.is_empty(), "{key:?}");
        assert_eq!(a.data.chats[0].live.flow.queue.len(), 1);
    }
}

#[test]
fn worker_rows_and_pending_counts_route_to_their_own_session() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = sample(tmp.path());
    let mut senders = vec![];
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1230., 820., 1.).unwrap();
    let first = &mut a.data.chats[0];
    first.title = "审查搜索逻辑".into();
    first.turns[0].model = "gpt-5.4".into();
    first.cwd = PathBuf::from("Atlas");
    first.turns[0].prompt = "检查搜索结果和空状态。".into();
    first.turns[0].answer = "正在并行检查搜索逻辑和键盘导航。".into();
    first.turns[0].activity.tools.clear();
    for (label, output, status) in [
        ("检查搜索结果", "读取 src/search.rs", Status::Running),
        ("验证键盘导航", "完成", Status::Success),
        ("检查空状态", "未通过", Status::Failed),
    ] {
        let id = format!("agent:{}", first.turns[0].activity.tools.len());
        first.turns[0]
            .activity
            .append(crate::background::task(&id, label, status, output).unwrap());
    }
    first.turns[0].activity.tools[0].child_usage = crate::agents::children::usage::codex(
        &json!({"total":{"totalTokens":12840,"inputTokens":12000,"cachedInputTokens":9234,"outputTokens":840}})
    ).map(Box::new);
    let (mut job, tx, parent_stop) = Job::simulated();
    let (tx_req, rx_req) = std::sync::mpsc::channel();
    job.replies = tx_req;
    tx.send(Event::ChildControl(
        crate::agents::children::Change::Register {
            agent: Agent::Codex,
            session: first.session.clone(),
            key: "agent:0".into(),
            ticket: 7,
        },
    ))
    .unwrap();
    senders.push(tx);
    first.live.run = Some(RunningTurn::new(job, None));
    a.data.cwd = first.cwd.clone();
    for (i, label) in ["选择测试范围", "运行项目测试", "更新文档"]
        .iter()
        .enumerate()
    {
        let mut chat:Chat=serde_json::from_value(json!({"agent":"codex","title":label,"session":format!("fixture-{i}"),"cwd":"Atlas","turns":[]})).unwrap();
        chat.turns.push(Turn {
            prompt: label.to_string(),
            ..Default::default()
        });
        if i == 2 {
            chat.live.unread = true;
        } else {
            let (job, tx, _) = Job::simulated();
            senders.push(tx);
            let mut run = RunningTurn::new(job, None);
            run.questions.push(crate::questions::Form::parse(&json!({"id":"q","request":{"questions":[{"id":if i==1{"permission"}else{"range"},"question":label,"allow_free_text":true}]}})).unwrap());
            chat.live.run = Some(run);
        }
        a.data.chats.push(chat);
    }
    for _ in 0..8 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "workers-zh");
    let title = format!(
        "检查搜索结果 · {}",
        Lang::Zh.t(parts::status_key(Status::Running))
    );
    crate::tests::click_named(&mut ctx, &mut canvas, &mut a, &title);
    assert_eq!(
        a.studio.selected_task,
        Some((a.data.chats[0].live.id, 0, 0))
    );
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "worker-detail");
    click_control(&mut ctx, &mut canvas, &mut a, "child_stop");
    assert!(rx_req.try_recv().is_err());
    click_control(&mut ctx, &mut canvas, &mut a, "child_stop_yes");
    assert!(matches!(
        rx_req.try_recv(),
        Ok(crate::questions::Reply::StopChild(7))
    ));
    assert!(!parent_stop.load(std::sync::atomic::Ordering::Relaxed));
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..6 {
        ctx.frame(&mut canvas, &mut a);
    }
    a.data.closed_folders.insert(history::identity(&a.data.cwd));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    let label = Lang::Zh.t("worker_needed").replace("{n}", "2");
    crate::tests::click_named(&mut ctx, &mut canvas, &mut a, &label);
    assert!(matches!(a.selected, Some(1 | 2)));
    assert!(a.current_run().is_some_and(|r| !r.questions.is_empty()));
}
