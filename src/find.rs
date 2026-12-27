//! Per-conversation search. Reveals are temporary and never enter saved layout state.
use crate::{I, Lang, Ui, attachments, icon, state::Turn};
use cpui::Key;
use std::{
    ops::Range,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    Prompt,
    Answer,
    Thought,
    Error,
    Steer(usize),
    Name(usize),
    Target(usize),
    Input(usize),
    Output(usize),
}
use Field::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hit {
    pub row: usize,
    pub field: Field,
    start: usize,
    end: usize,
    seek: bool,
}
impl Hit {
    pub fn within(self, field: Field, start: usize, len: usize) -> bool {
        self.field == field && self.start >= start && self.end <= start + len
    }
    pub fn tool(self, base: usize, len: usize) -> Option<Self> {
        let i = match self.field {
            Name(i) | Target(i) | Input(i) | Output(i) => i,
            _ => return None,
        };
        if i < base || i >= base + len {
            return None;
        }
        let i = i - base;
        Some(Self {
            field: match self.field {
                Name(_) => Name(i),
                Target(_) => Target(i),
                Input(_) => Input(i),
                _ => Output(i),
            },
            ..self
        })
    }
    pub fn show(self, ui: &mut Ui<'_>, text: &str, offset: usize, font: f32) {
        let Some(span) = self.range(text, offset) else {
            ui.text(text).w_fill().selectable();
            return;
        };
        let a = text[..span.start]
            .rfind('\n')
            .map_or(0, |i| i + 1)
            .max(text.ceil_char_boundary(span.start.saturating_sub(130)));
        let b = text[span.end..]
            .find('\n')
            .map_or(text.len(), |n| span.end + n)
            .min(text.floor_char_boundary((span.end + 130).min(text.len())));
        let t = ui.theme();
        ui.column().w_fill().gap(0).children(|ui| {
            if a > 0 {
                ui.text(text[..a].strip_suffix('\n').unwrap_or(&text[..a]))
                    .text_size(font)
                    .selectable()
                    .w_fill();
            }
            let (_, line) = ui.column().w_fill().children_with_response(|ui| {
                ui.rich_text::<()>(|r| {
                    r.text(&text[a..span.start]);
                    r.text(&text[span.clone()])
                        .bg(t.warning.alpha(0.43))
                        .font_bold();
                    r.text(&text[span.end..b]);
                })
                .text_size(font)
                .selectable()
                .w_fill();
            });
            if self.seek {
                ui.scroll_into_view(&line);
                ui.request_repaint_after(Duration::from_millis(25));
            }
            if b < text.len() {
                ui.text(text[b..].strip_prefix('\n').unwrap_or(&text[b..]))
                    .text_size(font)
                    .selectable()
                    .w_fill();
            }
        });
    }
    fn range(self, text: &str, base: usize) -> Option<Range<usize>> {
        let range = self.start.checked_sub(base)?..self.end.checked_sub(base)?;
        text.get(range.clone()).map(|_| range)
    }
    pub fn source(self, t: &Turn) -> &str {
        let tool = |n: usize| t.activity.tools.get(n);
        match self.field {
            Prompt => attachments::user_text(t),
            Answer => &t.answer,
            Thought => &t.activity.thinking,
            Error => &t.error,
            Steer(n) => t.trace.steers.get(n).map_or("", String::as_str),
            Name(i) => tool(i).map_or_else(
                || t.tools.get(i).map_or("", String::as_str),
                |v| v.name.as_str(),
            ),
            Target(i) => tool(i).map_or("", |v| v.target.as_str()),
            Input(i) => tool(i).map_or("", |v| v.input.as_str()),
            Output(i) => tool(i).map_or("", |v| v.output.as_str()),
        }
    }
    pub fn snippet(self, ui: &mut Ui<'_>, turn: &Turn) {
        let text = self.source(turn);
        let Some(range) = self.range(text, 0) else {
            return;
        };
        let before = text.ceil_char_boundary(range.start.saturating_sub(88));
        let after = text.floor_char_boundary((range.end + 180).min(text.len()));
        let t = ui.theme();
        ui.rich_text::<()>(|r| {
            r.text(&text[before..range.start]);
            r.text(&text[range.clone()])
                .bg(t.warning.alpha(0.4))
                .font_bold();
            r.text(&text[range.end..after]);
        })
        .text_size(13)
        .line_clamp(3)
        .w_fill()
        .selectable();
    }
}
const LIMIT: usize = 10000;
// Map expanded lowercase characters back to offsets of the original UTF-8 text.
fn matches(text: &str, needle: &str, mut add: impl FnMut(usize, usize) -> bool) {
    if needle.is_empty() {
        return;
    }
    if !needle.chars().any(|c| c.is_lowercase() || c.is_uppercase()) {
        for (start, _) in text.match_indices(needle) {
            if !add(start, start + needle.len()) {
                break;
            }
        }
        return;
    }
    let ascii = text.is_ascii();
    let lower = text.to_lowercase();
    let mut original = text.char_indices().peekable();
    let mut at = 0;
    for (start, _) in lower.match_indices(needle) {
        let end = start + needle.len();
        if ascii {
            if !add(start, end) {
                break;
            }
            continue;
        }
        while let Some(&(_, ch)) = original.peek() {
            let next = at + ch.to_lowercase().map(char::len_utf8).sum::<usize>();
            if next > start {
                break;
            }
            at = next;
            original.next();
        }
        let Some(&(first, _)) = original.peek() else {
            break;
        };
        let mut last = first;
        while at < end
            && let Some((i, c)) = original.next()
        {
            last = i + c.len_utf8();
            at += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        }
        if !add(first, last) {
            break;
        }
    }
}
pub fn collect(turns: &[Turn], query: &str) -> Vec<Hit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let mut out = Vec::new();
    for (row, turn) in turns.iter().enumerate() {
        if out.len() >= LIMIT {
            break;
        }
        let mut visit = |field| {
            let hit = Hit {
                row,
                field,
                start: 0,
                end: 0,
                seek: false,
            };
            if out.len() >= LIMIT {
                return;
            }
            matches(hit.source(turn), &q, |start, end| {
                out.push(Hit { start, end, ..hit });
                out.len() < LIMIT
            });
        };
        visit(Prompt);
        for i in 0..turn.trace.steers.len() {
            visit(Steer(i))
        }
        visit(Thought);
        for i in 0..turn.activity.tools.len().max(turn.tools.len()) {
            visit(Name(i));
            if let Some(tool) = turn.activity.tools.get(i) {
                if !tool.input.contains(&tool.target) {
                    visit(Target(i))
                }
                visit(Input(i));
                visit(Output(i));
            }
        }
        visit(Answer);
        visit(Error);
    }
    out
}
#[derive(Default)]
pub(crate) struct Find {
    open: bool,
    focus: bool,
    pub query: String,
    cached: String,
    hits: Vec<Hit>,
    current: usize,
    signature: u64,
    pending: Option<Hit>,
    until: Option<Instant>,
}
impl Find {
    pub fn start(&mut self, query: Option<(String, Hit)>) {
        self.open = true;
        self.focus = true;
        if let Some((text, hit)) = query {
            self.query = text;
            self.pending = Some(hit);
        }
    }
    #[cfg(test)]
    pub fn visible(&self) -> bool {
        self.open
    }
    #[cfg(test)]
    pub fn position(&self) -> (usize, usize) {
        (self.current, self.hits.len())
    }
    fn refresh(&mut self, turns: &[Turn]) -> bool {
        use std::hash::{Hash, Hasher};
        if self.query.trim().is_empty() {
            self.hits.clear();
            self.cached.clear();
            self.pending = None;
            self.current = 0;
            return false;
        }
        let mut h = std::hash::DefaultHasher::new();
        for t in turns {
            (
                t as *const Turn,
                t.answer.len(),
                t.error.len(),
                t.prompt.len(),
                t.trace.steers.len(),
                t.activity.thinking.len(),
                t.activity.tools.len(),
                t.tools.len(),
            )
                .hash(&mut h);
            for tool in &t.activity.tools {
                (
                    tool.input.len(),
                    tool.output.len(),
                    tool.name.len(),
                    tool.target.len(),
                )
                    .hash(&mut h);
            }
        }
        let sig = h.finish();
        if self.pending.is_none() && self.signature == sig && self.query == self.cached {
            return false;
        }
        let previously = self.pending.take().or_else(|| {
            (self.query == self.cached)
                .then(|| self.hits.get(self.current).copied())
                .flatten()
        });
        self.signature = sig;
        self.cached.clone_from(&self.query);
        self.hits = collect(turns, &self.query);
        let index = previously.and_then(|p| self.hits.iter().position(|v| *v == p));
        self.current = index.unwrap_or(0);
        index.is_none() || self.focus
    }
    pub fn bar(
        &mut self,
        ui: &mut Ui<'_>,
        turns: &[Turn],
        jump: &mut Option<usize>,
        l: Lang,
        w: f32,
    ) -> Option<Hit> {
        if !self.open {
            return None;
        }
        let mut next = 0_i32;
        let mut close = ui.key_pressed(Key::Escape) && ui.take_key(Key::Escape);
        ui.row().w(w).gap(9).items_center().py(9).children(|ui| {
            ui.icon(I::Search).size(15);
            let field = ui
                .text_input(&mut self.query)
                .w_fill()
                .clearable()
                .placeholder(l.t("find_everywhere"))
                .response();
            if self.focus {
                ui.focus(&field)
            }
            // Read modifiers from the key event before take_key removes it.
            // Shift may already be released when this frame is painted.
            if field.focused() && ui.input().preedit.is_empty() {
                let backward = ui
                    .input()
                    .shortcuts
                    .contains(&cpui::Shortcut::new(Key::Enter).shift());
                if ui.take_key(Key::Enter) {
                    next = if backward { -1 } else { 1 };
                }
            }
            let changed = self.refresh(turns);
            self.focus = false;
            let len = self.hits.len();
            ui.text(format!(
                "{} / {}{}",
                if len == 0 { 0 } else { self.current + 1 },
                len,
                if len == LIMIT { "+" } else { "" }
            ))
            .text_size(12)
            .muted();
            if icon(ui, I::ChevronUp, l.t("find_prev")) {
                next = -1
            }
            if icon(ui, I::ChevronDown, l.t("find_next")) {
                next = 1
            }
            if icon(ui, I::Close, l.t("close")) {
                close = true
            }
            if len > 0 && (changed || next != 0) {
                self.current = (self.current as i32 + next).rem_euclid(len as i32) as usize;
                *jump = Some(self.hits[self.current].row);
                self.until = Some(Instant::now() + Duration::from_millis(350));
                ui.request_repaint();
            }
        });
        if close {
            *self = Self::default();
            return None;
        }
        self.hits.get(self.current).copied().map(|hit| Hit {
            seek: self.until.is_some_and(|d| Instant::now() < d),
            ..hit
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_display_fields_have_original_utf8_offsets() {
        let mut turn = Turn {
            prompt: "İ Map".into(),
            answer: "~~~\nMAP map\n~~~".into(),
            error: "map".into(),
            ..Default::default()
        };
        turn.activity.think("地图 map");
        turn.activity.tools.push(crate::activity::Tool {
            name: "Map".into(),
            input: "map".into(),
            output: "a map".into(),
            ..Default::default()
        });
        let hits = collect(std::slice::from_ref(&turn), "mAP");
        assert_eq!(
            hits.iter().map(|h| h.field).collect::<Vec<_>>(),
            [
                Prompt,
                Thought,
                Name(0),
                Input(0),
                Output(0),
                Answer,
                Answer,
                Error
            ]
        );
        for h in hits {
            assert_eq!(h.source(&turn)[h.start..h.end].to_lowercase(), "map");
        }
        assert_eq!(collect(&[turn], "地图")[0].field, Thought);
    }
}
