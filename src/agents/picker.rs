//! Provider-advertised models and effort levels, fetched without starting a turn.
#[cfg(test)]
mod guide;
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
// Keep the full native hit target, focus and tooltip while aligning every
// label to the same leading edge, independent of ID length.
fn model_row(ui: &mut Ui<'_>, name: &str, icon: I, tip: &str, source: &str) -> bool {
    let t = ui.theme();
    ui.row().w_fill().children(|ui| {
        let r = ui
            .button("")
            .small()
            .ghost()
            .w_fill()
            .aria_label(name)
            .tooltip(tip)
            .response();
        ui.row()
            .absolute()
            .inset(0)
            .px(8)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.icon(icon).size(15).text_color(if icon == I::Check {
                    t.ring
                } else {
                    t.muted_foreground
                });
                ui.text(name).text_size(13).w_fill().truncate();
                if !source.is_empty() {
                    ui.row().w(105).justify_end().children(|ui| {
                        ui.text(source).text_size(11).muted().truncate();
                    });
                }
            });
        r.clicked()
    })
}
#[derive(Clone, Default, Debug)]
struct Catalog {
    selected: String,
    models: Vec<String>,
    sources: credentials::Sources,
    levels: Vec<Effort>,
    current: Option<Effort>,
}

fn model_tip(model: &str, source: &credentials::Source, l: Lang) -> String {
    let mut tip = format!("{model}\n{}", source.provider);
    if !source.auth.is_empty() {
        tip.push_str(" · ");
        tip.push_str(if source.auth == "api key" {
            l.t("route_auth_api")
        } else {
            source.auth
        });
    }
    tip
}

fn valid_model(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.starts_with('-') && !s.contains(char::is_control)
}

impl Catalog {
    fn jcode_route<'a>(&'a self, model: &str, provider: &str) -> Option<&'a str> {
        if !valid_model(model) || !self.models.iter().any(|id| id == model) {
            return None;
        }
        let routes = self.sources.get(model)?;
        let route = if provider.is_empty() {
            let [only] = routes.as_slice() else {
                return None;
            };
            only
        } else {
            routes.iter().find(|row| row.id == provider)?
        };
        (!credentials::zen_client_only(&route.id, model)).then_some(&route.id)
    }

    fn parse(report: Value) -> Option<Self> {
        let selected = report["selected_model"].as_str()?.trim();
        if !valid_model(selected) {
            return None;
        }
        let mut models = vec![];
        let mut seen = std::collections::HashSet::new();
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
            sources: Default::default(),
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
    selected_provider: String,
    legacy_selection: bool,
    model: String,
    configured: Vec<String>,
}

fn wait_success(child: &mut std::process::Child, limit: Duration) -> bool {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn agy_signed_in() -> bool {
    // Mirror Jcode's explicit override and PATH lookup. Never resolve a
    // relative executable against the open project or capture account data.
    let path = match env::var_os("JCODE_ANTIGRAVITY_CLI") {
        Some(path) => PathBuf::from(path),
        None => {
            let exe = format!("agy{}", env::consts::EXE_SUFFIX);
            let Some(path) = env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(&exe))
                .find(|path| path.is_file())
            else {
                return false;
            };
            path
        }
    };
    if !super::ui::valid(&path) {
        return false;
    }
    crate::engine::command(&path)
        .args(["login", "--status"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok_and(|mut child| wait_success(&mut child, Duration::from_secs(5)))
}

impl Query {
    fn merge_presets(&self, catalog: &mut Catalog, authorized: bool) {
        if !authorized {
            *catalog = Catalog::default();
            return;
        }
        if !self.provider.is_empty() {
            // CLI catalogs on custom endpoints are often the stock list.
            // Never advertise those IDs, even when the user left the list empty.
            catalog.models.clone_from(&self.configured);
            if self.configured.is_empty() {
                catalog.selected.clear();
                catalog.levels.clear();
                catalog.current = None;
            }
            return;
        }
        if self.configured.is_empty() {
            return;
        }
        let mut models = self.configured.clone();
        for model in std::mem::take(&mut catalog.models) {
            if !models.contains(&model) {
                models.push(model);
            }
        }
        catalog.models = models;
    }

    fn merge_jcode(
        &self,
        catalog: &mut Catalog,
        sources: &mut credentials::Sources,
        unavailable: &std::collections::HashSet<String>,
    ) {
        if self.configured.is_empty() || self.provider.is_empty() {
            return;
        }
        // Preserve Jcode's route identity. A saved ID alone is never
        // evidence of a valid login for a provider or a named profile.
        let (provider, auth) =
            if let Some(template) = sources.values().flatten().find(|s| s.id == self.provider) {
                (template.provider.clone(), template.auth)
            } else if let Some(name) = self.provider.strip_prefix("profile:") {
                // A profile may report a transport alias instead of its name.
                // fetch() has already checked the original profile's credentials.
                (name.to_owned(), "api key")
            } else {
                return;
            };
        for id in &self.configured {
            if credentials::zen_client_only(&self.provider, id) || unavailable.contains(id) {
                continue;
            }
            let entry = sources.entry(id.clone()).or_default();
            if !entry.iter().any(|s| s.id == self.provider) {
                entry.push(credentials::Source {
                    id: self.provider.clone(),
                    provider: provider.clone(),
                    auth,
                });
            }
            if !catalog.models.contains(id) {
                catalog.models.push(id.clone());
            }
        }
    }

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
                    json!({"id":4,"method":"account/read","params":{"refreshToken":false}}),
                ]
            }
            Agent::Claude => {
                cmd.env("DISABLE_AUTOUPDATER", "1");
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
                let mut account = None;
                for line in BufReader::new(output.take(8 * 1024 * 1024))
                    .lines()
                    .map_while(Result::ok)
                {
                    let Ok(mut v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if v["response"]["request_id"] == "list" {
                        let body = &mut v["response"]["response"];
                        let _ = tx.send((
                            body["models"].take(),
                            Value::Null,
                            credentials::claude(&body["account"]),
                        ));
                        break;
                    }
                    if v["id"] == 2 {
                        rows = Some(v["result"]["data"].take())
                    }
                    if v["id"] == 3 {
                        config = Some(v["result"]["config"].take())
                    }
                    if v["id"] == 4 {
                        account = Some(v["result"]["account"].take());
                    }
                    if let (Some(models), Some(cfg), Some(acct)) =
                        (&mut rows, &mut config, &account)
                    {
                        let ready = credentials::codex(cfg, acct);
                        let _=tx.send((models.take(),json!({"model":cfg["model"],"model_reasoning_effort":cfg["model_reasoning_effort"]}),ready));
                        break;
                    }
                }
            });
            let (rows, config, ready) = rx.recv_timeout(Duration::from_secs(15)).ok()?;
            let authorized = if self.provider.is_empty() {
                ready
            } else {
                credentials::has_env(&self.key)
            };
            self.decode(rows.as_array()?, &config, authorized)
        };
        let result = run();
        let _ = process.interrupt();
        let _ = process.child.wait();
        result
    }

    fn decode(&self, rows: &[Value], config: &Value, authorized: bool) -> Option<Catalog> {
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
        let available =
            |r: &Value| r["hidden"] != true && r["available"] != false && r["disabled"] != true;
        let models = rows
            .iter()
            .filter(|r| available(r))
            .map(name)
            .collect::<Vec<_>>();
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
        let mut catalog = Catalog::parse(
            json!({"selected_model":selected,"models":models,"available_efforts":levels,"reasoning_effort":current}),
        )?;
        self.merge_presets(&mut catalog, authorized);
        if !self.configured.is_empty() {
            let denied: std::collections::HashSet<_> = rows
                .iter()
                .filter(|r| !available(r))
                .flat_map(|r| [name(r), r["value"].as_str().unwrap_or_default().to_owned()])
                .collect();
            catalog.models.retain(|id| !denied.contains(id));
            if denied.contains(&catalog.selected) {
                catalog.selected.clear();
                catalog.current = None;
                catalog.levels.clear();
            }
        }
        Some(catalog)
    }

    fn builtin_catalog(&self) -> Option<Catalog> {
        // OpenCode 2 can wait on a shared server during discovery. Only its
        // models command accepts --standalone. Older versions reject the flag.
        if self.agent == Agent::OpenCode
            && let Some(c) = self.cli_models(true)
        {
            return Some(c);
        }
        self.cli_models(false)
    }

    fn command_output(&self, args: &[&str], standalone: bool) -> Option<Vec<u8>> {
        if !super::ui::valid(&self.path) {
            return None;
        }
        let mut cmd = crate::engine::command(&self.path);
        builtin_acp::environment(&mut cmd, self.agent);
        cmd.args(args)
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if self.agent == Agent::OpenCode {
            cmd.env("OPENCODE_DISABLE_MODELS_FETCH", "1");
            if standalone {
                cmd.arg("--standalone");
            }
        }
        let mut child = crate::engine::TurnProcess::spawn(cmd).ok()?;
        let output = child.child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if output.take(4 * 1024 * 1024).read_to_end(&mut bytes).is_ok() {
                let _ = tx.send(bytes);
            }
        });
        let timeout = if self.agent == Agent::Antigravity {
            60
        } else {
            20
        };
        let data = rx.recv_timeout(Duration::from_secs(timeout));
        if data.is_err() {
            let _ = child.interrupt();
            let _ = child.child.wait();
            return None;
        }
        if !wait_success(&mut child.child, Duration::from_secs(2)) {
            return None;
        }
        data.ok()
    }

    fn cli_models(&self, standalone: bool) -> Option<Catalog> {
        let bytes = self.command_output(&["models"], standalone)?;
        let text = std::str::from_utf8(&bytes).ok()?;
        let docs = native::configs(self.agent, &self.cwd);
        let auth = if self.agent == Agent::OpenCode {
            self.command_output(&["auth", "list", "--format", "json"], standalone)
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        } else {
            let signed_in = self.command_output(&["login", "--status"], false).is_some();
            if !signed_in && !native::agy_configured(&docs) {
                return Some(Catalog::default());
            }
            None
        };
        let routes = native::connected(auth.as_ref(), &docs);
        let mut seen = std::collections::BTreeSet::new();
        let mut models = vec![];
        for line in text.lines() {
            let Some(id) = line.split_whitespace().next() else {
                continue;
            };
            if valid_model(id)
                && !id.contains(char::is_whitespace)
                && (self.agent != Agent::OpenCode || id.contains('/'))
                && (self.agent != Agent::Antigravity || line.contains('\t') || id == line.trim())
                && (self.agent != Agent::OpenCode || native::available(id, &routes))
                && seen.insert(id)
            {
                models.push(id.to_string())
            }
        }
        if self.agent == Agent::OpenCode {
            models.sort_by_cached_key(|id| id.split('/').next().unwrap_or_default().to_owned());
        }
        let catalog = Catalog {
            models,
            ..Default::default()
        };
        self.with_options(catalog)
    }
    fn with_options(&self, mut catalog: Catalog) -> Option<Catalog> {
        if catalog.models.is_empty() {
            return Some(catalog);
        }
        if let Some(caps) =
            builtin_acp::history::options(self.agent, &self.path, &self.cwd, &self.model, "")
        {
            if self.agent == Agent::Antigravity && !caps.models.is_empty() {
                let mut distinct = std::collections::BTreeSet::new();
                catalog.models = catalog
                    .models
                    .iter()
                    .map(|id| caps.resolve_model(self.agent, id).0.to_owned())
                    .filter(|id| distinct.insert(id.clone()))
                    .collect();
            }
            if self.model.is_empty() || caps.resolve_model(self.agent, &self.model).0 == caps.model
            {
                if catalog.models.contains(&caps.model) {
                    catalog.selected = caps.model;
                }
                catalog.levels = caps
                    .levels
                    .iter()
                    .filter_map(|s| Effort::agent_parse(s))
                    .collect();
                catalog.current =
                    Effort::agent_parse(&caps.effort).filter(|e| catalog.levels.contains(e));
            }
        }
        Some(catalog)
    }

    fn fetch(&self) -> Option<Catalog> {
        let _lease = maintenance::Lease::using(self.agent, &self.path)?;
        if self.agent == Agent::Muse {
            let caps =
                builtin_acp::history::options(self.agent, &self.path, &self.cwd, &self.model, "")?;
            let mut catalog = Catalog::default();
            for model in caps.models {
                if valid_model(&model) && !catalog.models.contains(&model) {
                    catalog.models.push(model);
                }
            }
            if valid_model(&caps.model) && !catalog.models.contains(&caps.model) {
                catalog.models.insert(0, caps.model.clone());
            }
            if self.model.is_empty() || self.model == caps.model {
                catalog.selected = caps.model;
                catalog.levels = caps
                    .levels
                    .iter()
                    .filter(|s| s.as_str() != "none")
                    .filter_map(|s| Effort::agent_parse(s))
                    .collect();
                catalog.current = Effort::agent_parse(&caps.effort)
                    .filter(|level| catalog.levels.contains(level));
            }
            return Some(catalog);
        }
        if self.agent == Agent::Pi {
            let caps = pi::options(&self.path, &self.cwd, &self.model).or_else(|| {
                (!self.model.is_empty())
                    .then(|| pi::options(&self.path, &self.cwd, ""))
                    .flatten()
            })?;
            let selected = caps.model;
            let exact = self.model.is_empty()
                || self.model == selected
                || selected
                    .split_once('/')
                    .is_some_and(|(_, id)| id == self.model);
            let levels = if exact {
                caps.levels
                    .iter()
                    .filter_map(|v| Effort::agent_parse(v))
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            let current = Effort::agent_parse(&caps.effort).filter(|e| levels.contains(e));
            return Some(Catalog {
                selected,
                models: caps.models,
                levels,
                current,
                ..Default::default()
            });
        }
        if self.agent.builtin_acp() {
            return self.builtin_catalog();
        }
        if self.agent != Agent::Jcode {
            return self.protocol_catalog().or_else(|| {
                if !self.provider.is_empty()
                    && !self.configured.is_empty()
                    && credentials::has_env(&self.key)
                    && super::ui::valid(&self.path)
                {
                    Some(Catalog {
                        selected: self.model.clone(),
                        models: self.configured.clone(),
                        ..Default::default()
                    })
                } else {
                    None
                }
            });
        }
        // Temporary commands use a projected profile; check authorization
        // against the source profile, never files created in a project.
        let home = history::home(Agent::Jcode);
        let auth = self.jcode_json(&["auth", "status", "--json"], &self.provider, "")?;
        let credentials = credentials::Jcode::new(&auth, home.as_deref(), agy_signed_in);
        let args = ["model", "list", "--json"];
        // Do not inject the selected model into the default provider's routes.
        let base_model = if self.legacy_selection
            || (!self.selected_provider.is_empty() && self.selected_provider != self.provider)
        {
            ""
        } else {
            &self.model
        };
        let mut report = self.jcode_json(&args, &self.provider, base_model)?;
        let unavailable = report["routes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                r["available"] != true && credentials.route_id(r).as_deref() == Some(&self.provider)
            })
            .filter_map(|r| r["model"].as_str().map(str::to_owned))
            .collect::<std::collections::HashSet<_>>();
        let mut reported = report["available_efforts"].is_array();
        let mut sources = credentials.filter(&mut report);
        let mut catalog = Catalog::parse(report)?;
        if !self.provider.is_empty() {
            if !credentials.authorized(&self.provider) {
                return Some(Catalog::default());
            }
            sources.retain(|_, routes| {
                routes.retain(|r| r.id == self.provider);
                !routes.is_empty()
            });
            catalog.models.retain(|id| sources.contains_key(id));
        }
        if let Some(ids) = credentials.models.get(&self.provider) {
            let mut named = self.clone();
            for id in ids {
                if !named.configured.contains(id) {
                    named.configured.push(id.clone())
                }
            }
            named.merge_jcode(&mut catalog, &mut sources, &unavailable);
        } else {
            self.merge_jcode(&mut catalog, &mut sources, &unavailable);
        }
        // An explicit --provider narrows Jcode's entire catalog. Query only
        // the effort metadata on that route, retaining the other providers.
        catalog.sources = sources;
        let selected_provider = if self.legacy_selection {
            match catalog.sources.get(&self.model).map(Vec::as_slice) {
                Some([only]) => &only.id,
                _ => {
                    catalog.levels.clear();
                    catalog.current = None;
                    return Some(catalog);
                }
            }
        } else {
            &self.selected_provider
        };
        if credentials::zen_client_only(selected_provider, &self.model) {
            catalog.levels.clear();
            catalog.current = None;
        } else if !selected_provider.is_empty() && base_model.is_empty() && !self.model.is_empty() {
            catalog.levels.clear();
            catalog.current = None;
            // Older Jcode builds omit effort fields on every route. Avoid
            // another full provider refresh before their private ACP probe.
            if reported
                && let Some(route) = catalog.jcode_route(&self.model, selected_provider)
                && let Some(detail) = self.jcode_json(&args, route, &self.model)
                && detail["selected_model"] == self.model
            {
                reported = detail["available_efforts"].is_array();
                if let Some(detail) = Catalog::parse(detail) {
                    catalog.selected = detail.selected;
                    catalog.levels = detail.levels;
                    catalog.current = detail.current;
                }
            }
        }
        if !reported {
            let model = if self.model.is_empty() {
                &catalog.selected
            } else {
                &self.model
            };
            let provider = if selected_provider.is_empty() {
                &self.provider
            } else {
                selected_provider
            };
            if let Some(route) = catalog.jcode_route(model, provider)
                && let Some(caps) =
                    builtin_acp::history::options(self.agent, &self.path, &self.cwd, model, route)
                && caps.reported_options
                && caps.model == *model
            {
                catalog.selected = caps.model;
                catalog.levels = caps
                    .levels
                    .iter()
                    .filter_map(|s| Effort::agent_parse(s))
                    .collect();
                catalog.current = Effort::agent_parse(&caps.effort)
                    .filter(|level| catalog.levels.contains(level));
            }
        }
        Some(catalog)
    }

    fn jcode_json(&self, args: &[&str], provider: &str, model: &str) -> Option<Value> {
        let mut cmd = crate::engine::command(&self.path);
        cmd.args(args).current_dir(&self.cwd);
        // Catalog requests must not mutate a running session's private home.
        let private = self.temporary.then(tempfile::tempdir).transpose().ok()?;
        jcode::configure(
            &mut cmd,
            provider,
            private.as_ref().map(tempfile::TempDir::path),
        )
        .ok()?;
        if !model.is_empty() {
            if !valid_model(model) {
                return None;
            }
            cmd.arg("--model").arg(model);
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
            serde_json::from_slice(&bytes).ok()
        });
        if !wait_success(&mut child, Duration::from_secs(20)) {
            return None;
        }
        reader.join().ok()?
    }
}

#[derive(Default)]
pub(super) struct ModelList {
    target: Option<(Agent, PathBuf, PathBuf)>,
    rows: Vec<String>,
    pending: Option<Receiver<Option<Catalog>>>,
    completed: bool,
}
impl ModelList {
    pub(super) fn show(&mut self, ui: &mut Ui<'_>, deck: &Deck, agent: Agent, model: &mut String) {
        let lang = deck.data.lang;
        let target = (
            agent,
            deck.agent_path(agent).to_owned(),
            deck.data.cwd.clone(),
        );
        if self.target.as_ref() != Some(&target) {
            self.rows = deck.discovered_models(agent, &target.2).to_vec();
            self.pending = None;
            self.completed = false;
            self.target = Some(target.clone());
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(70))
                }
                result => {
                    self.rows = result.ok().flatten().map(|c| c.models).unwrap_or_default();
                    self.completed = true;
                    self.pending = None;
                }
            }
        }
        if !self.completed && self.rows.is_empty() {
            self.rows = deck.discovered_models(agent, &target.2).to_vec();
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if ui
                .button(lang.t("backend_get_models"))
                .icon(I::Refresh)
                .small()
                .ghost()
                .disabled(self.pending.is_some() || !deck.agent_available(agent))
                .clicked()
            {
                let (tx, rx) = mpsc::channel();
                self.pending = Some(rx);
                let q = Query {
                    agent,
                    path: target.1,
                    cwd: target.2,
                    model: model.clone(),
                    ..Default::default()
                };
                std::thread::spawn(move || {
                    let _ = tx.send(q.fetch());
                });
                ui.request_repaint();
            }
            if self.pending.is_some() {
                ui.spinner().size(15);
            }
            if !self.rows.is_empty() {
                let mut choices = vec![("", lang.t("auto"))];
                choices.extend(self.rows.iter().map(|s| (s.as_str(), s.as_str())));
                if !model.is_empty() && !self.rows.contains(model) {
                    choices.push((model.as_str(), model.as_str()));
                }
                let mut selected = model.as_str();
                ui.select(&mut selected, &choices)
                    .aria_label(lang.t("backend_choose_model"))
                    .w_fill();
                if selected != model {
                    *model = selected.to_string();
                }
            } else if self.completed && self.pending.is_none() {
                ui.text(lang.t("jc_failed")).w_fill().text_size(12).muted();
            }
        });
    }
    pub(super) fn models(&self) -> &[String] {
        &self.rows
    }
}

#[derive(Default)]
pub(super) struct Picker {
    cache: Vec<(Query, Catalog, Instant)>,
    query: Option<Query>,
    pending: Option<Receiver<Option<Catalog>>>,
    catalog: Option<Catalog>,
    filter: String,
    extra_rows: usize,
}

impl Deck {
    pub(crate) fn poll_agent_models(&mut self, ui: &mut Ui<'_>) {
        let agent = self.agent();
        if self.data.agents.disabled.contains(&agent) || self.cli_installing(agent) {
            self.agents.picker = Default::default();
            return;
        }
        let preset = self
            .data
            .agents
            .profiles
            .get(&agent)
            .and_then(controls::Profile::active);
        if preset.is_some_and(|p| !p.valid("config", agent)) {
            self.agents.picker = Default::default();
            return;
        }
        let mut configured = preset.map(controls::Entry::model_ids).unwrap_or_default();
        if configured.is_empty()
            && let Some(model) = self.data.agents.models.get(&agent)
            && crate::routes::valid_model_id(model)
        {
            configured.push(model.clone());
        }
        if agent == Agent::Acp {
            let model = self.agent_model();
            let catalog = self
                .selected
                .map(|i| {
                    let caps = &self.data.chats[i].live.acp;
                    let (model, _) = caps.resolve_model(agent, model);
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
                        models: caps.models.clone(),
                        sources: Default::default(),
                        levels,
                        current: Effort::agent_parse(&caps.effort),
                    }
                })
                .or_else(|| {
                    (!configured.is_empty()).then(|| Catalog {
                        selected: model.into(),
                        models: configured,
                        ..Default::default()
                    })
                });
            let picker = &mut self.agents.picker;
            picker.pending = None;
            picker.query = None;
            picker.catalog = catalog;
            return;
        }
        let query = Query {
            agent,
            key: preset.map(|p| p.extra.clone()).unwrap_or_default(),
            configured,
            path: self.agent_path(agent).into(),
            cwd: self.data.cwd.clone(),
            temporary: self.workspaces.temporary(&self.data.cwd),
            provider: preset.map(|p| p.value.clone()).unwrap_or_default(),
            selected_provider: self.jcode_selected_provider().into(),
            legacy_selection: agent == Agent::Jcode
                && !self.data.model.is_empty()
                && self.jcode_selected_provider().is_empty()
                && self
                    .selected
                    .and_then(|i| self.data.chats[i].session.as_ref())
                    .is_some_and(|id| self.data.agents.session_models.contains_key(id)),
            model: self.agent_model().into(),
        };
        let picker = &mut self.agents.picker;
        if picker.query.as_ref() != Some(&query) {
            let same_source = agent.builtin_acp()
                && picker.query.as_ref().is_some_and(|q| {
                    q.agent == agent
                        && q.path == query.path
                        && q.cwd == query.cwd
                        && q.configured == query.configured
                        && q.temporary == query.temporary
                });
            let (tx, rx) = mpsc::channel();
            picker.query = Some(query.clone());
            picker.catalog = if agent.builtin_acp() {
                picker
                    .cache
                    .iter()
                    .rev()
                    .find(|(old, _, at)| {
                        old.agent == agent
                            && old.cwd == query.cwd
                            && old.temporary == query.temporary
                            && old.path == query.path
                            && old.configured == query.configured
                            && at.elapsed() < Duration::from_secs(300)
                    })
                    .map(|(old, c, _)| {
                        let mut c = c.clone();
                        if old.model != query.model {
                            c.current = None;
                            c.levels.clear();
                            c.selected.clear();
                        }
                        c
                    })
            } else {
                None
            };
            picker.pending = Some(rx);
            picker.extra_rows = 0;
            picker.filter.clear();

            let cached = if same_source {
                picker.catalog.clone().filter(|c| !c.models.is_empty())
            } else {
                None
            };
            std::thread::spawn(move || {
                let result = if let Some(c) = cached {
                    query.with_options(c)
                } else {
                    query.fetch()
                };
                let _ = tx.send(result);
            });
        }
        if let Some(rx) = &picker.pending {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    ui.request_repaint_after(Duration::from_millis(70))
                }
                result => {
                    picker.catalog = result.ok().flatten();
                    if agent.builtin_acp()
                        && let (Some(q), Some(c)) = (&picker.query, &picker.catalog)
                    {
                        picker.cache.retain(|(prev, _, _)| prev != q);
                        if picker.cache.len() >= 12 {
                            picker.cache.remove(0);
                        }
                        picker.cache.push((q.clone(), c.clone(), Instant::now()));
                    }
                    picker.pending = None;
                }
            }
        }
    }
    pub(in crate::agents) fn discovered_models(&self, a: Agent, cwd: &Path) -> &[String] {
        let picker = &self.agents.picker;
        if let Some(query) = &picker.query
            && query.agent == a
            && query.cwd == cwd
            && query.path == self.agent_path(a)
            && let Some(c) = &picker.catalog
        {
            return &c.models;
        }
        picker
            .cache
            .iter()
            .rev()
            .find(|(q, _, at)| {
                q.agent == a
                    && q.cwd == cwd
                    && q.path == self.agent_path(a)
                    && at.elapsed() < Duration::from_secs(300)
            })
            .map_or(&[], |(_, c, _)| &c.models)
    }
    pub(crate) fn picker_name(&self) -> &str {
        if self.agent_model().is_empty()
            && self.agent().builtin_acp()
            && let Some(i) = self.selected
            && !self.data.chats[i].live.acp.model.is_empty()
        {
            return &self.data.chats[i].live.acp.model;
        }
        if self.agent_model().is_empty()
            && let Some(c) = &self.agents.picker.catalog
            && !c.selected.is_empty()
        {
            return &c.selected;
        }
        if self.agent() == Agent::Antigravity
            && !self.agent_model().is_empty()
            && let Some(i) = self.selected
        {
            return self.data.chats[i]
                .live
                .acp
                .resolve_model(Agent::Antigravity, self.agent_model())
                .0;
        }
        self.model()
    }
    fn session_options(&self) -> Option<&Capabilities> {
        let chat = &self.data.chats[self.selected?];
        let caps = &chat.live.acp;
        ((matches!(chat.agent, Agent::Jcode | Agent::Pi) || chat.agent.builtin_acp())
            && caps.reported_options
            && !caps.model.is_empty()
            && caps.model == self.picker_name())
        .then_some(caps)
    }

    pub(crate) fn picker_levels(&self) -> (Vec<Effort>, Option<Effort>) {
        if self.jcode_client_only() {
            return (vec![], None);
        }
        if let Some(caps) = self.session_options() {
            let levels: Vec<_> = caps
                .levels
                .iter()
                .filter_map(|v| Effort::agent_parse(v))
                .collect();
            let current = Effort::agent_parse(&caps.effort).filter(|v| levels.contains(v));
            return (levels, current);
        }
        self.agents
            .picker
            .catalog
            .as_ref()
            .map(|c| (c.levels.clone(), c.current))
            .unwrap_or_default()
    }
    pub(crate) fn picker_status(&self) -> String {
        if self.jcode_client_only() {
            return self.data.lang.t("jc_zen_client_only").into();
        }
        let picker = &self.agents.picker;
        let session = self.session_options();
        let key = if self.agent() == Agent::Acp && self.selected.is_none() {
            "acp_list"
        } else if session.is_none() && picker.pending.is_some() {
            "jc_loading"
        } else if session.is_none() && picker.catalog.is_none() {
            "jc_failed"
        } else if self.agent().builtin_acp()
            && picker.catalog.as_ref().is_some_and(|c| c.models.is_empty())
        {
            "backend_no_auth"
        } else if self.agent().builtin_acp()
            && session.is_none()
            && picker
                .catalog
                .as_ref()
                .is_some_and(|c| c.selected.is_empty())
        {
            "backend_levels_pending"
        } else {
            "jc_no_effort"
        };
        self.data
            .lang
            .t(key)
            .replace("{agent}", self.agent().name())
    }
    fn jcode_selected_provider(&self) -> &str {
        if self.agent() != Agent::Jcode {
            return "";
        }
        self.selected.map_or(&self.agents.draft_provider, |i| {
            &self.data.chats[i].provider
        })
    }

    fn jcode_client_only(&self) -> bool {
        if self.agent() != Agent::Jcode {
            return false;
        }
        let mut provider = self.jcode_selected_provider();
        if provider.is_empty() {
            provider = self
                .data
                .agents
                .profiles
                .get(&Agent::Jcode)
                .and_then(controls::Profile::active)
                .map_or("", |p| p.value.as_str());
        }
        credentials::zen_client_only(provider, self.agent_model())
    }

    pub(crate) fn jcode_send_provider(&self) -> Result<String, &'static str> {
        if self.jcode_client_only() {
            return Err("jc_zen_client_only");
        }
        let selected = self.jcode_selected_provider();
        if !selected.is_empty() {
            if selected.starts_with('-')
                || selected.contains(char::is_control)
                || selected
                    .strip_prefix("profile:")
                    .is_some_and(|s| s.is_empty() || s.starts_with('-'))
            {
                return Err("jc_choose_route");
            }
            return Ok(selected.to_owned());
        }
        // Before route-aware selection, only the explicitly chosen model was
        // stored. Never guess between accounts, or move a CLI default chat.
        let Some(session) = self
            .selected
            .and_then(|i| self.data.chats[i].session.as_ref())
        else {
            return Ok(String::new());
        };
        if !self.data.agents.session_models.contains_key(session) || self.data.model.is_empty() {
            return Ok(String::new());
        }
        let picker = &self.agents.picker;
        if picker.pending.is_some() {
            return Err("jc_loading");
        }
        if picker.query.as_ref().is_some_and(|q| {
            q.agent == Agent::Jcode && q.model == self.data.model && q.cwd == self.data.cwd
        }) && let Some(routes) = picker
            .catalog
            .as_ref()
            .and_then(|c| c.sources.get(&self.data.model))
            && let [route] = routes.as_slice()
        {
            return Ok(route.id.clone());
        }
        Err("jc_choose_route")
    }

    pub(crate) fn revert_next_model(&mut self) {
        if let Some(i) = self.selected
            && let Some(next) = self.data.chats[i].live.next_model.take()
        {
            self.effort = next.prior_effort;
        }
    }
    pub(crate) fn choose_next_model(&mut self, model: String) {
        let Some(i) = self.selected else { return };
        let c = &self.data.chats[i];
        if !matches!(c.agent, Agent::Codex | Agent::Claude)
            || !valid_model(&model)
            || c.live.run.is_some()
            || c.live.flow.editing()
            || !c.live.flow.queue.is_empty()
            || c.turns.last().is_none_or(|t| t.error.is_empty())
            || self.quota_waiting(c).is_some()
            || self.agent_model() == model
        {
            return;
        }
        self.revert_next_model();
        if self.agent_model() == model {
            return;
        }
        self.data.chats[i].live.next_model = Some(crate::state::NextModel {
            model,
            previous: self.agent_model().to_owned(),
            effort: None,
            prior_effort: self.effort,
        });
        self.effort = None;
    }
    pub(super) fn choose_agent_model(&mut self, model: String, provider: String) {
        self.revert_next_model();
        if !valid_model(&model)
            || (model == self.agent_model() && provider == self.jcode_selected_provider())
        {
            return;
        }
        if self.agent() == Agent::Jcode {
            if let Some(i) = self.selected {
                let chat = &mut self.data.chats[i];
                if chat.provider != provider {
                    chat.live.acp = Default::default();
                }
                chat.provider = provider;
            } else {
                self.agents.draft_provider = provider;
            }
        }
        self.data.model = model.clone();
        if let Some(i) = self.selected
            && let Some(id) = &self.data.chats[i].session
            && !self.workspaces.temporary(&self.data.chats[i].cwd)
        {
            self.data.quota_waits.remove(id);
            self.data.agents.session_models.insert(id.clone(), model);
            if self.data.chats[i].agent == Agent::Jcode {
                self.data
                    .agents
                    .session_providers
                    .insert(id.clone(), self.data.chats[i].provider.clone());
            }
        }
        self.set_effort(None);
    }
    pub(crate) fn picker_menu(&mut self, ui: &mut Ui<'_>, trigger: &cpui::Response) {
        self.picker_options(ui, trigger, false);
    }
    pub(crate) fn picker_options(&mut self, ui: &mut Ui<'_>, trigger: &cpui::Response, once: bool) {
        let l = self.data.lang;
        let agent = self.agent();
        let current = self.picker_name().to_string();
        let current_provider = self.jcode_selected_provider().to_owned();
        let mut choice = None;
        let original = if let Some(i) = self.selected {
            self.data.chats[i]
                .turns
                .last()
                .map_or("", |t| t.resume_model.as_deref().unwrap_or(&t.model))
        } else {
            self.agent_default_model()
        }
        .to_string();
        ui.popover(trigger)
            .side(Side::Top)
            .align(Align::End)
            .w(if agent == Agent::Jcode { 380 } else { 320 })
            .children(|ui| {
                let checks = self.model_checks(agent);
                let active = self
                    .data
                    .agents
                    .profiles
                    .get(&agent)
                    .and_then(controls::Profile::active);
                let jcode_route = active.map_or("", |p| p.value.as_str());
                let manual =
                    matches!(agent, Agent::Codex | Agent::Claude) && !jcode_route.is_empty();
                let hidden = |id: &str| {
                    (agent != Agent::Jcode || !jcode_route.is_empty())
                        && checks.get(id) == Some(&"mb_unavailable")
                };
                let session_catalog = agent == Agent::Acp;
                let picker = &mut self.agents.picker;
                ui.column().w_fill().gap(5).children(|ui| {
                    if once {
                        ui.text(l.t("relay_pick_once"))
                            .text_size(12)
                            .w_fill()
                            .muted();
                    }
                    ui.row().w_fill().gap(4).children(|ui| {
                        ui.text_input(&mut picker.filter)
                            .placeholder(l.t("jc_search"))
                            .aria_label(l.t("jc_search"))
                            .w_fill();
                        if !session_catalog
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
                    let names = picker
                        .catalog
                        .as_ref()
                        .map_or(&[][..], |c| c.models.as_slice());
                    if agent != Agent::Jcode
                        && !original.is_empty()
                        && names.contains(&original)
                        && !hidden(&original)
                        && original != current
                        && picker.filter.is_empty()
                        && model_row(
                            ui,
                            l.t(if self.selected.is_some() {
                                "original_model"
                            } else {
                                "default_model"
                            }),
                            I::RotateCcw,
                            &original,
                            "",
                        )
                    {
                        choice = Some((original.clone(), String::new()));
                    }
                    if names.iter().any(|m| hidden(m)) {
                        ui.text(l.t("mb_unavailable_hint"))
                            .text_size(12)
                            .muted()
                            .w_fill();
                    }
                    let query = picker.filter.trim().to_lowercase();
                    let mut matches = names
                        .iter()
                        .filter(|m| !hidden(m) && m.to_lowercase().contains(&query))
                        .peekable();
                    if matches.peek().is_none() {
                        let key = if picker.pending.is_some() {
                            "jc_loading"
                        } else if agent.builtin_acp()
                            && names.is_empty()
                            && picker.catalog.is_some()
                        {
                            "backend_no_auth"
                        } else if manual && active.is_some_and(|p| !credentials::has_env(&p.extra))
                        {
                            "multi_no_key"
                        } else if manual && checks.is_empty() {
                            "mb_manual_empty"
                        } else if !names.is_empty() && names.iter().all(|m| hidden(m)) {
                            return;
                        } else if agent == Agent::Acp && picker.catalog.is_none() {
                            "acp_list"
                        } else if picker.catalog.is_none() {
                            "jc_failed"
                        } else if names.is_empty() {
                            "no_authorized_models"
                        } else {
                            "no_match"
                        };
                        ui.text(l.t(key)).text_size(12).muted().w_fill();
                        return;
                    }
                    ui.scroll().max_h(248).w_fill().children(|ui| {
                        ui.column().w_fill().gap(2).children(|ui| {
                            let mut provider = None;
                            for m in matches.by_ref().take(100 + picker.extra_rows) {
                                if agent == Agent::OpenCode
                                    && let Some((id, _)) = m.split_once('/')
                                    && provider != Some(id)
                                {
                                    provider = Some(id);
                                    ui.text(id)
                                        .muted()
                                        .font_medium()
                                        .text_size(12)
                                        .w_fill()
                                        .truncate();
                                }
                                if let Some(routes) =
                                    picker.catalog.as_ref().and_then(|c| c.sources.get(m))
                                {
                                    for route in routes {
                                        let selected = m == &current
                                            && (route.id == current_provider
                                                || (current_provider.is_empty()
                                                    && routes.len() == 1));
                                        let status =
                                            checks.get(m).filter(|_| route.id == jcode_route);
                                        let label = status.map_or_else(
                                            || route.provider.clone(),
                                            |key| format!("{} · {}", route.provider, l.t(key)),
                                        );
                                        if model_row(
                                            ui,
                                            m,
                                            if selected { I::Check } else { I::Cube },
                                            &model_tip(m, route, l),
                                            &label,
                                        ) {
                                            choice = Some((m.clone(), route.id.clone()));
                                        }
                                    }
                                } else if model_row(
                                    ui,
                                    m,
                                    if m == &current { I::Check } else { I::Cube },
                                    m,
                                    checks.get(m).map_or_else(|| l.t("mb_cli"), |key| l.t(key)),
                                ) {
                                    choice = Some((m.clone(), String::new()));
                                }
                            }
                            if matches.next().is_some()
                                && model_row(ui, l.t("more"), I::ChevronDown, l.t("more"), "")
                            {
                                picker.extra_rows += 100;
                            }
                        });
                    });
                    if choice.is_some() {
                        ui.close_popover();
                    }
                });
            });
        if let Some((model, provider)) = choice {
            if once {
                self.choose_next_model(model)
            } else {
                self.choose_agent_model(model, provider);
            }
            ui.request_repaint();
        }
    }
}

#[cfg(test)]
pub(super) fn check_private_profile(exe: &Path, cwd: &Path) {
    let query = Query {
        agent: Agent::Jcode,
        path: exe.into(),
        cwd: cwd.into(),
        temporary: true,
        provider: "profile:studio".into(),
        model: "claude-opus-4-6".into(),
        configured: vec!["claude-opus-4-6".into()],
        ..Default::default()
    };
    let catalog = query.fetch().expect("temporary named profile catalog");
    assert!(catalog.models.iter().any(|id| id == "claude-opus-4-6"));
    assert!(catalog.levels.contains(&Effort::High), "{catalog:?}");
    assert!(
        catalog
            .sources
            .values()
            .flatten()
            .all(|source| source.id == "profile:studio")
    );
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
            Agent::OpenCode => "decktest/local-test",
            _ => "gpt-5.5",
        }
        .into(),
        ..Default::default()
    };
    let catalog = q.fetch().expect("model list");
    if agent == Agent::Jcode {
        assert_eq!(catalog.selected, q.model);
        assert_eq!(catalog.jcode_route(&q.model, ""), Some("anthropic-api"));
        let selected = Query {
            selected_provider: "anthropic-api".into(),
            ..q.clone()
        }
        .fetch()
        .expect("selected Jcode model");
        assert_eq!(selected.selected, q.model);
        assert!(selected.levels.contains(&Effort::High), "{selected:?}");
        assert_eq!(selected.sources, catalog.sources);
    }
    if agent == Agent::OpenCode {
        assert!(catalog.models.iter().any(|id| id == "decktest/local-test"));
        assert!(catalog.levels.contains(&Effort::High));
        return;
    }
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
            "models":["demo-alpha","demo-alpha","demo-beta","demo-gamma","-invalid"]
        })).unwrap()
    }

    #[test]
    fn an_empty_custom_endpoint_never_inherits_the_public_catalog() {
        let q = Query {
            provider: "https://provider.invalid".into(),
            ..Default::default()
        };
        let mut c = sample();
        q.merge_presets(&mut c, true);
        assert!(c.models.is_empty() && c.selected.is_empty() && c.levels.is_empty());
        let mut c = sample();
        q.merge_presets(&mut c, false);
        assert!(c.models.is_empty() && c.selected.is_empty() && c.levels.is_empty());
    }

    #[test]
    fn presets_are_scoped_to_the_authenticated_endpoint() {
        let mut q = Query {
            provider: "https://example.invalid/v1".into(),
            configured: vec!["mine".into(), "demo-beta".into()],
            ..Default::default()
        };
        let mut c = sample();
        q.merge_presets(&mut c, false);
        assert!(c.models.is_empty());
        let mut c = sample();
        q.merge_presets(&mut c, true);
        assert_eq!(c.models, ["mine", "demo-beta"]);
        q.provider.clear();
        let mut c = sample();
        q.merge_presets(&mut c, true);
        assert_eq!(c.models, ["mine", "demo-beta", "demo-alpha", "demo-gamma"]);
    }
    #[test]
    fn an_explicitly_disabled_model_cannot_be_added_back_by_a_preset() {
        let q = Query {
            agent: Agent::Claude,
            configured: vec![
                "hidden".into(),
                "disabled".into(),
                "offline".into(),
                "valid".into(),
            ],
            model: "valid".into(),
            ..Default::default()
        };
        let c = q
            .decode(
                &[
                    json!({"value":"hidden","resolvedModel":"resolved-hidden","hidden":true}),
                    json!({"value":"disabled","disabled":true}),
                    json!({"value":"offline","available":false}),
                    json!({"value":"valid"}),
                ],
                &Value::Null,
                true,
            )
            .unwrap();
        assert_eq!(c.models, ["valid"]);
    }
    #[test]
    fn jcode_effort_probes_need_an_authenticated_unambiguous_route() {
        let mut c = sample();
        c.models.extend(["demo".into(), "other-free".into()]);
        let source = |id: &str| credentials::Source {
            id: id.into(),
            provider: id.into(),
            auth: "api key",
        };
        c.sources.insert("demo".into(), vec![source("a")]);
        c.sources
            .insert("other-free".into(), vec![source("opencode")]);
        assert_eq!(c.jcode_route("demo", ""), Some("a"));
        assert_eq!(c.jcode_route("other", "a"), None);
        assert_eq!(c.jcode_route("demo", "b"), None);
        assert_eq!(c.jcode_route("other-free", "opencode"), None);
        c.sources.get_mut("demo").unwrap().push(source("b"));
        assert_eq!(c.jcode_route("demo", ""), None);
        assert_eq!(c.jcode_route("demo", "b"), Some("b"));
    }
    #[test]
    fn jcode_presets_require_a_matching_route_and_keep_zen_filtering() {
        let mut q = Query {
            agent: Agent::Jcode,
            provider: "opencode".into(),
            configured: vec!["new".into(), "zen-free".into(), "big-pickle".into()],
            ..Default::default()
        };
        let mut c = sample();
        let mut sources = credentials::Sources::new();
        q.merge_jcode(&mut c, &mut sources, &Default::default());
        assert!(!c.models.contains(&"new".to_owned()));
        sources.insert(
            "demo-alpha".into(),
            vec![credentials::Source {
                id: "opencode".into(),
                provider: "Zen".into(),
                auth: "api key",
            }],
        );
        q.merge_jcode(&mut c, &mut sources, &Default::default());
        assert_eq!(c.models, ["demo-alpha", "demo-beta", "demo-gamma", "new"]);
        assert_eq!(sources["new"][0].id, "opencode");
        q.provider = "other".into();
        q.merge_jcode(&mut c, &mut sources, &Default::default());
        assert_eq!(sources["new"].len(), 1);
    }
    #[test]
    fn an_empty_filtered_catalog_does_not_add_back_the_selected_model() {
        let mut report = json!({"selected_model":"old","models":["old","other"],"routes":[
            {"model":"old","provider":"test","available":true,"method":"api key"}
        ]});
        credentials::Jcode::default().filter(&mut report);
        let c = Catalog::parse(report).unwrap();
        assert_eq!(c.selected, "old");
        assert!(c.models.is_empty());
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
        app.choose_agent_model("demo-beta".into(), "opencode".into());
        assert_eq!(app.effort, None);
        app.set_effort(Some(Effort::Xhigh));
        app.mode_override = Some(Mode::Yolo);
        app.switch(None);
        app.switch(Some(0));
        assert_eq!(app.agent_model(), "demo-beta");
        assert_eq!(app.jcode_send_provider().unwrap(), "opencode");
        assert_eq!(app.effort, Some(Effort::Xhigh));
        assert_eq!(app.mode(), Mode::Read);
    }

    #[test]
    fn saved_zen_free_model_requires_reselection_without_changing_the_draft() {
        let mut app = Deck::new();
        app.data.chats.push(serde_json::from_value(json!({"agent":"jcode","title":"demo","cwd":"demo","provider":"opencode","turns":[],"session":Agent::Jcode.key("test")})).unwrap());
        app.switch(Some(0));
        app.data.model = "demo-free".into();
        app.draft = "unsent".into();
        assert_eq!(app.jcode_send_provider(), Err("jc_zen_client_only"));
        assert_eq!(app.picker_levels(), (vec![], None));
        assert_eq!(app.agent_model(), "demo-free");
        assert_eq!(app.draft, "unsent");
        app.choose_agent_model("demo-free".into(), "other".into());
        assert_eq!(app.jcode_send_provider().unwrap(), "other");
        app.choose_agent_model("demo".into(), "opencode".into());
        assert_eq!(app.jcode_send_provider().unwrap(), "opencode");
    }

    #[test]
    fn legacy_jcode_selection_requires_one_authenticated_route() {
        let mut app = Deck::new();
        let session = Agent::Jcode.key("legacy");
        app.data.chats.push(
            serde_json::from_value(
                json!({"agent":"jcode","cwd":"demo","title":"test","session":session,"turns":[]}),
            )
            .unwrap(),
        );
        app.data
            .agents
            .session_models
            .insert(session.clone(), "demo-alpha".into());
        app.switch(Some(0));
        assert_eq!(app.jcode_send_provider(), Err("jc_choose_route"));
        let mut catalog = sample();
        let source = |id: &str| credentials::Source {
            id: id.into(),
            provider: id.into(),
            auth: "api key",
        };
        catalog
            .sources
            .insert("demo-alpha".into(), vec![source("opencode")]);
        app.agents.picker.query = Some(Query {
            agent: Agent::Jcode,
            cwd: app.data.cwd.clone(),
            legacy_selection: true,
            model: "demo-alpha".into(),
            ..Default::default()
        });
        app.agents.picker.catalog = Some(catalog);
        assert_eq!(app.jcode_send_provider().unwrap(), "opencode");
        app.agents
            .picker
            .catalog
            .as_mut()
            .unwrap()
            .sources
            .get_mut("demo-alpha")
            .unwrap()
            .push(source("antigravity"));
        assert_eq!(app.jcode_send_provider(), Err("jc_choose_route"));
        app.choose_agent_model("demo-alpha".into(), "antigravity".into());
        assert_eq!(app.jcode_send_provider().unwrap(), "antigravity");
        app.switch(None);
        assert!(app.jcode_send_provider().unwrap().is_empty());
        app.data.chats[0].provider.clear();
        app.switch(Some(0));
        assert_eq!(app.jcode_send_provider().unwrap(), "antigravity");
        app.choose_agent_model("demo-alpha".into(), "opencode".into());
        assert_eq!(app.jcode_send_provider().unwrap(), "opencode");
    }

    #[test]
    fn session_effort_takes_priority_for_the_matching_model_only() {
        let mut app = Deck::new();
        app.data.chats.push(
            serde_json::from_value(
                json!({"agent":"jcode","title":"example","turns":[],"cwd":"demo"}),
            )
            .unwrap(),
        );
        app.switch(Some(0));
        app.agents.picker.catalog = Some(sample());
        let caps = &mut app.data.chats[0].live.acp;
        caps.reported_options = true;
        caps.model = "demo-alpha".into();
        caps.levels = vec!["high".into(), "max".into()];
        caps.effort = "high".into();
        assert_eq!(
            app.picker_levels(),
            (vec![Effort::High, Effort::Max], Some(Effort::High))
        );
        app.data.chats[0].live.acp.levels.clear();
        assert_eq!(app.picker_levels(), (vec![], None));
        assert!(app.picker_status().contains("Jcode"));
        app.data.model = "demo-beta".into();
        assert!(app.session_options().is_none());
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
        let mut catalog = sample();
        catalog.models.push("demo-long-model-3.5-preview".into());
        let mut report = json!({"models":catalog.models,"routes":[
            {"provider":"Demo Cloud","method":"api key","available":true,"model":"demo-alpha"},
            {"provider":"Demo Cloud","method":"api key","available":true,"model":"demo-beta"},
            {"provider":"Local","method":"oauth","available":true,"model":"demo-beta"},
            {"provider":"Local","method":"oauth","available":true,"model":"demo-gamma"},
            {"provider":"Demo Cloud","method":"api key","available":true,"model":"demo-long-model-3.5-preview"}
        ]});
        catalog.sources = credentials::Jcode::new(
            &json!({"providers":[
                {"id":"demo-cloud","status":"available","credential_source":"environment variable"},
                {"id":"local","status":"available","credential_source":"oauth"}
            ]}),
            None,
            || false,
        )
        .filter(&mut report);
        assert_eq!(
            model_tip("demo-beta", &catalog.sources["demo-beta"][0], Lang::Zh),
            "demo-beta\nDemo Cloud · API 密钥"
        );
        app.agents.picker.catalog = Some(catalog);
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
        assert!(matches!(
            app.jcode_send_provider().unwrap().as_str(),
            "demo-cloud" | "local"
        ));
    }
}
