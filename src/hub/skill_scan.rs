//! CodeWhale 0.10.5 omits this nested key from config list and refuses
//! config set. Edit only the global TOML setting used by the local service.
use super::*;
use toml_edit::{DocumentMut, Item, Table};

pub(crate) const KEY: &str = "skills.scan_codewhale_only";
const FIELD: &str = "scan_codewhale_only";
const ALIAS: &str = "scanCodewhaleOnly";

fn stored(doc: &DocumentMut) -> Result<(&'static str, Option<bool>), &'static str> {
    let Some(section) = doc.get("skills") else {
        return Ok((FIELD, None));
    };
    let table = section.as_table_like().ok_or("toml_failed")?;
    let (key, item) = match (table.get(FIELD), table.get(ALIAS)) {
        (None, None) => return Ok((FIELD, None)),
        (Some(item), None) => (FIELD, item),
        (None, Some(item)) => (ALIAS, item),
        _ => return Err("toml_failed"),
    };
    Ok((key, Some(item.as_bool().ok_or("toml_failed")?)))
}

pub(super) fn row(file: &Path) -> Option<V> {
    let (_, doc) = features::read_doc(file).ok()?;
    let (_, saved) = stored(&doc).ok()?;
    Some(serde_json::json!({
        "key":KEY,"type":"bool","file":file.to_str()?,
        "effective_value":saved.unwrap_or(false),"default":false,
        "source":if saved.is_some() {"config.toml"} else {"default"},
        "stored":saved,"modified":saved.is_some()
    }))
}

pub(super) fn save(
    file: &Path,
    expected: Option<bool>,
    next: Option<bool>,
) -> Result<(), &'static str> {
    let (old, mut doc) = features::read_doc(file).map_err(|_| "toml_failed")?;
    let (field, current) = stored(&doc)?;
    if current != expected {
        return Err("route_conflict");
    }
    if current == next {
        return Ok(());
    }
    if !doc.contains_key("skills") {
        doc["skills"] = Item::Table(Table::new());
    }
    let table = doc["skills"].as_table_like_mut().ok_or("toml_failed")?;
    if let Some(on) = next {
        let mut value = toml_edit::Value::from(on);
        if let Some(old) = table.get(field).and_then(Item::as_value) {
            *value.decor_mut() = old.decor().clone();
        }
        table.insert(field, Item::Value(value));
    } else {
        table.remove(field);
    }
    features::persist(file, old, doc).map_err(|_| "toml_failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn default_is_compatible_and_reset_preserves_other_skills() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        let initial = row(&file).unwrap();
        assert_eq!(initial["effective_value"], false);
        assert!(!file.exists());
        save(&file, None, Some(true)).unwrap();
        assert_eq!(row(&file).unwrap()["effective_value"], true);
        let before = "# keep\n[skills]\nscan_codewhale_only = true # enabled\nalways_load = ['daily']\n[skills.bundled]\ninstall = 'auto'\n";
        fs::write(&file, before).unwrap();
        save(&file, Some(true), Some(false)).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            before.replace("true", "false")
        );
        assert_eq!(save(&file, Some(true), None), Err("route_conflict"));
        save(&file, Some(false), None).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            before.replace("scan_codewhale_only = true # enabled\n", "")
        );
        assert_eq!(row(&file).unwrap()["modified"], false);
    }

    #[test]
    fn alias_inline_and_bad_values() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        fs::write(
            &file,
            "skills = { scanCodewhaleOnly = false, flat_workspace_root = true }\n",
        )
        .unwrap();
        save(&file, Some(false), Some(true)).unwrap();
        let value = fs::read_to_string(&file).unwrap();
        assert!(
            value.contains("scanCodewhaleOnly = true")
                && value.contains("flat_workspace_root = true")
        );
        for invalid in [
            "skills = 1",
            "[skills]\nscan_codewhale_only = 'false'",
            "[skills]\nscan_codewhale_only = false\nscanCodewhaleOnly = true",
            "[bad",
        ] {
            fs::write(&file, invalid).unwrap();
            assert!(row(&file).is_none());
            assert!(save(&file, None, Some(true)).is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), invalid);
        }
    }

    #[test]
    #[ignore = "requires scripts/test-questions.py --skill-scan and isolated CodeWhale"]
    fn native_skill_scan() {
        let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
        assert!(root.join("isolated-questions").is_file());
        let exe = PathBuf::from(std::env::var_os("PILOTDECK_CLI").unwrap());
        let state = root.join("state");
        let cwd = root.join("project");
        let file = state.join("config.toml");
        fs::create_dir_all(&state).unwrap();
        assert_eq!(routes::config_path(&exe).as_ref(), Some(&file));
        fs::write(&file, "# fixture\n[skills]\nflat_workspace_root = false\n").unwrap();
        let mut app = Deck::new();
        assert_eq!(
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .as_deref(),
            Some(root.as_os_str())
        );
        let shared = root.join(".agents/skills/shared-test");
        fs::create_dir_all(&shared).unwrap();
        fs::write(
            shared.join("SKILL.md"),
            "---\nname: shared-test\ndescription: Discovery probe.\n---\n\nFixture.\n",
        )
        .unwrap();
        fs::create_dir(root.join("pilot")).unwrap();
        app.file = Some(root.join("pilot"));
        app.data.cwd = cwd.clone();
        app.data.exe = exe.clone();
        app.data.lang = Lang::En;
        app.hub.show_config(&exe, &cwd);
        app.hub.query = KEY.to_owned();
        let mut skin = theme(false);
        skin.motion = 0.;
        let mut ctx = cpui::Context::new(skin);
        let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
        let wait = |app: &mut Deck, ctx: &mut cpui::Context, canvas: &mut cpui::Offscreen| {
            for _ in 0..600 {
                ctx.frame(canvas, app);
                if app.hub.loading.is_none() {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
            assert!(app.hub.loading.is_none() && app.hub.error.is_empty());
            for _ in 0..4 {
                ctx.frame(canvas, app);
            }
        };
        let has_shared = |app: &mut Deck| {
            for _ in 0..500 {
                app.manage_tick(cpui::Waker::new(|| {}));
                if !app.output_pending()
                    && let Some(api) = app.chat_api()
                {
                    let data = api.request("GET", "skills", &V::Null, Lang::En).unwrap();
                    return array(&data["skills"])
                        .iter()
                        .any(|row| row["name"] == "shared-test");
                }
                thread::sleep(Duration::from_millis(40));
            }
            panic!("service did not become ready");
        };
        assert!(has_shared(&mut app));
        wait(&mut app, &mut ctx, &mut canvas);
        for enabled in [true, false] {
            crate::tests::click_named(
                &mut ctx,
                &mut canvas,
                &mut app,
                preferences::describe(KEY, Lang::En).1,
            );
            crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "apply");
            assert!(matches!(app.hub.pending, Some(Change::SkillScan { .. })));
            ctx.input
                .push_shortcut(cpui::Shortcut::new(cpui::Key::Enter));
            wait(&mut app, &mut ctx, &mut canvas);
            assert_eq!(
                raw(&exe, &cwd, &["config", "get", KEY]).unwrap(),
                enabled.to_string()
            );
            assert_eq!(row(&file).unwrap()["effective_value"], enabled);
            assert!(app.output_pending());
            crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "output_restart");
            assert_eq!(has_shared(&mut app), !enabled);
            assert!(shared.join("SKILL.md").is_file());
            wait(&mut app, &mut ctx, &mut canvas);
            assert!(
                fs::read_to_string(&file)
                    .unwrap()
                    .contains("flat_workspace_root = false")
            );
        }
    }

    #[test]
    fn skill_scan_switch_is_searchable_and_confirmed() {
        use crate::tests::{click_control, click_named, preview};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (lang, suffix) in [(Lang::Zh, "zh"), (Lang::En, "en")] {
            let mut app = Deck::new();
            app.data.lang = lang;
            app.hub.page = "config";
            app.hub.tab = "configuration";
            app.hub.data = serde_json::json!({"effective":[row(&path).unwrap()]});
            app.hub.query = ".agents/skills".into();
            let mut t = theme(false);
            t.motion = 0.;
            let mut ctx = cpui::Context::new(t);
            let mut canvas = cpui::Offscreen::new(1180., 790., 1.).unwrap();
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut app);
            }
            click_named(
                &mut ctx,
                &mut canvas,
                &mut app,
                preferences::describe(KEY, lang).1,
            );
            ctx.input.pointer = None;
            for _ in 0..3 {
                ctx.frame(&mut canvas, &mut app);
            }
            preview(&canvas, &format!("skillscan{suffix}"));
            click_control(&mut ctx, &mut canvas, &mut app, "apply");
            assert!(matches!(
                app.hub.pending,
                Some(Change::SkillScan {
                    expected: None,
                    value: Some(true),
                    ..
                })
            ));
            assert!(!path.exists());
        }
    }
}
