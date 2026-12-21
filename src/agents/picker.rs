//! Provider-advertised models and effort levels, fetched without starting a turn.
use super::*;
use crate::{I, Ui, effort::Effort};
use cpui::{Align, Side};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::Stdio,
    sync::mpsc,
    time::{Duration, Instant},
};
#[derive(Default, Debug)]
struct Catalog {
    selected: String,
    models: Vec<String>,
    levels: Vec<Effort>,
    current: Option<Effort>,
}

fn valid_model(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.starts_with('-') && !s.contains(char::is_control)
}

impl Catalog {
    fn parse(report: Value) -> Option<Self> {
        let selected = report["selected_model"].as_str()?.trim();
        if !valid_model(selected) {
            return None;
        }
        let mut models = vec![selected.to_owned()];
        let mut seen = std::collections::HashSet::from([selected]);
        for item in report["models"].as_array()? {
            if let Some(name) = item.as_str().map(str::trim)
                && valid_model(name)
                && seen.insert(name)
            {
                models.push(name.into());
            }
        }
        let mut levels = vec![];
        for raw in report["available_efforts"].as_array().into_iter().flatten() {
            if let Some(level) = raw.as_str().and_then(Effort::agent_parse)
                && !levels.contains(&level)
            {
                levels.push(level);
            }
        }
        let current = report["reasoning_effort"]
            .as_str()
            .and_then(Effort::agent_parse)
            .filter(|e| levels.contains(e));
        Some(Self {
            selected: selected.into(),
            models,
            levels,
            current,
        })
    }
}

#[derive(Clone, Default, PartialEq)]
struct Query {
    agent: Agent,
    key: String,
    path: PathBuf,
    cwd: PathBuf,
    temporary: bool,
    provider: String,
    model: String,
}

impl Query {
    fn protocol_catalog(&self) -> Option<Catalog> {
        let mut cmd = crate::engine::command(&self.path);
        let requests = match self.agent {
            Agent::Codex => {
                cmd.args(["app-server", "--listen", "stdio://"]);
                vec![
                    json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"deckiyo","version":env!("CARGO_PKG_VERSION")}}}),
                    json!({"method":"initialized"}),
                    json!({"id":2,"method":"model/list","params":{"limit":100}}),
                    json!({"id":3,"method":"config/read","params":{}}),
                ]
            }
            Agent::Claude => {
                cmd.args([
                    "-p",
                    "--verbose",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--no-session-persistence",
                    "--strict-mcp-config",
                ]);
                vec![
                    json!({"type":"control_request","request_id":"list","request":{"subtype":"initialize"}}),
                ]
            }
            _ => return None,
        };
        if !self.provider.is_empty() {
            let entry = controls::Entry {
                value: self.provider.clone(),
                extra: self.key.clone(),
                ..Default::default()
            };
            bridge::apply_provider(&mut cmd, self.agent, Some(&entry), Lang::En).ok()?;
        }
        cmd.current_dir(&self.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = crate::engine::TurnProcess::spawn(cmd).ok()?;
        #[cfg(windows)]
        process.kill_with_owner();
        let run = || -> Option<Catalog> {
            let stdin = process.child.stdin.as_mut()?;
            for request in requests {
                writeln!(stdin, "{request}").ok()?;
            }
            let output = process.child.stdout.take()?;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let mut rows = None;
                let mut config = None;
                for line in BufReader::new(output.take(8 * 1024 * 1024))
                    .lines()
                    .map_while(Result::ok)
                {
                    let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if v["response"]["request_id"] == "list" {
                        let _ = tx.send((v["response"]["response"]["models"].take(), Value::Null));
                        break;
                    }
                    if v["id"] == 2 {
                        rows = Some(v["result"]["data"].take())
                    }
                    if v["id"] == 3 {
                        config = Some(v["result"]["config"].take())
                    }
                    if rows.is_some() && config.is_some() {
                        let _ = tx.send((
                            rows.take().unwrap_or_default(),
                            config.take().unwrap_or_default(),
                        ));
                        break;
                    }
                }
            });
            let (rows, config) = rx.recv_timeout(Duration::from_secs(15)).ok()?;
            self.decode(rows.as_array()?, &config)
        };
        let result = run();
        let _ = process.interrupt();
        let _ = process.child.wait();
        result
    }

    fn decode(&self, rows: &[Value], config: &Value) -> Option<Catalog> {
        let claude = self.agent == Agent::Claude;
        let name = |r: &Value| {
            if claude {
                r["resolvedModel"]
                    .as_str()
                    .or_else(|| r["value"].as_str())
                    .unwrap_or("")
                    .to_owned()
            } else {
                r["model"]
                    .as_str()
                    .or_else(|| r["id"].as_str())
                    .unwrap_or("")
                    .to_owned()
            }
        };
        let models = rows.iter().map(name).collect::<Vec<_>>();
        let configured = config["model"].as_str().unwrap_or_default();
        let selected = if !self.model.is_empty() {
            self.model.clone()
        } else if !configured.is_empty() {
            configured.to_owned()
        } else {
            name(
                rows.iter()
                    .find(|r| r["isDefault"] == true || r["value"] == "default")
                    .or_else(|| rows.first())?,
            )
        };
        let row = rows
            .iter()
            .find(|r| name(r) == selected || r["value"] == selected);
        let mut levels = vec![];
        let mut current = None;
        if let Some(r) = row {
            if claude {
                levels = r["supportedEffortLevels"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
            } else {
                levels = r["supportedReasoningEfforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|v| v["reasoningEffort"].clone())
                    .collect();
                current = config["model_reasoning_effort"]
                    .as_str()
                    .or_else(|| r["defaultReasoningEffort"].as_str());
            }
        }
        Catalog::parse(
            json!({"selected_model":selected,"models":models,"available_efforts":levels,"reasoning_effort":current}),
        )
    }

    fn fetch(&self) -> Option<Catalog> {
        if self.agent != Agent::Jcode {
            return self.protocol_catalog();
        }
        let mut cmd = crate::engine::command(&self.path);
        cmd.args(["model", "list", "--json"]).current_dir(&self.cwd);
        jcode::provider(&mut cmd, &self.provider);
        if !self.model.is_empty() {
            if !valid_model(&self.model) {
                return None;
            }
            cmd.arg("--model").arg(&self.model);
        }
        if self.temporary {
            let home = self.cwd.join(".jcode-private");
            if home.is_symlink() {
                return None;
            }
            cmd.env("JCODE_HOME", home).env("JCODE_NO_TELEMETRY", "1");
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut bytes = vec![];
            stdout.take(8 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
            Catalog::parse(serde_json::from_slice(&bytes).ok()?)
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return reader.join().ok()?,
                Ok(Some(_)) => return None,
                Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Picker {
    query: Option<Query>,
    pending: Option<Receiver<Option<Catalog>>>,
    catalog: Option<Catalog>,
    filter: String,
    extra_rows: usize,
}

impl Deck {
    pub(crate) fn poll_agent_models(&mut self, ui: &mut Ui<'_>) {
        let agent = self.agent();
        if self.data.agents.disabled.contains(&agent) {
            self.agents.picker = Default::default();
            return;
        }
        if agent == Agent::Acp {
            let model = self.agent_model();
            let catalog = self.selected.map(|i| {
                let caps = &self.data.chats[i].live.acp;
                let levels = if model.is_empty() || model == caps.model {
                    caps.levels
                        .iter()
                        .filter_map(|s| Effort::agent_parse(s))
                        .collect()
                } else {
                    vec![]
                };
                Catalog {
                    selected: caps.model.clone(),
                    models: vec![],
                    levels,
                    current: Effort::agent_parse(&caps.effort),
                }
            });
            let picker = &mut self.agents.picker;
            picker.pending = None;
            picker.query = None;
            picker.catalog = catalog;
            return;
        }
        let query = Query {
            agent,
            key: self
                .data
                .agents
                .profiles
                .get(&agent)
                .and_then(controls::Profile::active)
                .map(|p| p.extra.clone())
                .unwrap_or_default(),
            path: self.agent_path(agent).into(),
            cwd: self.data.cwd.clone(),
            temporary: self.workspaces.temporary(&self.data.cwd),
            provider: self
                .data
                .agents
                .profiles
                .get(&agent)
                .and_then(controls::Profile::active)
                .map(|p| p.value.clone())
                .unwrap_or_default(),
            model: self.agent_model().into(),
        };
        let picker = &mut self.agents.picker;
        if picker.query.as_ref() != Some(&query) {
            let (tx, rx) = mpsc::channel();
            picker.query = Some(query.clone());
            picker.catalog = None;
            picker.pending = Some(rx);
            picker.extra_rows = 0;
            picker.filter.clear();

            std::thread::spawn(move || {
                let _ = tx.send(query.fetch());
            });
        }
        if let Some(rx) = &picker.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(70))
                }
                result => {
                    picker.catalog = result.ok().flatten();
                    picker.pending = None;
                }
            }
        }
    }
    pub(crate) fn picker_name(&self) -> &str {
        if self.agent_model().is_empty()
            && let Some(c) = &self.agents.picker.catalog
            && !c.selected.is_empty()
        {
            return &c.selected;
        }
        self.model()
    }
    pub(crate) fn picker_levels(&self) -> (Vec<Effort>, Option<Effort>) {
        self.agents
            .picker
            .catalog
            .as_ref()
            .map(|c| (c.levels.clone(), c.current))
            .unwrap_or_default()
    }
    pub(crate) fn picker_status(&self) -> &'static str {
        self.data.lang.t(if self.agent() == Agent::Acp {
            "acp_list"
        } else if self.agents.picker.pending.is_some() {
            "jc_loading"
        } else if self.agents.picker.catalog.is_none() {
            "jc_failed"
        } else {
            "jc_no_effort"
        })
    }
    pub(super) fn choose_agent_model(&mut self, model: String) {
        if !valid_model(&model) || model == self.agent_model() {
            return;
        }
        self.data.model = model.clone();
        if let Some(i) = self.selected
            && let Some(id) = &self.data.chats[i].session
            && !self.workspaces.temporary(&self.data.chats[i].cwd)
        {
            self.data.agents.session_models.insert(id.clone(), model);
        }
        self.set_effort(None);
    }
    pub(crate) fn picker_menu(&mut self, ui: &mut Ui<'_>, trigger: &cpui::Response) {
        let l = self.data.lang;
        let agent = self.agent();
        let current = self.picker_name().to_string();
        let mut choice = None;
        let original = if let Some(i) = self.selected {
            self.data.chats[i].turns.last().map_or("", |t| &t.model)
        } else {
            self.agent_default_model()
        }
        .to_string();
        let picker = &mut self.agents.picker;
        ui.popover(trigger)
            .side(Side::Top)
            .align(Align::End)
            .w(320)
            .children(|ui| {
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.row().w_fill().gap(4).children(|ui| {
                        ui.text_input(&mut picker.filter)
                            .placeholder(l.t("jc_search"))
                            .aria_label(l.t("jc_search"))
                            .w_fill();
                        if agent != Agent::Acp
                            && ui
                                .button(l.t("refresh"))
                                .icon(I::RotateCcw)
                                .small()
                                .ghost()
                                .icon_only()
                                .tooltip(l.t("refresh"))
                                .disabled(picker.pending.is_some())
                                .clicked()
                        {
                            picker.query = None;
                        }
                    });
                    if !original.is_empty()
                        && original != current
                        && picker.filter.is_empty()
                        && ui
                            .button(l.t(if self.selected.is_some() {
                                "original_model"
                            } else {
                                "default_model"
                            }))
                            .small()
                            .ghost()
                            .icon(I::RotateCcw)
                            .tooltip(&original)
                            .w_fill()
                            .clicked()
                    {
                        choice = Some(original.clone());
                    }
                    let query = picker.filter.trim().to_lowercase();
                    let names = picker
                        .catalog
                        .as_ref()
                        .map(|c| &c.models)
                        .filter(|m| !m.is_empty())
                        .or_else(|| self.agents.models.get(&agent));
                    let mut matches = names
                        .into_iter()
                        .flatten()
                        .filter(|m| m.to_lowercase().contains(&query));
                    ui.scroll().max_h(248).w_fill().children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            for m in matches.by_ref().take(100 + picker.extra_rows) {
                                if ui
                                    .button(crate::short(m, 32))
                                    .tooltip(m)
                                    .icon(if m == &current { I::Check } else { I::Cube })
                                    .small()
                                    .ghost()
                                    .w_fill()
                                    .clicked()
                                {
                                    choice = Some(m.clone());
                                }
                            }
                            if matches.next().is_some()
                                && ui.button(l.t("more")).small().ghost().w_fill().clicked()
                            {
                                picker.extra_rows += 100;
                            }
                        });
                    });
                    if valid_model(picker.filter.trim())
                        && !names.is_some_and(|v| v.iter().any(|m| m == picker.filter.trim()))
                        && ui
                            .button(format!(
                                "{}  {}",
                                l.t("jc_use"),
                                crate::short(picker.filter.trim(), 22)
                            ))
                            .small()
                            .ghost()
                            .w_fill()
                            .clicked()
                    {
                        choice = Some(picker.filter.trim().to_owned());
                    }
                    if choice.is_some() {
                        ui.close_popover();
                    }
                });
            });
        if let Some(model) = choice {
            self.choose_agent_model(model);
            ui.request_repaint();
        }
    }
}

#[cfg(test)]
pub(super) fn check_catalog(agent: Agent, exe: &Path, cwd: &Path) {
    let q = Query {
        agent,
        path: exe.into(),
        cwd: cwd.into(),
        model: match agent {
            Agent::Jcode => "claude-opus-4-6",
            Agent::Claude => "opus",
            _ => "gpt-5.5",
        }
        .into(),
        ..Default::default()
    };
    let catalog = q.fetch().expect("model list");
    assert!(
        catalog.models.len() > 1 && catalog.levels.contains(&Effort::High),
        "{agent:?} {catalog:?}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_named, preview};
    use cpui::{Context, Offscreen};

    fn sample() -> Catalog {
        Catalog::parse(serde_json::json!({
            "selected_model":"demo-alpha",
            "available_efforts":["none","minimal","low","medium","high","xhigh","max","swarm","high"],
            "reasoning_effort":"medium",
            "models":["demo-alpha","demo-beta","demo-gamma","-invalid"]
        })).unwrap()
    }

    #[test]
    fn per_model_ladders_and_session_selection() {
        let catalog = sample();
        assert_eq!(catalog.models, ["demo-alpha", "demo-beta", "demo-gamma"]);
        assert_eq!(catalog.current, Some(Effort::Medium));
        assert_eq!(
            catalog
                .levels
                .iter()
                .map(|e| e.agent_flag())
                .collect::<Vec<_>>(),
            ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
        );
        let mut app = Deck::new();
        app.data.default_mode = Mode::Yolo;
        app.data.chats.push(serde_json::from_value(serde_json::json!({"title":"demo","agent":"jcode","cwd":app.data.cwd,"session":Agent::Jcode.key("abc"),"turns":[]})).unwrap());
        app.switch(Some(0));
        app.set_effort(Some(Effort::Max));
        app.choose_agent_model("demo-beta".into());
        assert_eq!(app.effort, None);
        app.set_effort(Some(Effort::Xhigh));
        app.mode_override = Some(Mode::Yolo);
        app.switch(None);
        app.switch(Some(0));
        assert_eq!(app.agent_model(), "demo-beta");
        assert_eq!(app.effort, Some(Effort::Xhigh));
        assert_eq!(app.mode(), Mode::Read);
    }

    #[test]
    fn jcode_composer() {
        let mut app = Deck::new();
        app.data.lang = Lang::Zh;
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        app.select_agent(Agent::Jcode);
        app.agents.picker.query = Some(Query {
            agent: Agent::Jcode,
            cwd: app.data.cwd.clone(),
            ..Default::default()
        });
        app.agents.picker.catalog = Some(sample());
        ctx.frame(&mut canvas, &mut app);
        click_named(&mut ctx, &mut canvas, &mut app, "demo-alpha  中");
        ctx.frame(&mut canvas, &mut app);
        preview(&canvas, "jc-effort");
        click_named(&mut ctx, &mut canvas, &mut app, "demo-alpha");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "jc-menu");
        click_named(&mut ctx, &mut canvas, &mut app, "demo-beta");
        assert_eq!(app.data.model, "demo-beta");
    }
}
