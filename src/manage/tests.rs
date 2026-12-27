use super::*;
use crate::tests::{click_control, preview};
use cpui::{Context, Offscreen};
#[test]
fn management_views() {
    let mut app = Deck::new();
    app.data.cwd = "Deckiyo".into();
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.version = "0.10.5".into();
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, id: &str| {
        for _ in 0..4 {
            ctx.frame(canvas, app);
        }
        preview(canvas, id);
    };
    app.hub.page = TASKS;
    draw(&mut ctx, &mut canvas, &mut app, "connect");
    app.hub.page = SKILLS;
    app.center.current = SKILLS;
    app.center.items = vec![
        json!({"name":"review","description":"检查当前工作区的修改，标出可能引入的缺陷和缺少的测试。","local_scope":"skill_project","id":"project"}),
        json!({"name":"release-notes","description":"按版本整理变更记录，生成中文和英文发布说明。","local_scope":"skill_global","id":"global"}),
        json!({"name":"workspace-guide","description":"快速了解项目的目录结构、开发约定和常用操作。","local_scope":"skill_builtin","id":"builtin"}),
    ];
    draw(&mut ctx, &mut canvas, &mut app, "skilllocal");
    let mut narrow = Offscreen::new(740., 550., 1.).unwrap();
    app.center.items.push(json!({"name":"workspace-guide-with-a-very-long-skill-name-".repeat(3),"description":"Long name","local_scope":"skill_builtin","id":"long"}));
    draw(&mut ctx, &mut narrow, &mut app, "skillnarrow");
    app.center.items.pop();
    draw(&mut ctx, &mut canvas, &mut app, "skilllocal");
    assert!(app.center.runtime.is_none());
    click_control(&mut ctx, &mut canvas, &mut app, "skill_connect");
    assert_eq!(app.center.pending.as_ref().unwrap().verb, "skill_connect");
    click_control(&mut ctx, &mut canvas, &mut app, "cancel");
    assert!(app.center.runtime.is_none() && app.center.pending.is_none());
    click_control(&mut ctx, &mut canvas, &mut app, "skill_install");
    assert_eq!(
        app.center.pending.as_ref().unwrap().verb,
        "skill_connect_install"
    );
    click_control(&mut ctx, &mut canvas, &mut app, "cancel");
    assert!(app.center.runtime.is_none() && app.center.pending.is_none());
    app.center.fixture = true;
    let run = json!({"id":"run1","automation_id":"sample","status":"completed","thread_id":"thr_sample","turn_id":"turn_sample","scheduled_for":"2026-12-18T01:00:00Z","_answer":"## 项目日报\n\n已完成 **3 项变更**，今天需要关注以下两项。\n\n- 完成多会话续聊测试\n- 检查通知跳转和未读标记"});
    let task = json!({"id":"sample","name":"每日项目简报","status":"active"});
    app.center.feed = vec![
        delivery::Entry::new(&task, &json!([run])),
        delivery::Entry::new(
            &json!({"id":"two","name":"检查依赖更新","status":"paused"}),
            &V::Null,
        ),
    ];
    for (page, data) in [
        (
            SKILLS,
            json!([
                {"name":"review","description":"检查代码变更，梳理潜在回归和缺少的测试。","enabled":true,"is_bundled":true},
                {"name":"release-notes","description":"根据项目的提交记录整理中文版与英文版发布说明。","enabled":true},
                {"name":"workspace-guide","description":"查看当前项目的开发约定与目录结构。","enabled":false}
            ]),
        ),
        (
            MCP,
            json!([{"name":"documentation","target":"https://docs.example.com","enabled":true,"auth":"oauth"},{"name":"local-files","target":"stdio","enabled":false}]),
        ),
        (
            TASKS,
            json!([{"name":"每日项目简报","rrule":"FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=9;BYMINUTE=0","cwds":["Deckiyo"],"id":"sample","prompt":"整理昨天合并的变更并列出需要跟进的问题。","status":"active","scheduled_here":true,"next_run_at":"2026-12-21T01:00:00Z"},{"name":"检查依赖更新","rrule":"FREQ=WEEKLY;BYDAY=FR;BYHOUR=14;BYMINUTE=30","cwds":["Deckiyo"],"id":"sample2","prompt":"检查依赖清单，汇总可用更新及兼容性变化。","status":"paused"}]),
        ),
    ] {
        app.hub.page = page;
        app.center.current = page;
        app.center.items = rows(&data).to_vec();
        if page == SKILLS {
            let prefix = if cfg!(windows) {
                "C:/demo"
            } else {
                "/home/demo"
            };
            app.center.items[0]["path"] = json!(format!(
                "{prefix}/.codewhale/skills/.system/review/SKILL.md"
            ));
            app.center.items[1]["path"] =
                json!(format!("{prefix}/.codewhale/skills/release-notes/SKILL.md"));
            app.center.items[2]["path"] = json!(format!(
                "{prefix}/projects/PilotDeck/.codewhale/skills/workspace-guide/SKILL.md"
            ));
            app.center.items[2]["managed_scope"] = json!("project");
            draw(&mut ctx, &mut narrow, &mut app, "skillpathscompact");
        }
        if page == TASKS {
            app.center.items[0]["_dedicated"] = true.into();
            app.center.items[0]["_missed"] =
                json!({"policy":"ask","owed":{"due_at":"2026-12-20T01:00:00Z"}});
            app.center.items[0]["auto_approve"] = true.into();
        }
        draw(&mut ctx, &mut canvas, &mut app, page);
        if page == TASKS {
            click_control(&mut ctx, &mut canvas, &mut app, "task_edit");
            assert!(app.center.edit.is_some());
            draw(&mut ctx, &mut canvas, &mut app, "taskedit");
            click_control(&mut ctx, &mut canvas, &mut app, "save");
            assert!(app.center.pending.is_some());
            click_control(&mut ctx, &mut canvas, &mut app, "cancel");
            assert!(app.center.pending.is_none());
            let mut small = Offscreen::new(740., 550., 1.).unwrap();
            draw(&mut ctx, &mut small, &mut app, "tasknarrow");
            app.center.edit = None;
            app.center.run_task = Some(task.clone());
            app.center.detail = Some(("task_runs", json!([run])));
            draw(&mut ctx, &mut canvas, &mut app, "taskreports");
            app.center.detail = Some((
                "task_runs",
                json!([{"id":"fail","task_id":"task_123","status":"failed","scheduled_for":"2026-12-20T01:00:00Z","started_at":"2026-12-20T01:00:00Z","ended_at":"2026-12-20T01:10:00Z","_wait_since":"2026-12-20T01:00:11Z","_wait_tool":"code_execution","error":"Interrupted by process restart"}]),
            ));
            draw(&mut ctx, &mut canvas, &mut app, "taskreason");
            click_control(&mut ctx, &mut canvas, &mut app, "task_retry");
            assert!(app.center.pending.is_some());
            click_control(&mut ctx, &mut canvas, &mut app, "cancel");
            app.center.detail = Some(("task_runs", json!([run])));
            draw(&mut ctx, &mut canvas, &mut app, "taskreports");
            click_control(&mut ctx, &mut canvas, &mut app, "task_follow");
            assert!(app.center.opening.is_none());
        }
    }
}
#[test]
#[ignore = "only run with isolated scratch profile, real CodeWhale and no real credentials"]
fn native_management() {
    let exe = PathBuf::from(std::env::var_os("PILOTDECK_CLI").unwrap());
    let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
    assert!(root.join("isolated-management").is_file());
    assert_eq!(history::home().unwrap(), root.join(".codewhale"));
    assert_eq!(std::env::home_dir().unwrap(), root);
    let l = Lang::En;
    // This must work even if the selected executable does not exist.
    let dir = root.join(".codewhale/skills/.system/readme");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: readme\ndescription: Local skill\n---\n# Offline",
    )
    .unwrap();
    let mut app = Deck::new();
    app.data.cwd = root.clone();
    app.data.exe = root.join("missing-codewhale");
    app.hub.page = SKILLS;
    let mut theme = theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(740., 550., 1.).unwrap();
    let settle = |ctx: &mut Context, app: &mut Deck, canvas: &mut Offscreen| {
        for _ in 0..200 {
            ctx.frame(canvas, app);
            if app.center.busy.is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        for _ in 0..3 {
            ctx.frame(canvas, app);
        }
        assert!(app.center.error.is_empty());
        assert!(app.center.runtime.is_none());
    };
    settle(&mut ctx, &mut app, &mut canvas);
    assert_eq!(app.center.items.len(), 1);
    assert_eq!(app.center.items[0]["local_scope"], "skill_builtin");
    click_control(&mut ctx, &mut canvas, &mut app, "skill_read");
    settle(&mut ctx, &mut app, &mut canvas);
    assert_eq!(app.center.detail.as_ref().unwrap().1["body"], "# Offline");
    let mock = json!({"name":"fixture"});
    let op = Action {
        verb: "mcp_add",
        item: mock.clone(),
        data: json!({"target":"https://example.invalid/mcp?token=never-show","transport":"http","env":"DUMMY_TOKEN"}),
    };
    let items = mcp(&exe, &root, &op, l).unwrap();
    assert!(!items.to_string().contains("never-show"));
    assert!(mcp(&exe, &root, &op, l).is_err());
    assert_eq!(
        mcp(&exe, &root, &action("manage_off", &mock), l).unwrap()[0]["enabled"],
        false
    );
    assert_eq!(
        mcp(&exe, &root, &action("manage_on", &mock), l).unwrap()[0]["enabled"],
        true
    );
    assert!(rows(&mcp(&exe, &root, &action("delete_now", &mock), l).unwrap()).is_empty());
    let mut desktop = Deck::new();
    desktop.file = Some(root.join("pilotdeck"));
    desktop.data.exe = exe.clone();
    desktop.data.cwd = root.clone();
    let wake = cpui::Waker::new(|| {});
    desktop.manage_tick(wake.clone());
    for _ in 0..360 {
        desktop.manage_tick(wake.clone());
        if desktop.runtime_status().0 == "runtime_connected" {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        desktop.runtime_status(),
        ("runtime_connected", Some(root.as_path()))
    );
    assert!(desktop.notice.is_empty());
    let api = desktop
        .center
        .runtime
        .as_ref()
        .unwrap()
        .api
        .clone()
        .unwrap();
    desktop.data.cwd = root.join("another");
    desktop.manage_tick(wake.clone());
    assert_eq!(desktop.runtime_status().1, Some(root.as_path()));
    let skills = manage(&api, SKILLS, &action("load", &V::Null), l).unwrap();
    let first = rows(&skills).iter().find(|r| r["enabled"] == true).unwrap();
    let detail = manage(&api, SKILLS, &action("skill_read", first), l).unwrap();
    assert!(!val(&detail, "body").is_empty());
    for (key, on) in [("manage_off", false), ("manage_on", true)] {
        let changed = manage(&api, SKILLS, &action(key, first), l).unwrap();
        assert!(
            rows(&changed)
                .iter()
                .any(|r| r["name"] == first["name"] && r["enabled"] == on)
        );
    }
    let op = Action {
        verb: "task_add",
        item: V::Null,
        data: json!({"name":"fixture","prompt":"test","cwds":[root],"status":"paused","rrule":"FREQ=ONCE;AT=2099-12-31T09:00"}),
    };
    let mut list = manage(&api, TASKS, &op, l).unwrap();
    assert_eq!(list[0]["status"], "paused");
    // Navigate through ordinary, non-project and temporary workspaces while
    // holding the original authenticated connection and scheduler open.
    let connection = desktop.chat_connection().unwrap();
    let dir = root.join("pilotdeck");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(root.join("another")).unwrap();
    desktop.workspaces = crate::workspaces::Workspaces::load(&dir);
    for temporary in [None, Some(false), Some(true)] {
        if let Some(t) = temporary {
            desktop.fresh_workspace(t);
        }
        let cwd = desktop.data.cwd.clone();
        let test_skill = cwd.join(".codewhale/skills/local-test");
        std::fs::create_dir_all(&test_skill).unwrap();
        std::fs::write(
            test_skill.join("SKILL.md"),
            "---\nname: local-test\ndescription: Demo\n---\n# local",
        )
        .unwrap();
        for page in [SKILLS, TASKS] {
            desktop.center.load(page, &desktop.data, wake.clone());
            assert!(desktop.center.ready());
            for _ in 0..400 {
                desktop.center.finish(l);
                if desktop.center.busy.is_none() {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            assert!(desktop.center.error.is_empty(), "{}", desktop.center.error);
            let items = &desktop.center.items;
            if page == TASKS {
                assert_eq!(items[0]["id"], list[0]["id"]);
                assert_eq!(items[0]["cwds"], json!([root]));
            } else {
                assert!(
                    items
                        .iter()
                        .any(|v| v["local_scope"] == "skill_project" && v["name"] == "local-test")
                );
                assert!(
                    items
                        .iter()
                        .any(|v| v["name"] == first["name"] && v["enabled"] == true)
                );
            }
            assert!(std::sync::Arc::ptr_eq(
                &connection,
                &desktop.chat_connection().unwrap()
            ));
        }
    }
    // Both creation paths must propose the same persistent directory.
    let temp = desktop.data.cwd.clone();
    assert!(desktop.workspaces.temporary(&temp));
    let permanent = dir.join("schedules").join(name(&temp));
    let req = engine::Request {
        temporary: true,
        extra_dirs: vec![],
        lang: l,
        exe: exe.clone(),
        cwd: temp.clone(),
        model: String::new(),
        mode: Mode::Read,
        effort: None,
        session: None,
        provider: String::new(),
        prompt: "fixture".into(),
    };
    let args = json!({"operation":"create","name":"later","prompt":"test","frequency":"daily","time":"10:00"});
    let call = json!({"tool":"pilotdeck_schedule","arguments":args});
    let proposal = assistant::plan(&api, &req, &call).unwrap();
    let form = editor::Editor::proposal(
        TASKS,
        &args,
        V::Null,
        &crate::workspaces::task_root(&temp, true),
    )
    .unwrap();
    assert_eq!(form.data["cwds"], json!([permanent]));
    assert!(
        proposal
            .review()
            .unwrap()
            .fields
            .iter()
            .any(|(k, v)| *k == "task_directory" && v == &permanent.display().to_string())
    );
    assert!(!permanent.exists());
    proposal.execute(&api, &req, "").unwrap();
    drop(std::mem::take(&mut desktop.workspaces));
    assert!(!temp.exists() && permanent.is_dir());
    let tasks = manage(&api, TASKS, &action("load", &V::Null), l).unwrap();
    let later = rows(&tasks).iter().find(|t| t["name"] == "later").unwrap();
    assert_eq!(later["cwds"], json!([permanent]));
    assert_eq!(delivery::existing(later), delivery::FIXED);
    assert!(later["destination_thread_id"].is_string());
    manage(&api, TASKS, &action("delete_now", later), l).unwrap();
    let edit = Action {
        verb: "task_edit",
        item: list[0].clone(),
        data: json!({"name":"renamed","expected_revision":list[0]["revision"]}),
    };
    list = manage(&api, TASKS, &edit, l).unwrap();
    assert_eq!(list[0]["name"], "renamed");
    assert_eq!(list[0]["cwds"], json!([root]));
    assert!(manage(&api, TASKS, &edit, l).is_err());
    for (key, status) in [("manage_on", "active"), ("manage_off", "paused")] {
        list = manage(&api, TASKS, &action(key, &list[0]), l).unwrap();
        assert_eq!(list[0]["status"], status);
    }
    assert_eq!(
        manage(&api, TASKS, &action("task_runs", &list[0]), l).unwrap(),
        json!([])
    );
    assert_eq!(
        manage(&api, TASKS, &action("delete_now", &list[0]), l).unwrap(),
        json!([])
    );

    drop(desktop);
    assert!(api.request("GET", "automations", &V::Null, l).is_err());
}

#[test]
fn runtime_start_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let wake = cpui::Waker::new(|| {});
    let mut app = Deck::new();
    app.data = serde_json::from_str("{}").unwrap();
    assert!(app.data.runtime_autostart);
    app.file = Some(tmp.path().into());
    app.data.cwd = tmp.path().into();
    app.data.exe = tmp.path().join("missing-app");
    app.manage_tick(wake.clone());
    assert_eq!(app.runtime_status().0, "runtime_failed");
    assert!(!app.notice.is_empty());
    app.notice.clear();
    app.manage_tick(wake.clone());
    assert!(app.notice.is_empty());
    app.start_runtime(wake.clone());
    assert!(!app.notice.is_empty());
    app.set_runtime_auto(false, None);
    app.data =
        serde_json::from_slice(&std::fs::read(tmp.path().join("config.json")).unwrap()).unwrap();
    assert!(!app.data.runtime_autostart);
    app.center = Default::default();
    app.notice.clear();
    app.manage_tick(wake);
    assert_eq!(app.runtime_status().0, "runtime_idle");
    assert!(app.notice.is_empty());
}

#[test]
#[ignore = "requires scripts/test-questions.py --schedules and isolated CodeWhale"]
fn native_delivery() {
    let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
    assert!(root.join("isolated-questions").is_file());
    assert_eq!(history::home().unwrap(), root.join("state"));
    assert!(
        std::env::var("PILOTDECK_STUB")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let mut app = Deck::new();
    std::fs::create_dir(root.join("pilot")).unwrap();
    app.data.cwd = root.join("project");
    app.file = Some(root.join("pilot"));
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    let wake = cpui::Waker::new(|| {});
    let pump = |app: &mut Deck, ready: &dyn Fn(&Deck) -> bool| {
        for _ in 0..700 {
            app.manage_tick(wake.clone());
            app.poll();
            if ready(app) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "task event timed out: {} chats, {} tasks",
            app.data.chats.len(),
            app.center.feed.len()
        );
    };
    pump(&mut app, &|a| a.chat_api().is_some());
    let api = app.chat_api().unwrap();
    let l = Lang::En;
    let args =
        json!({"name":"Morning","prompt":"schedule-fixture","frequency":"daily","time":"09:00"});
    let add = editor::Editor::proposal(TASKS, &args, V::Null, &app.data.cwd).unwrap();
    let mut task = managed(&api, TASKS, &add, &app.data.cwd, l).unwrap()[0].clone();
    let fixed = val(&task, "destination_thread_id").to_owned();
    assert!(!fixed.is_empty());
    assert_eq!(delivery::existing(&task), delivery::FIXED);
    pump(&mut app, &|a| !a.center.feed.is_empty());
    let run = |app: &mut Deck, task: &V| {
        let before = app.center.feed[0].latest.clone();
        manage(&api, TASKS, &action("task_run", task), l).unwrap();
        pump(app, &|a| a.center.feed[0].latest != before);
        app.center.feed[0].latest.clone().unwrap()
    };
    let first = run(&mut app, &task);
    assert_eq!(first.thread, fixed);
    assert!(app.data.task_sessions.contains(&fixed));
    assert_eq!(app.data.chats[0].turns[0].answer, "Report 1");
    assert!(app.data.chats[0].turns[0].duration_ms.is_some());
    app.draft = "do not lose".into();
    let second = run(&mut app, &task);
    assert_eq!(second.thread, fixed);
    assert_eq!(app.data.chats.len(), 1);
    assert_eq!(app.data.chats[0].turns.len(), 2);
    assert_eq!(app.draft, "do not lose");
    let runs = manage(&api, TASKS, &action("task_runs", &task), l).unwrap();
    assert_eq!(runs[0]["_answer"], "Report 2");
    assert_eq!(runs[1]["_answer"], "Report 1");
    let loaded = delivery::checkpoint(&api, second.clone(), l).unwrap();
    app.accept_schedule(loaded, true);
    assert_eq!(app.data.schedule_read[&second.task], second.run);
    // Reopen a chat saved before duration tracking was added.
    let first = &mut app.data.chats[0].turns[0];
    let duration = first.duration_ms.take();
    first.tools.push("read".into());
    pump(&mut app, &|a| {
        a.data.chats[0].turns[0].duration_ms.is_some()
    });
    assert_eq!(app.data.chats[0].turns[0].duration_ms, duration);
    app.draft = "follow-up".into();
    app.send();
    pump(&mut app, &|app| !app.any_running());
    assert_eq!(app.data.chats[0].session.as_deref(), Some(fixed.as_str()));
    assert_eq!(app.data.chats[0].turns.last().unwrap().answer, "Report 3");
    let edit = editor::Editor::proposal(
        TASKS,
        &json!({"delivery":"new"}),
        task.clone(),
        &app.data.cwd,
    )
    .unwrap();
    task = manage(&api, TASKS, &edit, l).unwrap()[0].clone();
    assert!(task["destination_thread_id"].is_null());
    let a = run(&mut app, &task);
    let b = run(&mut app, &task);
    assert_ne!(a.thread, b.thread);
    assert_ne!(a.thread, fixed);
    let mut edit =
        editor::Editor::proposal(TASKS, &json!({"delivery":"current"}), task, &app.data.cwd)
            .unwrap();
    edit.item["_session"] = json!(a.thread);
    let linked = manage(&api, TASKS, &edit, l).unwrap()[0].clone();
    assert_eq!(linked["destination_thread_id"], a.thread);
    assert_eq!(run(&mut app, &linked).thread, a.thread);
    let args = json!({"name":"Approval","prompt":"schedule-fixture approval-check","frequency":"daily","time":"09:00"});
    let mut add = editor::Editor::proposal(TASKS, &args, V::Null, &app.data.cwd).unwrap();
    add.item["_new_policy"] = json!("skip");
    let list = managed(&api, TASKS, &add, &app.data.cwd, l).unwrap();
    let item = rows(&list)
        .iter()
        .find(|t| t["name"] == "Approval")
        .unwrap();
    assert_eq!(policy::missed_policy(item), "skip");
    manage(&api, TASKS, &action("task_run", item), l).unwrap();
    pump(&mut app, &|a| !a.center.inbox.requests.is_empty());
    assert!(app.schedules_busy() && !app.can_replace_runtime() && !api.scheduler_idle());
    let request = app.center.inbox.requests[0].clone();
    request.decide(&api, false, l).unwrap();
    assert!(request.decide(&api, true, l).is_err());
    api.reload_tasks();
    pump(&mut app, &|a| !a.schedules_busy());
    let mut edit =
        editor::Editor::proposal(TASKS, &json!({}), item.clone(), &app.data.cwd).unwrap();
    edit.data["auto_approve"] = true.into();
    edit.item["_new_policy"] = json!("run_once");
    let list = manage(&api, TASKS, &edit, l).unwrap();
    let changed = rows(&list).iter().find(|r| r["id"] == item["id"]).unwrap();
    assert_eq!(changed["auto_approve"], true);
    assert_eq!(policy::missed_policy(changed), "run_once");
    let tid = val(changed, "destination_thread_id");
    let snap = api
        .request("GET", &format!("threads/{tid}"), &V::Null, l)
        .unwrap();
    assert_eq!(snap["thread"]["permission_posture"], "full_access");
    assert_eq!(snap["thread"]["allow_shell"], false);
    assert_eq!(snap["thread"]["trust_mode"], false);
    let mut revert =
        editor::Editor::proposal(TASKS, &json!({}), changed.clone(), &app.data.cwd).unwrap();
    revert.data["auto_approve"] = false.into();
    revert.item["_new_policy"] = json!("ask");
    manage(&api, TASKS, &revert, l).unwrap();
    let snap = api
        .request("GET", &format!("threads/{tid}"), &V::Null, l)
        .unwrap();
    assert_eq!(snap["thread"]["permission_posture"], "ask");

    // Simulate downtime only in this isolated fixture, with the service offline.
    let id = val(item, "id");
    let state = root.join("state/automations");
    let file = state.join("automations").join(format!("{id}.json"));
    let missed = state.join("missed").join(format!("{id}.json"));
    for verb in ["task_skip_slot", "task_catch_up"] {
        app.center = Default::default();
        let mut fixture: V = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let due = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
        fixture["status"] = "active".into();
        fixture["next_run_at"] = due.clone().into();
        std::fs::write(&file, serde_json::to_vec(&fixture).unwrap()).unwrap();
        let owed = json!({"policy":"ask","owed":{"due_at":due,"detected_at":chrono::Utc::now().to_rfc3339()},"outcomes":[]});
        std::fs::write(&missed, serde_json::to_vec(&owed).unwrap()).unwrap();
        pump(&mut app, &|a| a.chat_api().is_some());
        let next = app.chat_api().unwrap();
        let list = delivery::list(&next, l).unwrap();
        let current = rows(&list).iter().find(|t| t["id"] == id).unwrap();
        assert!(current["_missed"]["owed"]["due_at"].is_string());
        let previous = next
            .request(
                "GET",
                &format!("automations/{id}/runs?limit=30"),
                &V::Null,
                l,
            )
            .unwrap();
        let op = action(verb, current);
        let after = manage(&next, TASKS, &op, l).unwrap();
        let now = rows(&after).iter().find(|t| t["id"] == id).unwrap();
        assert!(now["_missed"]["owed"].is_null());
        assert!(manage(&next, TASKS, &op, l).is_err());
        let updated = next
            .request(
                "GET",
                &format!("automations/{id}/runs?limit=30"),
                &V::Null,
                l,
            )
            .unwrap();
        if verb == "task_catch_up" {
            assert_eq!(rows(&updated).len(), rows(&previous).len() + 1);
            let fresh = rows(&updated)
                .iter()
                .find(|r| !rows(&previous).iter().any(|before| before["id"] == r["id"]))
                .unwrap();
            pump(&mut app, &|a| {
                a.center.feed.iter().any(|e| {
                    e.id == id
                        && e.latest
                            .as_ref()
                            .is_some_and(|last| fresh["id"] == last.run)
                        && !e.running
                })
            });
        } else {
            assert_eq!(rows(&updated).len(), rows(&previous).len());
        }
    }
}

#[test]
#[ignore = "requires scripts/test-questions.py --deliverables and isolated CodeWhale"]
fn native_present() {
    let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
    assert!(root.join("isolated-questions").is_file());
    assert_eq!(history::home().unwrap(), root.join("state"));
    assert!(
        std::env::var("PILOTDECK_STUB")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    let mut app = Deck::new();
    app.data.cwd = root.join("project");
    std::fs::create_dir(app.data.cwd.join("output")).unwrap();
    std::fs::write(app.data.cwd.join("daily.md"), "# Fixture").unwrap();
    std::fs::write(app.data.cwd.join("output/chart.csv"), "a,b").unwrap();
    app.file = Some(root.join("pilot"));
    app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
    let wake = cpui::Waker::new(|| {});
    let pump = |app: &mut Deck, ready: &dyn Fn(&Deck) -> bool| {
        for _ in 0..1100 {
            app.manage_tick(wake.clone());
            app.poll();
            if ready(app) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("presentation timed out");
    };
    pump(&mut app, &|a| a.chat_api().is_some());
    let api = app.chat_api().unwrap();
    let verify = |chat: &crate::state::Chat| {
        let turn = &chat.turns[0];
        assert_eq!(turn.error, "");
        assert_eq!(turn.answer, "Files ready");
        let paths: Vec<_> = crate::deliverables::files(&turn.activity)
            .map(|(p, _)| p)
            .collect();
        assert_eq!(
            paths,
            [Path::new("daily.md"), Path::new("output/chart.csv")],
            "{:?}",
            turn.activity.tools
        );
    };
    app.mode_override = Some(crate::Mode::Read);
    app.draft = "Present sample files".into();
    app.send();
    pump(&mut app, &|app| !app.any_running());
    let chat = &app.data.chats[0];
    verify(chat);
    verify(&history::load_session(chat.session.as_deref().unwrap()).unwrap());
    let args =
        json!({"name":"Daily","prompt":"Present sample files","frequency":"daily","time":"09:00"});
    let add = editor::Editor::proposal(TASKS, &args, V::Null, &app.data.cwd).unwrap();
    let task = managed(&api, TASKS, &add, &app.data.cwd, Lang::En).unwrap()[0].clone();
    manage(&api, TASKS, &action("task_run", &task), Lang::En).unwrap();
    pump(&mut app, &|a| !a.data.task_sessions.is_empty());
    verify(
        app.data
            .chats
            .iter()
            .find(|c| {
                c.session
                    .as_ref()
                    .is_some_and(|id| app.data.task_sessions.contains(id))
            })
            .unwrap(),
    );
}

#[test]
fn schedule_results_use_only_the_requested_public_turn() {
    let snap = json!({"items":[
        {"kind":"agent_message","turn_id":"old","detail":"other"},
        {"kind":"agent_reasoning","turn_id":"one","detail":"thought"},
        {"kind":"agent_message","turn_id":"one","detail":"internal","metadata":{"visibility":"internal"}},
        {"kind":"agent_message","turn_id":"one","detail":"private","redacted":true},
        {"kind":"agent_message","turn_id":"one","detail":"first"},
        {"kind":"agent_message","turn_id":"one","detail":"second"}
    ]});
    assert_eq!(
        delivery::messages(&snap)["one"].join("\n\n"),
        "first\n\nsecond"
    );
    assert_eq!(delivery::existing(&V::Null), delivery::FIXED);
    assert_eq!(delivery::existing(&json!({"id":"old"})), delivery::FRESH);
    assert_eq!(
        delivery::existing(&json!({"destination_thread_id":"thr_a"})),
        delivery::KEEP
    );
}

#[test]
fn schedule_backend_menu_is_independent_of_the_chat() {
    use crate::agents::Agent;
    use crate::tests::click;
    use cpui::accesskit::Role;
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.cwd = std::env::current_dir().unwrap();
    app.data.dark = true;
    app.version = "0.10.6".into();
    app.center.fixture = true;
    app.center.current = TASKS;
    app.center.exe = app.data.exe.clone();
    app.center.root = app.data.cwd.clone();
    app.hub.page = TASKS;
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    let select = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, agent: Agent| {
        for _ in 0..3 {
            ctx.frame(canvas, app);
        }
        click_control(ctx, canvas, app, "schedule_backend");
        for _ in 0..3 {
            ctx.frame(canvas, app);
        }
        if agent == Agent::Claude {
            preview(canvas, "schedule-backends");
        }
        let rect = ctx
            .accessibility()
            .nodes
            .into_iter()
            .find_map(|(_, n)| {
                (n.role() == Role::MenuItem && n.label() == Some(agent.name()))
                    .then(|| n.bounds())
                    .flatten()
            })
            .expect("missing backend option");
        click(
            ctx,
            canvas,
            app,
            ((rect.x0 + rect.x1) / 2.) as f32,
            ((rect.y0 + rect.y1) / 2.) as f32,
        );
        for _ in 0..3 {
            ctx.frame(canvas, app);
        }
        assert_eq!(app.agents.scheduler.backend, agent);
        assert_eq!(app.agent(), Agent::CodeWhale);
    };
    let task = json!({"name":"Review changelog","prompt":"Check release notes","status":"active","cwds":[app.data.cwd],"rrule":"FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=9;BYMINUTE=30","auto_approve":true});
    app.center.edit = Some(editor::Editor::new(TASKS, task.clone()));
    select(&mut ctx, &mut canvas, &mut app, Agent::Claude);
    assert!(app.agents.scheduler.copy);
    preview(&canvas, "schedule-copy");
    select(&mut ctx, &mut canvas, &mut app, Agent::Jcode);
    assert!(app.data.agents.routines.is_empty());
    app.center.fixture = false;
    select(&mut ctx, &mut canvas, &mut app, Agent::CodeWhale);
    let op = app
        .center
        .edit
        .as_ref()
        .unwrap()
        .build(TASKS, &app.data.cwd)
        .unwrap();
    assert_eq!(op.data["status"], "paused");
    assert_eq!(op.data["rrule"], task["rrule"]);
    assert_eq!(op.data["cwds"], task["cwds"]);
    assert_eq!(op.data["prompt"], task["prompt"]);
    assert!(op.data["auto_approve"].is_null());
    assert_eq!(op.verb, "task_add");
}

#[test]
fn backend_switcher_and_visible_sidebar_agree() {
    use crate::agents::Agent;
    use cpui::accesskit::Role;
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.data.dark = true;
    app.version = "0.10.6".into();
    app.center.feed = vec![delivery::Entry::new(
        &json!({"id":"demo","name":"Hidden schedule","status":"paused"}),
        &V::Null,
    )];
    for (i, a) in [
        Agent::Claude,
        Agent::Codex,
        Agent::Claude,
        Agent::Jcode,
        Agent::CodeWhale,
    ]
    .into_iter()
    .enumerate()
    {
        let title = [
            "整理构建日志",
            "Hidden Codex",
            "回顾提交记录",
            "Hidden Jcode",
            "Hidden CodeWhale",
        ][i];
        app.data.chats.push(serde_json::from_value(json!({"agent":a,"cwd":"demo/Deckiyo","session":a.key(&format!("fixture-{i}")),"turns":[],"title":title,"local_pin":i<2})).unwrap());
    }
    app.switch(Some(0));
    let mut theme = chrome::chosen(&app.data, true).skin();
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut app);
    }
    let nodes = ctx.accessibility().nodes;
    assert!(
        !nodes
            .iter()
            .any(|(_, n)| n.label().is_some_and(|label| label.starts_with("Hidden")))
    );
    let rect = nodes
        .into_iter()
        .filter_map(|(_, n)| {
            (n.label() == Some("Claude Code") && n.role() == Role::Button)
                .then(|| n.bounds())
                .flatten()
        })
        .find(|r| r.x0 > 250.)
        .expect("composer picker");
    crate::tests::click(
        &mut ctx,
        &mut canvas,
        &mut app,
        ((rect.x0 + rect.x1) / 2.) as f32,
        ((rect.y0 + rect.y1) / 2.) as f32,
    );
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(
        ctx.accessibility()
            .nodes
            .into_iter()
            .any(|(_, n)| n.role() == Role::MenuItemCheckBox
                && n.label().is_some_and(|s| s.starts_with("Claude Code")))
    );
    preview(&canvas, "backend-menu-dark");
}

#[test]
fn codewhale_history_keeps_latest_visible_and_folds_older_runs() {
    use crate::tests::click_named;
    let mut a = Deck::new();
    a.data.lang = Lang::Zh;
    a.data.cwd = "Atlas".into();
    a.center.fixture = true;
    a.hub.page = TASKS;
    a.center.current = TASKS;
    a.center.root = a.data.cwd.clone();
    a.center.exe = a.data.exe.clone();
    a.data.dark = true;
    let task = json!({"id":"summary","name":"项目日报"});
    let runs = json!([
        {"id":"old","automation_id":"summary","status":"failed","scheduled_for":"2026-10-01T09:00:00Z","error":"模型暂不可用"},
        {"id":"latest","automation_id":"summary","thread_id":"thr_test","turn_id":"turn_b","status":"completed","started_at":"2026-10-02T09:00:00Z","_answer":"完成了 **3 项** 本地检查，测试均已通过。"}
    ]);
    a.center.feed = vec![delivery::Entry::new(&task, &runs)];
    a.center.run_task = Some(task);
    let older = run_history::label(a.data.lang, run_history::timestamp(&runs[0]));
    a.center.detail = Some(("task_runs", runs));
    let mut t = crate::theme(true);
    t.motion = 0.;
    let mut ctx = Context::new(t);
    let mut canvas = Offscreen::new(1000., 740., 1.).unwrap();
    for _ in 0..6 {
        ctx.frame(&mut canvas, &mut a);
    }
    let visible = |ctx: &Context, key| {
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some(Lang::Zh.t(key)))
    };
    assert!(visible(&ctx, "task_follow"));
    assert!(!visible(&ctx, "task_retry"));
    click_named(
        &mut ctx,
        &mut canvas,
        &mut a,
        &Lang::Zh.t("runs_earlier").replace("{n}", "1"),
    );
    click_named(
        &mut ctx,
        &mut canvas,
        &mut a,
        &format!("{older} · {}", Lang::Zh.t("task_failed")),
    );
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut a);
    }
    assert!(visible(&ctx, "task_retry"));
    assert!(a.center.pending.is_none() && a.center.busy.is_none() && a.center.opening.is_none());
    preview(&canvas, "native-scheduled-history");
}
