mod features;
mod preferences;
use super::*;
use crate::console::Terminal;
use serde_json::Value as V;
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
    pub term: Option<Terminal>,
    pub query: String,
    data: V,
    loading: Option<Receiver<Result<V, String>>>,
    error: String,
    menu: Vec<Cmd>,
    pick: usize,
    item: String,
    group: &'static str,
    edits: BTreeMap<String, String>,
    saving: Option<String>,
    pub changed: bool,
    fields: BTreeMap<String, String>,
    extras: String,
    pending: Option<Action>,
    tab: &'static str,
    slash_filter: String,
    cli_help: String,
    help_rx: Option<Receiver<Result<String, String>>>,
}
#[derive(Clone)]
struct Cmd {
    path: String,
    description: String,
    args: Vec<V>,
}
impl Cmd {
    fn collect(node: &V, path: String, items: &mut Vec<Self>) {
        items.push(Self {
            path: path.clone(),
            description: val(node, "about").into(),
            args: array(&node["args"]).to_owned(),
        });
        for sub in array(&node["subcommands"]) {
            let name = val(sub, "name");
            if !name.is_empty() {
                Self::collect(sub, format!("{} {}", path, name).trim().into(), items);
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
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let o = cmd
        .current_dir(cwd)
        .env("NO_COLOR", "1")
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
    if let Ok(schema) = json(exe, cwd, &["config", "schema"]) {
        manifest["schema"] = schema["properties"].clone();
    }
    // These commands delegate argument parsing to separate CodeWhale parsers.
    if let Some(children) = manifest["cli"]["subcommands"].as_array_mut() {
        for node in children {
            let name = val(node, "name").to_owned();
            let flag = match name.as_str() {
                "sessions" | "agents" => "help",
                "mcp" | "plugins" | "sandbox" | "features" => "--help",
                _ => continue,
            };
            let Ok(help) = raw(exe, cwd, &[&name, flag]) else {
                continue;
            };
            if let Some((_, commands)) = help.split_once("Commands:") {
                let mut existing = array(&node["subcommands"]).to_owned();
                for line in commands
                    .trim_start_matches(['\r', '\n'])
                    .lines()
                    .take_while(|s| s.starts_with("  "))
                {
                    let Some(sub) = line.split_whitespace().next() else {
                        continue;
                    };
                    if sub == "help"
                        || !sub.chars().all(|x| x.is_ascii_lowercase() || x == '-')
                        || existing.iter().any(|x| val(x, "name") == sub)
                    {
                        continue;
                    }
                    existing.push(serde_json::json!({"name":sub,"about":line.trim(),"args":[]}));
                }
                node["subcommands"] = V::Array(existing);
            }
        }
    }
    match json(exe, cwd, &["config", "list", "--json"]) {
        Ok(settings) => manifest["effective"] = settings,
        Err(e) => manifest["cfg_error"] = e.into(),
    }
    if let Ok(v) = features::flags(exe, cwd) {
        manifest["live_flags"] = v;
    }
    Ok(manifest)
}
enum Action {
    Run(Vec<String>, String, bool),
    Set(Vec<String>),
}
fn sensitive(id: &str) -> bool {
    matches!(
        id,
        "api_key"
            | "auth_token"
            | "access_token"
            | "password"
            | "token"
            | "secret"
            | "client_secret"
            | "refresh_token"
    )
}
fn render_args(
    ui: &mut Ui<'_>,
    args: &[V],
    fields: &mut BTreeMap<String, String>,
    lang: Lang,
) -> (Vec<String>, bool) {
    let mut options = vec![];
    let mut pos = vec![];
    let mut valid = true;
    for a in args {
        let id = val(a, "id");
        if id == "args" {
            continue;
        }
        let name = val(a, "long");
        let key = if name.is_empty() {
            id.to_owned()
        } else {
            format!("--{name}")
        };
        let req = a["required"] == true;
        let choices = array(&a["possible_values"]);
        let flag = choices.len() == 2
            && choices.contains(&V::from(true.to_string()))
            && name != "telemetry"
            && !name.is_empty();
        let entry = fields.entry(key.clone()).or_default();
        ui.key(&key, |ui| {
            ui.column().gap(4).w_fill().children(|ui| {
                if sensitive(id) {
                    ui.text(format!("{key}  ·  {}", lang.t("sensitive_input")))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    return;
                }
                if flag {
                    let mut value = entry == "true";
                    if ui.checkbox(&mut value, &key).changed() {
                        *entry = if value { "true".into() } else { String::new() };
                    }
                    if value {
                        options.push(key.clone());
                    }
                } else {
                    ui.text(if req { format!("{key} *") } else { key.clone() })
                        .mono()
                        .text_size(13);
                    if choices.is_empty() {
                        ui.text_input(entry)
                            .aria_label(&key)
                            .placeholder(label(&a["value_names"][0]))
                            .w_fill();
                    } else {
                        let mut values = vec![(String::new(), "—".to_string())];
                        values.extend(choices.iter().map(|v| (label(v), label(v))));
                        ui.select(entry, &values).w_fill();
                    }
                    if !entry.is_empty() {
                        if name.is_empty() {
                            pos.push(entry.clone());
                        } else {
                            options.extend([key.clone(), entry.clone()]);
                        }
                    } else if req {
                        valid = false;
                    }
                }
                let help = val(a, "help");
                if !help.is_empty() {
                    ui.text(help).text_size(12).muted().w_fill();
                }
            });
        });
    }
    options.extend(pos);
    (options, valid)
}
impl Hub {
    pub fn show(&mut self, key: &'static str, exe: &Path, cwd: &Path) {
        if key == "terminal"
            && let Some(term) = &mut self.term
        {
            term.focus = true;
        }
        self.page = key;
        self.query.clear();
        self.item.clear();
        self.error.clear();
        if key == "config" {
            self.tab = "configuration";
        }
        if self.loading.is_none() && (self.data.is_null() || key == "config") {
            self.reload(exe, cwd, None, Lang::default());
        }
    }
    fn reload(&mut self, exe: &Path, cwd: &Path, mutation: Option<Vec<String>>, l: Lang) {
        let (exe, cwd) = (exe.to_owned(), cwd.to_owned());
        let (tx, rx) = mpsc::channel();
        self.saving = mutation.as_ref().and_then(|args| args.get(2).cloned());
        self.loading = Some(rx);
        self.error.clear();
        self.item.clear();
        thread::spawn(move || {
            let run = || {
                if let Some(args) = mutation {
                    let args = args.iter().map(String::as_str).collect::<Vec<_>>();
                    if args[0] == "features" {
                        features::apply(&exe, &cwd, args[2], args[3], l)?;
                    } else {
                        raw(&exe, &cwd, &args)?;
                    }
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
                    self.menu.clear();
                    Cmd::collect(&data["cli"], String::new(), &mut self.menu);
                    self.pick = self.pick.min(self.menu.len().saturating_sub(1));
                    self.data = data;
                    if let Some(key) = self.saving.take() {
                        self.edits.remove(&key);
                        self.changed = true;
                    }
                }
                Err(e) => self.error = e,
            }
            ui.request_repaint();
        }
        if let Some(rx) = &self.help_rx
            && let Ok(result) = rx.try_recv()
        {
            self.help_rx = None;
            self.cli_help = result.unwrap_or_else(|e| e);
        }
        if let Some(t) = &mut self.term {
            t.poll();
            if t.exit.is_none() {
                ui.request_repaint_after(Duration::from_millis(if self.page == "terminal" {
                    35
                } else {
                    160
                }));
            }
        }
        if self.loading.is_some() || self.help_rx.is_some() {
            ui.request_repaint_after(Duration::from_millis(70));
        }
    }
    fn select_cmd(&mut self, i: usize, exe: &Path, cwd: &Path) {
        self.pick = i;
        self.fields.clear();
        self.extras.clear();
        self.cli_help.clear();
        let (exe, cwd) = (exe.to_owned(), cwd.to_owned());
        let path = self.menu[i].path.to_owned();
        let (tx, rx) = mpsc::channel();
        self.help_rx = Some(rx);
        thread::spawn(move || {
            let mut args = path.split_whitespace().collect::<Vec<_>>();
            args.push("--help");
            let _ = tx.send(raw(&exe, &cwd, &args));
        });
    }
    pub fn busy(&self) -> bool {
        self.term.as_ref().is_some_and(|t| t.exit.is_none())
    }
    fn confirm(&mut self, ui: &mut Ui<'_>, a: Action, l: Lang) {
        if self.busy() {
            ui.toast(l.t("running_cli"));
            return;
        }
        self.pending = Some(a);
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
            if self.page != "terminal" {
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
            } else {
                ui.spacer();
                if let Some(t) = &mut self.term {
                    ui.text(&t.name).text_size(12).muted().truncate().w(120);
                    if t.interactive
                        && t.exit.is_none()
                        && ui.button(l.t("slash")).icon(I::Terminal).ghost().clicked()
                    {
                        self.slash_filter.clear();
                        ui.open_dialog("slash");
                    }
                    if icon(ui, I::Copy, l.t("terminal_copy")) {
                        ui.copy_text(t.text());
                        ui.toast(l.t("copied"));
                    }
                    if let Some(status) = &t.exit {
                        ui.text(format!("{} {status}", l.t("exited"))).muted();
                        if icon(ui, I::Close, l.t("terminal_clear")) {
                            self.term = None;
                        }
                    } else if ui.button(l.t("end_cli")).icon(I::Stop).ghost().clicked() {
                        ui.open_dialog("quit-cli");
                    }
                }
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
        match self.page {
            "terminal" => self.terminal(ui, l, &chrome::chosen(s, s.dark).ansi),
            "commands" => self.commands(ui, s),
            "config" => self.config(ui, s, models),

            _ => {}
        }
    }
    fn commands(&mut self, ui: &mut Ui<'_>, s: &state::Store) {
        if self.menu.is_empty() {
            return;
        }
        let l = s.lang;
        let t = ui.theme();
        let query = self.query.to_lowercase();
        ui.row().fill().children(|ui| {
            ui.scroll().w(218).h_fill().p(9).gap(3).children(|ui| {
                for i in 0..self.menu.len() {
                    let entry = &self.menu[i];
                    if !query.is_empty()
                        && !entry.path.contains(&query)
                        && !entry.description.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    let path = if i == 0 { "codewhale" } else { &entry.path };
                    let (_, r) = ui
                        .row()
                        .w_fill()
                        .h(32)
                        .rounded(6)
                        .px(9)
                        .bg(if self.pick == i {
                            t.muted
                        } else {
                            t.background
                        })
                        .hover(|a| a.bg(t.muted))
                        .children_with_response(|ui| {
                            ui.text(path).mono().text_size(13).w_fill().truncate();
                        });
                    if hit(ui, r) {
                        self.select_cmd(i, &s.exe, &s.cwd);
                    }
                }
            });
            ui.column().w(1).h_fill().bg(t.border);
            let cmd = self.menu[self.pick].clone();
            ui.column().fill().children(|ui| {
                ui.row().w_fill().gap(8).p(14).children(|ui| {
                    ui.text(format!("codewhale {}", cmd.path))
                        .w_fill()
                        .truncate()
                        .font_semibold()
                        .mono();
                    if ui.button(l.t("usage")).icon(I::Help).small().clicked() {
                        let fields = std::mem::take(&mut self.fields);
                        let extra = std::mem::take(&mut self.extras);
                        self.select_cmd(self.pick, &s.exe, &s.cwd);
                        self.fields = fields;
                        self.extras = extra;
                        ui.open_dialog("cli-help");
                    }
                });
                let mut args = cmd
                    .path
                    .split_whitespace()
                    .map(String::from)
                    .collect::<Vec<_>>();
                let mut valid = false;
                ui.key(("cmd", self.pick), |ui| {
                    ui.scroll().fill().px(16).pb(15).gap(12).children(|ui| {
                        if !cmd.description.is_empty() {
                            ui.text(&cmd.description).w_fill().muted();
                        }
                        let fields = if cmd.args.is_empty()
                            || cmd.args.iter().any(|v| val(v, "id") == "args")
                        {
                            forwarded(&self.cli_help, &cmd.args)
                        } else {
                            cmd.args.clone()
                        };
                        let (values, ok) = render_args(ui, &fields, &mut self.fields, l);
                        valid = ok;
                        args.extend(values);
                        ui.text(l.t("one_per_line")).w_fill().font_medium();
                        ui.textarea(&mut self.extras).w_fill().mono().max_rows(10);
                        ui.text(l.t("no_secret")).text_size(12).muted();
                        args.extend(
                            self.extras
                                .lines()
                                .filter(|s| !s.is_empty())
                                .map(String::from),
                        );
                        if fields.len() <= 1 {
                            ui.text(&self.cli_help)
                                .mono()
                                .text_size(12)
                                .w_fill()
                                .selectable();
                        }
                    })
                });
                line(ui);
                ui.row().p(14).w_fill().gap(8).children(|ui| {
                    ui.text(preview(&args))
                        .w_fill()
                        .truncate()
                        .mono()
                        .text_size(12)
                        .muted();
                    if ui
                        .button(l.t("execute"))
                        .primary()
                        .icon(I::Play)
                        .disabled(!valid || self.loading.is_some())
                        .clicked()
                    {
                        self.confirm(
                            ui,
                            Action::Run(
                                args,
                                cmd.path.clone(),
                                cmd.path.is_empty() || cmd.path == "resume",
                            ),
                            l,
                        );
                    }
                });
            });
        });
    }
    fn config(&mut self, ui: &mut Ui<'_>, s: &state::Store, models: &[String]) {
        let l = s.lang;
        let tabs = [
            ("configuration", l.t("configuration")),
            ("providers", l.t("providers")),
            ("features", l.t("features")),
            ("permissions", l.t("permissions")),
            ("hooks", l.t("hooks")),
            ("keybindings", l.t("shortcuts")),
            ("slash_commands", l.t("slash")),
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
                self.confirm(
                    ui,
                    Action::Run(
                        vec!["config".into(), "doctor".into()],
                        "config doctor".into(),
                        false,
                    ),
                    l,
                );
            }
        });
        let query = self.query.to_lowercase();
        if self.tab == "features" && self.data["live_flags"].is_array() {
            self.features(ui, l);
            return;
        }
        if self.tab != "configuration" {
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
                                let name = ["label", "usage", "id", "key", "tool", "name"]
                                    .iter()
                                    .find_map(|k| row[k].as_str())
                                    .unwrap_or_default();
                                ui.text(name).font_semibold().w_fill().selectable();
                                if let Some(map) = row.as_object() {
                                    for (k, v) in map {
                                        if v == name
                                            || v.is_null()
                                            || v.as_array().is_some_and(Vec::is_empty)
                                        {
                                            continue;
                                        }
                                        ui.row().w_fill().gap(8).items_start().children(|ui| {
                                            ui.text(k).text_size(12).mono().w(140).muted();
                                            let value = if let Some(items) = v.as_array() {
                                                items
                                                    .iter()
                                                    .map(label)
                                                    .collect::<Vec<_>>()
                                                    .join("  ·  ")
                                            } else {
                                                label(v)
                                            };
                                            ui.text(value).text_size(13).w_fill().selectable();
                                        });
                                    }
                                }
                            });
                    }
                })
            });
            return;
        }
        self.preferences(ui, s, models);
    }
    fn terminal(&mut self, ui: &mut Ui<'_>, l: Lang, ansi: &[u32; 16]) {
        if let Some(t) = &mut self.term {
            let blocked = [
                "slash",
                "quit-cli",
                "prefs",
                "close-pilotdeck",
                "rename-chat",
                "find",
                "apply-native",
                "licenses",
            ]
            .iter()
            .any(|k| ui.is_dialog_open(*k));
            t.canvas(ui, blocked, ansi);
        } else {
            ui.column()
                .fill()
                .items_center()
                .justify_center()
                .gap(18)
                .children(|ui| {
                    ui.icon(I::Terminal).size(38);
                    ui.text("CodeWhale").font_bold().text_size(23);
                    ui.text(l.t("cli_info"))
                        .muted()
                        .w(385)
                        .text_align(cpui::Align::Center);
                    if ui
                        .button(l.t("open_cli"))
                        .primary()
                        .large()
                        .icon(I::Play)
                        .clicked()
                    {
                        self.confirm(ui, Action::Run(Vec::new(), "codewhale".into(), true), l);
                    }
                });
        }
    }
    pub fn dialogs(&mut self, ui: &mut Ui<'_>, s: &state::Store) {
        let l = s.lang;
        ui.dialog("cli-help").title(l.t("usage")).children(|ui| {
            ui.scroll().w_fill().h(340).children(|ui| {
                if self.help_rx.is_some() {
                    ui.spinner();
                } else {
                    ui.text(&self.cli_help)
                        .w_fill()
                        .mono()
                        .text_size(12)
                        .selectable();
                }
            });
            if ui.button(l.t("close")).clicked() {
                ui.close_dialog("cli-help");
            }
        });
        ui.dialog("slash").title(l.t("slash")).children(|ui| {
            ui.text_input(&mut self.slash_filter)
                .autofocus()
                .placeholder(l.t("filter"))
                .clearable();
            let query = self.slash_filter.to_lowercase();
            ui.scroll().h(320).w_fill().gap(5).children(|ui| {
                for row in array(&self.data["slash_commands"]) {
                    if !query.is_empty() && !row.to_string().to_lowercase().contains(&query) {
                        continue;
                    }
                    let name = val(row, "name");
                    ui.row().w_fill().gap(10).py(5).children(|ui| {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(val(row, "usage")).mono().text_size(13).w_fill();
                            ui.text(val(row, "description"))
                                .muted()
                                .text_size(12)
                                .w_fill();
                        });
                        if icon(ui, I::ArrowRight, l.t("type_cmd"))
                            && let Some(t) = &mut self.term
                        {
                            if name
                                .chars()
                                .all(|x| x.is_ascii_alphanumeric() || matches!(x, '-' | '_'))
                            {
                                t.send(&format!("/{name} "));
                                t.focus = true;
                            }
                            ui.close_dialog("slash");
                        }
                    });
                }
            });
        });
        if ui
            .alert_dialog("quit-cli", l.t("end_cli"))
            .description(l.t("stop_confirm"))
            .confirm(l.t("end_cli"))
            .cancel(l.t("cancel"))
            .danger()
            .confirmed()
        {
            self.term = None;
        }
        if let Some(action) = &self.pending {
            let (title, args) = match action {
                Action::Run(args, _, _) => ("confirm_run", args),
                Action::Set(args) => ("confirm_config", args),
            };
            let description = if matches!(action, Action::Set(_)) {
                let label = if args[0] == "features" {
                    features::title(&args[2], l)
                } else {
                    preferences::describe(&args[2], l).1
                };
                let next = args
                    .get(3)
                    .map(|s| preferences::localized(s, l))
                    .unwrap_or_else(|| l.t("reset").into());
                format!("{label}  →  {next}\n\n{}", args[2])
            } else {
                format!(
                    "{}\n\n{}\n\n{}",
                    s.cwd.display(),
                    preview(args),
                    l.t("run_policy")
                )
            };
            if ui
                .alert_dialog("apply-native", l.t(title))
                .description(description)
                .confirm(l.t("apply"))
                .cancel(l.t("cancel"))
                .confirmed()
            {
                match self.pending.take().unwrap() {
                    Action::Run(args, name, interactive) => {
                        match Terminal::spawn(&s.exe, &s.cwd, &args, name, interactive) {
                            Ok(t) => {
                                self.term = Some(t);
                                self.page = "terminal";
                                self.error.clear();
                                self.extras.clear();
                                self.fields.clear();
                            }
                            Err(e) => self.error = e,
                        }
                    }
                    Action::Set(args) => self.reload(&s.exe, &s.cwd, Some(args), l),
                }
                ui.request_repaint();
            }
        }
    }
}
fn preview(args: &[String]) -> String {
    let mut text = "codewhale".to_string();
    for arg in args {
        text.push(' ');
        if arg.is_empty() || arg.chars().any(char::is_whitespace) {
            text.push_str(&format!("{arg:?}"));
        } else {
            text.push_str(arg);
        }
    }
    text
}
#[cfg(test)]
impl Hub {
    pub fn ready(&self) -> bool {
        if self.loading.is_some() {
            return false;
        }
        assert!(self.error.is_empty(), "{}", self.error);
        assert!(!self.menu.is_empty());
        assert!(!array(&self.data["live_flags"]).is_empty());
        if self.page == "config" {
            let native = array(&self.data["config"]);
            for entry in native {
                let key = val(entry, "key");
                assert_ne!(preferences::describe(key, Lang::Zh).1, key);
            }
            eprintln!(
                "manifest: {} commands, {} paths, {} config, {} slash, {} flags",
                array(&self.data["cli"]["subcommands"]).len(),
                self.menu.len(),
                native.len(),
                array(&self.data["slash_commands"]).len(),
                array(&self.data["live_flags"]).len()
            );
        }
        assert!(array(&self.data["effective"]).len() >= 100);

        assert!(array(&self.data["slash_commands"]).len() > 100);
        true
    }
}
// Some commands expose an opaque ARGS entry in docs-manifest. Their --help
// still documents long options. Keep any extra arguments in their own argv slots.
fn forwarded(help: &str, known: &[V]) -> Vec<V> {
    let mut list = known.to_vec();
    for line in help.lines() {
        let line = line.trim();
        if !line.starts_with('-') {
            continue;
        }
        let Some((before, after)) = line.split_once("--") else {
            continue;
        };
        if !before.is_empty() && !(before.starts_with('-') && before.trim().ends_with(',')) {
            continue;
        }
        let mut parts = after.split_whitespace();
        let Some(flag) = parts.next() else { continue };
        if flag == "help"
            || flag.is_empty()
            || !flag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || list.iter().any(|v| val(v, "long") == flag)
        {
            continue;
        }
        let slot = parts.next().unwrap_or_default();
        let takes = slot.starts_with('<') || slot.starts_with("[<");
        let rest = if takes {
            parts.collect::<Vec<_>>().join(" ")
        } else {
            after[flag.len()..].trim().to_owned()
        };
        let allowed = if takes { vec![] } else { vec!["true", "false"] };
        let id = flag.replace('-', "_");
        list.push(serde_json::json!({"id":id,"long":flag,"possible_values":allowed,"help":rest,"value_names":[if takes{slot}else{""}]}));
    }
    list
}
#[test]
fn delegated_help_becomes_fields() {
    let fields = forwarded(
        "  -l, --limit <COUNT>  Max results\n      --all    All items\n      --help  Help\n",
        &[],
    );
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0]["long"], "limit");
    assert_eq!(fields[1]["possible_values"][0], "true");
}

impl Hub {
    pub fn receipt(&mut self, ui: &mut Ui<'_>, id: &str, l: Lang) {
        self.confirm(
            ui,
            Action::Run(
                vec!["receipts".into(), id.to_owned()],
                "receipts".into(),
                false,
            ),
            l,
        );
    }
}
