use super::*;
use crate::tests::{click_control, preview};
use toml_edit::DocumentMut;

const EXAMPLE: &str = r#"
[providers.gateway]
kind = "openai-compatible"
model = "chat-v2"
wire = "openai"
context_window = 131072
api_key_env = "GATEWAY_API_KEY"
[providers.gateway.model_context_windows]
"lab/chat.v1" = 32768
[providers.gateway.http_headers]
X-Project = "original"
"#;

fn example() -> Provider {
    let doc = EXAMPLE.parse::<DocumentMut>().unwrap();
    let mut p = Provider {
        id: "gateway".into(),
        name: "Gateway".into(),
        custom: true,
        api_key: true,
        configured: true,
        url: "https://api.example.com/v1".into(),
        wire: "openai-compatible".into(),
        selected_wire: "openai".into(),
        model: "chat-v2".into(),
        models: vec!["chat-v2".into(), "lab/chat.v1".into()],
        ..Default::default()
    };
    p.advanced = advanced::Advanced::read(p.entry(&doc).unwrap());
    p.revision = p.fingerprint(&doc);
    p
}

#[test]
fn model_settings_and_draft_protection() {
    let mut app = Deck::new();
    app.hub.page = "routes";
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    let p = example();
    app.routes = Routes {
        idx: Some(0),
        form: p.clone(),
        items: vec![
            p.clone(),
            Provider {
                name: "DeepSeek".into(),
                id: "deepseek".into(),
                ..Default::default()
            },
        ],
        active: p.id.clone(),
        path: "~/.codewhale/config.toml".into(),
        ..Default::default()
    };
    assert_eq!(
        app.routes
            .options("", &[p.model])
            .cloned()
            .collect::<Vec<_>>(),
        p.models
    );
    assert!(app.routes.can_test());
    app.routes.form.url.push('/');
    assert!(!app.routes.can_test());
    app.routes.form.url.pop();
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = cpui::Context::new(skin);
    let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "modelbasic");
    click_control(&mut ctx, &mut canvas, &mut app, "route_advanced");
    assert!(app.routes.advanced);
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "modeladvanced");
    click_control(&mut ctx, &mut canvas, &mut app, "route_new_limit");
    assert!(app.routes.dirty);
    assert!(!app.routes.can_test());
    assert!(app.routes.form.advanced.validate(Lang::Zh).is_err());
    assert_eq!(app.routes.form.advanced.models().last().unwrap(), "chat-v2");
}

#[test]
fn staged_config_preserves_headers_and_detects_external_edits() {
    let mut p = example();
    p.advanced_changed = true;
    let mut doc = EXAMPLE.parse::<DocumentMut>().unwrap();
    doc["providers"]["gateway"]["future_field"] = toml_edit::value("untouched");
    p.stage_provider(&mut doc, Lang::En).unwrap();
    let doc = doc.to_string().parse::<DocumentMut>().unwrap();
    let e = p.entry(&doc).unwrap();
    assert!(p.advanced == advanced::Advanced::read(e));
    assert_eq!(e["http_headers"]["X-Project"].as_str(), Some("original"));
    assert_eq!(e["future_field"].as_str(), Some("untouched"));
    let changed = EXAMPLE
        .replace("original", "changed")
        .parse::<DocumentMut>()
        .unwrap();
    assert_ne!(p.fingerprint(&changed), p.revision);
    for invalid in ["0", "4294967296", "-100", "1.5"] {
        let doc = EXAMPLE
            .replace("32768", invalid)
            .parse::<DocumentMut>()
            .unwrap();
        assert!(
            advanced::Advanced::read(p.entry(&doc).unwrap())
                .validate(Lang::Zh)
                .is_err()
        );
    }
}

#[test]
#[ignore = "requires an isolated CodeWhale home and loopback model server"]
fn isolated_provider_probe() {
    let home = PathBuf::from(std::env::var_os("CODEWHALE_HOME").unwrap());
    assert!(home.join("route-test-marker").is_file());
    let exe = PathBuf::from(std::env::var_os("PILOTDECK_CLI").unwrap());
    let url = format!(
        "http://127.0.0.1:{}/v1",
        std::env::var("PILOTDECK_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap()
    );
    let file = home.join("config.toml");
    assert!(!file.exists());
    assert_eq!(config_path(&exe).unwrap(), file);
    fs::write(&file,format!("provider=\"deepseek\"\nallow_shell=false\n[providers.deepseek]\nbase_url=\"{url}\"\nmodel=\"demo\"\nauth_mode=\"none\"\n")).unwrap();
    let mut p = example();
    p.revision = None;
    p.configured = false;
    p.advanced_changed = true;
    p.wire_changed = true;
    p.url = url;
    p.advanced = advanced::Advanced::read(
        &EXAMPLE
            .replace("X-Project = \"original\"", "")
            .parse::<DocumentMut>()
            .unwrap()["providers"]["gateway"],
    );
    p.advanced.mock_header();
    p.add_models(vec![
        "probe-v1".into(),
        "lab/Code.3".into(),
        "denied".into(),
    ]);
    save(&exe, &p, "", Change::Save, Lang::En).unwrap();
    let data = catalog(&exe).unwrap();
    assert_eq!(data.active, "deepseek");
    let saved = data.items.into_iter().find(|item| item.id == p.id).unwrap();
    assert!(saved.models.contains(&"lab/chat.v1".to_owned()));
    assert_eq!(saved.url, p.url);
    assert_eq!(
        saved.manual.ids,
        ["chat-v2", "probe-v1", "lab/Code.3", "denied"]
    );
    assert_eq!(saved.model, "chat-v2");
    assert!(saved.advanced == example().advanced);
    let before = fs::read(&file).unwrap();
    let mut app = Deck::new();
    app.data.exe = exe.clone();
    app.hub.page = "routes";
    app.version = "0.10.5".into();
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = cpui::Context::new(skin);
    let mut canvas = cpui::Offscreen::new(1180., 860., 1.).unwrap();
    app.routes = Routes {
        idx: Some(0),
        items: vec![saved.clone()],
        form: saved.clone(),
        path: file.clone(),
        ..Default::default()
    };
    for (model, expected) in [("probe-v1", true), ("denied", false)] {
        app.routes.form.models = vec![model.to_string()];
        app.routes.test.reset();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        let button = if expected {
            "route_test_model"
        } else {
            app.routes.form.model = model.to_string();
            "route_test"
        };
        click_control(&mut ctx, &mut canvas, &mut app, button);
        for _ in 0..700 {
            ctx.frame(&mut canvas, &mut app);
            if !app.routes.test.running() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(app.routes.test.successful(), expected);
        assert!(!app.routes.dirty);
        if expected {
            assert_eq!(app.routes.form.model, saved.model);
        }
        assert_eq!(fs::read(&file).unwrap(), before);
    }
    let mut modified = saved.clone();
    modified.remove_model("denied");
    modified.selected_wire = "responses".into();
    modified.wire_changed = true;
    modified.advanced_changed = true;
    modified.advanced.mock_profile();
    save(&exe, &modified, "", Change::Save, Lang::En).unwrap();
    let data = catalog(&exe).unwrap();
    assert!(data.items.iter().any(|r| r.id == "gateway"
        && r.selected_wire == "responses"
        && r.manual.ids == ["chat-v2", "probe-v1", "lab/Code.3"]
        && r.advanced == modified.advanced));
    assert_eq!(
        save(&exe, &saved, "", Change::Save, Lang::En),
        Err(Lang::En.t("route_conflict").into())
    );
    assert_eq!(data.active, "deepseek");
    let base = data.items.into_iter().find(|r| r.id == "deepseek").unwrap();
    let mut base = Provider {
        advanced_changed: true,
        ..base
    };
    base.advanced.mock_header();
    save(&exe, &base, "", Change::Activate, Lang::En).unwrap();
    let data = catalog(&exe).unwrap();
    assert_eq!(data.active, "deepseek");
    assert_eq!(data.model, "demo");
    let gateway = data.items.into_iter().find(|r| r.id == "gateway").unwrap();
    save(&exe, &gateway, "", Change::Remove, Lang::En).unwrap();
    assert!(
        !catalog(&exe)
            .unwrap()
            .items
            .iter()
            .any(|r| r.id == "gateway")
    );
    assert_eq!(
        output(&exe, None, &["config", "get", "allow_shell"]).unwrap(),
        "false"
    );
}

#[test]
fn add_models_via_dialog_and_switch_default() {
    let mut app = Deck::new();
    app.hub.page = "routes";
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    app.routes.select(None, Path::new(""));
    app.routes.form.id = "team-gateway".into();
    app.routes.form.url = "https://api.example.com/v1".into();
    app.routes.active = "deepseek".into();
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = cpui::Context::new(skin);
    let mut canvas = cpui::Offscreen::new(1180., 940., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    for raw in ["chat-v2", "lab/Code.3\nchat-v2，text-fast; chat-pro"] {
        click_control(&mut ctx, &mut canvas, &mut app, "route_add_models");
        app.routes.model_input.text = raw.into();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        if raw.contains('，') {
            preview(&canvas, "modelsdialog");
        }
        click_control(&mut ctx, &mut canvas, &mut app, "route_models_add");
    }
    assert!(app.routes.dirty);
    assert_eq!(app.routes.form.model, "chat-v2");
    assert_eq!(
        app.routes.form.manual.ids,
        ["chat-v2", "lab/Code.3", "text-fast", "chat-pro"]
    );
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "modelslist");
    let rect = ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter(|(_, node)| {
            node.role() == cpui::accesskit::Role::Button
                && node.label() == Some(Lang::Zh.t("route_remove_model"))
        })
        .filter_map(|(_, node)| node.bounds())
        .nth(1)
        .expect("second model row");
    crate::tests::click(
        &mut ctx,
        &mut canvas,
        &mut app,
        (rect.x0 - 90.) as f32,
        ((rect.y0 + rect.y1) * 0.5) as f32,
    );
    assert_eq!(app.routes.form.model, "lab/Code.3");
    let mut p = app.routes.form.clone();
    p.id = "active".into();
    app.routes.active = p.id.clone();
    app.routes.items = vec![p.clone()];
    let default = vec!["chat-v2".into()];
    assert_eq!(
        app.routes
            .options("", &default)
            .cloned()
            .collect::<Vec<_>>(),
        p.manual.ids
    );
    click_control(&mut ctx, &mut canvas, &mut app, "route_remove_model");
    assert_eq!(app.routes.form.model, "lab/Code.3");
    assert_eq!(
        app.routes.form.manual.ids,
        ["lab/Code.3", "text-fast", "chat-pro"]
    );
    app.routes.active = "other".into();
    assert_eq!(
        app.routes
            .options("active", &default)
            .cloned()
            .collect::<Vec<_>>(),
        p.manual.ids
    );
}

#[test]
fn model_menu_distinguishes_stored_keys_from_usable_routes() {
    let status = "configured yes no no config\nblocked yes no no not-sent\nxai no no no owned-oauth-configured\nopenai-codex no no no Codewhale-owned ChatGPT sign-in\nabsent no no no missing";
    assert_eq!(auth_state(status, "configured"), Some((true, true)));
    assert_eq!(auth_state(status, "blocked"), Some((true, false)));
    assert_eq!(auth_state(status, "xai"), Some((false, true)));
    assert_eq!(auth_state(status, "openai-codex"), Some((false, true)));
    assert_eq!(auth_state(status, "absent"), Some((false, false)));
    assert_eq!(auth_state(status, "unknown"), None);
    let mut routes = Routes::default();
    routes.authenticated_fixture("first");
    assert!(routes.authenticated(""));
    assert!(!routes.authenticated("second"));
}
