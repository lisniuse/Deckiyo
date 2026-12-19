use super::*;
use crate::tests::{click_control, preview};
use cpui::{Context, Offscreen};
#[test]
fn management_views() {
    let mut app = Deck::new();
    app.data.cwd = "PilotDeck".into();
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
    app.hub.page = SKILLS;
    draw(&mut ctx, &mut canvas, &mut app, "connect");
    app.center.fixture = true;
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
            json!([{"name":"每日项目简报","rrule":"FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR;BYHOUR=9;BYMINUTE=0","cwds":["PilotDeck"],"id":"sample","prompt":"整理昨天合并的变更并列出需要跟进的问题。","status":"active","scheduled_here":true,"next_run_at":"2026-12-21T01:00:00Z"},{"name":"检查依赖更新","rrule":"FREQ=WEEKLY;BYDAY=FR;BYHOUR=14;BYMINUTE=30","cwds":["PilotDeck"],"id":"sample2","prompt":"检查依赖清单，汇总可用更新及兼容性变化。","status":"paused"}]),
        ),
    ] {
        app.hub.page = page;
        app.center.current = page;
        app.center.items = rows(&data).to_vec();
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
    let server = Server::start(&exe, &root, cpui::Waker::new(|| {})).unwrap();
    let Event::Ready(api) = server.events.recv_timeout(Duration::from_secs(18)).unwrap() else {
        panic!("runtime not ready");
    };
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
    let edit = Action {
        verb: "task_edit",
        item: list[0].clone(),
        data: json!({"name":"renamed","expected_revision":list[0]["revision"]}),
    };
    list = manage(&api, TASKS, &edit, l).unwrap();
    assert_eq!(list[0]["name"], "renamed");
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

    drop(server);
    assert!(api.request("GET", "automations", &V::Null, l).is_err());
}
