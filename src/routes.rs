mod advanced;
mod custom_models;
pub(crate) use custom_models::{parse as parse_model_ids, valid_model_id};
mod probe;
#[cfg(test)]
mod tests;
type ModelFetch = Receiver<(bool, Result<Vec<String>, String>)>;
use super::*;
use crate::engine::codewhale_command;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::Stdio,
    sync::mpsc::{self, Receiver},
    thread,
};
#[derive(Clone, Default)]
struct Provider {
    id: String,
    name: String,
    wire: String,
    selected_wire: String,
    alternate_url: String,
    wire_changed: bool,
    default_url: String,
    url: String,
    model: String,
    models: Vec<String>,
    manual: custom_models::ModelList,
    stored: bool,
    authenticated: bool,
    keyless: bool,
    api_key: bool,
    custom: bool,
    configured: bool,
    advanced: advanced::Advanced,
    advanced_changed: bool,
    revision: Option<[u8; 32]>,
}
const WIRE_KEYS: [&str; 5] = ["wire", "api_style", "protocol", "wire_format", "dialect"];
fn canonical_wire(wire: &str) -> &str {
    match wire
        .trim()
        .to_ascii_lowercase()
        .replace(['_', ' '], "-")
        .as_str()
    {
        "chat" | "chat-completions" | "openai" | "openai-chat" | "openai-chat-completions" => {
            "openai"
        }
        "anthropic"
        | "anthropic-messages"
        | "messages"
        | "claude"
        | "anthropic-compatible"
        | "anthropic-compat" => "anthropic",
        "responses"
        | "responses-api"
        | "openai-responses"
        | "openai-responses-api"
        | "response"
        | "response-api"
        | "openai-responses-compat"
        | "responses-compat" => "responses",
        "generate-content" | "generatecontent" | "gemini" | "google-generate-content" => {
            "generate-content"
        }
        _ => wire,
    }
}
fn wire_label(key: &str, l: Lang) -> &'static str {
    l.t(match canonical_wire(key) {
        "openai" | "openai-compatible" => "protocol_chat",
        "responses" => "protocol_responses",
        "anthropic" => "protocol_messages",
        "generate-content" => "protocol_gemini",
        "model-aware" => "protocol_model",
        _ => "protocol_default",
    })
}
impl Provider {
    fn choices(&self) -> &'static [&'static str] {
        if self.custom || self.id == "custom" {
            &["", "openai", "responses", "anthropic", "generate-content"]
        } else if !self.alternate_url.is_empty() {
            &["", "openai", "anthropic"]
        } else {
            &[]
        }
    }
    fn endpoint(&self) -> &str {
        if self.selected_wire == "anthropic" && !self.alternate_url.is_empty() {
            &self.alternate_url
        } else {
            &self.default_url
        }
    }
    fn protocol_label(&self, l: Lang) -> &'static str {
        wire_label(
            if !self.selected_wire.is_empty()
                && self.choices().contains(&self.selected_wire.as_str())
            {
                &self.selected_wire
            } else {
                &self.wire
            },
            l,
        )
    }
    fn protocol_picker(&mut self, ui: &mut Ui<'_>, l: Lang) -> bool {
        let choices = self.choices();
        let mut changed = false;
        ui.column().w_fill().gap(5).children(|ui| {
            ui.row().w_fill().gap(8).children(|ui| {
                ui.text(l.t("protocol")).font_medium();
                ui.spacer();
                if choices.is_empty() {
                    ui.text(self.protocol_label(l)).muted().text_size(13);
                } else {
                    let default = format!(
                        "{} · {}",
                        l.t("protocol_default"),
                        wire_label(&self.wire, l)
                    );
                    let items = choices
                        .iter()
                        .map(|&s| {
                            (
                                s,
                                if s.is_empty() {
                                    default.as_str()
                                } else {
                                    wire_label(s, l)
                                },
                            )
                        })
                        .collect::<Vec<_>>();
                    let mut choice = choices
                        .iter()
                        .copied()
                        .find(|&s| s == self.selected_wire)
                        .unwrap_or("");
                    if ui.select(&mut choice, &items).w(269).changed() {
                        let reset = self.url == self.endpoint();
                        self.selected_wire = choice.into();
                        self.wire_changed = true;
                        if reset {
                            self.url = self.endpoint().to_owned();
                        }
                        changed = true;
                    }
                }
            });
            ui.text(l.t(if choices.is_empty() {
                "protocol_locked"
            } else {
                "protocol_scope"
            }))
            .w_fill()
            .text_size(12)
            .muted();
        });
        changed
    }
}
#[derive(Default)]
struct Catalog {
    items: Vec<Provider>,
    active: String,
    model: String,
    path: PathBuf,
}
#[derive(Default)]
pub struct Routes {
    pub active: String,
    pub model: String,
    items: Vec<Provider>,
    path: PathBuf,
    idx: Option<usize>,
    filter: String,
    search: String,
    form: Provider,
    secret: String,
    dirty: bool,
    error: String,
    loading: Option<Receiver<Result<Catalog, String>>>,
    fetching: Option<ModelFetch>,
    saving: Option<Receiver<Result<(), String>>>,
    pending: Option<Change>,
    pending_activation: bool,
    switch_to: Option<Option<usize>>,
    advanced: bool,
    test: probe::Test,
    model_input: custom_models::ModelInput,
}
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Save,
    Activate,
    Clear,
    Remove,
}
fn output(exe: &Path, config: Option<&Path>, args: &[&str]) -> Result<String, String> {
    let mut cmd = codewhale_command(exe);
    cmd.arg("--no-project-config");
    if let Some(p) = config {
        cmd.arg("--config").arg(p);
    }
    let o = cmd
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr)
            .lines()
            .next()
            .unwrap_or_default()
            .to_string());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().into())
}
fn get<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
pub(crate) fn config_path(exe: &Path) -> Option<PathBuf> {
    let p = PathBuf::from(output(exe, None, &["config", "path"]).ok()?);
    (p.is_absolute() && !p.is_symlink()).then_some(p)
}
fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
// CodeWhale can report a stored key but explicitly mark it as not sent
// for the selected endpoint. Keep settings and the chat picker distinct.
fn auth_state(report: &str, id: &str) -> Option<(bool, bool)> {
    report.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        if fields.next()? != id {
            return None;
        }
        let stored = fields.by_ref().take(3).any(|s| s == "yes");
        let route = line.split_whitespace().nth(4).unwrap_or_default();
        let ready = match route {
            "missing" | "not-sent" | "needs-repair" => false,
            "owned-oauth-configured"
            | "external-consent-configured"
            | "external-consent"
            | "Codewhale-owned" => true,
            _ => stored,
        };
        Some((stored, ready))
    })
}
fn catalog(exe: &Path) -> Result<Catalog, String> {
    let read = |a: &[&str]| output(exe, None, a);
    let active = read(&["config", "get", "provider"])?;
    let mut model = read(&["config", "get", "model"]).unwrap_or_default();
    let path = config_path(exe).ok_or_else(String::new)?;
    let json: Value = serde_json::from_str(&read(&["providers", "export", "--json"])?)
        .map_err(|e| e.to_string())?;
    let auth = read(&["auth", "list"]).unwrap_or_default();
    let doc = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|_| String::new())?
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| String::new())?
    } else {
        toml_edit::DocumentMut::new()
    };
    let mut items = Vec::<Provider>::new();
    for route in json["routes"].as_array().ok_or_else(String::new)? {
        let id = get(route, "id");
        if !valid_id(id) {
            continue;
        }
        let supports = |key: &str| {
            route["auth"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x["kind"] == key))
        };
        let url = get(route, "endpoint").to_owned();
        let models = route["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().map(str::to_string))
            .collect();
        items.push(Provider {
            id: id.into(),
            name: get(route, "label").into(),
            wire: get(route, "wire").into(),
            models,
            default_url: url.clone(),
            url,
            model: get(route, "defaultModel").into(),
            api_key: supports("api-key"),
            keyless: supports("keyless"),
            ..Default::default()
        });
    }
    for i in 0..items.len() {
        if matches!(
            items[i].id.as_str(),
            "deepseek" | "minimax" | "modelstudio-coding-plan" | "modelstudio-token-plan"
        ) {
            let alt = format!("{}-anthropic", items[i].id);
            if let Some(v) = items.iter().find(|p| p.id == alt) {
                items[i].alternate_url = v.default_url.clone();
            }
        }
    }
    if let Some(providers) = doc.get("providers").and_then(|i| i.as_table_like()) {
        for (id, entry) in providers.iter() {
            if !valid_id(id) {
                continue;
            }
            let param = |key: &str| entry.get(key).and_then(|v| v.as_str()).unwrap_or_default();
            let same = |x: &Provider| x.id == id || (!x.custom && advanced::table_id(&x.id) == id);
            if !items.iter().any(same) && param("kind") == "openai-compatible" {
                items.push(Provider {
                    id: id.into(),
                    name: id.into(),
                    custom: true,
                    api_key: true,
                    wire: "openai-compatible".into(),
                    ..Default::default()
                });
            }
            if let Some(p) = items.iter_mut().find(|p| same(p)) {
                p.advanced = advanced::Advanced::read(entry);
                p.authenticated = !param("api_key").trim().is_empty()
                    || crate::agents::credentials::has_env(param("api_key_env"));
                for model in p.advanced.models() {
                    if !p.models.contains(model) {
                        p.models.push(model.clone());
                    }
                }
                if !param("model").is_empty() {
                    p.model = param("model").into();
                }
                p.selected_wire = canonical_wire(
                    WIRE_KEYS
                        .into_iter()
                        .map(param)
                        .find(|s| !s.is_empty())
                        .unwrap_or(""),
                )
                .into();
                p.url = p.endpoint().to_owned();
                if !param("base_url").is_empty() {
                    p.url = param("base_url").into();
                }
                p.configured = true;
            }
        }
    }
    for p in &mut items {
        p.read_models(&doc);
        p.revision = p.fingerprint(&doc);
        if p.id == active {
            if model.is_empty() {
                model.clone_from(&p.model);
            } else {
                p.model.clone_from(&model);
            }
        }
        if let Some((stored, authenticated)) = auth_state(&auth, &p.id) {
            p.stored = stored;
            p.authenticated = authenticated;
        }
        p.authenticated &= !p.advanced.keyless();
        if !p.model.is_empty() && !p.models.contains(&p.model) {
            p.models.insert(0, p.model.clone());
        }
    }
    items.sort_by_key(|p| {
        (
            p.id != active,
            !p.stored && !p.configured,
            p.name.to_lowercase(),
        )
    });
    Ok(Catalog {
        items,
        active,
        model,
        path,
    })
}
fn models(exe: &Path, id: &str, online: bool) -> Result<Vec<String>, String> {
    let mut args = vec!["models", "--provider", id, "--json"];
    if online {
        args.push("--update");
    }
    let json: Value =
        serde_json::from_str(&output(exe, None, &args)?).map_err(|e| e.to_string())?;
    Ok(json
        .as_array()
        .ok_or_else(String::new)?
        .iter()
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect())
}
fn update_key(exe: &Path, id: &str, key: &str) -> bool {
    let Ok(mut child) = codewhale_command(exe)
        .args([
            "--no-project-config",
            "auth",
            "set",
            "--provider",
            id,
            "--api-key-stdin",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let ok = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(key.as_bytes()).is_ok());
    child.wait().is_ok_and(|status| status.success()) && ok
}
fn save(exe: &Path, p: &Provider, secret: &str, what: Change, l: Lang) -> Result<(), String> {
    let fail = || l.t("route_error").to_owned();
    if !valid_id(&p.id) {
        return Err(fail());
    }
    if what == Change::Clear {
        return output(exe, None, &["auth", "clear", "--provider", &p.id])
            .map(|_| ())
            .map_err(|_| l.t("route_auth_error").to_string());
    }
    let file = config_path(exe).ok_or_else(fail)?;
    let parent = file.parent().ok_or_else(fail)?;
    fs::create_dir_all(parent).map_err(|_| fail())?;
    let before = fs::read(&file)
        .or_else(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Ok(Vec::new())
            } else {
                Err(e)
            }
        })
        .map_err(|_| fail())?;
    let current = std::str::from_utf8(&before)
        .map_err(|_| fail())?
        .parse::<toml_edit::DocumentMut>()
        .map_err(|_| fail())?;
    if p.fingerprint(&current) != p.revision {
        return Err(l.t("route_conflict").into());
    }
    // Let CodeWhale perform its own migrations and validation on a private copy first.
    let temp = tempfile::Builder::new()
        .prefix(".pilotdeck-")
        .tempdir_in(parent)
        .map_err(|_| fail())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).map_err(|_| fail())?;
    }
    let staged = temp.path().join("config.toml");
    fs::write(&staged, &before).map_err(|_| fail())?;
    let apply = |a: &[&str]| output(exe, Some(&staged), a).map_err(|_| fail());
    let key = |field: &str| format!("providers.{}.{field}", p.id);
    if what == Change::Remove {
        if !p.custom || apply(&["config", "get", "provider"])? == p.id {
            return Err(fail());
        }
        // This CLI version accepts "unset providers.<id>" without removing its table.
        let mut data = current;
        let providers = data
            .get_mut("providers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(fail)?;
        let kind = providers
            .get(&p.id)
            .and_then(|r| r.get("kind"))
            .and_then(toml_edit::Item::as_str);
        if kind != Some("openai-compatible") {
            return Err(fail());
        }
        providers.remove(&p.id);
        fs::write(&staged, data.to_string()).map_err(|_| fail())?;
        apply(&["config", "get", "provider"])?;
    } else {
        let mut doc = current;
        p.stage_provider(&mut doc, l)?;
        p.stage_models(&mut doc, l)?;
        fs::write(&staged, doc.to_string()).map_err(|_| fail())?;
        apply(&["config", "set", &key("model"), &p.model])?;
        if p.wire_changed
            && !p.selected_wire.is_empty()
            && apply(&["config", "get", &key("wire")])? != p.selected_wire
        {
            return Err(fail());
        }
        if what == Change::Activate {
            apply(&["config", "set", "provider", &p.id])?;
            if apply(&["config", "get", "provider"])? != p.id
                || apply(&["config", "get", "model"])? != p.model
            {
                return Err(fail());
            }
        }
        if apply(&["config", "get", &key("model")])? != p.model {
            return Err(fail());
        }
    }
    let after = fs::read(&staged).map_err(|_| fail())?;
    if after.is_empty() {
        return Err(fail());
    }
    let mut commit = tempfile::NamedTempFile::new_in(parent).map_err(|_| fail())?;
    commit
        .write_all(&after)
        .and_then(|_| commit.as_file().sync_all())
        .map_err(|_| fail())?;
    if file.exists() && fs::read(&file).map_err(|_| fail())? != before
        || !file.exists() && !before.is_empty()
    {
        return Err(l.t("route_conflict").into());
    }
    commit.persist(file).map_err(|_| fail())?;
    if !secret.is_empty() && what != Change::Remove && !update_key(exe, &p.id, secret) {
        return Err(l.t("route_pending").into());
    }
    Ok(())
}
impl Routes {
    pub fn load(&mut self, exe: &Path) {
        let exe = exe.to_owned();
        let (tx, rx) = mpsc::channel();
        self.test.reset();
        self.loading = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(catalog(&exe));
        });
    }
    fn fetch(&mut self, exe: &Path, online: bool) {
        let (exe, id) = (exe.to_owned(), self.form.id.clone());
        let (tx, rx) = mpsc::channel();
        self.fetching = Some(rx);
        thread::spawn(move || {
            let _ = tx.send((online, models(&exe, &id, online)));
        });
    }
    fn select(&mut self, index: Option<usize>, exe: &Path) {
        self.error.clear();
        self.search.clear();
        self.test.reset();
        self.advanced = false;
        self.secret.clear();
        self.dirty = false;
        self.idx = index;
        self.fetching = None;
        self.form = if let Some(i) = index {
            self.items[i].clone()
        } else {
            Provider {
                custom: true,
                api_key: true,
                wire: "openai-compatible".into(),
                ..Default::default()
            }
        };
        if index.is_some() {
            self.fetch(exe, false);
        }
    }
    fn choose(&mut self, ui: &mut Ui<'_>, i: Option<usize>, exe: &Path) {
        if self.dirty {
            self.switch_to = Some(i);
            ui.open_dialog("route-discard");
        } else {
            self.select(i, exe);
        }
    }
    fn confirm(&mut self, ui: &mut Ui<'_>, what: Change, l: Lang) {
        self.error.clear();
        if matches!(what, Change::Save | Change::Activate) {
            self.form.id = self.form.id.trim().to_string();
            self.form.model = self.form.model.trim().to_string();
            self.form.url = self.form.url.trim().to_string();
            self.form.prepare_models();
            if self.form.supports_models() && self.form.model.contains([',', '，', ';', '；', '、'])
            {
                self.error = l.t("route_model_one").into();
                self.advanced = false;
                return;
            }
            if self.form.advanced_changed
                && let Err(e) = self.form.advanced.validate(l)
            {
                self.error = e;
                self.advanced = true;
                return;
            }
            if self.form.advanced.keyless() && !self.secret.trim().is_empty() {
                self.error = l.t("route_bad_auth").into();
                self.advanced = false;
                return;
            }
            let url = &self.form.url;
            if !valid_id(&self.form.id)
                || self.form.model.is_empty()
                || self.form.model.starts_with('-')
                || self
                    .form
                    .model
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control())
                || (self.form.custom && url.is_empty())
                || (!url.is_empty()
                    && url != &self.form.default_url
                    && (!(url.starts_with("https://") || url.starts_with("http://"))
                        || url.contains('@')
                        || url.contains(['?', '#'])
                        || url.chars().any(char::is_whitespace)))
            {
                self.error = l.t("route_invalid").into();
                return;
            }
            if self.idx.is_none()
                && self.items.iter().any(|p| {
                    p.id.eq_ignore_ascii_case(&self.form.id)
                        || (!p.custom
                            && advanced::table_id(&p.id).eq_ignore_ascii_case(&self.form.id))
                })
            {
                self.error = l.t("route_duplicate").into();
                return;
            }
        }
        self.test.reset();
        self.pending = Some(what);
        ui.open_dialog("route-save");
    }
    fn commit(&mut self, exe: &Path, l: Lang, what: Change) {
        let exe = exe.to_owned();
        let p = self.form.clone();
        let key = std::mem::take(&mut self.secret);
        let (tx, rx) = mpsc::channel();
        self.pending_activation = what == Change::Activate;
        self.saving = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(save(&exe, &p, key.trim(), what, l));
        });
    }
}

impl Deck {
    pub fn open_routes(&mut self, ui: &mut Ui<'_>) {
        self.hub.page = "routes";
        self.routes.filter.clear();
        if !self.routes.dirty {
            if self.routes.items.is_empty() {
                self.routes.load(&self.data.exe);
            } else {
                self.routes.select(Some(0), &self.data.exe);
            }
        }
        ui.request_repaint();
    }
    pub fn poll_routes(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let r = &mut self.routes;
        r.test.poll(ui);
        if let Some(rx) = &r.loading
            && let Ok(result) = rx.try_recv()
        {
            r.loading = None;
            match result {
                Ok(data) => {
                    r.active = data.active;
                    r.model = data.model;
                    if r.dirty && r.idx.is_some() {
                        r.idx = data.items.iter().position(|item| item.id == r.form.id);
                        r.switch_to = None;
                    }
                    r.items = data.items;
                    r.path = data.path;
                    if !r.dirty && self.hub.page == "routes" {
                        let i = r.items.iter().position(|p| p.id == r.form.id).unwrap_or(0);
                        if !r.items.is_empty() {
                            r.select(Some(i), &self.data.exe);
                        }
                    }
                }
                Err(_) => r.error = l.t("route_missing").into(),
            }
        }
        if let Some(rx) = &r.fetching
            && let Ok((online, result)) = rx.try_recv()
        {
            r.fetching = None;
            match result {
                Ok(items) => {
                    for m in items {
                        if !r.form.models.contains(&m) {
                            r.form.models.push(m);
                        }
                    }
                }
                Err(_) if online => r.error = l.t("route_refresh_error").into(),
                _ => {}
            }
        }
        if let Some(rx) = &r.saving
            && let Ok(result) = rx.try_recv()
        {
            r.saving = None;
            let refresh =
                result.is_ok() || result.as_ref().is_err_and(|e| e == l.t("route_pending"));
            match result {
                Ok(()) => {
                    r.dirty = false;
                    r.error.clear();
                    ui.toast(l.t("route_saved"));
                }
                Err(e) => {
                    if e == l.t("route_pending") {
                        // The provider was written even though key storage failed.
                        r.dirty = false;
                    }
                    r.error = e.clone();
                    ui.toast(e);
                }
            }
            if refresh {
                if (r.form.id == r.active || r.pending_activation) && self.agent().native() {
                    self.data.model.clear();
                }
                self.hub = Default::default();
                self.hub.page = "routes";
                self.save_preferences();
                self.probe();
            }
        }
        if self.routes.loading.is_some()
            || self.routes.fetching.is_some()
            || self.routes.saving.is_some()
        {
            ui.request_repaint_after(Duration::from_millis(50));
        }
    }
    pub fn route_view(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let t = ui.theme();
        let r = &mut self.routes;
        let busy = r.saving.is_some() || r.loading.is_some();
        let running = self.data.any_running();
        let narrow = ui.window_size().0 < 1040.;
        let mut back = false;
        ui.row().h(50).px(14).gap(8).w_fill().children(|ui| {
            if ui
                .button(l.t("settings"))
                .ghost()
                .icon(I::ArrowLeft)
                .disabled(busy)
                .clicked()
            {
                back = true;
            }
            ui.icon(I::ChevronRight)
                .size(14)
                .text_color(t.muted_foreground);
            ui.text(l.t("routes")).font_semibold().text_size(16);
            ui.spacer();
            if busy {
                ui.spinner().size(16);
            }
            if !narrow {
                ui.text(short(&r.path.to_string_lossy(), 48))
                    .muted()
                    .text_size(12)
                    .tooltip(r.path.display());
            }
            if ui
                .button(l.t("refresh"))
                .icon(I::Refresh)
                .icon_only()
                .ghost()
                .disabled(busy || r.dirty)
                .tooltip(l.t("refresh"))
                .clicked()
            {
                r.load(&self.data.exe);
            }
        });
        line(ui);
        ui.row().fill().children(|ui| {
            ui.column()
                .w(if narrow { 195 } else { 242 })
                .h_fill()
                .p(12)
                .gap(10)
                .disabled(busy)
                .children(|ui| {
                    ui.text_input(&mut r.filter)
                        .icon(I::Search)
                        .clearable()
                        .placeholder(l.t("provider_search"))
                        .w_fill();
                    if ui.button(l.t("add_route")).icon(I::Plus).w_fill().clicked() {
                        r.choose(ui, None, &self.data.exe);
                    }
                    let filter = r.filter.to_lowercase();
                    ui.scroll().fill().gap(3).children(|ui| {
                        for i in 0..r.items.len() {
                            let item = &r.items[i];
                            if !item.name.to_lowercase().contains(&filter)
                                && !item.id.to_lowercase().contains(&filter)
                            {
                                continue;
                            }
                            let selected = r.idx == Some(i);
                            let active = item.id == r.active;
                            let resp = ui
                                .row()
                                .w_fill()
                                .gap(8)
                                .p(9)
                                .rounded(8)
                                .bg(if selected {
                                    chrome::selected(t)
                                } else {
                                    t.background
                                })
                                .hover(|s| s.bg(t.muted))
                                .children_with_response(|ui| {
                                    ui.row()
                                        .size(27, 27)
                                        .rounded(7)
                                        .center()
                                        .bg(if selected {
                                            t.accent
                                        } else {
                                            crate::chrome::panel_fill(t)
                                        })
                                        .children(|ui| {
                                            ui.text(
                                                item.name
                                                    .chars()
                                                    .next()
                                                    .unwrap_or('?')
                                                    .to_uppercase(),
                                            )
                                            .font_bold()
                                            .text_color(if selected {
                                                t.accent_foreground
                                            } else {
                                                t.foreground
                                            });
                                        });
                                    ui.column().gap(2).w_fill().children(|ui| {
                                        ui.text(&item.name).w_fill().truncate().font_medium();
                                        if active || item.configured || item.stored {
                                            ui.text(if active {
                                                l.t("route_active")
                                            } else {
                                                &item.model
                                            })
                                            .muted()
                                            .text_size(11)
                                            .w_fill()
                                            .truncate();
                                        }
                                    });
                                    if active {
                                        ui.icon(I::Check).text_color(t.success).size(16);
                                    }
                                })
                                .1;
                            if hit(ui, resp) && !selected {
                                r.choose(ui, Some(i), &self.data.exe);
                            }
                        }
                    });
                });
            ui.column().w(1).h_fill().bg(t.border);
            ui.column().fill().disabled(busy).children(|ui| {
                let pad = if narrow { 14 } else { 23 };
                if !r.error.is_empty() {
                    ui.row().w_fill().px(pad).py(8).children(|ui| {
                        ui.text(&r.error).text_color(t.danger).w_fill();
                    });
                }
                if r.form.id.is_empty() && !r.form.custom {
                    return;
                }
                let active = r.form.id == r.active;
                let mut change = None;
                let mut fetch = false;
                let mut test_model = None;
                let mut remove_model = None;
                let can_test = r.can_test();
                let mut edited = false;
                ui.key(("provider", r.idx, r.advanced), |ui| {
                    ui.scroll().fill().p(pad).gap(12).children(|ui| {
                        let f = &mut r.form;
                        ui.row().w_fill().gap(9).children(|ui| {
                            ui.text(if r.idx.is_none() {
                                l.t("add_route")
                            } else {
                                &f.name
                            })
                            .font_semibold()
                            .text_size(20)
                            .w_fill()
                            .truncate();
                            if active {
                                ui.icon(I::Check).size(16).text_color(t.success);
                                ui.text(l.t("route_active"))
                                    .text_size(12)
                                    .text_color(t.success);
                            }
                            if ui
                                .button(l.t(if r.advanced {
                                    "route_basic"
                                } else {
                                    "route_advanced"
                                }))
                                .small()
                                .outline()
                                .icon(if r.advanced {
                                    I::ArrowLeft
                                } else {
                                    I::Settings
                                })
                                .clicked()
                            {
                                r.advanced = !r.advanced;
                                r.error.clear();
                                ui.request_repaint();
                            }
                        });
                        if r.advanced {
                            edited |= f.advanced_form(ui, l);
                            return;
                        }
                        if r.idx.is_none() {
                            ui.text(l.t("route_id")).font_medium();
                            edited |= ui
                                .text_input(&mut f.id)
                                .w_fill()
                                .placeholder("my-provider")
                                .changed();
                        }
                        edited |= f.protocol_picker(ui, l);
                        ui.column()
                            .w_fill()
                            .gap(9)
                            .p(14)
                            .rounded(10)
                            .bordered()
                            .bg(t.surface)
                            .children(|ui| {
                                ui.row().w_fill().children(|ui| {
                                    ui.text(l.t("endpoint")).font_medium();
                                    ui.spacer();
                                    if !f.default_url.is_empty()
                                        && ui
                                            .button(l.t("endpoint_reset"))
                                            .ghost()
                                            .small()
                                            .clicked()
                                    {
                                        f.url = f.endpoint().to_owned();
                                        edited = true;
                                    }
                                });
                                edited |= ui
                                    .text_input(&mut f.url)
                                    .w_fill()
                                    .placeholder("https://api.example.com/v1")
                                    .clearable()
                                    .changed();
                                ui.row().w_fill().gap(6).children(|ui| {
                                    ui.icon(I::Key).size(14).text_color(t.muted_foreground);
                                    ui.text(l.t(if f.advanced.keyless() {
                                        "route_auth_off"
                                    } else if f.stored {
                                        "connected"
                                    } else if f.advanced.uses_env() {
                                        "route_env_set"
                                    } else if f.keyless {
                                        "no_key"
                                    } else if f.api_key {
                                        "missing_key"
                                    } else {
                                        "other_auth"
                                    }))
                                    .text_size(13);
                                    ui.spacer();
                                    if f.api_key
                                        && f.stored
                                        && ui
                                            .button(l.t("clear_key"))
                                            .small()
                                            .ghost()
                                            .disabled(running || r.dirty)
                                            .clicked()
                                    {
                                        change = Some(Change::Clear);
                                    }
                                });
                                if f.api_key && (!f.advanced.keyless() || !r.secret.is_empty()) {
                                    edited |= ui
                                        .text_input(&mut r.secret)
                                        .password()
                                        .revealable()
                                        .w_fill()
                                        .placeholder(l.t("secret_prompt"))
                                        .changed();
                                    ui.text(l.t("secret_note")).muted().text_size(12).w_fill();
                                }
                            });
                        ui.column()
                            .w_fill()
                            .gap(10)
                            .p(14)
                            .rounded(10)
                            .bordered()
                            .bg(t.surface)
                            .children(|ui| {
                                ui.row().w_fill().gap(8).children(|ui| {
                                    ui.text(l.t("route_model")).font_medium();
                                    if f.supports_models()
                                        && ui
                                            .button(l.t("route_add_models"))
                                            .small()
                                            .outline()
                                            .icon(I::Plus)
                                            .clicked()
                                    {
                                        r.model_input.open(ui);
                                    }
                                    ui.spacer();
                                    ui.text(format!(
                                        "{}  {}",
                                        l.t("model_catalog"),
                                        f.models.len()
                                    ))
                                    .muted()
                                    .text_size(12);
                                    if r.fetching.is_some() {
                                        ui.spinner().size(15);
                                    } else if r.idx.is_some()
                                        && icon(ui, I::Refresh, l.t("route_refresh"))
                                    {
                                        fetch = true;
                                    }
                                });
                                edited |= ui
                                    .text_input(&mut f.model)
                                    .placeholder(l.t("model_id"))
                                    .w_fill()
                                    .changed();
                                if !f.models.is_empty() {
                                    ui.text_input(&mut r.search)
                                        .icon(I::Search)
                                        .clearable()
                                        .w_fill()
                                        .placeholder(l.t("model_filter"));
                                    let query = r.search.to_lowercase();
                                    ui.scroll().w_fill().h(146).gap(2).children(|ui| {
                                        for model in &f.models {
                                            if !model.to_lowercase().contains(&query) {
                                                continue;
                                            }
                                            let selected = &f.model == model;
                                            let resp = ui
                                                .row()
                                                .w_fill()
                                                .px(10)
                                                .gap(8)
                                                .h(32)
                                                .rounded(6)
                                                .bg(if selected { t.muted } else { t.surface })
                                                .hover(|s| s.bg(t.muted))
                                                .children_with_response(|ui| {
                                                    ui.icon(I::Cube)
                                                        .size(15)
                                                        .text_color(t.muted_foreground);
                                                    ui.text(model)
                                                        .mono()
                                                        .text_size(13)
                                                        .w_fill()
                                                        .truncate();
                                                    if can_test
                                                        && !r.test.running()
                                                        && ui
                                                            .button(l.t("route_test_model"))
                                                            .small()
                                                            .ghost()
                                                            .icon(I::Play)
                                                            .icon_only()
                                                            .tooltip(l.t("route_test_model"))
                                                            .clicked()
                                                    {
                                                        test_model = Some(model.clone());
                                                    }
                                                    if selected {
                                                        ui.icon(I::Check)
                                                            .size(15)
                                                            .text_color(t.ring);
                                                    }
                                                    if f.manual.ids.contains(model)
                                                        && icon(
                                                            ui,
                                                            I::Close,
                                                            l.t("route_remove_model"),
                                                        )
                                                    {
                                                        remove_model = Some(model.clone());
                                                    }
                                                })
                                                .1;
                                            if hit(ui, resp)
                                                && test_model.is_none()
                                                && remove_model.is_none()
                                            {
                                                f.model.clone_from(model);
                                                edited = true;
                                            }
                                        }
                                    });
                                }
                            });
                        if f.custom
                            && !active
                            && r.idx.is_some()
                            && ui
                                .button(l.t("route_remove"))
                                .icon(I::Trash)
                                .ghost()
                                .disabled(running || r.dirty)
                                .clicked()
                        {
                            change = Some(Change::Remove);
                        }
                    })
                });
                if let Some(id) = remove_model {
                    r.form.remove_model(&id);
                    edited = true;
                }
                if edited {
                    r.dirty = true;
                    r.error.clear();
                    r.test.reset();
                }
                if let Some(model) = test_model
                    && r.can_test()
                {
                    r.run_test(&self.data.exe, model);
                    ui.request_repaint();
                }
                if fetch {
                    r.fetch(&self.data.exe, true);
                }
                line(ui);
                ui.column().w_fill().px(pad).py(12).gap(8).children(|ui| {
                    r.test_controls(ui, &self.data.exe, l);
                    ui.text(l.t(if running { "config_busy" } else { "route_warn" }))
                        .w_fill()
                        .muted()
                        .text_size(12);
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui
                            .button(l.t("discard"))
                            .disabled(!r.dirty)
                            .ghost()
                            .clicked()
                        {
                            r.select(r.idx, &self.data.exe);
                        }
                        ui.spacer();
                        if !active
                            && ui
                                .button(l.t("route_save"))
                                .disabled(running || !r.dirty)
                                .clicked()
                        {
                            change = Some(Change::Save);
                        }
                        if ui
                            .button(l.t(if active { "route_save" } else { "route_enable" }))
                            .primary()
                            .disabled(running || (active && !r.dirty))
                            .clicked()
                        {
                            change = Some(Change::Activate);
                        }
                    });
                });
                if let Some(action) = change {
                    r.confirm(ui, action, l);
                }
            });
        });
        if back {
            if r.dirty {
                r.switch_to = None;
                ui.open_dialog("route-discard");
            } else {
                self.hub.page = "";
                self.settings(ui);
            }
        }
    }
    pub fn route_dialogs(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        self.routes.add_models_dialog(ui, l);
        let r = &mut self.routes;
        if ui
            .alert_dialog("route-discard", l.t("route_discard"))
            .confirm(l.t("discard"))
            .cancel(l.t("cancel"))
            .confirmed()
        {
            if let Some(i) = r.switch_to.take() {
                r.select(i, &self.data.exe);
            } else {
                r.dirty = false;
                r.secret.clear();
                self.hub.page = "";
                self.settings(ui);
            }
        }
        let r = &mut self.routes;
        if let Some(action) = r.pending {
            let p = &r.form;
            let key = match action {
                Change::Clear => "clear_key",
                Change::Remove => "route_remove",
                Change::Activate => "route_enable",
                Change::Save => "route_save",
            };
            let note = match action {
                Change::Clear => l.t("clear_key_ask"),
                Change::Remove => l.t("route_delete_hint"),
                _ if r
                    .idx
                    .and_then(|i| r.items.get(i))
                    .is_some_and(|item| item.url != p.url) =>
                {
                    l.t("route_url_warn")
                }
                _ => l.t("route_key_warn"),
            };
            let desc = format!(
                "{}    /    {}\n{}\n{}\n\n{note}",
                p.id,
                p.model,
                format_args!("{}    ·    {}", p.url, p.protocol_label(l)),
                if r.secret.is_empty() {
                    ""
                } else {
                    l.t("route_setkey")
                }
            );
            let mut desc = desc;
            if matches!(action, Change::Activate | Change::Save) {
                desc.push_str(&p.model_note(l));
            }
            if matches!(action, Change::Activate | Change::Save) && p.advanced.insecure() {
                desc.push_str("\n\n");
                desc.push_str(l.t("route_insecure"));
            }
            if ui
                .alert_dialog("route-save", l.t("route_apply"))
                .description(desc)
                .cancel(l.t("cancel"))
                .confirm(l.t(key))
                .confirmed()
            {
                r.pending = None;
                if self.data.any_running() {
                    ui.toast(l.t("config_busy"));
                } else {
                    r.commit(&self.data.exe, l, action);
                }
            }
        }
    }
}

#[test]
#[ignore = "only use a temporary CODEWHALE_HOME"]
fn route_roundtrip() {
    let home = PathBuf::from(std::env::var_os("CODEWHALE_HOME").unwrap());
    assert!(home.join("route-test-marker").is_file());
    let exe = PathBuf::from(std::env::var_os("PILOTDECK_CLI").unwrap());
    let mut app = Deck::new();
    app.data.exe = exe.clone();
    app.hub.page = "routes";
    app.probe();
    let mut skin = theme(false);
    skin.motion = 0.;
    let mut ctx = cpui::Context::new(skin);
    let mut target = cpui::Offscreen::new(1180., 790., 1.).unwrap();
    for _ in 0..150 {
        ctx.frame(&mut target, &mut app);
        if app.routes.loading.is_none() && app.routes.fetching.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(app.routes.items.len() >= 45, "{}", app.routes.error);
    app.routes.path = PathBuf::from("~/.codewhale/config.toml");
    ctx.frame(&mut target, &mut app);
    crate::tests::preview(&target, "providers");
    app.data.lang = Lang::Zh;
    app.routes.select(None, &exe);
    app.routes.form.id = "my-provider".into();
    for _ in 0..4 {
        ctx.frame(&mut target, &mut app);
    }
    crate::tests::preview(&target, "newprotocol");
    for phase in 0..5 {
        ctx.input.pointer = Some((1020., 253.));
        ctx.input.pressed = phase == 1;
        ctx.input.down = phase == 1;
        ctx.input.released = phase == 2;
        ctx.frame(&mut target, &mut app);
    }
    crate::tests::preview(&target, "wiremenu");
    for phase in 0..5 {
        ctx.input.pointer = Some((1020., 346.));
        ctx.input.pressed = phase == 1;
        ctx.input.down = phase == 1;
        ctx.input.released = phase == 2;
        ctx.frame(&mut target, &mut app);
    }
    assert_eq!(app.routes.form.selected_wire, "responses");
    assert!(app.routes.dirty && app.routes.form.wire_changed);
    let before = catalog(&exe).unwrap();
    assert_eq!(before.path, home.join("config.toml"));
    let mut new = before
        .items
        .iter()
        .find(|r| r.id == "openai")
        .unwrap()
        .clone();
    new.model = "gpt-5.5".into();
    save(&exe, &new, "", Change::Save, Lang::En).unwrap();
    assert_eq!(catalog(&exe).unwrap().active, before.active);
    let new = catalog(&exe)
        .unwrap()
        .items
        .into_iter()
        .find(|p| p.id == new.id)
        .unwrap();
    save(&exe, &new, "", Change::Activate, Lang::En).unwrap();
    let check = catalog(&exe).unwrap();
    assert_eq!(check.active, new.id);
    assert_eq!(check.model, new.model);
    assert!(update_key(&exe, &new.id, "mock-api-key-1234"));
    assert!(
        catalog(&exe)
            .unwrap()
            .items
            .iter()
            .find(|r| r.id == "openai")
            .unwrap()
            .stored
    );
    save(&exe, &new, "", Change::Clear, Lang::En).unwrap();
    assert!(
        !catalog(&exe)
            .unwrap()
            .items
            .iter()
            .find(|r| r.id == "openai")
            .unwrap()
            .stored
    );
    let mut demo = Provider {
        id: "pilotdeck-local".into(),
        custom: true,
        url: "http://127.0.0.1:18765/v1".into(),
        model: "trial".into(),
        ..Default::default()
    };
    save(&exe, &demo, "", Change::Save, Lang::En).unwrap();
    for protocol in ["responses", "anthropic", "generate-content", "openai", ""] {
        demo = catalog(&exe)
            .unwrap()
            .items
            .into_iter()
            .find(|p| p.id == demo.id)
            .unwrap();
        demo.selected_wire = protocol.into();
        demo.wire_changed = true;
        save(&exe, &demo, "", Change::Save, Lang::En).unwrap();
        let refreshed = catalog(&exe).unwrap();
        assert_eq!(
            refreshed
                .items
                .iter()
                .find(|p| p.id == demo.id)
                .unwrap()
                .selected_wire,
            protocol
        );
    }
    let demo = catalog(&exe)
        .unwrap()
        .items
        .into_iter()
        .find(|p| p.id == demo.id)
        .unwrap();
    save(&exe, &demo, "", Change::Remove, Lang::En).unwrap();
    assert!(!catalog(&exe).unwrap().items.iter().any(|r| r.id == demo.id));
    let original = catalog(&exe)
        .unwrap()
        .items
        .into_iter()
        .find(|p| p.id == before.active)
        .unwrap();
    save(&exe, &original, "", Change::Activate, Lang::En).unwrap();
    assert_eq!(catalog(&exe).unwrap().active, before.active);
    assert_eq!(
        output(&exe, None, &["config", "get", "allow_shell"]).unwrap(),
        "false"
    );
}

impl Routes {
    #[cfg(test)]
    pub(crate) fn authenticated_fixture(&mut self, id: &str) {
        self.active = id.into();
        self.items.push(Provider {
            id: id.into(),
            authenticated: true,
            ..Default::default()
        });
    }

    pub(crate) fn authenticated(&self, provider: &str) -> bool {
        let id = if provider.is_empty() {
            self.active.as_str()
        } else {
            provider
        };
        self.items.iter().any(|p| p.id == id && p.authenticated)
    }
    pub fn options<'a>(
        &'a self,
        id: &str,
        default: &'a [String],
    ) -> impl Iterator<Item = &'a String> {
        let active = id.is_empty() || id == self.active;
        let provider = self
            .items
            .iter()
            .find(|p| p.id == if active { &self.active } else { id });
        let base = if active {
            default
        } else {
            provider.map(|p| p.models.as_slice()).unwrap_or_default()
        };
        base.iter().chain(
            provider
                .into_iter()
                .flat_map(|p| {
                    p.manual
                        .ids
                        .iter()
                        .chain(p.advanced.models().filter(|m| !p.manual.ids.contains(m)))
                })
                .filter(move |m| !base.contains(m)),
        )
    }
}

#[test]
fn protocol_choices_follow_the_route() {
    let mut provider = Provider {
        wire: "chat-completions".into(),
        id: "openai".into(),
        ..Default::default()
    };
    assert!(provider.choices().is_empty());
    provider.custom = true;
    assert!(provider.choices().contains(&"generate-content"));
    assert_eq!(canonical_wire("anthropic_messages"), "anthropic");
    assert_eq!(canonical_wire("OpenAI Responses"), "responses");
    provider.custom = false;
    provider.id = "deepseek".into();
    provider.alternate_url = "https://example.invalid/anthropic".into();
    assert!(!provider.choices().contains(&"responses"));
    provider.selected_wire = "anthropic".into();
    assert_eq!(provider.endpoint(), provider.alternate_url);
}

use crate::manage::assistant::{Plan, Review};

pub(crate) struct ModelChange {
    provider: Provider,
    what: Change,
}
impl ModelChange {
    pub fn apply(&self, exe: &Path, key: &str, l: Lang) -> Result<(), String> {
        save(exe, &self.provider, key.trim(), self.what, l)
    }
}
pub(crate) fn model_plan(exe: &Path, input: &Value, l: Lang) -> Result<Plan, String> {
    let err = || l.t("route_invalid").to_owned();
    let catalog = catalog(exe).map_err(|_| l.t("route_missing"))?;
    let id = get(input, "provider");
    if input["operation"] == "list" {
        let list=catalog.items.iter().filter(|p|id.is_empty()||id==p.id).map(|p|{
            let mut item=serde_json::json!({"provider":p.id,"model":p.model,"active":catalog.active==p.id,"protocols":p.choices()});
            if !id.is_empty(){item["models"]=serde_json::json!(p.models);}
            item
        }).collect();
        return Ok(Plan::List(Value::Array(list)));
    }
    if !valid_id(id) {
        return Err(err());
    }
    let mut p = catalog
        .items
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id))
        .unwrap_or_else(|| Provider {
            id: id.into(),
            custom: true,
            api_key: true,
            ..Default::default()
        });
    if p.id != id {
        return Err(err());
    }
    let (what, verb) = match get(input, "operation") {
        "remove" if p.custom && p.configured && p.id != catalog.active => {
            (Change::Remove, "route_remove")
        }
        "activate" => (Change::Activate, "route_enable"),
        "save" => (Change::Save, "route_save"),
        _ => return Err(err()),
    };
    if what != Change::Remove {
        if let Some(model) = input["model"].as_str() {
            p.model = model.trim().into();
        }
        if let Some(wire) = input["protocol"].as_str() {
            if !p.choices().contains(&wire) {
                return Err(err());
            }
            let reset = p.url == p.endpoint();
            p.wire_changed = p.selected_wire != wire;
            p.selected_wire = wire.into();
            if reset {
                p.url = p.endpoint().into();
            }
        }
        if let Some(url) = input["base_url"].as_str() {
            p.url = url.trim().into();
        }
        if p.model.is_empty()
            || p.model.starts_with('-')
            || p.model.chars().any(char::is_whitespace)
            || (p.custom && p.url.is_empty())
            || (!p.url.is_empty()
                && (!(p.url.starts_with("https://") || p.url.starts_with("http://"))
                    || p.url.contains(['@', '?', '#'])
                    || p.url.chars().any(char::is_whitespace)))
        {
            return Err(err());
        }
    }
    let mut r = Review::new(
        "routes",
        verb,
        if what == Change::Remove {
            "route_delete_hint"
        } else {
            "route_url_warn"
        },
    );
    r.add("route_id", id);
    r.add("route_model", &p.model);
    r.add("protocol", p.protocol_label(l));
    r.add("endpoint", &p.url);
    r.key = what != Change::Remove && p.api_key;
    Ok(Plan::Model(r, Box::new(ModelChange { provider: p, what })))
}
