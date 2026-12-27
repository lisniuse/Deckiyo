mod features;
mod preferences;
mod report;
mod skill_scan;
use super::*;
#[cfg(test)]
pub(crate) use report::test_reports;
use serde_json::Value as V;
pub(crate) use skill_scan::KEY as SKILL_SCAN;
use std::{
    collections::BTreeMap,
    path::Path,
    process::Stdio,
    sync::mpsc::{self, Receiver},
    thread,
};

#[derive(Default)]
pub struct Hub {
    pub page: &'static str,
    pub query: String,
    data: V,
    loading: Option<Receiver<Result<V, String>>>,
    error: String,
    item: String,
    group: &'static str,
    edits: BTreeMap<String, String>,
    saving: Option<String>,
    pub changed: Option<String>,
    pending: Option<Change>,
    tab: &'static str,
    report: Option<report::Report>,
}

enum Change {
    SkillScan {
        file: PathBuf,
        expected: Option<bool>,
        value: Option<bool>,
    },
    Setting {
        key: String,
        value: Option<String>,
    },
    Feature {
        key: String,
        enabled: bool,
    },
}

impl Change {
    fn key(&self) -> &str {
        match self {
            Self::SkillScan { .. } => SKILL_SCAN,
            Self::Setting { key, .. } | Self::Feature { key, .. } => key,
        }
    }
    fn apply(&self, exe: &Path, cwd: &Path, l: Lang) -> Result<(), String> {
        match self {
            Self::SkillScan {
                file,
                expected,
                value,
            } => {
                if routes::config_path(exe).as_ref() != Some(file) {
                    return Err(l.t("route_conflict").into());
                }
                skill_scan::save(file, *expected, *value).map_err(|key| l.t(key).into())
            }
            Self::Feature { key, enabled } => {
                features::apply(exe, cwd, key, &enabled.to_string(), l)
            }
            Self::Setting { key, value } => {
                if let Some(value) = value {
                    raw(exe, cwd, &["config", "set", key, value])?;
                } else {
                    raw(exe, cwd, &["config", "unset", key])?;
                }
                Ok(())
            }
        }
    }
}

fn array(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn val<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn label(v: &V) -> String {
    match v {
        V::String(s) => s.clone(),
        V::Null => String::new(),
        _ => v.to_string(),
    }
}
fn raw(exe: &Path, cwd: &Path, args: &[&str]) -> Result<String, String> {
    let o = engine::codewhale_command(exe)
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
    if o.status.success() {
        Ok(out)
    } else {
        Err(if err.is_empty() { out } else { err })
    }
}
fn json(exe: &Path, cwd: &Path, args: &[&str]) -> Result<V, String> {
    serde_json::from_str(&raw(exe, cwd, args)?).map_err(|e| e.to_string())
}
fn collect(exe: &Path, cwd: &Path) -> Result<V, String> {
    let mut manifest = json(exe, cwd, &["docs-manifest"])?;
    if let Some(obj) = manifest.as_object_mut() {
        obj.retain(|k, _| {
            matches!(
                k.as_str(),
                "config" | "providers" | "permissions" | "hooks" | "features"
            )
        });
    }
    if let Ok(schema) = json(exe, cwd, &["config", "schema"]) {
        manifest["schema"] = schema["properties"].clone();
    }
    match json(exe, cwd, &["config", "list", "--json"]) {
        Ok(settings) => manifest["effective"] = settings,
        Err(e) => manifest["cfg_error"] = e.into(),
    }
    // Some manifest rows only advertise interactive shortcuts. They are
    // not preferences and cannot be edited or applied from this page.
    if let Some(rows) = manifest["effective"].as_array_mut() {
        rows.retain(|row| {
            !matches!(
                val(row, "key"),
                "goal_command"
                    | "mcp_open"
                    | "mcp_diagnose"
                    | "mcp_reconnect"
                    | "plugins_open"
                    | "sandbox_details"
                    | "workflow"
            )
        });
    }
    if let Some(rows) = manifest["effective"].as_array_mut() {
        rows.retain(|v| val(v, "key") != SKILL_SCAN);
        if let Some(row) = routes::config_path(exe).and_then(|file| skill_scan::row(&file)) {
            rows.push(row);
        } else {
            manifest["skill_scan_error"] = true.into();
        }
    }
    if let Ok(v) = features::flags(exe, cwd) {
        manifest["live_flags"] = v;
    }
    Ok(manifest)
}
impl Hub {
    pub(crate) fn engine_config(&self) -> bool {
        self.page == "config" && !self.tab.is_empty()
    }
    pub fn show_config(&mut self, exe: &Path, cwd: &Path) {
        self.page = "config";
        self.tab = "configuration";
        self.query.clear();
        if self.loading.is_none() {
            self.reload(exe, cwd, None, Lang::default());
        }
    }
    fn reload(&mut self, exe: &Path, cwd: &Path, mutation: Option<Change>, l: Lang) {
        let (exe, cwd) = (exe.to_owned(), cwd.to_owned());
        let (tx, rx) = mpsc::channel();
        self.saving = mutation.as_ref().map(|change| change.key().to_owned());
        self.loading = Some(rx);
        self.error.clear();
        self.item.clear();
        thread::spawn(move || {
            let run = || {
                if let Some(change) = mutation {
                    change.apply(&exe, &cwd, l)?;
                }
                collect(&exe, &cwd)
            };
            let _ = tx.send(run());
        });
    }
    pub fn poll(&mut self, ui: &mut Ui<'_>) {
        if let Some(rx) = &self.loading
            && let Ok(result) = rx.try_recv()
        {
            self.loading = None;
            match result {
                Ok(data) => {
                    self.data = data;
                    if let Some(key) = self.saving.take() {
                        self.edits.remove(&key);
                        self.changed = Some(key);
                    }
                }
                Err(e) => self.error = e,
            }
            ui.request_repaint();
        }
        if self.loading.is_some() {
            ui.request_repaint_after(Duration::from_millis(70));
        }
    }
    fn confirm(&mut self, ui: &mut Ui<'_>, change: Change) {
        self.pending = Some(change);
        ui.open_dialog("apply-native");
    }
    pub fn view(&mut self, ui: &mut Ui<'_>, s: &state::Store, models: &[String]) {
        let l = s.lang;
        ui.row().w_fill().px(16).h(49).gap(8).children(|ui| {
            if icon(ui, I::ArrowLeft, l.t("back")) {
                self.page = "";
                ui.request_repaint();
            }
            if !self.page.is_empty() {
                ui.text(l.t(self.page)).font_semibold().text_size(16);
            }
            if self.loading.is_some() {
                ui.spinner().size(16);
            }
            ui.spacer();
            ui.text_input(&mut self.query)
                .icon(I::Search)
                .clearable()
                .w(210)
                .placeholder(l.t("filter"));
            if icon(ui, I::Refresh, l.t("refresh")) && self.loading.is_none() {
                self.reload(&s.exe, &s.cwd, None, l);
            }
        });
        line(ui);
        if !self.error.is_empty() {
            let danger = ui.theme().danger;
            ui.text(&self.error)
                .text_color(danger)
                .w_fill()
                .line_clamp(3)
                .selectable();
        }
        if s.any_running() {
            ui.row().w_fill().px(16).pt(8).children(|ui| {
                ui.text(l.t("config_busy")).text_size(12).muted().w_fill();
            });
        }
        self.config(ui, s, models);
    }
    fn config(&mut self, ui: &mut Ui<'_>, s: &state::Store, models: &[String]) {
        let l = s.lang;
        let tabs = [
            ("configuration", l.t("configuration")),
            ("providers", l.t("providers")),
            ("features", l.t("features")),
            ("permissions", l.t("permissions")),
            ("hooks", l.t("hooks")),
        ];
        ui.row().w_fill().px(14).py(10).gap(8).children(|ui| {
            if ui.select(&mut self.tab, &tabs).w(176).changed() {
                self.item.clear();
                self.query.clear();
            }
            ui.spacer();
            if self.tab == "configuration"
                && ui
                    .button(l.t("diagnose"))
                    .ghost()
                    .icon(I::ShieldCheck)
                    .clicked()
            {
                self.diagnose(ui, s);
            }
        });
        if self.tab == "features" {
            if self.data["live_flags"].is_array() {
                self.features(ui, l, s.any_running());
            } else if self.loading.is_none() {
                ui.text(l.t("no_match")).muted();
            }
            return;
        }
        if self.tab != "configuration" {
            let query = self.query.to_lowercase();
            ui.key(self.tab, |ui| {
                ui.scroll().fill().px(15).gap(10).children(|ui| {
                    for row in array(&self.data[self.tab]) {
                        if !query.is_empty() && !row.to_string().to_lowercase().contains(&query) {
                            continue;
                        }
                        ui.column()
                            .w_fill()
                            .p(12)
                            .rounded(8)
                            .bordered()
                            .gap(6)
                            .children(|ui| {
                                let title = match self.tab {
                                    "providers" => val(row, "label"),
                                    "permissions" => val(row, "tool"),
                                    _ => val(row, "name"),
                                };
                                ui.text(title).font_semibold().w_fill().selectable();
                                let mut field = |name: &'static str, value: &str| {
                                    if value.is_empty() {
                                        return;
                                    }
                                    ui.row().w_fill().gap(8).items_start().children(|ui| {
                                        ui.text(l.t(name)).text_size(12).w(136).muted();
                                        ui.text(value).text_size(13).w_fill().selectable();
                                    });
                                };
                                match self.tab {
                                    "providers" => {
                                        field("default_model", val(row, "default_model"));
                                        field("endpoint", val(row, "endpoint"));
                                        field("provider_protocol", val(row, "wire"));
                                        field(
                                            "credential_vars",
                                            &array(&row["env_vars"])
                                                .iter()
                                                .filter_map(V::as_str)
                                                .collect::<Vec<_>>()
                                                .join(" · "),
                                        );
                                    }
                                    "permissions" => {
                                        let actions = array(&row["actions"])
                                            .iter()
                                            .filter_map(|item| item["action"].as_str())
                                            .collect::<Vec<_>>()
                                            .join(" · ");
                                        field("supported_actions", &actions);
                                    }
                                    _ => field("hook_kind", val(row, "steering")),
                                }
                            });
                    }
                });
            });
            return;
        }
        self.preferences(ui, s, models);
    }
    pub fn dialogs(&mut self, ui: &mut Ui<'_>, s: &state::Store) {
        self.report_dialog(ui, s.lang);
        let Some(change) = self.pending.as_ref() else {
            return;
        };
        let l = s.lang;
        let (title, next) = match change {
            Change::Feature { key, enabled } => (
                features::title(key, l),
                l.t(if *enabled { "option_on" } else { "option_off" })
                    .to_string(),
            ),
            Change::SkillScan { value, .. } => (
                preferences::describe(SKILL_SCAN, l).1,
                l.t(match value {
                    Some(true) => "option_on",
                    Some(false) => "option_off",
                    None => "reset",
                })
                .to_owned(),
            ),
            Change::Setting { key, value } => (
                preferences::describe(key, l).1,
                value
                    .as_ref()
                    .map(|v| preferences::localized(v, l))
                    .unwrap_or_else(|| l.t("reset").into()),
            ),
        };
        if ui
            .alert_dialog("apply-native", l.t("confirm_config"))
            .description(format!("{title}  →  {next}"))
            .confirm(l.t("apply"))
            .cancel(l.t("cancel"))
            .confirmed()
        {
            let change = self.pending.take();
            if s.any_running() {
                ui.toast(l.t("config_busy"));
            } else {
                self.reload(&s.exe, &s.cwd, change, l);
            }
            ui.request_repaint();
        } else if !ui.is_dialog_open("apply-native") {
            self.pending = None;
        }
    }
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        if self.loading.is_some() {
            return false;
        }
        assert!(self.error.is_empty(), "{}", self.error);
        assert!(!array(&self.data["live_flags"]).is_empty());
        assert!(array(&self.data["effective"]).len() >= 100);
        for entry in array(&self.data["config"]) {
            let key = val(entry, "key");
            assert_ne!(preferences::describe(key, Lang::Zh).1, key);
        }
        assert!(self.data.get("cli").is_none() && self.data.get("slash_commands").is_none());
        true
    }
}
