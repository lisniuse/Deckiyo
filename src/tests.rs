use super::*;
use cpui::{Context, Offscreen};
#[test]
fn layouts() {
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    for (w, h, dark, lang, id) in [
        (1180, 790, false, Lang::Zh, "home"),
        (980, 675, true, Lang::En, "dark"),
        (740, 550, false, Lang::En, "small"),
    ] {
        app.data.dark = dark;
        app.data.lang = lang;
        let mut ctx = Context::new(theme(dark));
        let mut canvas = Offscreen::new(w as f32, h as f32, 1.).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        let pixels = &canvas.snapshot().pixels;
        assert_eq!(pixels.len(), w * h);
        if let Some(dir) = std::env::var_os("PILOTDECK_PREVIEWS") {
            std::fs::write(
                PathBuf::from(dir).join(format!("{id}_{w}_{h}.raw")),
                pixels
                    .iter()
                    .flat_map(|p| p.to_le_bytes())
                    .collect::<Vec<u8>>(),
            )
            .unwrap();
        }
    }
}
pub(crate) fn click(ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, x: f32, y: f32) {
    for phase in 0..4 {
        ctx.input.pointer = Some((x, y));
        ctx.input.down = phase == 1;
        ctx.input.pressed = phase == 1;
        ctx.input.released = phase == 2;
        ctx.frame(canvas, app);
    }
}
// The dialog height depends on platform fonts, translated text and workspace path.
pub(crate) fn click_control(
    ctx: &mut Context,
    canvas: &mut Offscreen,
    app: &mut Deck,
    key: &'static str,
) {
    let name = app.data.lang.t(key);
    click_named(ctx, canvas, app, name);
}
pub(crate) fn click_named(ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, name: &str) {
    use cpui::accesskit::Role;
    click_role(
        ctx,
        canvas,
        app,
        name,
        &[Role::Button, Role::CheckBox, Role::Switch],
    );
}
pub(crate) fn click_menu_item(
    ctx: &mut Context,
    canvas: &mut Offscreen,
    app: &mut Deck,
    key: &'static str,
) {
    click_role(
        ctx,
        canvas,
        app,
        app.data.lang.t(key),
        &[cpui::accesskit::Role::MenuItem],
    );
}
fn click_role(
    ctx: &mut Context,
    canvas: &mut Offscreen,
    app: &mut Deck,
    name: &str,
    roles: &[cpui::accesskit::Role],
) {
    let rect = ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter(|(_, n)| roles.contains(&n.role()) && n.label() == Some(name))
        .find_map(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("missing control {name}"));
    click(
        ctx,
        canvas,
        app,
        ((rect.x0 + rect.x1) / 2.) as f32,
        ((rect.y0 + rect.y1) / 2.) as f32,
    );
}

#[test]
fn freeform_input_and_settings() {
    let mut app = Deck::new();
    assert_eq!(app.data.lang, Lang::En);
    app.data.lang = Lang::Zh;
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    click(&mut ctx, &mut canvas, &mut app, 493., 445.);
    assert!(app.draft.is_empty());
    ctx.input.text = "hello".into();
    ctx.frame(&mut canvas, &mut app);
    assert_eq!(app.draft, "hello");
    ctx.input.shift = true;
    ctx.input
        .push_shortcut(Shortcut::new(cpui::Key::Enter).shift());
    ctx.frame(&mut canvas, &mut app);
    assert!(app.draft.contains('\n'));
    ctx.input.shift = false;
    ctx.input.push_shortcut(Shortcut::command('n'));
    ctx.frame(&mut canvas, &mut app);
    assert!(app.draft.is_empty());
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "prefs");
    click(&mut ctx, &mut canvas, &mut app, 889., 216.);
    click(&mut ctx, &mut canvas, &mut app, 863., 280.);
    preview(&canvas, "langchanged");
    assert_eq!(app.data.lang, Lang::En);
}
pub(crate) fn preview(canvas: &Offscreen, id: &str) {
    let s = canvas.snapshot();
    if let Some(dir) = std::env::var_os("PILOTDECK_PREVIEWS") {
        std::fs::write(
            PathBuf::from(dir).join(format!("{id}_{}_{}.raw", s.width, s.height)),
            s.pixels
                .iter()
                .flat_map(|p| p.to_le_bytes())
                .collect::<Vec<u8>>(),
        )
        .unwrap();
    }
}
#[test]
fn storage_is_separate() {
    let mut app = Deck::new();
    let dir = std::env::temp_dir().join(format!(
        "pilotdeck-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    app.file = Some(dir.clone());
    app.data.lang = Lang::En;
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        stamp: 0,
        provider: String::new(),
        agent: Default::default(),
        external: false,
        cwd: ".".into(),
        title: "sample message".into(),
        session: None,
        turns: vec![],
    });
    app.save();
    app.save();
    let config = std::fs::read_to_string(dir.join("config.json")).unwrap();
    assert!(!config.contains("sample message"));
    assert!(config.contains("En"));
    assert!(
        std::fs::read_to_string(dir.join("history.json"))
            .unwrap()
            .contains("sample message")
    );
    std::fs::remove_file(dir.join("config.json")).unwrap();
    std::fs::remove_file(dir.join("history.json")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
#[ignore = "requires the local stub server and a CodeWhale binary"]
fn cli_roundtrip() {
    assert!(
        std::env::var("PILOTDECK_STUB")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let mut app = Deck::new();
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    app.data.cwd = std::env::var_os("PILOTDECK_WORK").unwrap().into();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let mut ctx = Context::new(theme(false));
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    app.effort = Some(effort::Effort::High);
    let mut last_id = None;
    for n in 0..2 {
        if n == 1 {
            let dir = app.data.cwd.join("state/sessions");
            app.data.chats.clear();
            app.selected = None;
            app.merge_history(history::scan(&dir));
            let found = app
                .data
                .chats
                .iter()
                .position(|c| c.session == last_id)
                .unwrap();
            app.switch(Some(found));
            assert_eq!(app.effort, Some(effort::Effort::High));
            app.set_effort(Some(effort::Effort::Max));
            assert_eq!(app.data.chats[found].turns.len(), 1);
            assert!(app.data.chats[found].external);
            assert!(app.data.chats[found].turns[0].completed_ms.is_some());
            ctx.frame(&mut canvas, &mut app);
        }
        click(
            &mut ctx,
            &mut canvas,
            &mut app,
            493.,
            if n == 0 { 445. } else { 663. },
        );
        ctx.input.text = if n == 0 {
            "检查工作区目录".into()
        } else {
            "再检查一次".into()
        };
        ctx.frame(&mut canvas, &mut app);
        ctx.frame(&mut canvas, &mut app);
        assert!(!app.draft.is_empty(), "input {n}");
        if n == 0 {
            click(&mut ctx, &mut canvas, &mut app, 1050., 511.);
        } else {
            ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.current_run().is_some(), "send {n}");
        for _ in 0..600 {
            std::thread::sleep(Duration::from_millis(50));
            ctx.frame(&mut canvas, &mut app);
            if !app.any_running() {
                break;
            }
        }
        assert!(!app.any_running());
        let chat = &app.data.chats[0];
        assert_eq!(chat.turns.len(), n + 1);
        let turn = &chat.turns[n];
        assert!(turn.error.is_empty(), "{}", turn.error);
        assert_eq!(turn.answer, "PilotDeck test OK");
        assert!(turn.completed_ms.is_some());
        assert!(chat.session.is_some());
        if std::env::var_os("PILOTDECK_TEST_THINKING").is_some() {
            let first = &chat.turns[0].activity;
            assert_eq!(first.thinking, "Inspecting a sample file.");
            assert_eq!(first.tools.len(), 1);
            assert_eq!(first.tools[0].name, "list_dir");
            assert_eq!(first.tools[0].status, activity::Status::Success);
            assert!(!first.tools[0].output.is_empty());
        }
        if n > 0 {
            assert_eq!(chat.session, last_id);
        }
        last_id = chat.session.clone();
        preview(&canvas, "chat");
    }
    // Exercise actual on-disk snapshots against the same isolated engine.
    let root = app.data.cwd.clone();
    let sessions = root.join("state/sessions");

    let profile = tempfile::tempdir_in(&root).unwrap();
    app.workspaces = workspaces::Workspaces::recover(profile.path(), Some(sessions.clone()));
    app.file = Some(profile.path().into());
    app.fresh_workspace(true);
    let temp = app.data.cwd.clone();
    assert!(app.workspaces.temporary(&temp));
    app.draft = "Check this temporary workspace".into();
    let picture =
        cpui::ClipboardImage::from_png(include_bytes!("../assets/deckiyo.png").to_vec()).unwrap();
    app.files
        .push(attachments::Attachment::screenshot(&mut app.uploads, picture, Lang::En).unwrap());
    let doc = profile.path().join("example.md");
    std::fs::write(&doc, "test").unwrap();
    app.attach_paths(vec![doc]);
    app.send();
    for _ in 0..600 {
        app.poll();
        if !app.any_running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let chat = &app.data.chats[0];
    assert_eq!(chat.turns[0].answer, "PilotDeck test OK");
    let snapshot = sessions.join(format!("{}.json", chat.session.as_ref().unwrap()));
    assert!(snapshot.is_file());
    let record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&snapshot).unwrap()).unwrap();
    assert!(
        record["messages"][0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["type"] == "image_url")
    );
    assert!(
        history::latest(
            &root.join("state"),
            chat.session.as_ref().unwrap(),
            &chat.turns[0].prompt
        )
        .is_some()
    );
    drop(app);
    assert!(!temp.exists() && !snapshot.exists());
    assert!(
        sessions
            .join(format!("{}.json", last_id.unwrap()))
            .is_file()
    );
}

#[test]
fn theme_picker() {
    let mut app = Deck::new();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click(&mut ctx, &mut canvas, &mut app, 258., 208.);
    preview(&canvas, "themes");
    click(&mut ctx, &mut canvas, &mut app, 615., 305.);
    assert_eq!(app.data.day_theme, "winc-paper");
    click(&mut ctx, &mut canvas, &mut app, 898., 590.);
    assert!(app.data.dark);
    assert_eq!(app.data.night_theme, "veil-umber");
    assert_eq!(app.data.day_theme, "winc-paper");
    app.data.lang = Lang::En;
    let start = std::time::Instant::now();
    ctx.input.pointer = None;
    for i in 0..30 {
        ctx.input.time = Some(start + Duration::from_millis(40 * i));
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(
        ctx.theme().background,
        chrome::chosen(&app.data, true).skin().background
    );
    preview(&canvas, "nightthemes");
}
#[test]
#[ignore = "requires isolated CODEWHALE_HOME and PILOTDECK_CLI"]
fn native_pages() {
    let mut app = Deck::new();
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    app.data.cwd = std::env::var_os("PILOTDECK_WORK").unwrap().into();
    assert_eq!(
        std::env::var_os("CODEWHALE_HOME").unwrap(),
        app.data.cwd.join("state").as_os_str()
    );
    app.version = "0.10.5".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    app.hub.show_config(&app.data.exe, &app.data.cwd);
    for _ in 0..200 {
        ctx.frame(&mut canvas, &mut app);
        if app.hub.ready() {
            break;
        }
        std::thread::sleep(Duration::from_millis(35));
    }
    assert!(app.hub.ready());
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    click(&mut ctx, &mut canvas, &mut app, 345., 211.);
    preview(&canvas, "config");
    click(&mut ctx, &mut canvas, &mut app, 346., 175.);
    preview(&canvas, "modelsettings");
    click(&mut ctx, &mut canvas, &mut app, 336., 326.);
    preview(&canvas, "sliders");
    click(&mut ctx, &mut canvas, &mut app, 332., 247.);
    preview(&canvas, "display");
    click(&mut ctx, &mut canvas, &mut app, 340., 207.);
    click(&mut ctx, &mut canvas, &mut app, 1085., 226.);
    preview(&canvas, "change");
    click(&mut ctx, &mut canvas, &mut app, 1130., 272.);
    preview(&canvas, "configapply");
    if std::env::var_os("PILOTDECK_ISOLATED_TEST").is_some() {
        let base = app.data.cwd.join("state");
        assert!(base.join("pilotdeck-test-marker").is_file());
        let read = || {
            std::process::Command::new(&app.data.exe)
                .current_dir(&app.data.cwd)
                .args(["config", "get", "allow_shell"])
                .output()
                .unwrap()
                .stdout
        };
        let before = read();
        click_control(&mut ctx, &mut canvas, &mut app, "apply");
        for _ in 0..170 {
            ctx.frame(&mut canvas, &mut app);
            if app.hub.ready() {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert!(app.hub.ready());
        let after = std::process::Command::new(&app.data.exe)
            .current_dir(&app.data.cwd)
            .args(["config", "get", "allow_shell"])
            .output()
            .unwrap()
            .stdout;
        assert_ne!(before, after);
    } else {
        ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
        ctx.frame(&mut canvas, &mut app);
    }
    hub::test_reports(&app.data);
}

#[test]
fn sidebar_transition() {
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let base = std::env::temp_dir();
    for (path, prompt) in [
        ("PilotDeck", "检查模型配置"),
        ("PilotDeck", "梳理工作区目录"),
        ("CodeWhale", "调试会话恢复"),
        ("CodeWhale", "检查构建日志"),
    ] {
        app.data.chats.push(state::Chat {
            local_pin: false,
            live: Default::default(),
            title: prompt.into(),
            cwd: base.join(path),
            session: None,
            stamp: 0,
            agent: Default::default(),
            external: false,
            provider: String::new(),
            turns: vec![state::Turn {
                prompt: prompt.into(),
                ..Default::default()
            }],
        });
    }
    let mut ctx = Context::new(theme(false));
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let epoch = std::time::Instant::now();
    let mut frames = Vec::new();
    for (id, ms, closed) in [
        ("tree", 0, false),
        ("start", 30, true),
        ("slide", 85, true),
        ("closed", 320, true),
        ("opening", 350, false),
        ("opened", 660, false),
    ] {
        app.collapsed = closed;
        ctx.input.time = Some(epoch + Duration::from_millis(ms));
        ctx.frame(&mut canvas, &mut app);
        preview(&canvas, id);
        frames.push(canvas.snapshot().pixels.clone());
    }
    assert_ne!(frames[0], frames[2]);
    assert_ne!(frames[2], frames[3]);
    assert_ne!(frames[3], frames[5]);
    if std::env::var_os("PILOTDECK_PREVIEWS").is_some() {
        for i in 0..42 {
            app.collapsed = (5..24).contains(&i);
            ctx.input.time = Some(epoch + Duration::from_millis(900 + i * 20));
            ctx.frame(&mut canvas, &mut app);
            preview(&canvas, &format!("anim{i:02}"));
        }
    }
}

#[test]
fn session_yolo_resets_on_switch() {
    let mut app = Deck::new();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    app.models.push("deepseek-flash".into());
    app.version = "0.10.5".into();
    ctx.frame(&mut canvas, &mut app);
    let mode = app.mode().label(app.data.lang);
    click_named(&mut ctx, &mut canvas, &mut app, mode);
    preview(&canvas, "modes");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_yolo");
    assert_eq!(app.mode(), Mode::Read);
    preview(&canvas, "yoloconfirm");
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    ctx.frame(&mut canvas, &mut app);
    assert_eq!(app.mode(), Mode::Read);
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "cancelafter");
    let mode = app.mode().label(app.data.lang);
    click_named(&mut ctx, &mut canvas, &mut app, mode);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_yolo");
    preview(&canvas, "askagain");
    click_control(&mut ctx, &mut canvas, &mut app, "yolo_confirm");
    preview(&canvas, "afteryes");
    assert_eq!(app.mode(), Mode::Yolo);
    ctx.input.pointer = None;
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "yoloactive");
    let mode = app.mode().label(app.data.lang);
    click_named(&mut ctx, &mut canvas, &mut app, mode);
    preview(&canvas, "yolomenu");
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    ctx.frame(&mut canvas, &mut app);
    app.data.dark = true;
    let mut night = theme(true);
    night.motion = 0.;
    ctx.set_theme(night);
    ctx.input.pointer = None;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "yolonight");
    app.switch(None);
    assert_eq!(app.mode(), Mode::Read);
}

#[test]
fn builtin_themes() {
    let mut store: state::Store =
        serde_json::from_str(r#"{"day_alt":true,"night_alt":true}"#).unwrap();
    chrome::migrate(&mut store);
    assert_eq!(store.day_theme, "winc-paper");
    assert_eq!(store.night_theme, "winc-slate");
    let ids = [
        "winc-day",
        "winc-paper",
        "sky",
        "paper",
        "vermilion",
        "mist",
        "veil-snow",
        "veil-linen",
        "winc-night",
        "winc-slate",
        "ink",
        "ember",
        "midnight",
        "dusk",
        "veil-night",
        "veil-umber",
    ];
    assert_eq!(chrome::THEMES.len(), ids.len());
    for (i, id) in ids.into_iter().enumerate() {
        let dark = i >= 8;
        if dark {
            store.night_theme = id.into();
        } else {
            store.day_theme = id.into();
        }
        let saved = serde_json::to_string(&store).unwrap();
        assert!(!saved.contains("_alt"));
        let loaded: state::Store = serde_json::from_str(&saved).unwrap();
        let p = chrome::chosen(&loaded, dark);
        assert_eq!(p.id, id);
        assert_eq!(chrome::THEMES[i].id, id);
        assert!(!p.name(Lang::Zh).is_empty() && !p.name(Lang::En).is_empty());
        let skin = p.skin();
        assert_ne!(skin.foreground, skin.background);
    }
}
#[test]
fn background_task_preview() {
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    let mut t = state::Turn {
        prompt: "扫描项目结构".into(),
        model: "demo-flash".into(),
        duration_ms: Some(493000),
        ..Default::default()
    };
    for notice in [
        "Background task started demo1 · Git history and status",
        "demo1 · bash · ✓ completed · 0.8s · exit 0",
        "Background task started demo2 · Recent git log",
        "demo2 · bash · ✗ failed · 1.2s · exit 1",
    ] {
        t.activity
            .append(crate::background::jcode("Background task", notice).unwrap());
    }
    t.activity
        .text(&mut t.answer, "扫描完成。项目包含一个前端和一个服务端。");
    t.activity.append(
        crate::background::jcode(
            "Runtime",
            "⏳ Sync wait flag injected: 88% of recent working time spent waiting on tools.",
        )
        .unwrap(),
    );
    t.activity.process_open = true;
    app.data.chats.push(state::Chat {
        agent: agents::Agent::Jcode,
        live: Default::default(),
        local_pin: false,
        external: false,
        title: "扫描项目结构".into(),
        stamp: 1,
        session: None,
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        turns: vec![t],
    });
    app.selected = Some(0);
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "bg-tasks");
    let title = app.data.chats[0].turns[0].activity.tools[0].background_title(Lang::Zh);
    click_named(&mut ctx, &mut canvas, &mut app, &title);
    assert!(app.data.chats[0].turns[0].activity.tools[0].open);
    let t = &mut app.data.chats[0].turns[0];
    t.activity.process_open = false;
    t.activity.append(
        crate::background::task("runtime:todo", "", activity::Status::Success, "").unwrap(),
    );
    t.activity
        .text(&mut t.answer, "\n\n补充检查完成。未发现缺失的配置文件。");
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "jcode-continuation");
}

#[test]
fn activity_panels() {
    use activity::{Activity, Status, Tool};
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let prompt = "这个项目使用了哪些界面框架？";
    let activity = Activity {
        thinking: "正在核对项目依赖和界面入口。".into(),
        tools: vec![
            Tool {
                name: "read".into(),
                input: r#"{ "path": "Cargo.toml" }"#.into(),
                target: "Cargo.toml".into(),
                output: "[dependencies]\ncpui = { workspace = true }".into(),
                ms: Some(18),
                status: Status::Success,
                ..Default::default()
            },
            Tool {
                name: "grep_files".into(),
                input: "cpui".into(),
                target: "cpui".into(),
                output: "src/main.rs".into(),
                ms: Some(32),
                status: Status::Success,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        title: prompt.into(),
        stamp: 1,
        agent: Default::default(),
        external: false,
        session: None,
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        turns: vec![state::Turn {
            prompt: prompt.into(),
            answer: "项目使用 **CPUI** 构建原生桌面界面，入口位于 \x60src/main.rs\x60。".into(),
            model: "deepseek-flash".into(),
            activity,
            ..Default::default()
        }],
    });
    let (job, _tx, _stop) = engine::Job::simulated();
    app.data.chats[0].live.run = Some(state::RunningTurn::new(job, None));
    app.selected = Some(0);
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 840., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "collapsed");
    click(&mut ctx, &mut canvas, &mut app, 400., 210.);
    let a = &app.data.chats[0].turns[0].activity;
    assert!(a.thinking_open && !a.tools_open);
    click(&mut ctx, &mut canvas, &mut app, 400., 265.);
    click(&mut ctx, &mut canvas, &mut app, 460., 298.);
    let a = &app.data.chats[0].turns[0].activity;
    assert!(a.thinking_open && a.tools_open && a.tools[0].open && !a.tools[1].open);
    ctx.input.pointer = None;
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "activity");
    click(&mut ctx, &mut canvas, &mut app, 400., 210.);
    let a = &app.data.chats[0].turns[0].activity;
    assert!(!a.thinking_open && a.tools_open && a.tools[0].open);
    click(&mut ctx, &mut canvas, &mut app, 460., 276.);
    assert!(!app.data.chats[0].turns[0].activity.tools[0].open);
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    let mut ink = chrome::chosen(&app.data, true).skin();
    ink.motion = 0.;
    ctx.set_theme(ink);
    ctx.input.pointer = Some((440., 240.));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "toolhover");
    let a = &mut app.data.chats[0].turns[0].activity;
    a.tools.clear();
    for (idx,cmd) in ["rtk git status --short", "rtk pwsh -NoProfile -Command 'Get-Content src/conversation.rs | Select-Object -Skip 232 -First 49'", "rtk cargo fmt --all", "rtk cargo check --release --target x86_64-unknown-linux-gnu --locked --offline --message-format short", "rtk cargo test --release", "rtk cargo build --release --locked"].iter().enumerate(){
        let mut tool=Tool::start(idx.to_string(),"bash".into(),serde_json::json!({"command":cmd}));
        tool.ms=Some([32,54,120,2220,3100,9200][idx]);
        tool.status=Status::Success;
        a.append(tool);
    }
    ctx.input.pointer = None;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "commandsview");
    let a = &mut app.data.chats[0].turns[0].activity;
    a.tools.truncate(2);
    a.tools[0].status = Status::Failed;
    a.tools[1].status = Status::Denied;
    a.tools[1].output = "Tool is not in the allowed-tools list".into();
    app.data.lang = Lang::En;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "commandsfailed");
    click(&mut ctx, &mut canvas, &mut app, 400., 240.);
    assert!(!app.data.chats[0].turns[0].activity.tools_open);
    let json = serde_json::to_string(&app.data.chats[0]).unwrap();
    assert!(!json.contains("Cargo.toml") && !json.contains("正在核对"));
}

#[test]
fn default_permission_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut app = Deck::new();
    app.file = Some(dir.path().to_owned());
    app.data = serde_json::from_str(r#"{"lang":"Zh","day_alt":true}"#).unwrap();
    assert_eq!(app.mode(), Mode::Read);
    assert_eq!(app.data.lang, Lang::Zh);
    for mode in [Mode::Edit, Mode::Yolo, Mode::Chat, Mode::Read] {
        app.mode_override = Some(Mode::Chat);
        app.set_default_mode(mode);
        assert_eq!(app.mode(), mode);
        assert_eq!(app.mode_override, None);
        let mut restarted = Deck::new();
        restarted.data = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(restarted.mode(), mode);
        restarted.data.chats.push(state::Chat {
            local_pin: false,
            live: Default::default(),
            stamp: 1,
            provider: String::new(),
            agent: Default::default(),
            external: true,
            title: "archived turn".into(),
            cwd: dir.path().to_owned(),
            session: Some("12345678".into()),
            turns: vec![state::Turn {
                mode: Mode::Read,
                ..Default::default()
            }],
        });
        restarted.mode_override = Some(Mode::Chat);
        restarted.switch(Some(0));
        assert_eq!(restarted.mode(), mode);
        assert_eq!(restarted.data.chats[0].turns[0].mode, Mode::Read);
        restarted.mode_override = Some(Mode::Edit);
        restarted.switch(None);
        assert_eq!(restarted.mode(), mode);
        app.mode_override = Some(Mode::Yolo);
        app.save();
        let saved: state::Store = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.default_mode, mode);
    }
    app.file = Some(path);
    app.mode_override = Some(Mode::Chat);
    app.set_default_mode(Mode::Yolo);
    assert!(!app.notice.is_empty());
    assert_eq!(app.data.default_mode, Mode::Read);
    assert_eq!(app.mode(), Mode::Chat);
}

#[test]
fn default_permission_picker() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.file = Some(dir.path().to_owned());
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    app.version = "0.10.5".into();
    app.data.exe = PathBuf::from(r"C:\Tools\CodeWhale\codewhale.exe");
    app.routes.active = "deepseek".into();
    app.routes.model = "deepseek-flash".into();
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "general");
    click_control(&mut ctx, &mut canvas, &mut app, "agents");
    ctx.input.pointer = None;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "prefs-cw");
    click_control(&mut ctx, &mut canvas, &mut app, "default_permission");
    preview(&canvas, "defaultmenu");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_yolo");
    preview(&canvas, "defaultask");
    assert_eq!(app.mode(), Mode::Read);
    assert!(!dir.path().join("config.json").exists());
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.data.default_mode, Mode::Read);
    click_control(&mut ctx, &mut canvas, &mut app, "default_permission");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_yolo");
    click(&mut ctx, &mut canvas, &mut app, 730., 451.);
    ctx.input.pointer = None;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "defaultactive");
    assert_eq!(app.data.default_mode, Mode::Yolo);
    assert_eq!(app.mode(), Mode::Yolo);
    app.data.lang = Lang::En;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "defaultenglish");
    app.data.lang = Lang::Zh;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    click_control(&mut ctx, &mut canvas, &mut app, "default_permission");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_chat");
    assert_eq!(app.mode(), Mode::Chat);
    click_control(&mut ctx, &mut canvas, &mut app, "default_permission");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "mode_edit");
    assert_eq!(app.mode(), Mode::Chat);
    click(&mut ctx, &mut canvas, &mut app, 730., 450.);
    assert_eq!(app.mode(), Mode::Edit);
}

#[test]
fn chat_outline() {
    let mut app = Deck::new();
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let topics = [
        (
            "默认权限保存在哪里？",
            "默认权限保存在本机的 \x60~/.pilot-deck/config.json\x60 中。下次启动 PilotDeck、切换工作区或打开历史会话时，都会读取你选定的权限。",
        ),
        (
            "我可以只给这一轮会话开启编辑吗？",
            "可以。点击输入框左下角的权限菜单，选择「允许编辑」。修改仅作用于当前对话，再次切换会话时恢复通用设置。",
        ),
        (
            "在哪里查看工具调用？",
            "点击回复上方的「工具调用」即可展开列表。每条记录会显示调用状态，点击记录可以查看调用参数、执行结果和耗时。",
        ),
        (
            "如何快速定位到之前的提问？",
            "将鼠标移到聊天区左侧的短横线上，就能预览对应的提问和回复。点击短横线，可以跳转到那轮对话。",
        ),
    ];
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        stamp: 1,
        provider: String::new(),
        agent: Default::default(),
        external: false,
        session: Some("test".into()),
        cwd: app.data.cwd.clone(),
        title: "会话与工作区设置".into(),
        turns: (0..28)
            .map(|i| {
                let (q, a) = topics[i % topics.len()];
                state::Turn {
                    prompt: q.into(),
                    answer: a.into(),
                    model: "deepseek-flash".into(),
                    ..Default::default()
                }
            })
            .collect(),
    });
    app.switch(Some(0));
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "outline");
    let bottom = canvas.snapshot().pixels.clone();
    ctx.input.pointer = Some((269., 149.));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "outlinehover");
    click(&mut ctx, &mut canvas, &mut app, 269., 149.);
    ctx.input.pointer = None;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "outlinejump");
    let mid = canvas.snapshot().pixels.clone();
    // The selected mark widens beyond x=274. Check the scroll target and active mark.
    let mark = |pixels: &[u32], i: usize| pixels[(69 + 10 * i) * 1180 + 274];
    assert_ne!(mark(&bottom, 27), mark(&bottom, 8));
    assert_eq!(mark(&bottom, 27), mark(&mid, 8));
    assert_ne!(
        bottom[100 * 1180 + 600..163 * 1180],
        mid[100 * 1180 + 600..163 * 1180]
    );
    click(&mut ctx, &mut canvas, &mut app, 269., 69.);
    ctx.input.pointer = None;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "outlinefirst");
    assert_eq!(mark(&bottom, 27), mark(&canvas.snapshot().pixels, 0));
    ctx.input.pointer = Some((610., 305.));
    ctx.input.scroll = 475.;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "outlinewheel");
    assert_ne!(mark(&bottom, 27), mark(&canvas.snapshot().pixels, 0));
    app.data.dark = false;
    app.data.lang = Lang::En;
    let mut light = theme(false);
    light.motion = 0.;
    ctx.set_theme(light);
    let mut small = Offscreen::new(740., 550., 1.).unwrap();
    app.data.chats[0].turns.extend((0..55).map(|i| state::Turn {
        prompt: format!("Question {i}"),
        answer: "A short reply".into(),
        ..Default::default()
    }));
    app.end = true;
    ctx.input.pointer = None;
    for _ in 0..6 {
        ctx.frame(&mut small, &mut app);
    }
    preview(&small, "outlinesmall");
}

pub(crate) fn drag(
    ctx: &mut Context,
    canvas: &mut Offscreen,
    app: &mut Deck,
    start: (f32, f32),
    end: (f32, f32),
) {
    for phase in 0..6 {
        ctx.input.pointer = Some(if phase < 2 { start } else { end });
        ctx.input.down = (1..4).contains(&phase);
        ctx.input.pressed = phase == 1;
        ctx.input.released = phase == 4;
        ctx.frame(canvas, app);
    }
}

#[test]
fn sidebar_resize() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.file = Some(dir.path().to_owned());
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let pixel = |canvas: &Offscreen, x: usize| canvas.snapshot().pixels[373 * 1180 + x];
    let idle = pixel(&canvas, 250);
    assert_eq!(idle, pixel(&canvas, 247));
    ctx.input.pointer = Some((250., 373.));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_ne!(pixel(&canvas, 250), idle);
    drag(&mut ctx, &mut canvas, &mut app, (250., 373.), (330., 373.));
    preview(&canvas, "resized");
    ctx.input.pointer = Some((500., 373.));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(pixel(&canvas, 330), idle);
    preview(&canvas, "resizedidle");
    assert_eq!(app.data.sidebar_width, Some(321));
    let stored: state::Store =
        serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(stored.sidebar_width, Some(321));
    assert_eq!(app.sidebar_size(890.), 238.);
    assert_eq!(app.sidebar_size(1180.), 321.);
    app.collapsed = true;
    ctx.frame(&mut canvas, &mut app);
    app.collapsed = false;
    ctx.frame(&mut canvas, &mut app);
    assert_eq!(app.sidebar_size(1180.), 321.);
    drag(&mut ctx, &mut canvas, &mut app, (330., 373.), (40., 373.));
    assert_eq!(app.data.sidebar_width, Some(210));
}

#[test]
fn effort_picker() {
    use effort::Effort;
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    app.routes.authenticated_fixture("deepseek");
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    app.configured_effort = Some(Effort::Auto);
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click(&mut ctx, &mut canvas, &mut app, 984., 512.);
    preview(&canvas, "effortmenu");
    assert_eq!(app.effort, None);
    drag(&mut ctx, &mut canvas, &mut app, (794., 458.), (920., 458.));
    assert_eq!(app.effort, Some(Effort::High));
    ctx.input.pointer = None;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "efforthigh");
    click(&mut ctx, &mut canvas, &mut app, 795., 466.);
    assert_eq!(app.effort, Some(Effort::Off));
    click(&mut ctx, &mut canvas, &mut app, 1000., 466.);
    assert_eq!(app.effort, Some(Effort::Auto));
    click(&mut ctx, &mut canvas, &mut app, 964., 466.);
    assert_eq!(app.effort, Some(Effort::Max));
    app.models.push("deepseek-pro".into());
    click(&mut ctx, &mut canvas, &mut app, 885., 429.);
    preview(&canvas, "modelmenu");
    click(&mut ctx, &mut canvas, &mut app, 855., 329.);
    assert_eq!(app.data.model, "deepseek-pro");
    assert_eq!(app.effort, Some(Effort::Max));
    app.switch(None);
    assert_eq!(app.effort, None);
    assert_eq!(app.configured_effort, Some(Effort::Auto));
}

#[test]
fn native_toolbar_has_no_duplicate_title() {
    let mut app = Deck::new();
    let mut theme = theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    assert!(!app.data.system_chrome);
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    let custom = canvas.snapshot().pixels.clone();
    app.native_bar = true;
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "nativetoolbar");
    let toolbar = &canvas.snapshot().pixels;
    let logo_pixels = |pixels: &[u32]| {
        (10..35)
            .flat_map(|y| (48..80).map(move |x| pixels[y * 1180 + x]))
            .filter(|p| (p & 255) > ((p >> 16) & 255) + 75)
            .count()
    };
    assert!(logo_pixels(&custom) > 80);
    assert_eq!(logo_pixels(toolbar), 0);
}

#[test]
fn preference_pages() {
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.data.exe = PathBuf::from(r"C:\Tools\CodeWhale\codewhale.exe");
    app.routes.active = "deepseek".into();
    app.routes.model = "deepseek-flash".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.frame(&mut canvas, &mut app);
    preview(&canvas, "gearidle");
    click(&mut ctx, &mut canvas, &mut app, 34., 754.);
    assert_eq!(app.edit_exe, app.data.exe.to_string_lossy());
    for (page, key) in [
        ("generalview", "general"),
        ("lookview", "appearance"),
        ("engineview", "agents"),
        ("editorsview", "editors"),
        ("keysview", "shortcuts"),
        ("aboutview", "prefs_about"),
    ] {
        click_control(&mut ctx, &mut canvas, &mut app, key);
        ctx.input.pointer = None;
        ctx.frame(&mut canvas, &mut app);
        preview(&canvas, page);
    }
    click(&mut ctx, &mut canvas, &mut app, 264., 139.);
    ctx.input.text = "YOLO".into();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "searchsettings");
    assert_eq!(app.prefs.query, "YOLO");
    click(&mut ctx, &mut canvas, &mut app, 965., 142.);
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "settingsclosed");
    click(&mut ctx, &mut canvas, &mut app, 34., 754.);
    assert!(app.prefs.query.is_empty());
    let mut small = Offscreen::new(740., 550., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut small, &mut app);
    }
    click(&mut ctx, &mut small, &mut app, 100., 125.);
    preview(&small, "smallprefs");
}

fn secondary_click(ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, x: f32, y: f32) {
    ctx.input.pointer = Some((x, y));
    ctx.frame(canvas, app);
    ctx.input.secondary = true;
    for _ in 0..4 {
        ctx.frame(canvas, app);
    }
}
#[test]
fn deliverable_cards_and_context_menu() {
    use serde_json::json;
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Reports");
    fs::create_dir_all(root.join("reports")).unwrap();
    fs::write(
        root.join("reports/weekly-brief.md"),
        "# Weekly brief\n\nA **summary** of the week.\n\n- Product updates\n- Project trends",
    )
    .unwrap();
    fs::write(root.join("reports/projects.csv"), "name,stars").unwrap();
    for (lang, dark, tag) in [(Lang::Zh, true, "zh"), (Lang::En, false, "en")] {
        let mut app = Deck::new();
        let zh = lang == Lang::Zh;
        app.data.cwd = root.clone();
        app.data.lang = lang;
        app.version = "0.10.5".into();
        app.data.dark = dark;
        app.models.push("deepseek-flash".into());
        let snapshot = json!({
            "metadata":{"workspace":root,"id":"12345678","model":"deepseek-flash","title":if zh {"每周项目简报"}else{"Weekly project brief"}},
            "messages":[
                {"role":"user","content":[{"type":"text","text":if zh {"整理这周的项目动态，给我一份简报和一份数据表。"} else {"Prepare a weekly brief and a spreadsheet of project activity."}}]},
                {"role":"assistant","content":[{"type":"tool_use","id":"a","name":"present","input":{"files":["reports/weekly-brief.md","reports/projects.csv"]}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"Presented 2 files.\n- reports/weekly-brief.md (14100 bytes, sha256 ...)\n- reports/projects.csv (8010 bytes, sha256 ...)"}]},
                {"role":"assistant","content":[{"type":"text","text":if zh {"简报汇总了 **8 个项目** 本周的更新。可以在 CSV 中按项目筛选。"}else{"The brief covers updates to **eight projects** this week. The CSV contains the underlying data for filtering."}}]}
            ]
        });
        fs::write(tmp.path().join("12345678.json"), snapshot.to_string()).unwrap();
        app.merge_history(history::scan(tmp.path()));
        app.selected = Some(0);
        let mut t = theme(dark);
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1080., 780., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("deliver{tag}"));
        let button = ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, n)| n.label() == Some(lang.t("delivery_folder")))
            .filter_map(|(_, n)| n.bounds())
            .min_by(|a, b| a.y0.total_cmp(&b.y0))
            .unwrap();
        let (x, y) = (
            button.x0 as f32 - 250.,
            ((button.y0 + button.y1) * 0.5) as f32,
        );
        secondary_click(&mut ctx, &mut canvas, &mut app, x, y);
        preview(&canvas, &format!("delivermenu{tag}"));
        for key in ["delivery_open", "delivery_folder", "delivery_copy_path"] {
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.role() == cpui::accesskit::Role::MenuItem
                        && n.label() == Some(lang.t(key))),
                "{key}"
            );
        }
        use crate::deliverables::{Action, LAST_OPEN};
        let opened = || LAST_OPEN.with(|last| last.take());
        let expected = root.join("reports/weekly-brief.md");
        click_menu_item(&mut ctx, &mut canvas, &mut app, "delivery_open");
        assert_eq!(opened(), Some((Action::Open, expected.clone())));
        assert!(app.file_preview.is_none());
        click(&mut ctx, &mut canvas, &mut app, x, y);
        assert_eq!(opened(), Some((Action::Open, expected)));
        assert!(app.file_preview.is_none());
        secondary_click(&mut ctx, &mut canvas, &mut app, x, y);
        click_menu_item(&mut ctx, &mut canvas, &mut app, "delivery_folder");
        assert_eq!(opened(), Some((Action::Folder, root.join("reports"))));
        click(
            &mut ctx,
            &mut canvas,
            &mut app,
            (button.x0 + button.x1) as f32 / 2.,
            y,
        );
        assert_eq!(opened(), Some((Action::Folder, root.join("reports"))));
        assert!(app.file_preview.is_none());
    }
}

#[test]
fn dark_menu_hover_stands_out_from_popup() {
    for palette in chrome::THEMES.iter() {
        let t = palette.skin();
        if t.is_dark() {
            assert!(t.muted.g - t.surface.g >= 0.11, "{}", palette.id);
            assert!(t.foreground.g - t.muted.g > 0.32, "{}", palette.id);
        }
    }
}
#[test]
fn recent_menus() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.file = Some(temp.path().into());
    app.data.dark = true;
    app.data.night_theme = "ink".into();
    for (n, (folder, title)) in [
        ("PilotDeck", "检查模型配置"),
        ("PilotDeck", "梳理工作区目录"),
        ("CodeWhale", "调试会话恢复"),
    ]
    .into_iter()
    .enumerate()
    {
        app.data.chats.push(state::Chat {
            local_pin: false,
            live: Default::default(),
            title: title.into(),
            cwd: temp.path().join(folder),
            session: Some(format!("12345678-00{n}")),
            stamp: 10 - n as u64,
            agent: Default::default(),
            external: n == 0,
            provider: String::new(),
            turns: vec![state::Turn {
                prompt: title.into(),
                answer: "完成".into(),
                ..Default::default()
            }],
        });
    }
    for folder in ["PilotDeck", "CodeWhale"] {
        std::fs::create_dir(temp.path().join(folder)).unwrap();
    }
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    app.switch(Some(2));
    app.draft = "keep draft".into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 392.);
    preview(&canvas, "foldermenu");
    ctx.input.pointer = Some((180., 443.));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "folderhover");
    let folder_hover = canvas.snapshot().pixels[443 * 1180 + 290];
    assert_ne!(folder_hover, canvas.snapshot().pixels[409 * 1180 + 290]);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "new");
    assert!(app.selected.is_none() && app.draft.is_empty());
    assert_eq!(app.data.cwd, temp.path().join("PilotDeck"));
    assert_eq!(app.data.chats.len(), 3);
    app.switch(Some(2));
    assert_eq!(app.draft, "keep draft");
    app.switch(None);
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 392.);
    click(&mut ctx, &mut canvas, &mut app, 180., 410.);
    assert_eq!(app.data.pinned_folders.len(), 1);
    assert!(app.data.pinned_sessions.is_empty());
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 356.);
    click(&mut ctx, &mut canvas, &mut app, 180., 375.);
    assert!(app.data.pinned_folders.is_empty());
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 425.);
    click(&mut ctx, &mut canvas, &mut app, 180., 444.);
    assert!(app.data.pinned_sessions.contains("12345678-000"));
    let config: state::Store =
        serde_json::from_slice(&std::fs::read(temp.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(config.pinned_sessions, app.data.pinned_sessions);
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 356.);
    click(&mut ctx, &mut canvas, &mut app, 180., 375.);
    assert!(app.data.pinned_sessions.is_empty());
    for (key, y) in [("pinned", 322.), ("projects", 357.), ("recent", 558.)] {
        click(&mut ctx, &mut canvas, &mut app, 51., y);
        assert!(app.data.closed_sections.contains(key));
        click(&mut ctx, &mut canvas, &mut app, 51., y);
        assert!(app.data.closed_sections.is_empty());
    }
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 425.);
    preview(&canvas, "chatmenu");
    ctx.input.pointer = Some((190., 476.));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "chathover");
    assert_eq!(folder_hover, canvas.snapshot().pixels[476 * 1180 + 290]);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "rename_chat");
    preview(&canvas, "rename");
    assert!(matches!(
        app.history_action,
        Some(history::HistoryAction::Rename { index: 0, .. })
    ));
    ctx.input.text = "新会话名称".into();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.data.chats[0].title, "新会话名称");
    assert!(app.selected.is_none());
    app.switch(Some(2));
    app.draft = "保留我的草稿".into();
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 425.);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "delete_now");
    preview(&canvas, "confirmchat");
    assert!(matches!(
        app.history_action,
        Some(history::HistoryAction::Delete(0))
    ));
    assert_eq!(app.data.chats.len(), 3);
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.data.chats.len(), 3);
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 392.);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "delete_now");
    preview(&canvas, "confirmfolder");
    assert!(matches!(
        app.history_action,
        Some(history::HistoryAction::Folder { .. })
    ));
    click_control(&mut ctx, &mut canvas, &mut app, "delete_now");
    assert_eq!(app.data.chats.len(), 1);
    assert_eq!(app.selected, Some(0));
    assert_eq!(app.draft, "保留我的草稿");
    assert_eq!(app.data.hidden.len(), 2);
    assert!(app.titles.is_empty());
    app.data.lang = Lang::Zh;
    for title in ["VS Code", "Zed"] {
        app.data.editors.push(folder_actions::Editor {
            name: title.into(),
            executable: std::env::current_exe().unwrap(),
        });
    }
    app.data
        .pinned_folders
        .insert(history::identity(&app.data.chats[0].cwd));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 356.);
    preview(&canvas, "foldereditors");
    click_menu_item(&mut ctx, &mut canvas, &mut app, "new");
    assert!(app.selected.is_none() && app.draft.is_empty());
    assert_eq!(app.data.cwd, temp.path().join("CodeWhale"));
    assert_eq!(app.data.chats[0].live.draft, "保留我的草稿");
}

#[test]
fn install_guide() {
    let mut app = Deck::new();
    app.data.exe = PathBuf::new();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "missing");
    app.draft = "Keep this draft".into();
    click(&mut ctx, &mut canvas, &mut app, 1050., 493.);
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "installation");
    assert!(!app.any_running());
    assert_eq!(app.draft, "Keep this draft");
    app.version = "0.10.4".into();
    app.updates = updates::Updates::Available(semver::Version::new(0, 10, 5));
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "available");
    app.version = "0.10.5".into();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "uptodate");
}

#[test]
fn markdown_replies() {
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.data.model = "deepseek-flash".into();
    let prompt = "随便返回一个表格给我";
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        title: prompt.into(),
        stamp: 1,
        agent: Default::default(),
        external: false,
        session: None,
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        turns: vec![state::Turn {
            prompt: prompt.into(),
            answer: "| 项目 | 数值 |\n|------".into(),
            model: "deepseek-flash".into(),
            ..Default::default()
        }],
    });
    app.selected = Some(0);
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 840., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let initial = canvas.snapshot().pixels.clone();
    for part in [
        "|------|\n| 苹果 | 3 |\n| 香蕉 | 5 |",
        "\n| 橙子 | 2 |\n| 葡萄 | 8 |",
    ] {
        app.data.chats[0].turns[0].answer.push_str(part);
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
    }
    assert!(initial != canvas.snapshot().pixels);
    // Check all four body rows for pixels different from their cell background.
    // A successful parse alone would not catch an accidentally collapsed CPUI table.
    let pixels = &canvas.snapshot().pixels;
    for y in [251, 288, 325, 362] {
        for x in [357, 726] {
            assert!(
                (y - 10..y + 10).any(|row| {
                    let start = row * 1180 + x;
                    pixels[start..start + 48]
                        .iter()
                        .any(|p| *p != pixels[start - 4])
                }),
                "blank cell at {x}, {y}"
            );
        }
    }
    preview(&canvas, "markdown");
    app.data.dark = false;
    let mut t = chrome::chosen(&app.data, false).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    app.data.chats[0].turns[0].prompt = "总结一下，再给一个 Rust 示例".into();
    app.data.chats[0].turns[0].answer="## 水果统计\n\n共有 **4 种**水果，合计 *18* 个。详见 [项目文档](https://example.org)。\n\n> 数量最多的是 **葡萄**，占比约 44%。\n\n- [x] 核对数量\n- [ ] 汇总到 `total`\n\n| 名称 | 数量 | 占比 |\n|:---|:---:|---:|\n|葡萄|**8**|44.4%|\n|其他|10|55.6%|\n\n~~~rust\nlet total: u32 = [3, 5, 2, 8].iter().sum();\nassert_eq!(total, 18);\n~~~".into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "mixedmd");
    let mut canvas = Offscreen::new(760., 650., 1.).unwrap();
    app.data.chats[0].turns[0].answer="|第一列|第二列|第三列|第四列|第五列|第六列|第七列|第八列|\n|---|---|---|---|---|---|---|---|\n|多行<br>内容|2|3|4|5|6|7|8|\n\n1. 这是一个列表\n   - 嵌套项目\n2. ~~删除线~~".into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "widemd");
}

#[test]
fn window_choice() {
    use tray::CloseAction::*;
    let dir = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.file = Some(dir.path().to_owned());
    app.version = "0.10.5".into();
    app.data.dark = true;
    app.models.push("deepseek-flash".into());
    let mut t = chrome::chosen(&app.data, true).skin();
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.data.close_action, Ask);
    assert!(!app.close_requested(cpui::Window::MAIN));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "closechoice");
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(!app.desktop.hidden && !app.desktop.exiting);
    assert_eq!(app.data.close_action, Ask);
    assert!(!app.close_requested(cpui::Window::MAIN));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click_control(&mut ctx, &mut canvas, &mut app, "close_remember");
    preview(&canvas, "closeremember");
    click_control(&mut ctx, &mut canvas, &mut app, "close_tray");
    assert!(app.desktop.hidden);
    assert_eq!(app.data.close_action, Tray);
    app.desktop.hidden = false;
    assert!(!app.close_requested(cpui::Window::MAIN));
    ctx.frame(&mut canvas, &mut app);
    assert!(app.desktop.hidden);
    let cfg: state::Store =
        serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(cfg.close_action, Tray);
    app.desktop.hidden = false;
    app.set_close_action(Exit);
    assert!(app.close_requested(cpui::Window::MAIN));
}
#[test]
fn retract_during_reply() {
    use engine::{Event, Job};
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.models.push("deepseek-flash".into());
    let prompt = "帮我梳理一下项目结构";
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        title: prompt.into(),
        stamp: 1,
        agent: Default::default(),
        external: false,
        session: None,
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        turns: vec![state::Turn {
            prompt: prompt.into(),
            answer: "正在查看项目的目录结构。".into(),
            model: "deepseek-flash".into(),
            ..Default::default()
        }],
    });
    app.selected = Some(0);
    let (job, tx, flag) = Job::simulated();
    app.data.chats[0].live.run = Some(state::RunningTurn::new(job, None));
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let image =
        cpui::ClipboardImage::from_png(include_bytes!("../assets/deckiyo.png").to_vec()).unwrap();
    let run = app.data.chats[0].live.run.as_mut().unwrap();
    run.files
        .push(attachments::Attachment::screenshot(&mut app.uploads, image, Lang::Zh).unwrap());
    run.original = Some(prompt.into());
    preview(&canvas, "recall");
    click(&mut ctx, &mut canvas, &mut app, 1067., 132.);
    assert!(flag.load(std::sync::atomic::Ordering::Acquire));
    assert!(app.current_run().is_some() && app.current_run().unwrap().recalling);
    tx.send(Event::Text("late chunk".into())).unwrap();
    tx.send(Event::End(true)).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(app.selected.is_none() && app.data.chats.is_empty());
    assert!(app.focused);
    assert_eq!(app.draft, prompt);
    assert_eq!(app.files.len(), 1);
    preview(&canvas, "recalled");
    app.files.clear();
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        title: prompt.into(),
        stamp: 1,
        agent: Default::default(),
        external: false,
        session: Some("existing".into()),
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        turns: vec![
            state::Turn {
                prompt: "old".into(),
                answer: "ok".into(),
                ..Default::default()
            },
            state::Turn {
                prompt: "edit".into(),
                ..Default::default()
            },
        ],
    });
    app.selected = Some(0);
    let (job, tx, _) = Job::simulated();
    app.data.chats[0].live.run = Some(state::RunningTurn::new(job, None));
    app.data.chats[0].live.run.as_mut().unwrap().recalling = true;
    tx.send(Event::End(true)).unwrap();
    app.poll();
    assert_eq!(app.data.chats[0].turns.len(), 1);
    assert_eq!(app.draft, format!("edit\n\n{prompt}"));
    assert_eq!(app.data.chats[0].session.as_deref(), Some("existing"));
    let (job, tx, _) = Job::simulated();
    app.data.chats[0].live.run = Some(state::RunningTurn::new(job, None));
    app.data.chats[0].live.run.as_mut().unwrap().recalling = true;
    tx.send(Event::End(false)).unwrap();
    app.poll();
    assert_eq!(app.data.chats[0].turns.len(), 1);
    assert!(!app.any_running());
}

#[test]
#[ignore = "requires isolated slow local CodeWhale test endpoint"]
fn cli_lifecycle() {
    use std::sync::mpsc;
    assert!(
        std::env::var("PILOTDECK_STUB")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let mut app = Deck::new();
    let temp = tempfile::tempdir().unwrap();
    app.file = Some(temp.path().to_owned());
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    app.data.cwd = std::env::var_os("PILOTDECK_WORK").unwrap().into();
    app.models.push("deepseek-flash".into());
    app.version = "0.10.5".into();
    let (tx, rx) = mpsc::channel();
    app.desktop.waker = Some(cpui::Waker::new(move || {
        let _ = tx.send(());
    }));
    // Wakers are shared with asynchronous history, metadata and UI events.
    // A wake is a chance to drain events, not proof that the turn has ended.
    let wait_for_end = |app: &mut Deck, seconds| {
        let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
        while app.any_running() {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "CLI turn did not finish in time");
            rx.recv_timeout(remaining)
                .expect("missing wake while turn was active");
            app.poll();
        }
    };
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let request = "withdraw while running";
    app.draft = request.into();
    app.send();
    for _ in 0..140 {
        ctx.frame(&mut canvas, &mut app);
        if app.data.cwd.join("in_progress").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(app.data.cwd.join("in_progress").exists());
    click(&mut ctx, &mut canvas, &mut app, 1067., 132.);
    wait_for_end(&mut app, 4);
    assert!(!app.any_running());
    assert_eq!(app.draft, request);
    assert!(app.data.chats.is_empty());
    app.data =
        serde_json::from_slice(&std::fs::read(temp.path().join("config.json")).unwrap()).unwrap();
    app.merge_history(history::scan(&app.data.cwd.join("state/sessions")));
    assert!(app.data.chats.is_empty(), "incomplete request reimported");
    app.draft = "save when hidden".into();
    app.send();
    app.desktop.hidden = true;
    wait_for_end(&mut app, 15);
    assert!(!app.any_running());
    let saved: Vec<state::Chat> =
        serde_json::from_slice(&std::fs::read(temp.path().join("history.json")).unwrap()).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].turns[0].answer, "PilotDeck test OK");
    let marker = app.data.cwd.join("in_progress");
    std::fs::remove_file(&marker).unwrap();
    app.desktop.hidden = false;
    app.draft = "withdraw follow-up".into();
    app.send();
    for _ in 0..160 {
        if marker.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(marker.exists());
    app.data.chats[0].live.run.as_mut().unwrap().recalling = true;
    app.current_run().unwrap().job.cancel();
    wait_for_end(&mut app, 4);
    assert_eq!(app.draft, "withdraw follow-up");
    app.merge_history(history::scan(&app.data.cwd.join("state/sessions")));
    assert_eq!(app.data.chats.len(), 1);
    assert_eq!(app.data.chats[0].turns.len(), 1);
    assert_eq!(app.data.chats[0].turns[0].answer, "PilotDeck test OK");
}

// Reproducible documentation screenshots with synthetic data and an in-memory store.
#[test]
fn readme_previews() {
    if std::env::var_os("PILOTDECK_PREVIEWS").is_none() {
        return;
    }
    for (lang, suffix) in [(Lang::En, "en"), (Lang::Zh, "zh")] {
        let mut app = Deck::new();
        let zh = lang == Lang::Zh;
        let demo = tempfile::tempdir().unwrap();
        app.file = Some(demo.path().to_owned());
        app.data.lang = lang;
        app.data.dark = true;
        app.data.night_theme = "ink".into();
        app.data.cwd = PathBuf::from("Atlas");
        app.data.exe = "codewhale".into();
        app.version = "0.10.5".into();
        app.routes.active = "deepseek".into();
        app.routes.model = "deepseek-flash".into();
        app.models.push("deepseek-flash".into());
        app.configured_effort = Some(effort::Effort::High);
        let items = if zh {
            [
                "桌面端发布清单",
                "验证离线恢复",
                "检查键盘导航",
                "导出项目笔记",
                "地图配色方案",
            ]
        } else {
            [
                "Release artifacts",
                "Offline recovery",
                "Keyboard navigation",
                "Export project notes",
                "Map color palette",
            ]
        };
        for (n, title) in items.iter().enumerate() {
            let mut activity = activity::Activity::default();
            for path in ["Cargo.toml", ".github/workflows/desktop.yml"] {
                activity.tools.push(activity::Tool {
                    name: "read".into(),
                    target: path.into(),
                    ms: Some(14),
                    status: activity::Status::Success,
                    ..Default::default()
                });
            }
            let prompt = if zh {
                "帮我检查一下发布流程。每个平台需要哪些文件？"
            } else {
                "Check the release workflow. Which files should we ship for each platform?"
            };
            let answer = if zh {
                "## 桌面版发布清单\n\n为三个平台准备 **五个发布包**。每个包包含一个可执行文件和许可声明。\n\n| 平台 | 架构 | 发布包 |\n|:---|:---|:---|\n| Windows | x64 / ARM64 | 两个 ZIP 包 |\n| macOS | Intel 和 Apple Silicon | 一个通用包 |\n| Linux | x64 / ARM64 | 两个 tar.gz 包 |\n\n创建版本标签前，使用锁定的依赖运行测试并构建。\n\n~~~sh\ncargo test --release --locked\ncargo build --release --locked\n~~~"
            } else {
                "## Desktop release checklist\n\nShip **five packages** for three platforms. Each includes one executable and license notices.\n\n| Platform | Architecture | Packages |\n|:---|:---|:---|\n| Windows | x64 / ARM64 | Two ZIP archives |\n| macOS | Intel and Apple Silicon | One universal archive |\n| Linux | x64 / ARM64 | Two tar.gz archives |\n\nBefore tagging the release, run the tests and build with the locked dependencies.\n\n~~~sh\ncargo test --release --locked\ncargo build --release --locked\n~~~"
            };
            app.data.chats.push(state::Chat {
                local_pin: false,
                live: Default::default(),
                stamp: 10 - n as u64,
                agent: Default::default(),
                external: false,
                provider: "deepseek".into(),
                session: None,
                cwd: PathBuf::from(["Atlas", "Atlas", "Atlas", "Fieldnotes", "Compass"][n]),
                title: (*title).into(),
                turns: vec![state::Turn {
                    prompt: prompt.into(),
                    answer: answer.into(),
                    model: "deepseek-flash".into(),
                    activity,
                    duration_ms: Some(12600),
                    usage: Some((1248, 186)),
                    ..Default::default()
                }],
            });
        }
        app.data.chats[0].local_pin = true;
        app.data.closed_folders.extend(
            ["Fieldnotes", "Compass"]
                .into_iter()
                .map(|dir| history::identity(std::path::Path::new(dir))),
        );
        app.selected = Some(0);
        let mut t = chrome::chosen(&app.data, true).skin();
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1200., 880., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidechat{suffix}"));
        let turn = &mut app.data.chats[0].turns[0];
        let old = std::mem::replace(
            turn,
            state::Turn {
                prompt: if zh {
                    "给我一段冒泡排序法"
                } else {
                    "Show me bubble sort in Python."
                }
                .into(),
                answer: format!(
                    "~~~python\ndef bubble_sort(arr):\n    n = len(arr)\n    for i in range(n - 1):\n        swapped = False       # {}\n        for j in range(n - 1 - i):\n            if arr[j] > arr[j + 1]:\n                arr[j], arr[j + 1] = arr[j + 1], arr[j]\n                swapped = True\n        if not swapped:\n            break\n    return arr\n\nif __name__ == \"__main__\":\n    data = [3, 2, 1, 5, 6]\n    print(bubble_sort(data))\n~~~",
                    if zh {
                        "本轮是否发生过交换"
                    } else {
                        "Track swaps"
                    }
                ),
                model: "deepseek-flash".into(),
                ..Default::default()
            },
        );
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("bubble{suffix}"));
        app.data.chats[0].turns[0] = old;
        let prompts = if zh {
            [
                "发布前如何验证重启后能继续之前的对话？",
                "发布前检查一下键盘能否切换标签页。",
                "能把发布说明导出成 Markdown 吗？",
                "新版地图配色什么时候发布？",
            ]
        } else {
            [
                "How do we test session recovery before release?",
                "Check keyboard navigation before release.",
                "Export the release notes to Markdown.",
                "When will we release the new map colors?",
            ]
        };
        for (ch, prompt) in app.data.chats.iter_mut().skip(1).zip(prompts) {
            ch.turns[0].prompt = prompt.into();
            ch.turns[0].answer.clear();
        }
        ctx.input.push_shortcut(Shortcut::command('k'));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        ctx.input.text = if zh { "发布" } else { "release" }.into();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidesearch{suffix}"));
        assert_eq!(app.search.query, if zh { "发布" } else { "release" });
        app.switch(None);
        app.data.dark = false;
        app.focus = false;
        let mut t = chrome::chosen(&app.data, false).skin();
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1180., 860., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidehome{suffix}"));

        app.data.editors = ["VS Code", "Zed"]
            .map(|name| folder_actions::Editor {
                name: name.into(),
                executable: PathBuf::new(),
            })
            .to_vec();
        for target in ["newchat", "workspace"] {
            if target == "newchat" {
                click(&mut ctx, &mut canvas, &mut app, 110., 80.);
            } else {
                click_control(&mut ctx, &mut canvas, &mut app, "open_workspace_in");
            }
            ctx.input.pointer = None;
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, &format!("guide{target}{suffix}"));
            ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
            for _ in 0..3 {
                ctx.frame(&mut canvas, &mut app);
            }
        }
        app.data.editors.clear();
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.input.push_shortcut(Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidesettings{suffix}"));
        click_control(&mut ctx, &mut canvas, &mut app, "agents");
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidebackends{suffix}"));
        click(&mut ctx, &mut canvas, &mut app, 257., 208.);
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidethemes{suffix}"));
        click_control(&mut ctx, &mut canvas, &mut app, "prefs_about");
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guideupdates{suffix}"));

        // Use the settings search to show complete sections in both languages.
        app.preview_output_settings(PathBuf::from("config.toml"));
        app.prefs.query = lang.t("output_group").into();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guideoutput{suffix}"));

        app.data.fonts = serde_json::from_value(serde_json::json!({
            "interface":{"family":"Segoe UI","size":14},
            "chat":{"family":if zh {"Microsoft YaHei"} else {"Georgia"},"size":18},
            "code":{"family":"Cascadia Mono","size":15}
        }))
        .unwrap();
        let _ = cpui_render::installed_fonts();
        app.prefs.query = lang.t("fonts").into();
        for _ in 0..40 {
            ctx.frame(&mut canvas, &mut app);
            std::thread::sleep(Duration::from_millis(12));
        }
        preview(&canvas, &format!("guidefonts{suffix}"));

        app.data.fonts = Default::default();
        app.data.dark = true;
        app.data.chats[1].title = if zh {
            "预览 Atlas 文档"
        } else {
            "Preview Atlas docs"
        }
        .into();
        app.data.chats[2].title = if zh {
            "运行地图编辑器"
        } else {
            "Run the map editor"
        }
        .into();
        app.preview_background_jobs();
        // Leave a clear area beneath the title bar for the process popover.
        let mut canvas = Offscreen::new(1180., 1280., 1.).unwrap();
        let mut t = chrome::chosen(&app.data, true).skin();
        t.motion = 0.;
        let mut ctx = Context::new(t);
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_title");
        ctx.input.pointer = None;
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, &format!("guidejobs{suffix}"));
    }
}

#[test]
fn update_preference_controls() {
    use crate::app_update::{self, Status};
    let mut app = Deck::new();
    app.data = serde_json::from_str(r#"{"lang":"Zh","dark":true}"#).unwrap();
    assert!(app.data.auto_check && !app.data.auto_install);
    let dir = tempfile::tempdir().unwrap();
    app.file = Some(dir.path().to_owned());
    app.version = "0.10.5".into();
    app.data.auto_install = true;
    app.app_update.status = Status::Checked(app_update::current(), None);
    let mut theme = theme(true);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click_control(&mut ctx, &mut canvas, &mut app, "prefs_about");
    click_control(&mut ctx, &mut canvas, &mut app, "app_auto_check");
    assert!(!app.data.auto_check && !app.data.auto_install);
    assert!(!app.app_update.busy());
    click_control(&mut ctx, &mut canvas, &mut app, "app_auto_install");
    assert!(!app.data.auto_install);
    let saved: state::Store =
        serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert!(!saved.auto_check && !saved.auto_install);
    assert_eq!(saved.lang, Lang::Zh);
    app.tick_app_updates(cpui::Waker::new(|| {}));
    assert!(!app.app_update.busy());
    preview(&canvas, "updatesoff");
}

#[test]
fn desktop_navigation() {
    for width in [1180., 740.] {
        let mut app = Deck::new();
        let mut ctx = Context::new(theme(false));
        let mut canvas = Offscreen::new(width, 700., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        if width < 875. {
            click_control(&mut ctx, &mut canvas, &mut app, "toggle");
        }
        let nodes = ctx.accessibility().nodes;
        let visible = |text: &str| {
            nodes
                .iter()
                .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
        };
        assert!(visible("Configuration") && visible("Search chats"));
        assert!(visible("Skills") && visible("MCP servers") && visible("Scheduled tasks"));
        assert!(!visible("Terminal") && !visible("Commands"));
    }
}

#[test]
fn search_navigation() {
    use cpui::Key;
    let mut app = Deck::new();
    let tmp = tempfile::tempdir().unwrap();
    app.file = Some(tmp.path().to_owned());
    app.data.lang = Lang::Zh;
    for n in 0..16 {
        app.data.chats.push(state::Chat {
            local_pin: false,
            live: Default::default(),
            title: format!("桌面界面 {n}"),
            cwd: PathBuf::from(if n == 0 { "one/Deck" } else { "two/Deck" }),
            session: None,
            stamp: 20 - n,
            agent: Default::default(),
            external: false,
            provider: String::new(),
            turns: vec![state::Turn {
                prompt: format!("恢复历史对话 {n}"),
                answer: if n == 1 {
                    format!("{}İ😀蓝鲸 CODEwhale", "🐳".repeat(400))
                } else {
                    "已完成".into()
                },
                ..Default::default()
            }],
        });
    }
    app.switch(Some(0));
    app.draft = "草稿".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(740., 550., 1.).unwrap();
    let render = |ctx: &mut Context, app: &mut Deck, canvas: &mut Offscreen| {
        for _ in 0..4 {
            ctx.frame(canvas, app);
        }
    };
    render(&mut ctx, &mut app, &mut canvas);
    ctx.input.push_shortcut(Shortcut::command('k'));
    render(&mut ctx, &mut app, &mut canvas);
    preview(&canvas, "searchcompact");
    ctx.input.text = "未找到的内容".into();
    render(&mut ctx, &mut app, &mut canvas);
    preview(&canvas, "searchempty");
    assert_eq!(app.search.query, "未找到的内容");
    for key in [Key::Enter, Key::Escape] {
        ctx.input.push_shortcut(Shortcut::new(key));
        render(&mut ctx, &mut app, &mut canvas);
    }
    assert_eq!(app.draft, "草稿");
    assert_eq!(app.selected, Some(0));
    ctx.input.push_shortcut(Shortcut::command('k'));
    render(&mut ctx, &mut app, &mut canvas);
    assert!(app.search.query.is_empty());
    for _ in 0..10 {
        ctx.input.push_shortcut(Shortcut::new(Key::Down));
        ctx.frame(&mut canvas, &mut app);
    }
    render(&mut ctx, &mut app, &mut canvas);
    preview(&canvas, "searchscrolled");
    ctx.input.push_shortcut(Shortcut::new(Key::Up));
    render(&mut ctx, &mut app, &mut canvas);
    ctx.input.push_shortcut(Shortcut::new(Key::Enter));
    render(&mut ctx, &mut app, &mut canvas);
    assert_eq!(app.selected, Some(9));
    ctx.input.push_shortcut(Shortcut::command('k'));
    render(&mut ctx, &mut app, &mut canvas);
    ctx.input.text = " 蓝鲸 codeWhAle ".into();
    render(&mut ctx, &mut app, &mut canvas);
    preview(&canvas, "searchunicode");
    ctx.input.push_shortcut(Shortcut::new(Key::Enter));
    render(&mut ctx, &mut app, &mut canvas);
    assert_eq!(app.selected, Some(1));
    assert!(!app.any_running());
    app.draft = "再次打开当前会话".into();
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.input.push_shortcut(Shortcut::command('k'));
    render(&mut ctx, &mut app, &mut canvas);
    ctx.input.text = "TWO/DECK".into();
    render(&mut ctx, &mut app, &mut canvas);
    click(&mut ctx, &mut canvas, &mut app, 191., 265.);
    assert_eq!(app.draft, "再次打开当前会话");
    ctx.input.push_shortcut(Shortcut::command('k'));
    render(&mut ctx, &mut app, &mut canvas);
    assert!(app.search.query.is_empty());
    ctx.input.pointer = Some((211., 268.));
    render(&mut ctx, &mut app, &mut canvas);
    click(&mut ctx, &mut canvas, &mut app, 191., 265.);
    assert_eq!(app.selected, Some(0));
}

mod parallel;

#[test]
fn workspace_menu() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.file = Some(tmp.path().into());
    app.workspaces = workspaces::Workspaces::recover(tmp.path(), None);
    let project = tmp.path().join("sample-project");
    std::fs::create_dir(&project).unwrap();
    app.data.cwd = project.clone();
    app.draft = "draft".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    click(&mut ctx, &mut canvas, &mut app, 110., 80.);
    preview(&canvas, "newmenu");
    click(&mut ctx, &mut canvas, &mut app, 100., 124.);
    let persistent = app.data.cwd.clone();
    assert!(app.workspaces.managed(&persistent) && persistent.is_dir());
    assert!(app.draft.is_empty());
    click(&mut ctx, &mut canvas, &mut app, 110., 80.);
    click(&mut ctx, &mut canvas, &mut app, 100., 156.);
    let temporary = app.data.cwd.clone();
    assert!(app.workspaces.temporary(&temporary));
    click(&mut ctx, &mut canvas, &mut app, 110., 80.);
    click(&mut ctx, &mut canvas, &mut app, 100., 191.);
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "directory");
    ctx.input.text = "sample".into();
    ctx.frame(&mut canvas, &mut app);
    assert_eq!(app.workspaces.query, "sample");
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.data.cwd, project);
    assert_eq!(app.draft, "draft");
    drop(app);
    assert!(persistent.is_dir() && project.is_dir() && !temporary.exists());
}

#[test]
fn message_actions_and_hover_time() {
    use chrono::TimeZone;
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.data.lang = Lang::Zh;
    let prompt = "这个项目使用了哪些界面框架？";
    let completed = chrono::Local
        .with_ymd_and_hms(2026, 12, 19, 15, 7, 9)
        .single()
        .unwrap()
        .timestamp_millis();
    app.data.chats.push(state::Chat {
        local_pin: false,
        live: Default::default(),
        title: prompt.into(),
        stamp: 1,
        agent: Default::default(),
        external: false,
        session: None,
        cwd: "PilotDeck".into(),
        provider: String::new(),
        turns: vec![state::Turn {
            prompt: prompt.into(),
            answer: "项目使用 **CPUI** 构建原生桌面界面，入口位于 `src/main.rs`。".into(),
            model: "deepseek-flash".into(),
            duration_ms: Some(18_000),
            usage: Some((107984, 1773)),
            completed_ms: Some(completed),
            ..Default::default()
        }],
    });
    let saved = serde_json::to_vec(&app.data.chats).unwrap();
    app.data.chats = serde_json::from_slice(&saved).unwrap();
    app.selected = Some(0);
    app.draft = "untouched".into();
    let mut theme = theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
        for _ in 0..4 {
            ctx.frame(canvas, app);
        }
    };
    draw(&mut ctx, &mut canvas, &mut app);
    let idle = canvas.snapshot().pixels.clone();
    ctx.input.pointer = Some((435., 208.));
    draw(&mut ctx, &mut canvas, &mut app);
    preview(&canvas, "completedzh");
    let hover = &canvas.snapshot().pixels;
    assert_ne!(idle[225 * 1180..277 * 1180], hover[225 * 1180..277 * 1180]);
    ctx.input.pointer = None;
    draw(&mut ctx, &mut canvas, &mut app);
    assert_eq!(
        idle[225 * 1180..277 * 1180],
        canvas.snapshot().pixels[225 * 1180..277 * 1180]
    );
    app.data.lang = Lang::En;
    ctx.input.pointer = Some((436., 248.));
    draw(&mut ctx, &mut canvas, &mut app);
    preview(&canvas, "completeden");
    let copy = ctx
        .accessibility()
        .nodes
        .into_iter()
        .find_map(|(_, n)| {
            (n.role() == cpui::accesskit::Role::Button
                && n.label() == Some(Lang::En.t("copy_prompt")))
            .then(|| n.bounds())
            .flatten()
        })
        .unwrap();
    let mut copied = None;
    for phase in 0..4 {
        ctx.input.pointer = Some((
            ((copy.x0 + copy.x1) * 0.5) as f32,
            ((copy.y0 + copy.y1) * 0.5) as f32,
        ));
        ctx.input.down = phase == 1;
        ctx.input.pressed = phase == 1;
        ctx.input.released = phase == 2;
        copied = ctx.frame(&mut canvas, &mut app).clipboard.or(copied);
    }
    assert_eq!(copied.as_deref(), Some(prompt));
    assert_eq!(app.draft, "untouched");
}

#[test]
fn drop_files_only_on_visible_composer() {
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.cwd = "PilotDeck".into();
    app.version = "0.10.5".into();
    app.draft = "帮我查看这两个文件".into();
    let tmp = tempfile::tempdir().unwrap();
    let picture = tmp.path().join("icon.png");
    let file = tmp.path().join("项目说明.md");
    std::fs::write(&picture, include_bytes!("../assets/deckiyo.png")).unwrap();
    std::fs::write(&file, "fixture").unwrap();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    ctx.input.pointer = Some((118., 267.));
    ctx.input.dropped = vec![picture.clone()];
    ctx.frame(&mut canvas, &mut app);
    assert!(app.files.is_empty());
    ctx.input.pointer = Some((600., 445.));
    ctx.input.file_hover = true;
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "dragcomposer");
    ctx.input.file_hover = false;
    ctx.input.dropped = vec![file.clone(), picture.clone(), file];
    ctx.frame(&mut canvas, &mut app);
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert_eq!(app.files.len(), 2);
    assert_eq!(app.draft, "帮我查看这两个文件");
    assert!(!app.any_running());
    preview(&canvas, "droppedcomposer");
    app.files.clear();
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    ctx.input.dropped = vec![picture];
    ctx.frame(&mut canvas, &mut app);
    assert!(app.files.is_empty());
}

#[test]
fn folder_drop_persists_without_chats() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("Project Demo");
    std::fs::create_dir(&folder).unwrap();
    let mut app = Deck::new();
    app.file = Some(tmp.path().to_path_buf());
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    app.draft = "Unchanged".into();
    app.data.closed_sections.insert("projects".into());
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    ctx.input.pointer = Some((100., 320.));
    ctx.input.dropped = vec![folder.clone(), folder.clone()];
    ctx.frame(&mut canvas, &mut app);
    assert!(app.files.is_empty() && app.data.chats.is_empty());
    assert_eq!(app.draft, "Unchanged");
    assert!(!app.data.closed_sections.contains("projects"));
    let saved: state::Store =
        serde_json::from_slice(&std::fs::read(tmp.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved.projects, vec![folder.clone()]);
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "projectdrop");
    click(&mut ctx, &mut canvas, &mut app, 100., 392.);
    assert_eq!(app.data.cwd, folder);
    secondary_click(&mut ctx, &mut canvas, &mut app, 125., 392.);
    click_menu_item(&mut ctx, &mut canvas, &mut app, "delete_now");
    click_control(&mut ctx, &mut canvas, &mut app, "delete_now");
    assert!(app.data.projects.is_empty() && folder.is_dir());
}

#[test]
fn large_sidebar_mounts_a_window_of_rows_and_scrolls() {
    let mut app = Deck::new();
    for i in 0..500 {
        app.data.chats.push(state::Chat {
            title: format!("Session {i}"),
            cwd: app.data.cwd.clone(),
            provider: String::new(),
            session: None,
            local_pin: false,
            live: Default::default(),
            agent: Default::default(),
            external: false,
            stamp: 1,
            turns: vec![],
        });
    }
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let mut visible = |ctx: &mut Context| {
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        ctx.accessibility()
            .nodes
            .into_iter()
            .filter_map(|(_, n)| {
                n.value()
                    .or(n.label())
                    .filter(|s| s.starts_with("Session "))
                    .map(str::to_owned)
            })
            .collect::<Vec<_>>()
    };
    let initial = visible(&mut ctx);
    assert!(
        (1..50).contains(&initial.len()),
        "unexpected count {}",
        initial.len()
    );
    ctx.input.pointer = Some((110., 450.));
    ctx.input.scroll = 1200.;
    let next = visible(&mut ctx);
    assert_ne!(initial, next);
    assert!((1..50).contains(&next.len()));
}
fn long_chat_fixture() -> Deck {
    let mut app = Deck::new();
    app.version = "0.10.5".into();
    app.data.cwd = "Project".into();
    let turns = (0..500)
        .map(|i| state::Turn {
            prompt: format!("Question {i}"),
            answer: format!(
                "### Report {i}\n\n**Status** available. Review the following steps.\n\n\
                 - Read files\n- Run checks\n\n~~~rust\nlet n = {i};\n~~~"
            ),
            model: "demo".into(),
            ..Default::default()
        })
        .collect();
    app.data.chats.push(state::Chat {
        title: "Long chat".into(),
        cwd: app.data.cwd.clone(),
        provider: String::new(),
        session: None,
        local_pin: false,
        live: Default::default(),
        agent: Default::default(),
        external: false,
        stamp: 1,
        turns,
    });
    app
}

#[test]
fn jump_to_latest_resumes_following_for_single_and_virtual_chats() {
    for count in [1, 500] {
        let mut app = long_chat_fixture();
        app.data.chats[0].turns.truncate(count);
        if count == 1 {
            app.data.chats[0].turns[0].answer = "A long paragraph.\n\n".repeat(60);
        }
        app.switch(Some(0));
        let mut t = theme(false);
        t.motion = 0.;
        let mut ctx = Context::new(t);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
            for _ in 0..6 {
                ctx.frame(canvas, app);
            }
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(app.data.lang.t("jump_latest")))
        };
        assert!(!draw(&mut ctx, &mut canvas, &mut app));
        ctx.input.pointer = Some((700., 300.));
        ctx.input.scroll = -475.;
        assert!(draw(&mut ctx, &mut canvas, &mut app));
        app.data.chats[0]
            .turns
            .last_mut()
            .unwrap()
            .answer
            .push_str("\n\nMore output");
        assert!(draw(&mut ctx, &mut canvas, &mut app));
        click_control(&mut ctx, &mut canvas, &mut app, "jump_latest");
        assert!(!draw(&mut ctx, &mut canvas, &mut app));
        app.data.chats[0]
            .turns
            .last_mut()
            .unwrap()
            .answer
            .push_str(&"\n\nNew output".repeat(10));
        assert!(!draw(&mut ctx, &mut canvas, &mut app));
    }
}

#[test]
fn long_chat_limits_widgets_and_navigates_to_search_hit() {
    let mut app = long_chat_fixture();
    app.switch(Some(0));
    app.draft = "unsent".into();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let mut draw = |ctx: &mut Context, app: &mut Deck| {
        for _ in 0..6 {
            ctx.frame(&mut canvas, app);
        }
    };
    let check = |ctx: &mut Context, prompt: &str| {
        let nodes = ctx.accessibility().nodes;
        let copies = nodes
            .iter()
            .filter(|(_, n)| n.label() == Some(Lang::En.t("copy_prompt")))
            .count();
        assert!((1..20).contains(&copies), "mounted {copies} prompts");
        assert!(
            nodes
                .iter()
                .any(|(_, n)| n.label() == Some(prompt) || n.value() == Some(prompt)),
            "missing {prompt}"
        );
    };
    draw(&mut ctx, &mut app);
    check(&mut ctx, "Question 499");
    for (query, prompt) in [
        ("Report 123", "Question 123"),
        ("Long chat", "Question 499"),
    ] {
        ctx.input.push_shortcut(Shortcut::command('k'));
        draw(&mut ctx, &mut app);
        ctx.input.text = query.into();
        draw(&mut ctx, &mut app);
        ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
        draw(&mut ctx, &mut app);
        check(&mut ctx, prompt);
        assert_eq!(app.draft, "unsent");
    }
}
#[test]
#[ignore = "local offscreen comparison for long chats"]
fn long_chat_performance() {
    use std::time::Instant;
    let mut app = long_chat_fixture();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    app.switch(Some(0));
    let start = Instant::now();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    let opened = start.elapsed();
    let mut costs = Vec::new();
    ctx.input.pointer = Some((700., 300.));
    for _ in 0..21 {
        ctx.input.scroll = -120.;
        let tick = Instant::now();
        ctx.frame(&mut canvas, &mut app);
        costs.push(tick.elapsed().as_secs_f64() * 1000.);
    }
    costs.sort_by(f64::total_cmp);
    println!(
        "500 turns, initial 4 frames {:.2} ms, median scroll {:.2} ms, p95 {:.2} ms",
        opened.as_secs_f64() * 1000.,
        costs[10],
        costs[19]
    );
}

#[test]
fn reopen_window_and_reading_position() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = long_chat_fixture();
    app.file = Some(temp.path().to_owned());
    app.data.chats[0].session = Some("12345678".into());
    app.switch(Some(0));
    app.collapsed = true;
    app.data.chats[0].live.jump = Some(123);
    app.data.chats[0].turns[123].activity.process_open = true;
    let mut canvas = Offscreen::new(1040., 680., 1.).unwrap();
    let mut t = theme(false);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    ctx.set_window_position(Some((77., 88.)));
    for _ in 0..6 {
        ctx.frame(&mut canvas, &mut app);
    }
    app.data.close_action = tray::CloseAction::Exit;
    assert!(app.request_window_close());
    let mut next = long_chat_fixture();
    next.data.chats[0].session = Some("12345678".into());
    next.read_layout(temp.path());
    assert!(next.collapsed);
    let opts = window_options(&next);
    assert_eq!(opts.position, Some((77., 88.)));
    assert_eq!(opts.size, (1040., 680.));
    let mut ctx = Context::new(t);
    for _ in 0..6 {
        ctx.frame(&mut canvas, &mut next);
    }
    assert_eq!(next.selected, Some(0));
    assert!(next.data.chats[0].turns[123].activity.process_open);
    assert!(
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.value() == Some("Question 123") || n.label() == Some("Question 123"))
    );
    let mut missing = Deck::new();
    missing.read_layout(temp.path());
    ctx.frame(&mut canvas, &mut missing);
    assert!(missing.selected.is_none());
}
