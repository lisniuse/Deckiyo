use super::*;
use crate::tests::{click_control, preview};
use cpui::{Context, Offscreen};
use std::fs;

#[test]
fn agents_are_created_on_save_and_detect_racing_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(".codewhale/AGENTS.md");
    let mut doc = Agents::load(path.clone()).unwrap();
    assert!(doc.missing());
    doc.save().unwrap();
    assert!(!path.exists());
    doc.text = "My instructions".into();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "\u{feff}original\r\n").unwrap();
    assert_eq!(doc.save(), Err("instructions_conflict"));
    let mut doc = Agents::load(path.clone()).unwrap();
    assert_eq!(doc.text, "original\n");
    doc.text.push_str("示例\n");
    doc.save().unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "\u{feff}original\r\n示例\r\n"
    );
    fs::write(&path, "outside change").unwrap();
    doc.text.clear();
    assert_eq!(doc.save(), Err("instructions_conflict"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "outside change");
    assert!(doc.dirty());
}

#[test]
fn file_references_preserve_other_settings_and_detect_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("config.toml");
    let a = tmp.path().join("a.md");
    let b = tmp.path().join("中文 b.md");
    for path in [&a, &b] {
        fs::write(path, "sample").unwrap();
    }
    let original = "# comment\nmodel = 'demo'\n[other]\ninstructions = ['nested']\n";
    fs::write(&cfg, original).unwrap();
    let mut files = Files::load(cfg.clone()).unwrap();
    files.add(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(
        files.add(std::slice::from_ref(&b)),
        Err("instructions_duplicate")
    );
    assert_eq!(files.paths.len(), 2);
    files.paths.swap(0, 1);
    fs::write(&cfg, original.replace("demo", "new")).unwrap();
    files.save().unwrap();
    let text = fs::read_to_string(&cfg).unwrap();
    assert!(
        text.contains("# comment")
            && text.contains("model = 'new'")
            && text.contains("instructions = ['nested']")
    );
    let mut other = Files::load(cfg.clone()).unwrap();
    assert_eq!(other.paths, [b.to_str().unwrap(), a.to_str().unwrap()]);
    files.paths.clear();
    files.save().unwrap();
    assert!(a.exists() && b.exists());
    other.paths.remove(0);
    assert_eq!(other.save(), Err("instructions_conflict"));
    assert!(Files::load(cfg.clone()).unwrap().paths.is_empty());
    for invalid in [
        "instructions = 1",
        "instructions = ['file', 3]",
        "invalid toml",
    ] {
        fs::write(&cfg, invalid).unwrap();
        assert!(Files::load(cfg.clone()).is_err());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), invalid);
    }
}

#[test]
fn settings_edit_reload_and_read_only_reference() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("AGENTS.md");
    let cfg = tmp.path().join("config.toml");
    let mut app = Deck::new();
    app.data.lang = Lang::Zh;
    app.version = "0.10.5".into();
    app.data.cwd = "PilotDeck".into();
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
    ctx.frame(&mut canvas, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    ctx.frame(&mut canvas, &mut app);
    app.prefs.page = Page::Instructions;
    let form = &mut app.prefs.instructions;
    form.exe = app.data.exe.clone();
    form.agents = Some(Agents::load(path.clone()));
    form.files = Some(Files::load(cfg.clone()));
    let doc = form.agents.as_mut().unwrap().as_mut().unwrap();
    let sample = "# 通用工作习惯\n\n- 优先使用简体中文交流。\n- 修改代码后，运行与本次改动相关的测试。\n- 提交前检查工作区，保留已有修改。";
    doc.path = "~/.codewhale/AGENTS.md".into();
    for _ in 0..5 {
        ctx.frame(&mut canvas, &mut app);
    }
    crate::tests::click(&mut ctx, &mut canvas, &mut app, 520., 312.);
    ctx.input.text = sample.into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "instructionszh");
    app.prefs
        .instructions
        .agents
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .path = path.clone();
    click_control(&mut ctx, &mut canvas, &mut app, "save");
    assert_eq!(fs::read_to_string(&path).unwrap(), sample);
    click_control(&mut ctx, &mut canvas, &mut app, "instructions_files");
    assert!(app.prefs.instructions.tab == Tab::Files);
    let list = app
        .prefs
        .instructions
        .files
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap();
    list.path = "~/.codewhale/config.toml".into();
    list.paths = vec![
        "~/Documents/团队约定.md".into(),
        "~/Documents/review.md".into(),
    ];
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "instructionsfiles");
    app.prefs
        .instructions
        .files
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .path = cfg.clone();
    click_control(&mut ctx, &mut canvas, &mut app, "instructions_down");
    click_control(&mut ctx, &mut canvas, &mut app, "save");
    assert_eq!(
        Files::load(cfg.clone()).unwrap().paths[0],
        "~/Documents/review.md"
    );
    click_control(&mut ctx, &mut canvas, &mut app, "instructions_remove");
    assert!(app.prefs.instructions.dirty());
    click_control(&mut ctx, &mut canvas, &mut app, "instructions_base");
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut app);
    }
    preview(&canvas, "instructionsbase");
    assert!(app.prefs.instructions.tab == Tab::Base);
    assert!(
        BASE.contains("## Codewhale")
            && BASE.contains("## Language")
            && BASE.contains("## Output Formatting")
    );
    assert_eq!(Files::load(cfg).unwrap().paths.len(), 2);
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Escape));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    ctx.input.push_shortcut(Shortcut::command(','));
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut app);
    }
    assert!(app.prefs.instructions.dirty());
    app.prefs.page = Page::Instructions;
    app.data.lang = Lang::En;
    app.data.dark = true;
    let mut skin = crate::theme(true);
    skin.motion = 0.;
    let mut ctx = Context::new(skin);
    let mut small = Offscreen::new(740., 550., 1.).unwrap();
    ctx.frame(&mut small, &mut app);
    ctx.input.push_shortcut(Shortcut::command(','));
    ctx.frame(&mut small, &mut app);
    app.prefs.page = Page::Instructions;
    app.prefs.instructions.tab = Tab::Files;
    app.prefs
        .instructions
        .files
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .path = "~/.codewhale/config.toml".into();
    for _ in 0..4 {
        ctx.frame(&mut small, &mut app);
    }
    preview(&small, "instructionssmall");
    click_control(&mut ctx, &mut small, &mut app, "discard");
    click_control(&mut ctx, &mut small, &mut app, "cancel");
    assert!(app.prefs.instructions.dirty());
}

#[test]
#[ignore = "requires a local CodeWhale executable and an isolated profile"]
fn native_cli_reads_saved_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = std::env::var_os("PILOTDECK_INSTRUCTION_CLI").unwrap();
    let config = home.join("engine");
    fs::create_dir(&config).unwrap();
    let run = |args: &[&str]| {
        let output = engine::command(std::path::Path::new(&exe))
            .current_dir(home)
            .env("HOME", home)
            .env("USERPROFILE", home)
            .env("CODEWHALE_HOME", &config)
            .env("LOCALAPPDATA", home)
            .env("APPDATA", home)
            .env_remove("CODEWHALE_CONFIG")
            .env_remove("DEEPSEEK_API_KEY")
            .args(["--no-project-config", "config"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let cfg = PathBuf::from(run(&["path"]));
    assert_eq!(cfg, config.join("config.toml"));
    let mut files = Files::load(cfg.clone()).unwrap();
    let a = home.join("guidelines.md");
    let b = home.join("开发 约定.md");
    fs::write(&a, "Example one").unwrap();
    fs::write(&b, "Example two").unwrap();
    files.add(&[a, b]).unwrap();
    files.paths.swap(0, 1);
    files.save().unwrap();
    // CLI "get" returns a TOML value, including literal Windows paths.
    let actual = run(&["get", "instructions"])
        .parse::<toml_edit::Value>()
        .unwrap();
    assert_eq!(
        actual
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>(),
        files.paths
    );
    files.paths.clear();
    files.save().unwrap();
    assert_eq!(run(&["get", "instructions"]), "[]");
}
