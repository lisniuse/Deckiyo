//! Synthetic Pi session rendered through the real history parser, composer and settings.
use super::*;
use crate::tests::{click_control, click_named, preview};
use cpui::{Context, Offscreen, Shortcut};

#[test]
fn pi_readme_previews() {
    if env::var_os("PILOTDECK_PREVIEWS").is_none() {
        return;
    }
    for (lang, tag) in [(Lang::En, "en"), (Lang::Zh, "zh")] {
        let label = |en: &str, cn: &str| {
            if lang == Lang::Zh {
                cn.to_owned()
            } else {
                en.to_owned()
            }
        };
        let demo = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        let a = Agent::Pi;
        let model = "studio/coder";
        app.file = Some(demo.path().into());
        app.data.lang = lang;
        app.data.dark = true;
        app.data.night_theme = "ink".into();
        app.data.cwd = "Atlas".into();
        app.data.agents.default = a;
        app.data.agents.import.insert(a);
        app.data.agents.models.insert(a, model.into());
        let path = demo.path().join("pi.exe");
        std::fs::write(&path, []).unwrap();
        app.agents.detected.insert(a, path.clone());
        let file = demo.path().join("sample_search.jsonl");
        let prompt = label(
            "Why does search sometimes show results for my previous query?",
            "为什么快速输入时，搜索结果偶尔会退回到上一次的关键词？",
        );
        let title = label("Fix stale search results", "修复搜索结果错乱");
        let intro = label(
            "## The last response wins\n\nBoth requests update the same list. If the slower request finishes last, it overwrites the latest results. Check the request ID before updating the list.",
            "## 旧请求覆盖了新结果\n\n两次请求都会更新同一份列表。先发出的请求如果更晚返回，就会覆盖新结果。给每次搜索分配一个序号，只让最新请求更新列表。",
        );
        let check = label(
            "**Regression test** · Type `map`, then `maps`. Return the `maps` response first. The list should still show `maps` after the slower response arrives.",
            "**回归测试**　依次输入 `地图` 和 `地图集`，让 `地图集` 的请求先返回。等 `地图` 的请求结束后，列表仍应显示 `地图集` 的结果。",
        );
        let answer = format!(
            "{intro}\n\n~~~ts\nlet latest = 0;\n\nasync function search(query: string) {{\n  const id = ++latest;\n  const results = await fetchResults(query);\n  if (id === latest) setResults(results);\n}}\n~~~\n\n{check}"
        );
        let original =
            "async function search(query: string) {\n  setResults(await fetchResults(query));\n}";
        let entries = [
            json!({"type":"session", "version":3, "id":"search", "cwd":demo.path()}),
            json!({
                "type":"message", "id":"a", "parentId":null,
                "message":{"role":"user", "content":prompt}
            }),
            json!({
                "type":"message", "id":"b", "parentId":"a",
                "message":{"role":"assistant", "content":[{
                    "type":"toolCall", "id":"read-1", "name":"read",
                    "arguments":{"path":"src/search.ts"}
                }]}
            }),
            json!({
                "type":"message", "id":"c", "parentId":"b",
                "message":{
                    "role":"toolResult", "toolCallId":"read-1", "durationMs":18,
                    "content":[{"type":"text","text":original}]
                }
            }),
            json!({
                "type":"message", "id":"d", "parentId":"c",
                "message":{
                    "role":"assistant", "provider":"studio", "model":"coder",
                    "content":[{"type":"text","text":answer}], "stopReason":"stop"
                }
            }),
            json!({"type":"session_info", "id":"e", "parentId":"d", "name":title}),
        ];
        std::fs::write(
            &file,
            entries
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let mut chat = history::parse(a, "search", &file, &file.metadata().unwrap(), true).unwrap();
        chat.cwd = app.data.cwd.clone();
        chat.session = Some(a.session_key(&chat.cwd, "search"));
        chat.turns[0].duration_ms = Some(8400);
        chat.turns[0].activity.process_open = false;
        app.data.chats.push(chat);
        for (index, (project, en, cn)) in [
            ("Atlas", "Map shortcuts", "整理地图快捷键"),
            ("Atlas", "Cache map tiles", "缓存地图瓦片"),
            (
                "Fieldnotes",
                "Export notes to Markdown",
                "导出 Markdown 笔记",
            ),
            ("Fieldnotes", "Offline sync tests", "离线同步测试"),
            ("Compass", "Route preview", "路线预览"),
        ]
        .iter()
        .enumerate()
        {
            let example = json!({
                "agent":a,
                "title":label(en,cn),
                "cwd":project,
                "session":a.session_key(Path::new(project),&index.to_string()),
                "turns":[]
            });
            app.data
                .chats
                .push(serde_json::from_value(example).unwrap());
        }
        app.data
            .pinned_sessions
            .insert(app.data.chats[1].session.clone().unwrap());
        app.data.closed_folders.extend(
            ["Fieldnotes", "Compass"].map(|name| crate::history::identity(Path::new(name))),
        );
        app.selected = Some(0);
        // Seed the picker without launching a CLI or sending a prompt.
        app.agents.picker.query = Some(Query {
            agent: a,
            path,
            cwd: app.data.cwd.clone(),
            model: model.into(),
            configured: vec![model.into()],
            ..Default::default()
        });
        app.agents.picker.catalog = Some(Catalog {
            models: [
                "studio/coder",
                "studio/coder-fast",
                "studio/reasoner",
                "local/atlas",
            ]
            .map(String::from)
            .into(),
            selected: model.into(),
            levels: vec![
                Effort::Off,
                Effort::Minimal,
                Effort::Low,
                Effort::Medium,
                Effort::High,
            ],
            current: Some(Effort::Medium),
            ..Default::default()
        });
        let mut theme = crate::chrome::chosen(&app.data, true).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1200., 840., 1.).unwrap();
        let render = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck, name: &str| {
            ctx.input.pointer = None;
            for _ in 0..5 {
                ctx.frame(canvas, app);
            }
            assert!(app.agents.picker.pending.is_none());
            preview(canvas, &format!("pi-guide-{name}-{tag}"));
        };
        render(&mut ctx, &mut canvas, &mut app, "chat");
        // Leave room above the composer to show both levels of the model menu.
        let mut canvas = Offscreen::new(1200., 1120., 1.).unwrap();
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_named(
            &mut ctx,
            &mut canvas,
            &mut app,
            &format!("{model}  {}", Effort::Medium.label(lang)),
        );
        render(&mut ctx, &mut canvas, &mut app, "effort");
        click_named(&mut ctx, &mut canvas, &mut app, model);
        render(&mut ctx, &mut canvas, &mut app, "model");
        app.data.dark = false;
        let mut theme = crate::chrome::chosen(&app.data, false).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 840., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        ctx.input.push_shortcut(Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "agents");
        assert_eq!(app.prefs.backend, a);
        render(&mut ctx, &mut canvas, &mut app, "settings");
        click_control(&mut ctx, &mut canvas, &mut app, "manage");
        click_control(&mut ctx, &mut canvas, &mut app, "route_test");
        render(&mut ctx, &mut canvas, &mut app, "presets");
        assert!(!app.any_running());
    }
}
