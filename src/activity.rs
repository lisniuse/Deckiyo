//! Per-turn activity supplied by the selected agent, separate from the answer.
use crate::find::{Field, Hit as Match};
use crate::images::Inline;
use crate::{I, Lang, Ui, icon, state::short};
use serde_json::Value;

const DETAIL_GAP: f32 = 6.;

#[derive(Clone, Copy)]
pub enum Phase {
    Running,
    Paused,
    Completed(Option<u64>),
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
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
    pub image: Option<std::path::PathBuf>,
    pub presented: Vec<std::path::PathBuf>,
    pub output: String,
    pub status: Status,
    pub ms: Option<u64>,
    pub(crate) child_usage: Option<Box<crate::agents::children::usage::Usage>>,
    pub open: bool,
}
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Activity {
    pub tools: Vec<Tool>,
    pub thinking: String,
    pub thinking_open: bool,
    pub tools_open: bool,
    pub process_open: bool,
    pub(crate) parts: Vec<Part>,
}

// Byte offsets refer to the canonical Markdown or visible reasoning. Tool
// offsets refer to calls, so a late result never moves a call to the end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stream {
    Text,
    Thought,
    Tools,
    Notice,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub(crate) stream: Stream,
    pub(crate) range: std::ops::Range<usize>,
    pub(crate) open: bool,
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
    fn record(&mut self, stream: Stream, start: usize, end: usize) {
        if start == end {
            return;
        }
        if let Some(last) = self.parts.last_mut()
            && last.stream == stream
            && last.range.end == start
            && (stream != Stream::Tools
                || start == 0
                || (self.tools[start - 1].background_id().is_none()
                    && self.tools[start].background_id().is_none()))
        {
            last.range.end = end;
        } else {
            self.parts.push(Part {
                stream,
                range: start..end,
                open: false,
            });
        }
    }
    pub fn text(&mut self, answer: &mut String, chunk: &str) {
        let start = answer.len();
        answer.push_str(chunk);
        self.record(Stream::Text, start, answer.len());
    }
    // Keep the original answer and byte offsets on disk. Only suppress
    // complete, recognized Jcode notices in the rendered transcript.
    pub(crate) fn jcode_history_text(&mut self, answer: &mut String, chunk: &str) {
        let mut pos = 0;
        let mut fenced = false;
        for (at, _) in chunk.match_indices("[Jcode: ") {
            if at < pos || at > 0 && !chunk[..at].ends_with('\n') {
                continue;
            }
            let prior = &chunk[pos..at];
            for line in prior.lines() {
                if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                    fenced = !fenced;
                }
            }
            self.text(answer, prior);
            pos = at;
            if !fenced && let Some((task, len)) = crate::background::legacy(&chunk[at..]) {
                self.append(task);
                let start = answer.len();
                answer.push_str(&chunk[at..at + len]);
                self.record(Stream::Notice, start, answer.len());
                pos += len;
            }
        }
        self.text(answer, &chunk[pos..]);
    }

    pub fn think(&mut self, chunk: &str) {
        let start = self.thinking.len();
        self.thinking.push_str(chunk);
        self.record(Stream::Thought, start, self.thinking.len());
    }
    pub(crate) fn copy_answer<'a>(&self, answer: &'a str) -> std::borrow::Cow<'a, str> {
        if self.parts.iter().any(|p| p.stream == Stream::Notice) && self.covers(answer) {
            return std::borrow::Cow::Owned(
                self.parts
                    .iter()
                    .filter(|p| p.stream == Stream::Text)
                    .map(|p| &answer[p.range.clone()])
                    .collect(),
            );
        }
        std::borrow::Cow::Borrowed(answer)
    }
    fn covers(&self, answer: &str) -> bool {
        let mut ends = [0; 3];
        for part in &self.parts {
            let end = &mut ends[if part.stream == Stream::Notice {
                0
            } else {
                part.stream as usize
            }];
            if part.range.start != *end
                || !match part.stream {
                    Stream::Text | Stream::Notice => answer.get(part.range.clone()).is_some(),
                    Stream::Thought => self.thinking.get(part.range.clone()).is_some(),
                    Stream::Tools => part.range.end <= self.tools.len(),
                }
            {
                return false;
            }
            *end = part.range.end;
        }
        ends == [answer.len(), self.thinking.len(), self.tools.len()]
    }

    pub(crate) fn append_native(&mut self, t: Tool) {
        let task = if matches!(t.status, Status::Success | Status::Failed) {
            let name = self
                .tools
                .iter()
                .rev()
                .find(|x| x.id == t.id)
                .map_or(t.name.as_str(), |x| x.name.as_str());
            crate::background::codewhale(name, &t.output)
        } else {
            None
        };
        self.append(t);
        if let Some(task) = task {
            self.append(task);
        }
    }

    pub fn append(&mut self, mut t: Tool) {
        if t.background_id().is_some()
            && let Some(previous) = self
                .tools
                .iter_mut()
                .rev()
                .find(|x| x.id == t.id && x.background_id().is_some())
        {
            if previous.status != Status::Running && t.status == Status::Running {
                return;
            }
            previous.status = t.status;
            previous.ms = t.ms.or(previous.ms);
            if t.child_usage.is_some() {
                previous.child_usage = t.child_usage.take();
            }
            if previous.input.is_empty() {
                previous.input = t.input.clone();
            }
            if previous.target.is_empty() || t.background_id() == Some("runtime:wait") {
                previous.target = t.target;
            }
            if !t.output.is_empty() {
                previous.output = t.output;
            }
            return;
        }
        // Native snapshots only have is_error and the original CodeWhale message.
        if t.status == Status::Failed
            && t.output.starts_with("Error: Tool '")
            && t.output.contains("' was denied:")
        {
            t.status = Status::Denied;
        }
        if t.status != Status::Running && t.background_id().is_none() {
            let found = self.tools.iter_mut().rev().find(|x| {
                if t.id.is_empty() {
                    x.name == t.name && x.status == Status::Running
                } else {
                    x.id == t.id
                }
            });
            if let Some(call) = found {
                call.status = t.status;
                // An ACP update can include arguments missing from the initial call.
                if call.input.is_empty() && !t.input.is_empty() {
                    call.input = t.input;
                }
                call.ms = t.ms;
                if t.child_usage.is_some()
                    && matches!(call.name.as_str(), "Agent" | "Task")
                    && !t.id.is_empty()
                {
                    call.child_usage = t.child_usage;
                }
                call.output = t.output;
                if !t.presented.is_empty() {
                    call.name = "present".into();
                    call.presented = t.presented;
                }
                return;
            }
        }
        let start = self.tools.len();
        self.tools.push(t);
        self.record(Stream::Tools, start, start + 1);
    }
    pub fn finish(&mut self, stopped: bool) {
        for x in &mut self.tools {
            if x.status == Status::Running {
                x.status = if stopped && x.background_id().is_none() {
                    Status::Stopped
                } else {
                    Status::Unknown
                };
            }
        }
    }
    pub fn supplement(&mut self, mut source: Self, answer: &str) {
        // Saved sessions use execution IDs while the interactive stream uses
        // item IDs. Match the same sequence by position when these differ.
        let same_calls = self.tools.len() == source.tools.len()
            && self
                .tools
                .iter()
                .zip(&source.tools)
                .all(|(a, b)| a.name == b.name);
        let complete = source.covers(answer)
            && (self.tools.is_empty() || same_calls)
            && (source.thinking.starts_with(&self.thinking)
                || (!source.thinking.is_empty() && source.thinking.trim() == self.thinking.trim()));
        if complete
            && (!self.covers(answer)
                || source.parts.len() > self.parts.len()
                || source.thinking.len() > self.thinking.len())
        {
            for part in &mut source.parts {
                if let Some(previous) = self
                    .parts
                    .iter()
                    .find(|old| old.stream == part.stream && old.range.start == part.range.start)
                {
                    part.open = previous.open;
                }
            }
            self.parts = source.parts;
            self.thinking = source.thinking;
        } else if self.parts.is_empty() && source.thinking.starts_with(&self.thinking) {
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
                        .filter(|x| {
                            x.name == call.name
                                && (same_calls || x.id.is_empty() || call.id.is_empty())
                        })
                        .map(|_| index)
                });
            if let Some(i) = found {
                let current = &mut self.tools[i];
                // A positional match can hydrate text, never metering data.
                if current.child_usage.is_none()
                    && !call.id.is_empty()
                    && current.id == call.id
                    && current.name == call.name
                {
                    current.child_usage = call.child_usage;
                }
                if current.id.is_empty() {
                    current.id = call.id;
                }
                if current.output.is_empty() {
                    current.output = call.output;
                }
                if current.target.is_empty() {
                    current.target = call.target;
                }
                if current.presented.is_empty() {
                    current.presented = call.presented;
                }
                if current.image.is_none() {
                    current.image = call.image;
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
                let at = index.min(self.tools.len());
                self.tools.insert(at, call);
                if !self.parts.is_empty() {
                    if let Some(last) = self
                        .parts
                        .iter_mut()
                        .rev()
                        .find(|p| p.stream == Stream::Tools && p.range.start <= at)
                    {
                        last.range.end += 1;
                    } else {
                        self.parts.clear();
                        continue;
                    }
                    for p in &mut self.parts {
                        if p.stream == Stream::Tools && p.range.start > at {
                            p.range.start += 1;
                            p.range.end += 1;
                        }
                    }
                }
            }
        }
    }
    // A completed reply followed by an automatic todo continuation is
    // still user-facing. Keep both replies outside the process disclosure.
    fn reply_parts(&self, answer: &str) -> Vec<usize> {
        let mut replies = Vec::new();
        let mut last = None;
        for (index, part) in self.parts.iter().enumerate() {
            match part.stream {
                Stream::Text if !answer[part.range.clone()].trim().is_empty() => last = Some(index),
                Stream::Tools
                    if self.tools[part.range.clone()]
                        .iter()
                        .any(|t| t.background_id() == Some("runtime:todo")) =>
                {
                    if let Some(i) = last.take() {
                        replies.push(i);
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = last {
            replies.push(i);
        }
        replies
    }

    pub fn draw(
        &mut self,
        ui: &mut Ui<'_>,
        legacy: &[String],
        answer: &str,
        style: crate::fonts::ChatStyle,
        phase: Phase,
        pictures: &mut Inline<'_>,
    ) {
        let l = style.lang;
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
        let ordered = !self.parts.is_empty() && self.covers(answer);
        let mark = pictures.mark;
        let has_process = !self.tools.is_empty() || !self.thinking.trim().is_empty();
        if !has_process {
            if !answer.is_empty() {
                answer_text(ui, answer, style, mark, 0);
            }
            return;
        }
        let replies = if ordered && matches!(phase, Phase::Completed(_)) {
            self.reply_parts(answer)
        } else {
            Vec::new()
        };
        if let Phase::Completed(duration_ms) = phase
            && !answer.trim().is_empty()
        {
            let label = duration_label(duration_ms, l);
            let process = self.process_open
                || mark.is_some_and(|h| match h.field {
                    Field::Thought
                    | Field::Name(_)
                    | Field::Target(_)
                    | Field::Input(_)
                    | Field::Output(_) => true,
                    Field::Answer => {
                        ordered
                            && self.parts.iter().enumerate().any(|(i, part)| {
                                part.stream == Stream::Text
                                    && !replies.contains(&i)
                                    && h.within(Field::Answer, part.range.start, part.range.len())
                            })
                    }
                    _ => false,
                });
            let mut theme = ui.theme();
            theme.font_size_sm = 14.;
            theme.control_height_sm = 28.;
            let trigger = ui.row().w_fill().gap(8).items_center().children(|ui| {
                let trigger = ui.with_theme(theme, |ui| {
                    ui.button(label)
                        .small()
                        .ghost()
                        .icon_end(if process {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        })
                        .response()
                });
                let summary = crate::background::summary(&self.tools, l);
                if !summary.is_empty() {
                    ui.text(&summary)
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(&summary);
                }
                trigger
            });
            if trigger.clicked() {
                self.process_open = !self.process_open;
                ui.request_repaint();
            }
            ui.reveal("process", process)
                .restore_focus(&trigger)
                .children(|ui, shown| {
                    ui.column().w_fill().gap(16).opacity(shown).children(|ui| {
                        self.draw_process(ui, answer, style, (ordered, &replies), false, pictures);
                    });
                });
        } else {
            self.draw_process(
                ui,
                answer,
                style,
                (ordered, &replies),
                matches!(phase, Phase::Running),
                pictures,
            );
        }
        for index in replies {
            ui.key(("activity", index), |ui| {
                let part = &self.parts[index];
                answer_text(
                    ui,
                    &answer[part.range.clone()],
                    style,
                    mark,
                    part.range.start,
                );
            });
        }
        if !ordered && !answer.is_empty() {
            answer_text(ui, answer, style, mark, 0);
        }
    }

    fn draw_process(
        &mut self,
        ui: &mut Ui<'_>,
        answer: &str,
        style: crate::fonts::ChatStyle,
        (ordered, replies): (bool, &[usize]),
        follow: bool,
        pictures: &mut Inline<'_>,
    ) {
        let l = style.lang;
        if ordered {
            let count = self.parts.len();
            for (index, part) in self.parts.iter_mut().enumerate() {
                if replies.binary_search(&index).is_ok() {
                    continue;
                }
                ui.key(("activity", index), |ui| match part.stream {
                    Stream::Notice => {}
                    Stream::Text => {
                        let text = answer[part.range.clone()].trim_start_matches(['\r', '\n']);
                        if !text.trim().is_empty() {
                            answer_text(
                                ui,
                                &answer[part.range.clone()],
                                style,
                                pictures.mark,
                                part.range.start,
                            );
                        }
                    }
                    Stream::Thought => {
                        let text = self.thinking[part.range.clone()].trim();
                        if !text.is_empty() {
                            thought(
                                ui,
                                &self.thinking[part.range.clone()],
                                &mut part.open,
                                follow && index + 1 == count,
                                l,
                                pictures.mark,
                                part.range.start,
                            );
                        }
                    }
                    Stream::Tools => tools(
                        ui,
                        &mut self.tools[part.range.clone()],
                        &mut part.open,
                        part.range.start,
                        follow,
                        l,
                        pictures,
                    ),
                });
            }
            return;
        }
        // Older PilotDeck records may only contain tool names and a reply.
        ui.column().w_fill().gap(3).children(|ui| {
            if !self.thinking.trim().is_empty() {
                ui.key("thinking", |ui| {
                    thought(
                        ui,
                        &self.thinking,
                        &mut self.thinking_open,
                        follow,
                        l,
                        pictures.mark,
                        0,
                    );
                });
            }
            if !self.tools.is_empty() {
                ui.key("tools", |ui| {
                    tools(
                        ui,
                        &mut self.tools,
                        &mut self.tools_open,
                        0,
                        follow,
                        l,
                        pictures,
                    )
                });
            }
        });
    }
}

pub(crate) fn duration_label(ms: Option<u64>, l: Lang) -> String {
    let Some(ms) = ms else {
        return l.t("turn_process").to_owned();
    };
    l.t("turn_duration")
        .replace("{time}", &duration_text(ms, l))
}
pub(crate) fn duration_text(ms: u64, l: Lang) -> String {
    let seconds = ms / 1000;
    let mut units = Vec::new();
    if seconds >= 3600 {
        units.push(format!("{}{}", seconds / 3600, l.t("turn_hour")));
    }
    if !(seconds / 60).is_multiple_of(60) {
        units.push(format!("{}{}", seconds / 60 % 60, l.t("turn_minute")));
    }
    if !seconds.is_multiple_of(60) || units.is_empty() {
        units.push(if ms < 1000 {
            l.t("turn_subsecond").to_owned()
        } else {
            format!("{}{}", seconds % 60, l.t("turn_second"))
        });
    }
    units.join(" ")
}

fn answer_text(
    ui: &mut Ui<'_>,
    body: &str,
    style: crate::fonts::ChatStyle,
    hit: Option<Match>,
    base: usize,
) {
    if let Some(h) = hit.filter(|h| h.within(Field::Answer, base, body.len())) {
        h.show(ui, body, base, style.size);
    } else {
        crate::markdown_view::chat(ui, body.trim_start_matches(['\r', '\n']), style);
    }
}
fn thought(
    ui: &mut Ui<'_>,
    text: &str,
    open: &mut bool,
    follow: bool,
    l: Lang,
    hit: Option<Match>,
    base: usize,
) {
    let mark = hit.filter(|h| h.within(Field::Thought, base, text.len()));
    ui.column().w_fill().gap(3).children(|ui| {
        let mut expanded = true;
        let trigger = heading(
            ui,
            I::Lightbulb,
            l.t("thoughts"),
            if mark.is_some() { &mut expanded } else { open },
            follow,
        );
        ui.reveal("body", *open || mark.is_some())
            .restore_focus(&trigger)
            .children(|ui, shown| {
                branch(ui, shown, |ui| {
                    if let Some(h) = mark {
                        ui.scroll()
                            .w_fill()
                            .max_h(260)
                            .children(|ui| h.show(ui, text, base, 13.));
                    } else {
                        thought_body(ui, text.trim(), follow);
                    }
                });
            });
    });
}

fn thought_body(ui: &mut Ui<'_>, text: &str, follow: bool) -> cpui::Response {
    let color = ui.theme().muted_foreground;
    ui.scroll()
        .w_fill()
        .max_h(260)
        .when(follow, |scroll| scroll.stick_to_end())
        .children_with_response(|ui| {
            ui.text(text)
                .w_fill()
                .text_size(13)
                .line_height(21)
                .text_color(color)
                .selectable();
        })
        .1
}

fn tools(
    ui: &mut Ui<'_>,
    calls: &mut [Tool],
    open: &mut bool,
    base: usize,
    live: bool,
    l: Lang,
    pictures: &mut Inline<'_>,
) {
    let mark = pictures.mark.and_then(|h| h.tool(base, calls.len()));
    if calls.iter().any(|t| t.background_id().is_some()) {
        let mut offset = base;
        for (index, group) in calls
            .chunk_by_mut(|a, b| a.background_id().is_none() && b.background_id().is_none())
            .enumerate()
        {
            ui.key(("task-group", index), |ui| {
                if group[0].background_id().is_some() {
                    group[0].draw(ui, l, pictures.mark.and_then(|h| h.tool(offset, 1)));
                } else {
                    tools(ui, group, open, offset, live, l, pictures)
                }
            });
            offset += group.len();
        }
        return;
    }
    ui.column().w_fill().gap(3).children(|ui| {
        let (symbol, title, active) = summary(calls, l);
        let mut expanded = true;
        let trigger = heading(
            ui,
            symbol,
            &title,
            if mark.is_some() { &mut expanded } else { open },
            live && active,
        );
        ui.reveal("body", *open || mark.is_some())
            .restore_focus(&trigger)
            .children(|ui, shown| {
                branch(ui, shown, |ui| {
                    for (index, tool) in calls.iter_mut().enumerate() {
                        ui.key(index, |ui| {
                            tool.draw(ui, l, mark.and_then(|h| h.tool(index, 1)));
                            if matches!(tool.status, Status::Running | Status::Success)
                                && let Some(path) = &tool.image
                            {
                                pictures.thumbnail(ui, path, l, tool.status == Status::Success);
                            }
                        });
                    }
                });
            });
    });
}

fn summary(calls: &[Tool], l: Lang) -> (I, String, bool) {
    let n = calls.len();
    let shell = calls.iter().all(|t| t.kind() == Kind::Command);
    let active = calls.iter().any(|t| t.status == Status::Running);
    let failed = calls
        .iter()
        .filter(|t| matches!(t.status, Status::Failed | Status::Denied | Status::Stopped))
        .count();
    if n > 0 && calls.iter().all(|t| t.status == Status::Denied) {
        let key = if shell {
            "commands_denied"
        } else {
            "tools_denied"
        };
        return (I::Lock, l.t(key).replace("{n}", &n.to_string()), false);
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
    (if shell { I::Terminal } else { I::Wrench }, title, active)
}

const SWEEP_SECONDS: f64 = 2.2;

fn sweep_weight(distance: f32) -> f32 {
    let x = (1. - distance).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

// Use the live turn's existing repaint cadence. No animation timer survives a turn.
fn highlight(ui: &mut Ui<'_>, title: &str, standalone: bool) {
    let t = ui.theme();
    let font = cpui::Font::ui(14.);
    let metrics = ui.font_system().metrics(font);
    let width = ui.font_system().measure(font, title).ceil();
    let height = (metrics.ascent + metrics.descent).ceil();
    // Keep the weight constant. A wide, low-contrast crest crosses the
    // entire title and clears both ends before the phase wraps.
    let base = t.muted_foreground;
    // A few palettes use almost identical muted and normal foregrounds.
    // Shift the existing tone evenly, keeping its hue and a bounded contrast.
    let offset = if t.is_dark() { 0.17 } else { -0.16 };
    let crest = cpui::Color {
        r: (base.r + offset).clamp(0., 1.),
        g: (base.g + offset).clamp(0., 1.),
        b: (base.b + offset).clamp(0., 1.),
        ..base
    };
    let radius = (width * 0.68).clamp(42., 96.);
    let phase = (ui.elapsed().as_secs_f64() % SWEEP_SECONDS) as f32 / SWEEP_SECONDS as f32;
    let center = phase * (width + 2. * radius) - radius;
    // Explicit advances keep adjacent fallback glyphs separate on CJK systems.
    let canvas = ui.canvas(width, height).pointer_events_none();
    let canvas = if standalone {
        canvas.aria_label(title)
    } else {
        canvas
    };
    canvas.paint(|p| {
        let mut x = 0.;
        for (start, c) in title.char_indices() {
            let glyph = &title[start..start + c.len_utf8()];
            let advance = p.measure(font, glyph);
            let distance = (x + advance * 0.5 - center).abs() / radius;
            let weight = sweep_weight(distance);
            p.text(font, (x, 0.), glyph, base.mix(crest, weight));
            x += advance;
        }
    });
}

pub fn compaction(ui: &mut Ui<'_>, l: Lang) {
    let t = ui.theme();
    ui.row().items_center().gap(6).px(10).py(6).children(|ui| {
        ui.icon(I::Shrink).size(16).text_color(t.muted_foreground);
        if t.motion > 0. {
            highlight(ui, l.t("compacting"), true);
        } else {
            ui.text(l.t("compacting")).text_size(14.).muted();
        }
    });
}

fn heading(
    ui: &mut Ui<'_>,
    symbol: I,
    title: &str,
    open: &mut bool,
    active: bool,
) -> cpui::Response {
    let mut theme = ui.theme();
    let animate = active && theme.motion > 0.;
    let fg = theme.muted_foreground;
    let chevron = if *open {
        I::ChevronDown
    } else {
        I::ChevronRight
    };
    theme.foreground = if animate { fg.alpha(0.) } else { fg };
    theme.font_size_sm = 14.;
    theme.control_height_sm = 28.;
    theme.muted = theme.background.mix(theme.muted, 0.6);
    let trigger = ui.row().children(|ui| {
        // Keep the native button's layout, accessible name and focus target.
        let button = ui.with_theme(theme, |ui| {
            ui.button(title)
                .small()
                .ghost()
                .icon(symbol)
                .icon_end(chevron)
                .response()
        });
        if animate {
            ui.row()
                .absolute()
                .inset(0)
                .center()
                .gap(theme.spacing * 0.75)
                .children(|ui| {
                    ui.icon(symbol).size(16).text_color(fg);
                    highlight(ui, title, false);
                    ui.icon(chevron).size(16).text_color(fg);
                });
        }
        button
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
        // The display label is normalized and truncated. Keep the actual path separate.
        if tool.kind() == Kind::Read {
            tool.image = ["path", "file_path", "file"]
                .iter()
                .find_map(|k| input[*k].as_str())
                .or_else(|| input.as_str())
                .map(std::path::PathBuf::from)
                .filter(|p| crate::images::supported(p));
        }
        if tool.kind() == Kind::Present {
            tool.presented = crate::deliverables::paths(&input);
        }
        tool.target = tool.kind().target(&input);
        tool.input = pretty(input);
        tool
    }
    fn kind(&self) -> Kind {
        match self.name.as_str() {
            "bash" | "shell" | "exec_command" | "powershell" | "run_command" => Kind::Command,
            "read" | "read_file" | "view_image" => Kind::Read,
            "write" | "write_file" => Kind::Write,
            "edit" | "edit_file" | "apply_patch" => Kind::Edit,
            "list_dir" => Kind::List,
            "grep_files" | "file_search" | "search" => Kind::Search,
            "present" => Kind::Present,
            _ => Kind::Other,
        }
    }
    pub(crate) fn elapsed(&self, l: Lang) -> Option<String> {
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
    fn draw(&mut self, ui: &mut Ui<'_>, l: Lang, mark: Option<Match>) {
        let t = ui.theme();
        let (symbol, color) = match self.status {
            Status::Failed => (I::Error, t.danger),
            Status::Denied => (I::Lock, t.danger),
            Status::Stopped => (I::Stop, t.muted_foreground),
            Status::Running => (I::Clock, t.ring),
            _ => (self.kind().symbol(), t.muted_foreground),
        };
        let (title, mut info, symbol, color) = if let Some(id) = self.background_id() {
            let runtime = id.starts_with("runtime:");
            let info = if runtime {
                l.t("bg_runtime").into()
            } else {
                format!("{} · {id}", l.t("bg_id"))
            };
            let (symbol, color) = match self.status {
                _ if runtime => (I::Clock, t.muted_foreground),
                Status::Success => (I::Check, t.success),
                Status::Unknown => (I::Clock, t.muted_foreground),
                _ => (symbol, color),
            };
            (crate::studio::inbox::name(self, l), info, symbol, color)
        } else {
            (self.description(l), self.name.clone(), symbol, color)
        };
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
                        .aria_label(if self.background_id().is_some() {
                            self.background_title(l)
                        } else {
                            title.clone()
                        })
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
                if crate::studio::inbox::task(self) {
                    if let Some(time) = self.elapsed(l) {
                        ui.text(time).text_size(12).muted();
                    }
                    crate::studio::parts::status(ui, self.status, l);
                    ui.icon(if self.open {
                        I::ChevronDown
                    } else {
                        I::ChevronRight
                    })
                    .size(14)
                    .text_color(t.muted_foreground);
                }
                trigger
            });
        if crate::hit(ui, row) || trigger.clicked() {
            self.open = !self.open;
            ui.request_repaint();
        }
        ui.reveal("detail", self.open || mark.is_some())
            .restore_focus(&trigger)
            .children(|ui, shown| {
                ui.column()
                    .w_fill()
                    .pl(30)
                    .gap(DETAIL_GAP)
                    .opacity(shown)
                    .children(|ui| {
                        ui.text(info).muted().text_size(12).w_fill().truncate();
                        if let Some(h) = mark {
                            match h.field {
                                Field::Name(_) => h.show(ui, &self.name, 0, 13.),
                                Field::Target(_) => h.show(ui, &self.target, 0, 13.),
                                _ => {}
                            }
                        }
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
                                    .bg(crate::chrome::panel_fill(t))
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
                                            let field = if id == "arguments" {
                                                Field::Input(0)
                                            } else {
                                                Field::Output(0)
                                            };
                                            if let Some(h) = mark.filter(|h| h.field == field) {
                                                h.show(ui, text, 0, 12.);
                                                return;
                                            }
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
fn automatic_continuation_keeps_each_finished_reply_visible() {
    let mut a = Activity::default();
    let mut answer = String::new();
    a.text(&mut answer, "Working");
    a.append(Tool::start("a".into(), "read".into(), Value::Null));
    a.text(&mut answer, "Report");
    a.append(crate::background::task("runtime:todo", "", Status::Success, "").unwrap());
    a.text(&mut answer, "Checking");
    a.append(Tool::start("b".into(), "read".into(), Value::Null));
    a.text(&mut answer, "Conclusion");
    a.finish(false);
    assert_eq!(a.reply_parts(&answer), [2, 6]);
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
    legacy.supplement(a, "");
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
    assert_eq!(summary(&activity.tools, Lang::En).1, "Ran 1 command");
    let mut write = Tool::start(
        "2".into(),
        "write".into(),
        serde_json::json!({"path":"src/app.rs","content":"private"}),
    );
    write.status = Status::Success;
    assert_eq!(write.description(Lang::Zh), "已写入 src/app.rs");
    activity.append(write);
    assert_eq!(summary(&activity.tools, Lang::Zh).1, "调用了 2 次工具");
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
    assert!(!summary(&denied.tools, Lang::Zh).1.contains("执行了"));
    assert!(
        denied.tools[0]
            .description(Lang::En)
            .contains("not allowed")
    );
}

#[test]
fn elapsed_labels() {
    assert_eq!(duration_label(Some(406_980), Lang::Zh), "用时 6分钟 46秒");
    assert_eq!(duration_label(Some(406_980), Lang::En), "Worked for 6m 46s");
    assert_eq!(duration_label(Some(3_600_000), Lang::Zh), "用时 1小时");
    assert_eq!(
        duration_label(Some(3_659_400), Lang::En),
        "Worked for 1h 59s"
    );
    assert_eq!(duration_label(Some(920), Lang::Zh), "用时 不到 1 秒");
    assert_eq!(duration_label(None, Lang::Zh), "执行过程");
}

#[test]
fn thought_follows_until_scrolled_away() {
    use cpui::{App, Context, Offscreen};
    #[derive(Default)]
    struct Log {
        text: String,
        offset: f32,
        bottom: bool,
        follow: bool,
    }
    impl App for Log {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let area = thought_body(ui, &self.text, self.follow);
            self.offset = ui.scroll_offset(&area);
            self.bottom = ui.is_scrolled_to_end(&area);
        }
    }
    let mut skin = crate::theme(false);
    skin.motion = 0.;
    let mut ctx = Context::new(skin);
    let mut canvas = Offscreen::new(500., 400., 1.).unwrap();
    let mut log = Log {
        text: "sample\n".repeat(36),
        follow: true,
        ..Default::default()
    };
    let mut draw = |app: &mut Log, dy: f32| {
        ctx.input.pointer = Some((40., 60.));
        ctx.input.scroll = dy;
        for _ in 0..4 {
            ctx.frame(&mut canvas, app);
        }
    };
    draw(&mut log, 0.);
    assert!(log.bottom && log.offset > 0.);
    let initial = log.offset;
    log.text.push_str("next\n");
    draw(&mut log, 0.);
    assert!(log.bottom && log.offset > initial);
    draw(&mut log, -100.);
    assert!(!log.bottom);
    let paused = log.offset;
    log.text.push_str("more\n");
    draw(&mut log, 0.);
    assert_eq!(log.offset, paused);
    draw(&mut log, 1000.);
    log.text.push_str("last\n");
    draw(&mut log, 0.);
    assert!(log.bottom && log.offset > initial);
}

#[test]
fn only_live_headings_highlight_and_respect_reduced_motion() {
    use cpui::{App, Context, Offscreen};
    struct Sample(bool);
    impl App for Sample {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let bg = ui.theme().background;
            ui.column().fill().items_start().bg(bg).children(|ui| {
                heading(
                    ui,
                    I::Terminal,
                    Lang::Zh.t("commands_active"),
                    &mut false,
                    self.0,
                );
                heading(ui, I::Lightbulb, Lang::Zh.t("thoughts"), &mut false, self.0);
                heading(ui, I::Lightbulb, Lang::En.t("thoughts"), &mut false, self.0);
                if self.0 {
                    compaction(ui, Lang::Zh);
                }
            });
        }
    }
    for palette in crate::chrome::THEMES.iter() {
        for (active, motion) in [(true, 1.), (false, 1.), (true, 0.)] {
            let mut skin = palette.skin();
            skin.motion = motion;
            let mut ctx = Context::new(skin);
            let mut canvas = Offscreen::new(400., 120., 1.).unwrap();
            let mut sample = Sample(active);
            let epoch = std::time::Instant::now();
            let preview = active
                && motion > 0.
                && matches!(palette.id.as_str(), "winc-paper" | "midnight")
                && std::env::var_os("PILOTDECK_PREVIEWS").is_some();
            let frames: Vec<_> = if preview {
                (0..=2200).step_by(50).collect()
            } else {
                vec![0, 50, 1100, 2150, 2200]
            };
            let mut first = Vec::new();
            let mut next = Vec::new();
            for ms in frames {
                ctx.input.time = Some(epoch + std::time::Duration::from_millis(ms));
                ctx.frame(&mut canvas, &mut sample);
                if preview {
                    crate::tests::preview(&canvas, &format!("sweep{}{ms}", palette.id));
                }
                match ms {
                    50 => first = canvas.snapshot().pixels[..400 * 84].to_vec(),
                    1100 => next = canvas.snapshot().pixels[..400 * 84].to_vec(),
                    2150 | 2200 => assert_eq!(
                        first.as_slice(),
                        &canvas.snapshot().pixels[..400 * 84],
                        "wrap {}",
                        palette.id
                    ),
                    _ => {}
                }
            }
            for (a, b) in first
                .as_chunks::<{ 400 * 28 }>()
                .0
                .iter()
                .zip(next.as_chunks::<{ 400 * 28 }>().0)
            {
                let delta = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| x.to_le_bytes()[1].abs_diff(y.to_le_bytes()[1]))
                    .max()
                    .unwrap();
                if active && motion > 0. {
                    assert!(
                        (16..=65).contains(&delta),
                        "{} contrast delta {delta}",
                        palette.id
                    );
                } else {
                    assert_eq!(delta, 0);
                }
            }
            // Check the second half of the Chinese label, before the chevron.
            assert!((0..28).any(|y| {
                first[y * 400 + 65..y * 400 + 100]
                    .iter()
                    .any(|pixel| *pixel != first[0])
            }));
        }
    }
}
