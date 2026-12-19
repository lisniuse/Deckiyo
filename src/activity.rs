//! Transient, per-turn activity. Details come from CodeWhale, never from the answer.
use crate::{I, Lang, Ui, icon, state::short};
use serde_json::Value;

const DETAIL_GAP: f32 = 6.;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Status {
    #[default]
    Running,
    Success,
    Failed,
    Denied,
    Stopped,
    Unknown,
}
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub input: String,
    pub target: String,
    pub output: String,
    pub status: Status,
    pub ms: Option<u64>,
    pub open: bool,
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Activity {
    pub tools: Vec<Tool>,
    pub thinking: String,
    pub thinking_open: bool,
    pub tools_open: bool,
}
fn confidential(key: &str) -> bool {
    let k = key.to_ascii_lowercase().replace('-', "_");
    matches!(
        k.as_str(),
        "authorization"
            | "cookie"
            | "set_cookie"
            | "password"
            | "passwd"
            | "secret"
            | "token"
            | "apikey"
            | "credential"
            | "private_key"
    ) || k.ends_with("_token")
        || k.ends_with("_secret")
        || k.ends_with("_password")
        || k.ends_with("api_key")
}
fn scrub(v: &mut Value) {
    match v {
        Value::Object(obj) => {
            for (k, x) in obj {
                if confidential(k) {
                    *x = Value::from("••••");
                } else {
                    scrub(x);
                }
            }
        }
        Value::Array(a) => {
            for x in a {
                scrub(x)
            }
        }
        _ => {}
    }
}
fn clean_text(s: &str) -> String {
    let mut text = String::new();
    let mut private_key = false;
    for line in s.lines() {
        let k = line.to_ascii_lowercase();
        if k.contains("-----begin ") && k.contains("private key-----") {
            private_key = true;
        }
        if private_key && k.contains("-----end ") && k.contains("private key-----") {
            private_key = false;
            continue;
        }
        if private_key
            || k.contains("authorization:")
            || k.contains("bearer ")
            || k.contains("--api-key ")
            || k.split_once(['=', ':'])
                .is_some_and(|(key, _)| confidential(key.trim().trim_matches('"')))
        {
            text.push_str("••••");
        } else {
            for ch in line.chars().filter(|c| !c.is_control() || *c == '\t') {
                text.push(ch);
                if text.len() >= 65536 {
                    break;
                }
            }
        }
        if text.len() >= 65536 {
            text.push_str("\n…");
            break;
        }
        text.push('\n');
    }
    text.trim_end().to_owned()
}
pub fn pretty(mut v: Value) -> String {
    if v.is_null() {
        return String::new();
    }
    if let Some(s) = v.as_str() {
        let s = s.trim();
        if s.len() <= 65536
            && (s.starts_with('[') || s.starts_with('{'))
            && let Ok(parsed) = serde_json::from_str::<Value>(s)
        {
            v = parsed;
        } else {
            return clean_text(s);
        }
    }
    scrub(&mut v);
    clean_text(&serde_json::to_string_pretty(&v).unwrap_or_default())
}

impl Activity {
    pub fn append(&mut self, mut t: Tool) {
        // Native snapshots only have is_error and the original CodeWhale message.
        if t.status == Status::Failed
            && t.output.starts_with("Error: Tool '")
            && t.output.contains("' was denied:")
        {
            t.status = Status::Denied;
        }
        if t.status != Status::Running {
            let found = self.tools.iter_mut().rev().find(|x| {
                if t.id.is_empty() {
                    x.name == t.name && x.status == Status::Running
                } else {
                    x.id == t.id
                }
            });
            if let Some(call) = found {
                call.status = t.status;
                call.ms = t.ms;
                call.output = t.output;
                return;
            }
        }
        self.tools.push(t);
    }
    pub fn finish(&mut self, stopped: bool) {
        for x in &mut self.tools {
            if x.status == Status::Running {
                x.status = if stopped {
                    Status::Stopped
                } else {
                    Status::Unknown
                };
            }
        }
    }
    pub fn supplement(&mut self, source: Self) {
        if source.thinking.starts_with(&self.thinking) {
            self.thinking = source.thinking;
        }
        if self.tools.is_empty() {
            self.tools = source.tools;
            return;
        }
        for (index, call) in source.tools.into_iter().enumerate() {
            let found = self
                .tools
                .iter()
                .position(|x| !call.id.is_empty() && x.id == call.id)
                .or_else(|| {
                    self.tools
                        .get(index)
                        .filter(|x| x.name == call.name && (x.id.is_empty() || call.id.is_empty()))
                        .map(|_| index)
                });
            if let Some(i) = found {
                let current = &mut self.tools[i];
                if current.id.is_empty() {
                    current.id = call.id;
                }
                if current.output.is_empty() {
                    current.output = call.output;
                }
                if current.target.is_empty() {
                    current.target = call.target;
                }
                if current.input.is_empty() {
                    current.input = call.input;
                }
                if current.ms.is_none() {
                    current.ms = call.ms;
                }
                if matches!(current.status, Status::Running | Status::Unknown) {
                    current.status = call.status;
                }
            } else {
                self.tools.insert(index.min(self.tools.len()), call);
            }
        }
    }
    pub fn draw(&mut self, ui: &mut Ui<'_>, legacy: &[String], l: Lang) {
        if self.tools.is_empty() && !legacy.is_empty() {
            self.tools = legacy
                .iter()
                .map(|name| Tool {
                    name: name.clone(),
                    status: Status::Unknown,
                    ..Default::default()
                })
                .collect();
        }
        if self.tools.is_empty() && self.thinking.trim().is_empty() {
            return;
        }
        let t = ui.theme();
        ui.column().w_fill().gap(3).children(|ui| {
            if !self.thinking.trim().is_empty() {
                ui.key("thinking", |ui| {
                    let trigger =
                        heading(ui, I::Lightbulb, l.t("thoughts"), &mut self.thinking_open);
                    ui.reveal("body", self.thinking_open)
                        .restore_focus(&trigger)
                        .children(|ui, shown| {
                            branch(ui, shown, |ui| {
                                ui.scroll().w_fill().max_h(212).children(|ui| {
                                    ui.text(&self.thinking)
                                        .w_fill()
                                        .text_size(13)
                                        .line_height(21)
                                        .text_color(t.muted_foreground)
                                        .selectable();
                                });
                            });
                        });
                });
            }
            if !self.tools.is_empty() {
                ui.key("tools", |ui| {
                    let (symbol, title) = self.summary(l);
                    let trigger = heading(ui, symbol, &title, &mut self.tools_open);
                    ui.reveal("body", self.tools_open)
                        .restore_focus(&trigger)
                        .children(|ui, shown| {
                            branch(ui, shown, |ui| {
                                for (index, tool) in self.tools.iter_mut().enumerate() {
                                    ui.key(index, |ui| tool.draw(ui, l));
                                }
                            });
                        });
                });
            }
        });
    }

    fn summary(&self, l: Lang) -> (I, String) {
        let n = self.tools.len();
        let shell = self.tools.iter().all(|t| t.kind() == Kind::Command);
        let active = self.tools.iter().any(|t| t.status == Status::Running);
        let failed = self
            .tools
            .iter()
            .filter(|t| matches!(t.status, Status::Failed | Status::Denied | Status::Stopped))
            .count();
        if n > 0 && self.tools.iter().all(|t| t.status == Status::Denied) {
            let key = if shell {
                "commands_denied"
            } else {
                "tools_denied"
            };
            return (I::Lock, l.t(key).replace("{n}", &n.to_string()));
        }
        let key = match (shell, active, n) {
            (true, false, _) if failed > 0 => "commands_attempted",
            (true, true, _) => "commands_active",
            (false, true, _) => "tools_active",
            (true, false, 1) => "commands_ran_one",
            (true, false, _) => "commands_ran",
            (false, false, 1) => "tools_used_one",
            (false, false, _) => "tools_used",
        };
        let mut title = l.t(key).replace("{n}", &n.to_string());
        if active {
            title.push_str(&format!("  ·  {n}"));
        }
        if failed > 0 {
            title.push_str(&format!("  ·  {failed} {}", l.t("calls_failed")));
        }
        (if shell { I::Terminal } else { I::Wrench }, title)
    }
}

fn heading(ui: &mut Ui<'_>, symbol: I, title: &str, open: &mut bool) -> cpui::Response {
    let mut theme = ui.theme();
    theme.foreground = theme.muted_foreground;
    theme.font_size_sm = 14.;
    theme.control_height_sm = 28.;
    theme.muted = theme.background.mix(theme.muted, 0.6);
    let trigger = ui.with_theme(theme, |ui| {
        ui.button(title)
            .small()
            .ghost()
            .icon(symbol)
            .icon_end(if *open {
                I::ChevronDown
            } else {
                I::ChevronRight
            })
            .response()
    });
    if trigger.clicked() {
        *open = !*open;
        ui.request_repaint();
    }
    trigger
}

// The rail follows the full height of the visible children, including open details.
fn branch(ui: &mut Ui<'_>, shown: f32, body: impl FnOnce(&mut Ui<'_>)) {
    let color = ui.theme().border;
    ui.row()
        .w_fill()
        .items_stretch()
        .pl(17)
        .pt(DETAIL_GAP - 3.)
        .gap(9)
        .opacity(shown)
        .children(|ui| {
            ui.column().w(1).bg(color);
            ui.column().w_fill().gap(5).children(body);
        });
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Command,
    Read,
    Write,
    Edit,
    List,
    Search,
    Present,
    Other,
}
impl Kind {
    fn symbol(self) -> I {
        match self {
            Self::Command => I::Terminal,
            Self::Read => I::FileText,
            Self::Write => I::FilePlus,
            Self::Edit => I::Edit,
            Self::List => I::FolderOpen,
            Self::Search => I::Search,
            Self::Present => I::Files,
            Self::Other => I::Wrench,
        }
    }
    fn verb(self) -> &'static str {
        match self {
            Self::Command => "ran_command",
            Self::Read => "read_path",
            Self::Write => "wrote_path",
            Self::Edit => "edited_path",
            Self::List => "listed_path",
            Self::Search => "searched_for",
            Self::Present => "presented_path",
            Self::Other => "used_tool",
        }
    }
    fn target(self, v: &Value) -> String {
        let keys: &[&str] = match self {
            Self::Command => &["command", "cmd", "script"],
            Self::Search => &["pattern", "query", "glob", "path"],
            Self::Read | Self::Write | Self::Edit | Self::List | Self::Present => {
                &["path", "file_path", "file", "directory", "files"]
            }
            Self::Other => return String::new(),
        };
        let Some(value) = keys
            .iter()
            .find_map(|&k| v.get(k))
            .or_else(|| v.is_string().then_some(v))
        else {
            return String::new();
        };
        let raw = match value {
            Value::String(s) => s.clone(),
            Value::Array(items) => items
                .iter()
                .filter_map(|x| x.as_str().or_else(|| x["path"].as_str()))
                .collect::<Vec<_>>()
                .join(if self == Self::Command { " " } else { ", " }),
            _ => return String::new(),
        };
        if matches!(self, Self::Command | Self::Search) && sensitive_command(&raw) {
            return String::new();
        }
        let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        short(&single, 240)
    }
}

fn sensitive_command(s: &str) -> bool {
    let lower = s.to_ascii_lowercase().replace('-', "_");
    [
        "api_key",
        "apikey",
        "password",
        "passwd",
        "secret",
        "token",
        "authorization",
        "bearer ",
        "cookie",
        "private key",
        "private_key",
        "sk_",
        "ghp_",
        "credential",
    ]
    .iter()
    .any(|k| lower.contains(k))
        || lower.split_whitespace().any(|s| {
            s.split_once("://")
                .is_some_and(|(_, rest)| rest.contains('@'))
        })
}

impl Tool {
    pub fn start(id: String, name: String, input: Value) -> Self {
        let mut tool = Self {
            id,
            name,
            ..Default::default()
        };
        let input = if let Some(raw) = input.as_str().filter(|s| s.trim_start().starts_with('{')) {
            serde_json::from_str(raw).unwrap_or(input)
        } else {
            input
        };
        tool.target = tool.kind().target(&input);
        tool.input = pretty(input);
        tool
    }
    fn kind(&self) -> Kind {
        match self.name.as_str() {
            "bash" | "shell" | "exec_command" | "powershell" | "run_command" => Kind::Command,
            "read" | "read_file" => Kind::Read,
            "write" | "write_file" => Kind::Write,
            "edit" | "edit_file" | "apply_patch" => Kind::Edit,
            "list_dir" => Kind::List,
            "grep_files" | "file_search" | "search" => Kind::Search,
            "present" => Kind::Present,
            _ => Kind::Other,
        }
    }
    fn elapsed(&self, l: Lang) -> Option<String> {
        self.ms.map(|n| {
            if n >= 1000 {
                format!("{:.1} {}", n as f64 / 1000., l.t("unit_sec"))
            } else {
                format!("{n} {}", l.t("unit_ms"))
            }
        })
    }
    fn description(&self, l: Lang) -> String {
        let kind = self.kind();
        let name = short(&self.name, 48);
        let target = if self.target.is_empty() {
            name.clone()
        } else {
            self.target.clone()
        };
        if self.status == Status::Success {
            if kind == Kind::Command
                && self.ms.is_some_and(|n| n >= 1000)
                && let Some(time) = self.elapsed(l)
            {
                return l
                    .t("ran_timed")
                    .replace("{time}", &time)
                    .replace("{command}", &target);
            }
            return format!(
                "{} {target}",
                l.t(if self.target.is_empty() && kind != Kind::Command {
                    "used_tool"
                } else {
                    kind.verb()
                })
            );
        }
        let key = match self.status {
            Status::Running => "tool_pending",
            Status::Failed => "call_error",
            Status::Denied if self.output.contains("not in the allowed-tools list") => {
                "tool_not_allowed"
            }
            Status::Denied => "tool_denied",
            Status::Stopped => "call_stopped",
            Status::Unknown => "call_logged",
            Status::Success => unreachable!(),
        };
        let action = if kind == Kind::Command || self.target.is_empty() {
            target
        } else {
            format!("{name}  {target}")
        };
        format!("{}  ·  {action}", l.t(key))
    }
    fn draw(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let t = ui.theme();
        let (symbol, color) = match self.status {
            Status::Failed => (I::Error, t.danger),
            Status::Denied => (I::Lock, t.danger),
            Status::Stopped => (I::Stop, t.muted_foreground),
            Status::Running => (I::Clock, t.ring),
            _ => (self.kind().symbol(), t.muted_foreground),
        };
        let title = self.description(l);
        let mut info = self.name.clone();
        if let Some(time) = self.elapsed(l) {
            info.push_str(&format!("  ·  {time}"));
        }
        let (trigger, row) = ui
            .row()
            .w_fill()
            .h(28)
            .gap(2)
            .pr(6)
            .rounded(6)
            .bg(if self.open { t.muted } else { t.background })
            .hover(|s| s.bg(t.muted))
            .children_with_response(|ui| {
                let mut theme = t;
                theme.control_height_sm = 28.;
                theme.font_size_sm = 14.;
                theme.foreground = color;
                let trigger = ui.with_theme(theme, |ui| {
                    ui.button(&title)
                        .icon(symbol)
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(&info)
                        .response()
                });
                ui.text(&title)
                    .text_size(14)
                    .text_color(if self.open {
                        t.foreground
                    } else {
                        t.muted_foreground
                    })
                    .w_fill()
                    .truncate();
                trigger
            });
        if crate::hit(ui, row) || trigger.clicked() {
            self.open = !self.open;
            ui.request_repaint();
        }
        ui.reveal("detail", self.open)
            .restore_focus(&trigger)
            .children(|ui, shown| {
                ui.column()
                    .w_fill()
                    .pl(30)
                    .gap(DETAIL_GAP)
                    .opacity(shown)
                    .children(|ui| {
                        ui.text(info).muted().text_size(12).w_fill().truncate();
                        if self.input.is_empty() && self.output.is_empty() {
                            ui.text(l.t("no_details")).muted().text_size(12);
                        }
                        for (id, text) in [("arguments", &self.input), ("result", &self.output)] {
                            if text.is_empty() {
                                continue;
                            }
                            ui.key(id, |ui| {
                                ui.column()
                                    .w_fill()
                                    .px(10)
                                    .pb(9)
                                    .rounded(7)
                                    .bg(t.muted)
                                    .children(|ui| {
                                        ui.row().w_fill().children(|ui| {
                                            ui.text(l.t(id)).font_medium().text_size(12).muted();
                                            ui.spacer();
                                            if icon(ui, I::Copy, l.t("copy")) {
                                                ui.copy_text(text);
                                                ui.toast(l.t("copied"));
                                            }
                                        });
                                        ui.scroll().w_fill().max_h(184).children(|ui| {
                                            ui.text(text)
                                                .w_fill()
                                                .mono()
                                                .text_size(12)
                                                .line_height(18)
                                                .selectable();
                                        });
                                    });
                            });
                        }
                    });
            });
    }
}

#[test]
fn tool_results_are_correlated() {
    let mut a = Activity::default();
    for id in ["one", "two"] {
        a.append(Tool {
            id: id.into(),
            name: "read".into(),
            ..Default::default()
        });
    }
    a.append(Tool {
        id: "two".into(),
        status: Status::Success,
        output: "ok".into(),
        ms: Some(8),
        ..Default::default()
    });
    a.finish(true);
    assert_eq!(a.tools.len(), 2);
    assert_eq!(a.tools[0].status, Status::Stopped);
    assert_eq!(a.tools[1].output, "ok");
    let s = pretty(
        serde_json::json!({"headers":{"Authorization":"sample"},"api_key":"sample","path":"src/lib.rs"}),
    );
    assert!(!s.contains("sample") && s.contains("src/lib.rs"));
    assert!(
        !clean_text(
            "-----BEGIN OPENSSH PRIVATE KEY-----\nsample\n-----END OPENSSH PRIVATE KEY-----"
        )
        .contains("sample")
    );
    let mut legacy = Activity {
        tools: vec![Tool {
            name: "read".into(),
            status: Status::Unknown,
            open: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    legacy.supplement(a);
    assert!(legacy.tools[0].open);
    assert_eq!(legacy.tools.len(), 2);
    assert_eq!(legacy.tools[1].output, "ok");
}

#[test]
fn localized_activity_summaries() {
    let mut activity = Activity::default();
    let mut cmd = Tool::start(
        "1".into(),
        "bash".into(),
        serde_json::json!({"command":"cargo test","description":"test"}),
    );
    cmd.status = Status::Success;
    assert_eq!(cmd.description(Lang::Zh), "已运行 cargo test");
    assert_eq!(cmd.description(Lang::En), "Ran cargo test");
    activity.append(cmd);
    assert_eq!(activity.summary(Lang::En).1, "Ran 1 command");
    let mut write = Tool::start(
        "2".into(),
        "write".into(),
        serde_json::json!({"path":"src/app.rs","content":"private"}),
    );
    write.status = Status::Success;
    assert_eq!(write.description(Lang::Zh), "已写入 src/app.rs");
    activity.append(write);
    assert_eq!(activity.summary(Lang::Zh).1, "调用了 2 次工具");
    let hidden = Tool::start(
        "3".into(),
        "bash".into(),
        serde_json::json!({"command":"export API_KEY=sample"}),
    );
    assert!(hidden.target.is_empty());
    let presented = Tool::start(
        "4".into(),
        "present".into(),
        serde_json::json!({"files":["one.txt",{"path":"two.txt"}]}),
    );
    assert_eq!(presented.target, "one.txt, two.txt");
    let mut denied = Activity::default();
    denied.append(Tool::start(
        "5".into(),
        "bash".into(),
        serde_json::json!({"command":"example"}),
    ));
    denied.append(Tool{id:"5".into(),status:Status::Failed,output:"Error: Tool 'bash' was denied: Tool 'bash' is not in the allowed-tools list for the current command.".into(),..Default::default()});
    assert_eq!(denied.tools[0].status, Status::Denied);
    assert!(!denied.summary(Lang::Zh).1.contains("执行了"));
    assert!(
        denied.tools[0]
            .description(Lang::En)
            .contains("not allowed")
    );
}
