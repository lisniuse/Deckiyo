//! Exercise both Runtime undo endpoints with a real, isolated CodeWhale process.
use super::*;
use crate::{Deck, Mode, history};
use std::{env, fs, thread, time::Duration};

fn until(app: &mut Deck, ready: impl Fn(&Deck) -> bool) {
    let wake = cpui::Waker::new(|| {});
    for _ in 0..1000 {
        app.manage_tick(wake.clone());
        app.poll();
        if ready(app) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("isolated Runtime timed out");
}

#[test]
#[ignore = "requires scripts/test-questions.py --rewind and isolated CodeWhale"]
fn native_rewind() {
    let root = PathBuf::from(env::var_os("PILOTDECK_WORK").unwrap());
    assert_eq!(
        fs::canonicalize(env::current_dir().unwrap()).unwrap(),
        fs::canonicalize(&root).unwrap()
    );
    assert!(root.join("isolated-questions").is_file());
    assert_eq!(history::home().unwrap(), root.join("state"));
    assert_eq!(env::var("DEEPSEEK_API_KEY").as_deref(), Ok("local-test"));
    let url = env::var("PILOTDECK_STUB").unwrap();
    assert_eq!(env::var("DEEPSEEK_BASE_URL").unwrap(), url);
    assert!(
        url.strip_prefix("http://127.0.0.1:")
            .unwrap()
            .parse::<u16>()
            .is_ok()
    );

    let cwd = root.join("project");
    let file = cwd.join("rewind.txt");
    let other = cwd.join("unrelated.txt");
    assert_eq!(fs::read_dir(&cwd).unwrap().count(), 0);
    fs::write(&other, "untouched").unwrap();
    let mut app = Deck::new();
    fs::create_dir(root.join("pilot")).unwrap();
    app.file = Some(root.join("pilot"));
    app.data.cwd.clone_from(&cwd);
    app.data.exe = env::var_os("PILOTDECK_CLI").unwrap().into();
    app.routes.active = "deepseek".into();
    until(&mut app, |a| a.chat_api().is_some());
    let api = app.chat_api().unwrap();
    let prompts = ["rewind-keep".to_owned(), "rewind-write".to_owned()];
    for (prompt, answer) in prompts.iter().zip(["retained", "created"]) {
        app.mode_override = Some(Mode::Yolo);
        app.draft.clone_from(prompt);
        app.send();
        until(&mut app, |a| !a.any_running());
        let turn = app.data.chats[0].turns.last().unwrap();
        assert_eq!(turn.error, "");
        assert_eq!(turn.prompt, *prompt);
        assert_eq!(turn.answer, answer);
    }
    assert_eq!(fs::read(&file).unwrap(), b"fixture");
    let session = app.data.chats[0].session.as_deref().unwrap();
    let preview = |questions: &[String]| prepare(&api, Lang::En, session, &cwd, questions, 1);
    let mut wrong = prompts.clone();
    wrong[0].push('!');
    assert!(preview(&wrong).is_err());
    let plan = preview(&prompts).unwrap();
    assert_eq!(plan.unavailable, None);
    assert_eq!(plan.paths, ["rewind.txt"]);
    assert_eq!(fs::read(&file).unwrap(), b"fixture");

    let check_fork = |branch: &str| {
        assert_ne!(branch, session);
        let chat = history::load_session(branch).unwrap();
        assert_eq!(chat.turns.len(), 1);
        assert_eq!(chat.turns[0].prompt, prompts[0]);
        assert_eq!(chat.turns[0].answer, "retained");
        assert_eq!(history::load_session(session).unwrap().turns.len(), 2);
        assert_eq!(fs::read(&other).unwrap(), b"untouched");
    };
    let conversation = apply(&plan, false).unwrap();
    check_fork(&conversation);
    assert_eq!(fs::read(&file).unwrap(), b"fixture");

    // A user edit between preview and submission must survive the request.
    let stale = preview(&prompts).unwrap();
    fs::write(&file, "edited later").unwrap();
    assert_eq!(
        apply(&stale, true).unwrap_err(),
        Lang::En.t("rewind_files_conflict")
    );
    assert_eq!(fs::read(&file).unwrap(), b"edited later");
    fs::write(&file, "fixture").unwrap();
    let valid = preview(&prompts).unwrap();
    assert_eq!(valid.paths, ["rewind.txt"]);
    let restored = apply(&valid, true).unwrap();
    assert_ne!(restored, conversation);
    check_fork(&restored);
    assert!(!file.exists());
}
