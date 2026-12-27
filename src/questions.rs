//! Transient per-turn forms. Never serialize answers into PilotDeck history.
use crate::manage::assistant::Review;
use crate::{I, Lang, Ui, engine::Job, hit};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Choice {
    label: String,
    #[serde(default)]
    description: String,
    #[serde(skip)]
    selected: bool,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct Question {
    id: String,
    #[serde(default)]
    header: String,
    question: String,
    detail: Option<String>,
    #[serde(default)]
    options: Vec<Choice>,
    #[serde(default)]
    allow_free_text: bool,
    #[serde(default)]
    multi_select: bool,
    #[serde(skip)]
    custom: String,
    #[serde(skip)]
    skipped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    pub id: String,
    questions: Vec<Question>,
    review: Option<Box<Review>>,
    secret: LocalKey,
    page: usize,
    pub sending: bool,
    pub failed: bool,
}
#[derive(Clone, Default, PartialEq)]
struct LocalKey(String);
impl std::fmt::Debug for LocalKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[local]")
    }
}
pub enum Reply {
    Steer(String),
    StopChild(u64),
    Answers {
        id: String,
        body: Value,
    },
    Decision {
        id: String,
        approved: bool,
        key: String,
    },
}
impl Reply {
    pub fn id(&self) -> &str {
        match self {
            Self::Steer(_) | Self::StopChild(_) => "",
            Self::Answers { id, .. } | Self::Decision { id, .. } => id,
        }
    }
}
impl Question {
    fn choose(&mut self, i: usize) {
        self.skipped = false;
        if !self.multi_select {
            self.custom.clear();
            for option in &mut self.options {
                option.selected = false;
            }
        }
        self.options[i].selected = !self.options[i].selected;
    }
    fn answered(&self) -> bool {
        self.skipped || !self.custom.trim().is_empty() || self.options.iter().any(|o| o.selected)
    }
    fn answers(&self, out: &mut Vec<Value>) {
        if self.skipped {
            out.push(json!({"id":self.id,"kind":"skipped","label":"","value":""}));
            return;
        }
        for o in &self.options {
            if o.selected {
                out.push(json!({"id":self.id,"kind":"choice","label":o.label,"value":o.label}));
            }
        }
        if !self.custom.trim().is_empty() {
            out.push(json!({"id":self.id,"kind":"custom","label":"","value":self.custom.trim()}));
        }
    }
    fn draw(&mut self, ui: &mut Ui<'_>, l: Lang, locked: bool) {
        let t = ui.theme();
        ui.text(&self.question)
            .font_semibold()
            .text_size(16)
            .w_fill()
            .selectable();
        if let Some(detail) = &self.detail
            && !detail.trim().is_empty()
        {
            ui.text(detail).w_fill().text_size(13).selectable();
        }
        let mut pick = None;
        for (i, o) in self.options.iter().enumerate() {
            let on = o.selected && !self.skipped;
            let row = ui
                .row()
                .w_fill()
                .gap(11)
                .px(12)
                .py(9)
                .rounded(10)
                .border(1, if on { t.ring } else { t.border })
                .bg(if on {
                    t.surface.mix(t.ring, 0.085)
                } else {
                    t.surface
                })
                .hover(|s| s.bg(t.surface.mix(t.ring, 0.065)))
                .children_with_response(|ui| {
                    ui.column()
                        .size(21, 21)
                        .items_center()
                        .justify_center()
                        .rounded(if self.multi_select { 5 } else { 11 })
                        .bg(if on {
                            t.ring
                        } else {
                            crate::chrome::panel_fill(t)
                        })
                        .children(|ui| {
                            if on {
                                ui.icon(I::Check).size(14).text_color(t.surface);
                            } else {
                                ui.text((i + 1).to_string()).text_size(12).muted();
                            }
                        });
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(&o.label).w_fill().font_medium().text_size(14);
                        if !o.description.is_empty() {
                            ui.text(&o.description).w_fill().muted().text_size(13);
                        }
                    });
                })
                .1;
            if !locked && hit(ui, row) {
                pick = Some(i);
            }
        }
        if let Some(i) = pick {
            self.choose(i);
        }
        if self.allow_free_text {
            let hint = l.t(if self.options.is_empty() {
                "ask_type"
            } else {
                "ask_other"
            });
            let changed = ui
                .textarea(&mut self.custom)
                .multiline(1)
                .max_rows(4)
                .placeholder(hint)
                .aria_label(hint)
                .disabled(locked)
                .w_fill()
                .response()
                .changed();
            if changed && !self.custom.trim().is_empty() {
                self.skipped = false;
                if !self.multi_select {
                    for o in &mut self.options {
                        o.selected = false;
                    }
                }
            }
        }
    }
}

impl Form {
    pub fn review(id: &str, r: &Review) -> Self {
        Self {
            id: format!("review/{id}"),
            questions: vec![],
            review: Some(Box::new(r.clone())),
            secret: LocalKey::default(),
            page: 0,
            sending: false,
            failed: false,
        }
    }
    pub(crate) fn approval(&self) -> bool {
        self.review.is_some() || self.questions.iter().any(|q| q.id == "permission")
    }
    pub fn status(&self, l: Lang) -> &'static str {
        l.t(if self.review.is_some() {
            "review_title"
        } else if self.approval() {
            "task_waiting"
        } else {
            "ask_waiting"
        })
    }
    pub fn matches(&self, other: &Self) -> bool {
        self.id == other.id && self.review == other.review
    }
    pub fn parse(v: &Value) -> Option<Self> {
        let id = v["id"].as_str()?.to_owned();
        crate::manage::segment(&id).ok()?;
        let mut questions: Vec<Question> =
            serde_json::from_value(v["request"]["questions"].clone()).ok()?;
        if !(1..=10).contains(&questions.len()) {
            return None;
        }
        let mut ids = std::collections::HashSet::new();
        for q in &mut questions {
            if q.id.trim().is_empty()
                || !ids.insert(q.id.clone())
                || q.question.trim().is_empty()
                || (q.options.is_empty() && !q.allow_free_text)
            {
                return None;
            }
            // Native model questions accept custom answers. Typed client
            // requests (e.g. a plan review) can explicitly disallow them.
            q.allow_free_text |= v["request"]["require_typed_answers"] != true;
        }
        Some(Self {
            id,
            questions,
            review: None,
            secret: LocalKey::default(),
            page: 0,
            sending: false,
            failed: false,
        })
    }
    fn submit(&mut self, job: &Job) {
        if self.sending || job.stopping() {
            return;
        }
        if let Some(page) = self.questions.iter().position(|q| !q.answered()) {
            self.page = page;
            return;
        }
        let mut answers = vec![];
        for q in &self.questions {
            q.answers(&mut answers);
        }
        self.sending = job
            .replies
            .send(Reply::Answers {
                id: self.id.clone(),
                body: json!({"answers":answers}),
            })
            .is_ok();
        self.failed = !self.sending;
    }
    pub fn draw(&mut self, ui: &mut Ui<'_>, job: &Job, l: Lang, w: f32, h: f32) {
        let t = ui.theme();
        if let Some(review) = self.review.as_ref() {
            let locked = self.sending || job.stopping();
            let mut decision = None;
            ui.column()
                .w(w)
                .p(15)
                .gap(11)
                .rounded(17)
                .border(1, t.border_strong)
                .bg(t.surface)
                .children(|ui| {
                    ui.row().gap(8).w_fill().children(|ui| {
                        ui.icon(I::ShieldCheck).text_color(t.ring).size(18);
                        ui.text(l.t(review.page)).text_color(t.ring).font_medium();
                        ui.text("·").muted();
                        ui.text(l.t(review.verb)).font_semibold();
                    });
                    ui.key(&self.id, |ui| {
                        ui.scroll()
                            .w_fill()
                            .max_h((h * 0.43).clamp(65., 360.).min((h - 125.).max(60.)))
                            .pr(6)
                            .gap(9)
                            .children(|ui| {
                                for (label, value) in &review.fields {
                                    ui.row().w_fill().gap(9).children(|ui| {
                                        ui.text(l.t(label)).muted().w(105).text_size(13);
                                        ui.text(value).w_fill().selectable().text_size(13);
                                    });
                                }
                                ui.text(l.t(review.warning))
                                    .w_fill()
                                    .text_size(12)
                                    .text_color(t.warning);
                                if review.key {
                                    ui.text_input(&mut self.secret.0)
                                        .password()
                                        .disabled(locked)
                                        .w_fill()
                                        .aria_label(l.t("review_key"))
                                        .placeholder(l.t("review_key"));
                                }
                            });
                    });
                    ui.row().gap(7).w_fill().children(|ui| {
                        if ui
                            .button(l.t("stop"))
                            .icon(I::Stop)
                            .icon_only()
                            .ghost()
                            .tooltip(l.t("stop"))
                            .clicked()
                        {
                            job.cancel();
                        }
                        ui.spacer();
                        if locked {
                            ui.spinner().size(15);
                        }
                        if ui
                            .button(l.t("review_reject"))
                            .ghost()
                            .disabled(locked)
                            .clicked()
                        {
                            decision = Some(false);
                        }
                        let confirm = ui.button(l.t("review_apply")).disabled(locked);
                        if (if matches!(review.verb, "delete_now" | "route_remove") {
                            confirm.danger()
                        } else {
                            confirm.primary()
                        })
                        .clicked()
                        {
                            decision = Some(true);
                        }
                    });
                });
            if let Some(approved) = decision
                && !job.stopping()
            {
                let key = std::mem::take(&mut self.secret.0);
                self.sending = job
                    .replies
                    .send(Reply::Decision {
                        id: self.id.clone(),
                        approved,
                        key: if approved { key } else { String::new() },
                    })
                    .is_ok();
            }
            return;
        }
        let n = self.questions.len();
        let page = self.page;
        let last = page + 1 == n;
        let locked = self.sending || job.stopping();
        ui.column()
            .w(w)
            .p(14)
            .gap(10)
            .rounded(17)
            .bg(t.surface)
            .border(1, t.border_strong)
            .shadow(16, 5, t.shadow.alpha(0.07))
            .children(|ui| {
                let q = &mut self.questions[page];
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.icon(I::MessageCircle).size(17).text_color(t.ring);
                    ui.text(if q.header.is_empty() {
                        l.t("ask_waiting")
                    } else {
                        &q.header
                    })
                    .text_color(t.ring)
                    .font_semibold()
                    .text_size(13)
                    .w_fill()
                    .truncate();
                    if q.allow_free_text || q.question.chars().count() > 90 || q.detail.is_some() {
                        let r = ui
                            .button(l.t("ask_read"))
                            .small()
                            .ghost()
                            .icon(I::Info)
                            .tooltip(l.t("ask_read_tip"))
                            .response();
                        ui.popover(&r)
                            .side(cpui::Side::Top)
                            .w(w.clamp(250., 540.))
                            .children(|ui| {
                                ui.scroll()
                                    .w_fill()
                                    .max_h((h * 0.42).clamp(140., 360.))
                                    .gap(10)
                                    .pr(6)
                                    .children(|ui| {
                                        ui.text(&q.question).w_fill().font_semibold().selectable();
                                        if let Some(detail) = &q.detail {
                                            ui.text(detail).w_fill().selectable();
                                        }
                                        for item in &q.options {
                                            ui.text(format!(
                                                "{}  {}",
                                                item.label, item.description
                                            ))
                                            .text_size(13)
                                            .w_fill()
                                            .muted()
                                            .selectable();
                                        }
                                    });
                            });
                    }
                    if q.multi_select {
                        ui.text(l.t("ask_multi")).muted().text_size(12);
                    }
                    if n > 1 {
                        ui.text(format!("{} / {n}", page + 1)).text_size(13).muted();
                    }
                });
                ui.key((&self.id, page), |ui| {
                    ui.scroll()
                        .w_fill()
                        .max_h((h * 0.45).clamp(65., 410.).min((h - 125.).max(60.)))
                        .pr(6)
                        .gap(8)
                        .children(|ui| q.draw(ui, l, locked));
                });
                if self.failed {
                    ui.text(l.t("ask_failed"))
                        .text_color(t.danger)
                        .w_fill()
                        .text_size(12);
                }
                ui.row().gap(6).w_fill().children(|ui| {
                    if ui
                        .button(l.t("stop"))
                        .icon(I::Stop)
                        .icon_only()
                        .ghost()
                        .tooltip(l.t("stop"))
                        .clicked()
                    {
                        job.cancel();
                    }
                    if ui
                        .button(l.t("ask_skip"))
                        .ghost()
                        .disabled(locked)
                        .clicked()
                    {
                        self.questions[page].skipped = true;
                        if last {
                            self.submit(job);
                        } else {
                            self.page += 1;
                        }
                        return;
                    }
                    ui.spacer();
                    if locked {
                        ui.spinner().size(15);
                    }
                    if page > 0
                        && ui
                            .button(l.t("ask_previous"))
                            .ghost()
                            .disabled(locked)
                            .clicked()
                    {
                        self.page -= 1;
                    }
                    if ui
                        .button(l.t(if last { "ask_submit" } else { "ask_next" }))
                        .primary()
                        .disabled(locked || !self.questions[page].answered())
                        .clicked()
                    {
                        if last {
                            self.submit(job);
                        } else {
                            self.page += 1;
                        }
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Deck, Mode,
        engine::Event,
        state,
        tests::{click_control, preview},
    };
    use cpui::{Context, Offscreen};
    use std::{sync::mpsc, thread, time::Duration};

    fn sample() -> Form {
        Form::parse(&json!({"id":"req-123","request":{"questions":[
            {"header":"执行时间","id":"time","question":"希望每天什么时候生成项目日报？",
            "options":[{"label":"每天早上 9 点","description":"汇总前一天的提交，方便晨会前查看。"},{"label":"每天下午 6 点","description":"整理当天的开发进展和待办事项。"}]},
            {"header":"内容","id":"items","question":"需要包含哪些内容？","multi_select":true,
            "options":[{"label":"提交记录"},{"label":"任务进度"}]}
        ]}})).unwrap()
    }
    #[test]
    fn card_navigation_and_isolation() {
        let mut app = Deck::new();
        app.data.cwd = "PilotDeck".into();
        app.version = "0.10.5".into();
        app.data.lang = Lang::Zh;
        app.data.dark = true;
        let mut theme = crate::chrome::chosen(&app.data, true).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        let mut senders = vec![];
        let mut receivers = vec![];
        for title in ["创建项目日报", "调整模型设置"] {
            let (mut job, tx, _) = Job::simulated();
            let (send, rx) = mpsc::channel();
            job.replies = send;
            receivers.push(rx);
            tx.send(Event::Questions(vec![sample()])).unwrap();
            senders.push(tx);
            let live = state::Live {
                run: Some(state::RunningTurn::new(job, None)),
                ..Default::default()
            };
            app.data.chats.push(state::Chat {
                live,
                local_pin: false,
                provider: String::new(),
                session: None,
                agent: Default::default(),
                external: false,
                stamp: 1,
                title: title.into(),
                cwd: app.data.cwd.clone(),
                turns: vec![state::Turn {
                    prompt: "帮我设置每天自动生成项目日报。".into(),
                    answer: "我先确认一下执行时间和日报内容。".into(),
                    model: "deepseek-flash".into(),
                    ..Default::default()
                }],
            });
        }
        app.selected = Some(0);
        app.draft = "later".into();
        app.poll();
        let form = |app: &mut Deck, i: usize| {
            app.data.chats[i].live.run.as_mut().unwrap().questions[0].clone()
        };
        app.data.chats[0].live.run.as_mut().unwrap().questions[0].questions[0].choose(0);
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "questions");
        click_control(&mut ctx, &mut canvas, &mut app, "ask_next");
        assert_eq!(form(&mut app, 0).page, 1);
        app.switch(Some(1));
        senders[0].send(Event::Questions(vec![sample()])).unwrap();
        app.poll();
        assert!(!form(&mut app, 1).questions[0].answered());
        app.switch(Some(0));
        assert_eq!(app.draft, "later");
        assert_eq!(form(&mut app, 0).page, 1);
        let q = &mut app.data.chats[0].live.run.as_mut().unwrap().questions[0].questions[1];
        q.choose(0);
        q.choose(1);
        q.custom = "fixture-private".into();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "ask_read");
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "question-context");
        ctx.input
            .push_shortcut(cpui::Shortcut::new(cpui::Key::Escape));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert_eq!(form(&mut app, 0).questions[1].custom, "fixture-private");
        click_control(&mut ctx, &mut canvas, &mut app, "ask_submit");
        let Reply::Answers { body, .. } = receivers[0].try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(body["answers"].as_array().unwrap().len(), 4);
        assert_eq!(body["answers"][3]["kind"], "custom");
        assert!(receivers[1].try_recv().is_err());
        assert!(
            !serde_json::to_string(&app.data.chats)
                .unwrap()
                .contains("fixture-private")
        );
        senders[0]
            .send(Event::AnswerFailed("req-123".into()))
            .unwrap();
        app.poll();
        assert!(form(&mut app, 0).failed);
        let mut narrow = Offscreen::new(740., 550., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut narrow, &mut app);
        }
        preview(&narrow, "questionssmall");
        click_control(&mut ctx, &mut narrow, &mut app, "ask_skip");
        let Reply::Answers { body, .. } = receivers[0].try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(body["answers"][1]["kind"], "skipped");
        assert_eq!(body["answers"].as_array().unwrap().len(), 2);
        let mut r = Review::new("schedules", "task_add", "task_note");
        r.add("manage_name", "项目日报");
        r.add("workspace_title", "PilotDeck");
        r.add("task_frequency", "每天  ·  09:00");
        r.add("task_activate", "启用");
        r.add("task_prompt", "汇总前一天的提交，整理开发进展和待办事项。");
        senders[0]
            .send(Event::Questions(vec![Form::review("call1", &r)]))
            .unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "change");
        click_control(&mut ctx, &mut canvas, &mut app, "review_reject");
        assert!(matches!(
            receivers[0].try_recv(),
            Ok(Reply::Decision {
                approved: false,
                ..
            })
        ));
    }

    #[test]
    fn typed_forms_and_malformed_requests() {
        let mut raw = json!({"id":"safe","request":{"require_typed_answers":true,"questions":[{"id":"q","question":"ok?","options":[{"label":"Yes"},{"label":"No"}]}]}});
        let mut f = Form::parse(&raw).unwrap();
        assert!(!f.questions[0].allow_free_text);
        f.questions[0].choose(0);
        f.questions[0].choose(1);
        assert!(!f.questions[0].options[0].selected);
        raw["id"] = json!("../bad");
        assert!(Form::parse(&raw).is_none());
        raw["id"] = json!("safe");
        raw["request"]["questions"] = json!([]);
        assert!(Form::parse(&raw).is_none());
    }
    fn until(app: &mut Deck, ready: impl Fn(&Deck) -> bool) {
        for _ in 0..900 {
            app.poll();
            if ready(app) {
                return;
            }
            if !app.any_running() {
                break;
            }
            thread::sleep(Duration::from_millis(45));
        }
        panic!(
            "unexpected turn state: {:?}",
            app.data
                .chats
                .iter()
                .map(|c| (
                    &c.title,
                    &c.turns.last().unwrap().error,
                    &c.turns.last().unwrap().answer
                ))
                .collect::<Vec<_>>()
        );
    }
    #[test]
    #[ignore = "requires scripts/test-questions.py and a local CodeWhale binary"]
    fn native_questions() {
        let root = std::path::PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
        assert!(root.join("isolated-questions").is_file());
        assert_eq!(crate::history::home().unwrap(), root.join("state"));
        assert!(
            std::env::var("PILOTDECK_STUB")
                .unwrap()
                .starts_with("http://127.0.0.1:")
        );
        let mut app = Deck::new();
        std::fs::create_dir(root.join("pilot")).unwrap();
        app.workspaces = crate::workspaces::Workspaces::load(&root.join("pilot"));
        app.file = Some(root.join("pilot"));
        app.data.cwd = root.join("project");
        app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
        app.routes.active = "deepseek".into();
        let wake = cpui::Waker::new(|| {});
        for _ in 0..400 {
            app.manage_tick(wake.clone());
            if app.chat_api().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let api = app.chat_api().unwrap();
        let list = || {
            api.request("GET", "automations", &Value::Null, Lang::En)
                .unwrap()
        };
        for (title, mode) in [
            ("alpha-question", Mode::Read),
            ("beta-question", Mode::Chat),
        ] {
            if mode == Mode::Chat {
                app.fresh_workspace(true);
            } else {
                app.switch(None);
            }
            app.mode_override = Some(mode);
            app.draft = title.into();
            app.send();
        }
        until(&mut app, |a| {
            a.data
                .chats
                .iter()
                .filter(|c| c.live.run.as_ref().is_some_and(|r| !r.questions.is_empty()))
                .count()
                == 2
        });
        assert_eq!(app.data.chats[0].title, "beta-question");
        app.current_run().unwrap().job.cancel();
        until(&mut app, |a| a.current_run().is_none());
        assert_eq!(app.data.chats[0].turns[0].error, Lang::En.t("cancelled"));
        let temp_id = app.data.chats[0].session.clone().unwrap();
        assert!(temp_id.starts_with("thr_"));
        app.switch(Some(1));
        let run = app.data.chats[1].live.run.as_mut().unwrap();
        let f = &mut run.questions[0];
        f.questions[0].choose(0);
        f.questions[1].choose(0);
        f.questions[1].choose(1);
        f.questions[1].custom = "synthetic-private".into();
        f.submit(&run.job);
        until(&mut app, |a| {
            a.current_run()
                .is_some_and(|r| r.questions.iter().any(|f| f.review.is_some()))
        });
        assert_eq!(list(), json!([]));
        let run = app.current_run().unwrap();
        let f = &run.questions[0];
        assert_eq!(f.review.as_ref().unwrap().verb, "task_add");
        run.job
            .replies
            .send(Reply::Decision {
                id: f.id.clone(),
                approved: true,
                key: String::new(),
            })
            .unwrap();
        until(&mut app, |a| !a.any_running());
        let c = &app.data.chats[1];
        assert_eq!(c.turns[0].error, "");
        assert_eq!(c.turns[0].answer, "scheduled");
        assert_eq!(list()[0]["name"], "morning");
        let session = c.session.clone().unwrap();
        assert_eq!(
            crate::history::snapshot_count(&root.join("state"), &session),
            1
        );
        app.draft = "resume-question".into();
        app.mode_override = Some(Mode::Edit);
        app.send();
        until(&mut app, |a| !a.any_running());
        let c = &app.data.chats[0];
        assert_eq!(c.turns[1].error, "");
        assert_eq!(c.turns[1].answer, "resumed");
        assert_eq!(c.session.as_ref(), Some(&session));
        assert_eq!(
            crate::history::snapshot_count(&root.join("state"), &session),
            2
        );
        app.switch(None);
        app.mode_override = Some(Mode::Yolo);
        app.draft = "deny-question".into();
        app.send();
        until(&mut app, |a| {
            a.current_run()
                .is_some_and(|r| r.questions.iter().any(|f| f.review.is_some()))
        });
        let run = app.current_run().unwrap();
        let f = &run.questions[0];
        run.job
            .replies
            .send(Reply::Decision {
                id: f.id.clone(),
                approved: false,
                key: String::new(),
            })
            .unwrap();
        until(&mut app, |a| !a.any_running());
        assert_eq!(app.data.chats[0].turns[0].answer, "declined");
        assert_eq!(list().as_array().unwrap().len(), 1);
        drop(std::mem::take(&mut app.workspaces));
        assert!(
            api.request("GET", &format!("threads/{temp_id}"), &Value::Null, Lang::En)
                .is_err()
        );
        assert!(
            api.request("GET", &format!("threads/{session}"), &Value::Null, Lang::En)
                .is_ok()
        );
        assert_eq!(
            std::fs::read_dir(root.join("pilot/temporary-threads"))
                .unwrap()
                .count(),
            0
        );

        let req = crate::engine::Request {
            temporary: false,
            extra_dirs: vec![],
            lang: Lang::En,
            exe: app.data.exe.clone(),
            cwd: app.data.cwd.clone(),
            model: String::new(),
            mode: Mode::Read,
            effort: None,
            session: None,
            provider: String::new(),
            prompt: "fixture".into(),
        };
        let plan = |tool: &str, arguments: Value| {
            crate::manage::assistant::plan(&api, &req, &json!({"tool":tool,"arguments":arguments}))
        };
        let execute =
            |tool: &str, args: Value| plan(tool, args).unwrap().execute(&api, &req, "").unwrap();
        let skills = execute("pilotdeck_skill", json!({"operation":"list"}));
        let enabled = skills
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["enabled"] == true)
            .unwrap();
        for op in ["disable", "enable"] {
            execute(
                "pilotdeck_skill",
                json!({"operation":op,"name":enabled["name"]}),
            );
        }
        assert!(plan("pilotdeck_mcp",json!({"operation":"add","transport":"http","name":"bad","target":"http://localhost/?key=private"})).is_err());
        execute(
            "pilotdeck_mcp",
            json!({"operation":"add","transport":"http","name":"test-only","target":"http://127.0.0.1:1/mcp"}),
        );
        let servers = execute("pilotdeck_mcp", json!({"operation":"list"}));
        assert_eq!(servers[0]["name"], "test-only");
        execute(
            "pilotdeck_mcp",
            json!({"operation":"remove","name":"test-only"}),
        );
        assert!(
            plan(
                "pilotdeck_model",
                json!({"operation":"save","provider":"fixture","api_key":"never"})
            )
            .is_err()
        );
        execute(
            "pilotdeck_model",
            json!({"operation":"save","provider":"fixture","base_url":"http://127.0.0.1:1/v1","model":"test-model","protocol":"responses"}),
        );
        let providers = execute(
            "pilotdeck_model",
            json!({"operation":"list","provider":"fixture"}),
        );
        assert_eq!(providers[0]["model"], "test-model");
        execute(
            "pilotdeck_model",
            json!({"operation":"remove","provider":"fixture"}),
        );
    }
}
