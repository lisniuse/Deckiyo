use super::*;
use crate::tests::{click, drag, preview};
use cpui::{Context, Offscreen};
fn fixture(root: &std::path::Path, l: Lang) -> Deck {
    let mut a = Deck::new();
    a.file = Some(root.to_owned());
    a.version = "0.10.5".into();
    a.data.lang = l;
    a.data.cwd = "Atlas".into();
    let zh = l == Lang::Zh;
    for (n, agent) in [Agent::CodeWhale, Agent::Codex].into_iter().enumerate() {
        let (title, prompt, answer, model) = match (n, zh) {
            (0, true) => (
                "修复搜索结果错乱",
                "搜索为什么偶尔退回上一次的结果？",
                "## 旧请求覆盖了新结果\n\n在发起请求时记录序号，只有最后一次请求可以更新列表。\n\n~~~ts\nconst id = ++latest;\nconst items = await search(query);\nif (id === latest) update(items);\n~~~\n\n已覆盖两次请求逆序返回的场景。",
                "deepseek-flash",
            ),
            (0, false) => (
                "Fix stale search results",
                "Why does search show an older result?",
                "## A stale response wins\n\nAllow only the latest request to update the list.\n\n~~~ts\nconst id = ++latest;\nconst items = await search(query);\nif (id === latest) update(items);\n~~~",
                "deepseek-flash",
            ),
            (_, true) => (
                "审查搜索逻辑",
                "帮我审查上次的修改，还要注意哪些边界？",
                "## 建议补充两项测试\n\n1. 清空输入框时，旧请求不能重新填入搜索结果。\n2. 离开页面后，未完成的请求应取消。\n\n**建议**　将序号校验也用于错误和加载状态。",
                "gpt-5.4",
            ),
            (_, false) => (
                "Review search changes",
                "What edge cases should we test?",
                "## Two cases to cover\n\n1. Clear the input while a request is running.\n2. Close the page before the response arrives.\n\n**Recommendation** Check errors and loading states too.",
                "gpt-5.4",
            ),
        };
        a.data.chats.push(state::Chat {
            agent,
            local_pin: false,
            live: Default::default(),
            stamp: n as u64,
            provider: String::new(),
            external: false,
            title: title.into(),
            session: Some(format!("session-{n}")),
            cwd: a.data.cwd.clone(),
            turns: vec![state::Turn {
                prompt: prompt.into(),
                answer: answer.into(),
                model: model.into(),
                ..Default::default()
            }],
        });
    }
    a
}
#[test]
fn split_can_swap_independent_drafts_and_restore_the_saved_pair() {
    let tmp = tempfile::tempdir().unwrap();
    for (lang, tag, w, h, stacked) in [
        (Lang::Zh, "split-zh", 1370., 800., false),
        (Lang::En, "split-en", 1320., 810., false),
        (Lang::Zh, "split-stack", 1070., 886., true),
        (Lang::En, "split-small", 740., 550., false),
    ] {
        let mut a = fixture(tmp.path(), lang);
        a.switch(Some(0));
        a.draft = if lang == Lang::Zh {
            "再检查一下加载状态。"
        } else {
            "Check loading states too."
        }
        .into();
        let original = a.draft.clone();
        a.data.chats[1].live.draft = if lang == Lang::Zh {
            "补上这两个测试。"
        } else {
            "Add tests for both."
        }
        .into();
        let other = a.data.chats[1].live.draft.clone();
        a.split_with(1, stacked);
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(w, h, 1.).unwrap();
        for _ in 0..8 {
            ctx.frame(&mut canvas, &mut a);
        }
        preview(&canvas, tag);
        click(&mut ctx, &mut canvas, &mut a, w - 170., h - 54.);
        assert_eq!(a.selected, Some(1), "{tag}");
        assert_eq!(a.other_chat(), Some(0));
        assert_eq!(a.draft, other);
        assert_eq!(a.data.chats[0].live.draft, original);
        a.panes.ratio = 0.58;
        a.save_layout();
        let mut b = fixture(tmp.path(), lang);
        b.read_layout(tmp.path());
        for _ in 0..5 {
            ctx.frame(&mut canvas, &mut b);
        }
        assert_eq!(b.selected, Some(1));
        assert_eq!(b.other_chat(), Some(0));
        assert_eq!(b.panes.stacked, stacked);
        assert!(b.panes.second);
        assert!((b.panes.ratio - 0.58).abs() < 0.001);
        a.close_current();
        assert!(!a.panes.open());
        assert_eq!(a.selected, Some(0));
        assert_eq!(a.draft, original);
        ctx.input.push_shortcut(Shortcut::command('t').shift());
        ctx.frame(&mut canvas, &mut a);
        assert_eq!(a.selected, Some(1));
        assert_eq!(a.draft, other);
    }
}
#[test]
fn split_draft_follows_its_own_agent_and_no_grants_are_transferred() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = fixture(tmp.path(), Lang::En);
    a.switch(Some(0));
    a.draft = "primary".to_string();
    a.mode_override = Some(Mode::Yolo);
    a.split_with(0, false);
    assert!(a.selected.is_none());
    a.select_agent(Agent::Codex);
    a.draft = "other".into();
    a.swap_panes();
    assert_eq!(a.selected, Some(0));
    assert_eq!(a.draft, "primary");
    assert!(a.mode_override.is_none());
    a.swap_panes();
    assert!(a.selected.is_none());
    assert_eq!(a.agent(), Agent::Codex);
    assert_eq!(a.draft, "other");
    a.close_current();
    assert_eq!(a.selected, Some(0));
    assert_eq!(a.draft, "primary");
}

#[test]
fn split_routes_input_and_attachments_to_the_active_job_only() {
    let tmp = tempfile::tempdir().unwrap();
    let mut a = fixture(tmp.path(), Lang::En);
    a.switch(Some(0));
    let mut senders = vec![];
    let mut receivers = vec![];
    for c in &mut a.data.chats {
        let (mut job, tx, _) = crate::engine::Job::simulated();
        let (out, rx) = std::sync::mpsc::channel();
        job.replies = out;
        c.live.run = Some(state::RunningTurn::new(job, None));
        senders.push(tx);
        receivers.push(rx);
    }
    a.split_with(1, false);
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1140., 750., 1.).unwrap();
    let path = tmp.path().join("local-note.txt");
    std::fs::write(&path, "note").unwrap();
    a.attach_paths(vec![path]);
    for _ in 0..6 {
        ctx.frame(&mut canvas, &mut a);
    }
    click(&mut ctx, &mut canvas, &mut a, 920., 660.);
    assert_eq!(a.selected, Some(1));
    assert_eq!(a.data.chats[0].live.files.len(), 1);
    assert!(a.files.is_empty());
    ctx.input.text = "review my changes".into();
    ctx.frame(&mut canvas, &mut a);
    assert_eq!(a.draft, "review my changes");
    ctx.input.push_shortcut(Shortcut::new(cpui::Key::Enter));
    ctx.frame(&mut canvas, &mut a);
    assert_eq!(a.data.chats[1].live.flow.queue.len(), 1);
    assert!(a.data.chats[0].live.flow.queue.is_empty());
    assert!(
        a.data
            .chats
            .iter()
            .all(|c| !c.live.run.as_ref().unwrap().job.stopping())
    );
    assert!(receivers.iter().all(|r| r.try_recv().is_err()));
}

#[test]
fn drag_dividers_and_restore_resized_layout() {
    let tmp = tempfile::tempdir().unwrap();
    for stacked in [false, true] {
        let mut a = fixture(tmp.path(), Lang::Zh);
        a.switch(Some(0));
        a.split_with(1, stacked);
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1440., 928., 1.).unwrap();
        for _ in 0..6 {
            ctx.frame(&mut canvas, &mut a);
        }
        let rect = ctx
            .accessibility()
            .nodes
            .into_iter()
            .filter(|(_, node)| node.role() == cpui::accesskit::Role::Splitter)
            .filter_map(|(_, node)| node.bounds())
            .find(|r| r.x0 > 275. || r.y0 > 250.)
            .expect("conversation divider");
        let point = (
            ((rect.x0 + rect.x1) / 2.) as f32,
            ((rect.y0 + rect.y1) / 2.) as f32,
        );
        let dest = if stacked {
            (point.0, point.1 + 78.)
        } else {
            (point.0 + 96., point.1)
        };
        drag(&mut ctx, &mut canvas, &mut a, point, dest);
        assert!(
            a.panes.ratio > 0.56 && a.panes.ratio < 0.61,
            "ratio {}",
            a.panes.ratio
        );
        assert_eq!(a.selected, Some(0));
        a.save_layout();
        let mut b = fixture(tmp.path(), Lang::Zh);
        b.read_layout(tmp.path());
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut b);
        }
        assert!(b.panes.open());
        assert_eq!(b.panes.stacked, stacked);
        assert!((a.panes.ratio - b.panes.ratio).abs() < 0.001);
    }
}

#[test]
fn keys_cycle_matches_without_sending_draft() {
    use cpui::Key;
    use cpui::{Context, Offscreen, Shortcut};
    let tmp = tempfile::tempdir().unwrap();
    let mut deck = fixture(tmp.path(), Lang::En);
    deck.switch(Some(0));
    deck.split_with(1, false);
    deck.draft = "stay in composer".into();
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1150., 750., 1.).unwrap();
    deck.data.chats[0].turns[0].prompt = "alpha alpha alpha".into();
    for _ in 0..4 {
        ctx.frame(&mut canvas, &mut deck);
    }
    ctx.input.push_shortcut(Shortcut::command('f'));
    ctx.frame(&mut canvas, &mut deck);
    ctx.input.text = "alpha".into();
    for _ in 0..3 {
        ctx.frame(&mut canvas, &mut deck);
    }
    assert_eq!(deck.data.chats[0].live.find.position().1, 3);
    let enter = Shortcut::new(Key::Enter);
    for (key, index) in [
        (enter, 1),
        (enter.shift(), 0),
        (enter.shift(), 2),
        (enter, 0),
    ] {
        ctx.input.push_shortcut(key);
        ctx.frame(&mut canvas, &mut deck);
        assert_eq!(deck.data.chats[0].live.find.position().0, index);
        assert_eq!(deck.draft, "stay in composer");
        assert!(!deck.any_running());
    }
}

#[test]
fn restart_restores_split_with_an_unsent_draft_on_either_side() {
    for focus_draft in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("sample");
        std::fs::create_dir(&folder).unwrap();
        let make = || {
            let mut d = fixture(tmp.path(), Lang::En);
            d.data.cwd = folder.clone();
            for c in &mut d.data.chats {
                c.cwd = folder.clone();
            }
            d
        };
        let mut a = make();
        a.load_drafts();
        a.switch(Some(0));
        a.draft = "existing chat draft".into();
        a.data.model = "my-selected-model".into();
        a.split_with(0, false);
        a.select_agent(Agent::Codex);
        a.draft = "new chat draft".into();
        a.data.model = "alternative-model".into();
        a.effort = Some(crate::effort::Effort::High);
        a.mode_override = Some(Mode::Yolo);
        a.swap_panes();
        assert_eq!(a.data.model, "my-selected-model");
        assert!(a.mode_override.is_none());
        assert_eq!(a.draft, "existing chat draft");
        a.swap_panes();
        assert_eq!(a.data.model, "alternative-model");
        assert_eq!(a.effort, Some(crate::effort::Effort::High));
        assert!(a.mode_override.is_none());
        if !focus_draft {
            a.swap_panes();
        }
        a.save_layout();
        a.flush_drafts();
        let layout = std::fs::read_to_string(tmp.path().join("window.json")).unwrap();
        assert!(!layout.contains("chat draft") && !layout.contains("alternative-model"));
        let mut b = make();
        b.data.agents.default = Agent::Codex;
        b.read_layout(tmp.path());
        b.load_drafts();
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1350., 780., 1.).unwrap();
        for _ in 0..6 {
            ctx.frame(&mut canvas, &mut b);
        }
        assert!(b.panes.open());
        assert_eq!(b.panes.second, focus_draft);
        if !focus_draft {
            b.swap_panes();
        }
        assert_eq!(b.selected, None);
        assert_eq!(b.agent(), Agent::Codex);
        assert_eq!(b.draft, "new chat draft");
        assert!(b.mode_override.is_none());
        b.swap_panes();
        assert_eq!(b.selected, Some(0));
        assert_eq!(b.draft, "existing chat draft");
        assert_eq!(b.agent(), Agent::CodeWhale);
    }
}

#[test]
fn scrolling_and_closing_the_other_pane_does_not_change_the_active_conversation() {
    use cpui::accesskit::Role;
    let tmp = tempfile::tempdir().unwrap();
    let mut a = fixture(tmp.path(), Lang::En);
    for c in &mut a.data.chats {
        let t = &mut c.turns[0];
        t.answer = "Content in the other pane.\n\n".repeat(125);
    }
    a.switch(Some(0));
    a.split_with(1, false);
    a.draft = "left".into();
    a.mode_override = Some(Mode::Chat);
    let mut theme = crate::theme(false);
    theme.motion = 0.;
    let mut ctx = Context::new(theme);
    let mut canvas = Offscreen::new(1370., 810., 1.).unwrap();
    let geometry = |ctx: &Context, label: &str| {
        ctx.accessibility()
            .nodes
            .into_iter()
            .filter(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
            .filter_map(|(_, n)| n.bounds())
            .map(|r| (((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32))
            .collect::<Vec<_>>()
    };
    let draw = |ctx: &mut Context, canvas: &mut Offscreen, app: &mut Deck| {
        for _ in 0..6 {
            ctx.frame(canvas, app);
        }
    };
    draw(&mut ctx, &mut canvas, &mut a);
    let jump = a.data.lang.t("jump_latest");
    assert!(geometry(&ctx, jump).is_empty());
    ctx.input.pointer = Some((1030., 350.));
    ctx.input.scroll = -470.;
    draw(&mut ctx, &mut canvas, &mut a);
    let positions = geometry(&ctx, jump);
    assert_eq!(positions.len(), 1);
    let (x, y) = positions[0];
    assert!(x > 865. && y > 400., "{positions:?}");
    assert_eq!(a.selected, Some(0));
    assert_eq!(a.draft, "left");
    click(&mut ctx, &mut canvas, &mut a, x, y);
    draw(&mut ctx, &mut canvas, &mut a);
    assert!(geometry(&ctx, jump).is_empty());
    assert_eq!(a.selected, Some(0));
    let (x, y) = geometry(&ctx, a.data.lang.t("pane_close"))
        .into_iter()
        .find(|(x, _)| *x > 1100.)
        .unwrap();
    click(&mut ctx, &mut canvas, &mut a, x, y);
    assert!(!a.panes.open());
    assert_eq!(a.selected, Some(0));
    assert_eq!(a.draft, "left");
    assert_eq!(a.mode_override, Some(Mode::Chat));
}
