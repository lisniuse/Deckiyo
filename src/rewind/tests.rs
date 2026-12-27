use super::*;
use crate::{
    Mode,
    activity::{Status, Tool},
    state::{Live, Turn},
    tests::{click_control, preview},
};
use cpui::{Context, Offscreen};
use std::{fs, time::Duration};

fn sample(dir: &Path) -> Deck {
    let mut a = Deck::new();
    let cwd = dir.join("workspace");
    fs::create_dir_all(&cwd).unwrap();
    let profile = dir.join("profile");
    fs::create_dir_all(&profile).unwrap();
    a.uploads = crate::workspaces::Uploads::load(&profile);
    a.file = Some(profile);
    a.data.cwd = cwd.clone();
    a.data.lang = Lang::Zh;
    a.data.chats.push(Chat {
        agent: Agent::Acp,
        cwd,
        stamp: 1,
        session: Some(Agent::Acp.key("fixture")),
        provider: String::new(),
        title: "Workspace".to_owned(),
        external: false,
        local_pin: false,
        live: Live::default(),
        turns: vec![
            Turn {
                prompt: "Keep this".into(),
                answer: "Retained".into(),
                checkpoint: Some("none".into()),
                ..Default::default()
            },
            Turn {
                prompt: "Change the heading".into(),
                answer: "Discard this".into(),
                ..Default::default()
            },
        ],
    });
    a.selected = Some(0);
    a
}
fn receipt(a: &Deck) -> Journal {
    let c = &a.data.chats[0];
    Journal {
        operation: "sample-fork".into(),
        target: Target {
            agent: c.agent,
            cwd: c.cwd.clone(),
            keep: 1,
            digest: Target::digest(c),
            session: c.session.clone(),
        },
        scope: Scope::Conversation,
        preserve: true,
        paths: vec![],
        change: Some(Change {
            session: None,
            continuation: Some(Continuation::Context),
        }),
    }
}
fn recorded_edit(a: &mut Deck) -> PathBuf {
    let path = a.data.cwd.join("chapter.md");
    fs::write(&path, "old").unwrap();
    let mut capture = files::begin(a.file.as_ref().unwrap(), &a.data.cwd).unwrap();
    fs::write(&path, "new").unwrap();
    capture.observe(&Tool {
        id: "x".into(),
        name: "Write".into(),
        status: Status::Success,
        input: serde_json::json!({"file_path":"chapter.md","content":"new"}).to_string(),
        ..Default::default()
    });
    a.data.chats[0].turns[1].checkpoint = Some(capture.finish().unwrap());
    path
}
#[test]
fn retained_prefix_survives_restart_and_receipt_cleanup_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let log = receipt(&a);
    let file = a.file.clone().unwrap();
    let record = file.join(JOURNAL);
    assert!(a.try_save());
    state::write(record.clone(), &log).unwrap();
    a.recover_rewind();
    assert!(!a.rewind.unresolved);
    assert!(!record.exists());
    assert_eq!(a.data.chats.len(), 2);
    assert_eq!(a.data.chats[0].turns.len(), 1);
    assert_eq!(a.data.chats[1].turns.len(), 2);
    assert_eq!(a.draft, "Change the heading");
    state::write(record.clone(), &log).unwrap();
    let mut restarted = Deck::new();
    restarted.file = Some(file.clone());
    restarted.start_local_history(file.join("history.json"));
    restarted.recover_rewind();
    assert!(!record.exists());
    assert!(!restarted.rewind.unresolved);
    assert_eq!(restarted.data.chats.len(), 2);
    let chat = &restarted.data.chats[0];
    assert_eq!(chat.turns[0].continuation, Some(Continuation::Context));
    let body = context(&chat.turns).unwrap();
    assert!(body.contains("Retained") && !body.contains("Discard this"));
    assert!(chat.session.is_none());
    assert!(restarted.data.chats[1].session.is_some());
}
#[test]
fn unresolved_intent_or_moved_head_never_replays() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let mut log = receipt(&a);
    let path = a.file.as_ref().unwrap().join(JOURNAL);
    log.change = None;
    state::write(path.clone(), &log).unwrap();
    a.recover_rewind();
    assert!(a.rewind.unresolved && path.exists());
    assert_eq!(a.data.chats[0].turns.len(), 2);
    let log = receipt(&a);
    a.data.chats[0].turns[1].answer.push('!');
    assert!(!a.finish_rewind(&log, None));
    assert_eq!(a.data.chats.len(), 1);
}
#[test]
fn returned_attachment_is_independent_and_draft_is_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    a.mode_override = Some(Mode::Yolo);
    a.draft = "unsent".into();
    let image = cpui::ClipboardImage::from_png(include_bytes!("../../assets/deckiyo.png").to_vec())
        .unwrap();
    let file = attachments::Attachment::screenshot(&mut a.uploads, image, Lang::En).unwrap();
    for t in &mut a.data.chats[0].turns {
        t.attachments.push(file.sent(&a.uploads, true).unwrap());
        t.prompt.push_str("\n[Attached image: screenshot.png]");
    }
    let log = receipt(&a);
    assert!(a.finish_rewind(&log, None));
    assert_eq!(a.draft, "Change the heading\n\nunsent");
    assert!(a.mode_override.is_none());
    for t in &a.data.chats[1].turns {
        t.attachments[0].forget(&a.uploads);
    }
    assert!(
        a.data.chats[0].turns[0].attachments[0]
            .recall(&mut a.uploads, Lang::En)
            .is_some()
    );
    assert!(a.files[0].image_path().unwrap().is_file());
}
#[test]
fn files_only_never_replaces_the_original_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let path = recorded_edit(&mut a);
    let log = receipt(&a);
    let input = Input {
        target: log.target.clone(),
        lang: Lang::En,
        dir: a.file.clone().unwrap(),
        exe: PathBuf::new(),
        temporary: false,
        masked: false,
        expected: vec![],
        portable: true,
        checkpoints: vec![a.data.chats[0].turns[1].checkpoint.clone().unwrap()],
    };
    let stop = AtomicBool::new(false);
    let plan = input.prepare(None, &stop).unwrap();
    assert_eq!(plan.paths, [PathBuf::from("chapter.md")]);
    let saved = plan
        .apply(Scope::Files, false, &stop)
        .map_err(|e| e.reason)
        .unwrap();
    assert!(a.finish_rewind(&saved, None));
    assert_eq!(fs::read_to_string(path).unwrap(), "old");
    assert_eq!(a.data.chats[0].session, log.target.session);
    assert_eq!(a.data.chats[0].turns.len(), 2);
    assert!(a.draft.is_empty());
}
#[test]
fn dialog_requires_confirmation_before_restoring_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let path = recorded_edit(&mut a);
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_title");
    for _ in 0..60 {
        ctx.frame(&mut canvas, &mut a);
        if a.rewind.pending.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut a);
    }
    let review = a.rewind.review.as_ref().expect("open rewind");
    assert_eq!(review.scope, Scope::Conversation);
    assert_eq!(review.plan.as_ref().unwrap().paths.len(), 1);
    preview(&canvas, "rewind");
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_both");
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_next");
    assert!(a.rewind.review.as_ref().unwrap().confirm);
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    preview(&canvas, "rewind-confirm");
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_restore");
    for _ in 0..150 {
        a.poll_rewind();
        if a.rewind.pending.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!a.rewind.unresolved, "{}", a.notice);
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert!(!a.draft.is_empty());
    assert!(a.data.chats[0].turns.len() < 2);
    assert!(!a.file.as_ref().unwrap().join(JOURNAL).exists());
}

#[test]
#[ignore = "requires the isolated Python fixture from scripts/test-agents.py"]
fn acp_new_session_only_receives_retained_text() {
    use std::env;
    assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
    let workspace = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
    assert!(workspace.join(".deckiyo-loopback").is_file());
    let root = tempfile::tempdir_in(&workspace).unwrap();
    let mut a = sample(root.path());
    let python = PathBuf::from(env::var_os("TEST_PYTHON").unwrap());
    assert!(python.is_absolute());
    let cwd = a.data.cwd.clone();
    let script = cwd.join("mock_agent.py");
    fs::write(&script,r#"import json,sys
from pathlib import Path
def out(**msg):
    print(json.dumps(dict(jsonrpc="2.0",**msg)),flush=True)
def update(kind,**body):
    out(method="session/update",params=dict(sessionId="fresh",update=dict(sessionUpdate=kind,**body)))
for line in sys.stdin:
    v=json.loads(line)
    m=v["method"]
    if m=="initialize":
        res=dict(protocolVersion=1,agentCapabilities=dict(loadSession=True))
    elif m=="session/new":
        res=dict(sessionId="fresh")
    elif m=="session/prompt":
        body=json.dumps(v["params"]["prompt"])
        assert "Keep this" in body and "Retained" in body and "revised" in body
        assert "Discard this" not in body and "Change the heading" not in body
        update("tool_call",toolCallId="write",title="Write",rawInput=dict(file_path="test.md",content="result"),status="in_progress")
        Path("test.md").write_text("result")
        update("tool_call_update",toolCallId="write",status="completed")
        update("agent_message_chunk",content=dict(type="text",text="ok"))
        res=dict(stopReason="end_turn")
    else:
        raise AssertionError(m)
    out(id=v["id"],result=res)
"#).unwrap();
    a.data.agents.paths.insert(Agent::Acp, python);
    a.data.agents.args = vec![
        "-I".into(),
        "-u".into(),
        script.to_string_lossy().into_owned(),
    ];
    a.remember_chat_origin(0, a.current_provider_binding(Agent::Acp));
    let log = receipt(&a);
    assert!(a.finish_rewind(&log, None));
    a.draft = "revised".into();
    a.send();
    assert!(a.any_running(), "{}", a.notice);
    for _ in 0..1000 {
        a.poll();
        if !a.any_running() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!a.any_running());
    let chat = &a.data.chats[0];
    assert!(
        chat.session
            .as_deref()
            .is_some_and(|s| s.ends_with(":fresh"))
    );
    let last = chat.turns.last().unwrap();
    assert_eq!(last.error, "");
    assert_eq!(last.prompt, "revised");
    assert_eq!(last.answer, "ok");
    let dir = a.file.as_ref().unwrap();
    let changes = files::preview(dir, &cwd, &[last.checkpoint.clone().unwrap()]).unwrap();
    assert_eq!(changes, [PathBuf::from("test.md")]);
}

#[test]
fn edit_after_stopping_a_follow_up_keeps_original_and_returns_the_draft() {
    use crate::{
        engine::{Event, Job},
        state::RunningTurn,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let (job, events, flag) = Job::simulated();
    a.data.chats[0].live.run = Some(RunningTurn::new(job, None));
    a.draft = "additional text".into();
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_control(&mut ctx, &mut canvas, &mut a, "recall");
    assert!(flag.load(Ordering::Acquire));
    events.send(Event::End(true)).unwrap();
    for _ in 0..80 {
        ctx.frame(&mut canvas, &mut a);
        if a.rewind.pending.is_none() && a.rewind.review.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    let r = a.rewind.review.as_ref().unwrap();
    assert!(r.preserve && r.editing);
    assert_eq!(r.count, 1);
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_start_edit");
    for _ in 0..150 {
        a.poll_rewind();
        if a.rewind.pending.is_none() {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(a.draft, "Change the heading\n\nadditional text");
    assert_eq!(a.data.chats[0].turns.len(), 1);
    assert_eq!(a.data.chats[1].turns.len(), 2);
    assert!(a.data.chats[0].session.is_none());
    assert_eq!(a.data.chats[1].session, Some(Agent::Acp.key("fixture")));
}

#[test]
fn preview_rewind_before_a_confirmed_native_branch() {
    for (lang, tag, prompt, folder) in [
        (
            Lang::En,
            "en",
            "Add keyboard shortcuts to the map editor",
            "/projects/atlas",
        ),
        (
            Lang::Zh,
            "zh",
            "给地图编辑器加上键盘快捷键",
            "/项目/地图编辑器",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut a = sample(dir.path());
        a.data.lang = lang;
        a.data.chats[0].turns.truncate(1);
        a.data.chats[0].turns[0].prompt = prompt.into();
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut a);
        }
        click_control(&mut ctx, &mut canvas, &mut a, "rewind_title");
        for _ in 0..80 {
            ctx.frame(&mut canvas, &mut a);
            if a.rewind.pending.is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Illustrate the dialog with synthetic paths. No native CLI is launched.
        let r = a.rewind.review.as_mut().unwrap();
        r.count = 2;
        r.preserve = true;
        r.scope = Scope::Both;
        let p = r.plan.as_mut().unwrap();
        p.input.target.agent = Agent::Codex;
        p.input.target.cwd = folder.into();
        p.method = Method::Codex;
        p.unavailable = None;
        p.paths = vec!["src/shortcuts.rs".into(), "src/map_editor.rs".into()];
        for _ in 0..6 {
            ctx.frame(&mut canvas, &mut a);
        }
        preview(&canvas, &format!("history-rewind-{tag}"));
        click_control(&mut ctx, &mut canvas, &mut a, "cancel");
        assert!(a.rewind.pending.is_none() && a.rewind.review.is_none());
        assert!(a.draft.is_empty());
    }
}

#[test]
fn scheduled_chats_cannot_drop_the_original_and_parallel_edits_are_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    assert!(!a.rewind_bound(&a.data.chats[0]));
    let target = a.data.chats[0].session.clone().unwrap();
    a.data.task_sessions.insert(target);
    assert!(a.rewind_bound(&a.data.chats[0]));
    let child = a.data.cwd.join("subdir");
    fs::create_dir(&child).unwrap();
    let (job, _events, _flag) = crate::engine::Job::simulated();
    a.data.chats[0].live.run = Some(crate::state::RunningTurn::new(job, None));
    assert!(a.workspace_busy(&child));
    assert!(a.workspace_busy(dir.path()));
    assert!(!a.workspace_busy(a.file.as_ref().unwrap()));
}

#[test]
fn card_restores_one_verified_turn_without_touching_later_files_or_history() {
    use crate::tests::{click_control, click_named, preview};
    let dir = tempfile::tempdir().unwrap();
    let mut a = sample(dir.path());
    let path = recorded_edit(&mut a);
    a.data.chats[0].turns.remove(0);
    let mut capture = files::begin(a.file.as_ref().unwrap(), &a.data.cwd).unwrap();
    let later = a.data.cwd.join("later.md");
    fs::write(&later, "later").unwrap();
    capture.observe(&Tool {
        id: "y".into(),
        name: "Write".into(),
        status: Status::Success,
        input: serde_json::json!({"file_path":"later.md","content":"later"}).to_string(),
        ..Default::default()
    });
    a.data.chats[0].turns.push(Turn {
        prompt: "Create another file".into(),
        answer: "Added the second page.".into(),
        checkpoint: capture.finish(),
        ..Default::default()
    });
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = cpui::Context::new(theme);
    let mut canvas = cpui::Offscreen::new(1130., 1260., 1.).unwrap();
    for _ in 0..100 {
        ctx.frame(&mut canvas, &mut a);
        if ctx
            .accessibility()
            .nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(a.data.lang.t("turn_restore")))
            .count()
            == 2
        {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    click_named(&mut ctx, &mut canvas, &mut a, "chapter.md");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    preview(&canvas, "verified-turns");
    click_control(&mut ctx, &mut canvas, &mut a, "turn_restore");
    for _ in 0..100 {
        ctx.frame(&mut canvas, &mut a);
        if a.rewind.pending.is_none() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut a);
    }
    let review = a.rewind.review.as_ref().unwrap();
    assert!(review.single_turn);
    assert_eq!(review.scope, Scope::Files);
    assert_eq!(
        review.plan.as_ref().unwrap().paths,
        [PathBuf::from("chapter.md")]
    );
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_next");
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    click_control(&mut ctx, &mut canvas, &mut a, "rewind_restore");
    for _ in 0..150 {
        a.poll_rewind();
        if a.rewind.pending.is_none() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert_eq!(fs::read_to_string(&later).unwrap(), "later");
    assert_eq!(a.data.chats[0].turns.len(), 2);
    assert!(!a.rewind.unresolved);
    assert!(a.draft.is_empty());
}
