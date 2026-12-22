//! Session search stays local. Cache the matching turns until the query or history changes.
use super::*;
use crate::agents::Agent;
use cpui::{Key, Scrollbar};
use state::Chat;
use std::ops::Range;

#[derive(Default)]
pub struct Search {
    pub query: String,
    cached: Option<(Agent, String)>,
    rows: Vec<ResultRow>,
    index: usize,
    pointer: Option<(f32, f32)>,
}

struct ResultRow {
    chat: usize,
    live_id: u64,
    turn: usize,
    folder: Option<String>,
    snippet: String,
    mark: Range<usize>,
    body_hit: bool,
    prompt_start: usize,
    answer_start: usize,
}

// Case conversion can expand a character (e.g. İ). Always slice the original
// message using its own character boundaries.
fn locate(text: &str, needle: &str) -> Option<Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    // Uncased queries (e.g. Chinese text or numbers) need no folded copy.
    if !needle.chars().any(|c| c.is_lowercase() || c.is_uppercase()) {
        return text.find(needle).map(|i| i..i + needle.len());
    }
    let folded = text.to_lowercase();
    let start = folded.find(needle)?;
    let end = start + needle.len();
    if text.is_ascii() {
        return Some(start..end);
    }
    let mut offset = 0;
    let mut first = 0;
    for (byte, c) in text.char_indices() {
        if offset <= start {
            first = byte;
        }
        offset += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if offset >= end {
            return Some(first..byte + c.len_utf8());
        }
    }
    None
}

fn excerpt(text: &str, at: usize, before: usize, limit: usize) -> (String, usize) {
    let start = text[..at]
        .char_indices()
        .rev()
        .nth(before.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    let body = &text[start..];
    let mut out = String::new();
    if start != 0 {
        out.push('…');
    }
    let hit = out.len() + at - start;
    if let Some((end, _)) = body.char_indices().nth(limit) {
        out.push_str(&body[..end]);
        out.push('…');
    } else {
        out.push_str(body);
    }
    (out, hit)
}

impl ResultRow {
    fn find(chat: usize, ch: &Chat, q: &str) -> Option<Self> {
        let mut turn = ch.turns.len().saturating_sub(1);
        let mut prompt = None;
        let mut answer = None;
        if !q.is_empty() {
            for (n, t) in ch.turns.iter().enumerate().rev() {
                prompt = locate(&t.prompt, q);
                answer = locate(&t.answer, q);
                if prompt.is_some() || answer.is_some() {
                    turn = n;
                    break;
                }
            }
            if prompt.is_none()
                && answer.is_none()
                && !ch.title.to_lowercase().contains(q)
                && !ch.cwd.to_string_lossy().to_lowercase().contains(q)
            {
                return None;
            }
        }
        let text = ch.turns.get(turn).map_or("", |t| {
            if prompt.is_none() && (answer.is_some() || t.prompt.is_empty() || t.prompt == ch.title)
            {
                &t.answer
            } else {
                &t.prompt
            }
        });
        let matched = prompt.as_ref().or(answer.as_ref());
        let before = if text.is_ascii() { 27 } else { 16 };
        let (snippet, start) = excerpt(text, matched.map_or(0, |r| r.start), before, 112);
        let clean = snippet.trim_start_matches(['#', ' ', '\n', '\r', '\t']);
        let skip = (snippet.len() - clean.len()).min(if matched.is_some() {
            start
        } else {
            snippet.len()
        });
        let snippet = &snippet[skip..];
        let start = start.saturating_sub(skip);
        let mark = start..start + matched.map_or(0, |r| r.len()).min(snippet[start..].len());
        let mark = if snippet.is_char_boundary(mark.end) {
            mark
        } else {
            0..0
        };
        Some(Self {
            chat,
            live_id: ch.live.id,
            turn,
            folder: None,
            snippet: snippet.replace(['\n', '\r', '\t'], " "),
            mark,
            body_hit: matched.is_some(),
            prompt_start: prompt.map_or(0, |r| r.start),
            answer_start: answer.map_or(0, |r| r.start),
        })
    }
    fn preview(
        &self,
        ui: &mut Ui<'_>,
        ch: &Chat,
        l: Lang,
        width: f32,
        spaces: &crate::workspaces::Workspaces,
    ) {
        let t = ui.theme();
        ui.scroll()
            .w(width)
            .h_fill()
            .overflow_hidden()
            .p(22)
            .gap(16)
            .scrollbar(Scrollbar::Scroll)
            .children(|ui| {
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(&ch.title)
                        .font_semibold()
                        .text_size(18)
                        .line_clamp(2)
                        .w_fill();
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.icon(I::Folder).size(14).text_color(t.muted_foreground);
                        ui.text(if spaces.managed(&ch.cwd) {
                            spaces.label(&ch.cwd, l)
                        } else {
                            ch.cwd.display().to_string()
                        })
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate();
                        if ch.turns.len() > 1 {
                            ui.text(format!("{} / {}", self.turn + 1, ch.turns.len()))
                                .muted()
                                .text_size(12);
                        }
                    });
                });
                line(ui);
                let Some(turn) = ch.turns.get(self.turn) else {
                    ui.text(l.t("search_blank")).muted();
                    return;
                };
                if !turn.prompt.is_empty() {
                    ui.column().w_fill().gap(7).children(|ui| {
                        ui.text(l.t("you")).text_size(12).font_semibold().muted();
                        ui.column()
                            .w_fill()
                            .p(12)
                            .rounded(10)
                            .bg(chrome::selected(t))
                            .children(|ui| {
                                ui.text(excerpt(&turn.prompt, self.prompt_start, 60, 280).0)
                                    .w_fill()
                                    .line_height(21)
                                    .selectable();
                            });
                    });
                }
                if !turn.answer.is_empty() || !turn.error.is_empty() {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.image(ch.agent.icon(t.is_dark())).size(16, 16);
                        ui.text(ch.agent.name()).text_size(13).font_semibold();
                        ui.text(&turn.model)
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                    });
                    if turn.answer.is_empty() {
                        ui.text(short(&turn.error, 280)).w_fill().muted();
                    } else {
                        let body = excerpt(&turn.answer, self.answer_start, 160, 1400).0;
                        markdown_view::draw(ui, &body, l);
                    }
                }
            });
    }
}

impl Search {
    pub fn invalidate(&mut self) {
        self.cached = None;
    }

    fn refresh(&mut self, chats: &[Chat], agent: Agent) -> bool {
        let q = self.query.trim().to_lowercase();
        if self
            .cached
            .as_ref()
            .is_some_and(|(a, text)| *a == agent && text == &q)
        {
            return false;
        }
        // A background completion may refresh the index as the user navigates.
        let keep = self
            .rows
            .get(self.index)
            .filter(|_| self.cached.is_none())
            .map(|r| r.live_id);
        self.rows.clear();
        self.index = 0;
        for group in history::groups(chats, &[], agent) {
            let mut folder = Some(group.label);
            for i in group.indices {
                if let Some(mut row) = ResultRow::find(i, &chats[i], &q) {
                    row.folder = folder.take();
                    if keep == Some(row.live_id) {
                        self.index = self.rows.len();
                    }
                    self.rows.push(row);
                }
            }
        }
        self.cached = Some((agent, q));
        true
    }

    fn results(
        &mut self,
        ui: &mut Ui<'_>,
        chats: &[Chat],
        l: Lang,
        wide: bool,
        moved: bool,
        reveal: bool,
    ) -> bool {
        let t = ui.theme();
        let mut open = false;
        let mut active = self.index;
        ui.row().h(38).w_fill().px(18).gap(8).children(|ui| {
            ui.text(l.t(if self.query.trim().is_empty() {
                "history"
            } else {
                "search_results"
            }))
            .font_semibold()
            .text_size(13);
            ui.text(self.rows.len()).muted().text_size(12);
        });
        let area = ui
            .list(self.rows.len())
            .estimated_row_height(66)
            .fill()
            .scrollbar(Scrollbar::Scroll)
            .show(|ui, n| {
                let row = &self.rows[n];
                ui.column().w_fill().px(8).gap(0).children(|ui| {
                    if let Some(label) = &row.folder {
                        ui.row().w_fill().h(30).px(10).gap(7).children(|ui| {
                            ui.icon(I::Folder).size(14).text_color(t.muted_foreground);
                            ui.text(label)
                                .muted()
                                .font_medium()
                                .text_size(12)
                                .w_fill()
                                .truncate();
                        });
                    }
                    let selected = n == self.index;
                    let (_, r) = ui
                        .row()
                        .w_fill()
                        .h(58)
                        .px(10)
                        .gap(10)
                        .rounded(8)
                        .bg(if selected {
                            chrome::selected(t)
                        } else {
                            t.background
                        })
                        .children_with_response(|ui| {
                            ui.icon(I::MessageSquare).size(15).text_color(if selected {
                                t.ring
                            } else {
                                t.muted_foreground
                            });
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(&chats[row.chat].title)
                                    .font_medium()
                                    .text_size(14)
                                    .w_fill()
                                    .truncate();
                                if row.snippet.trim().is_empty() {
                                    ui.text(l.t("search_blank")).text_size(12).muted();
                                } else {
                                    ui.rich_text::<String>(|s| {
                                        if !row.mark.is_empty() {
                                            s.text(&row.snippet[..row.mark.start]);
                                            s.text(&row.snippet[row.mark.clone()])
                                                .font_bold()
                                                .text_color(t.ring);
                                        }
                                        s.text(&row.snippet[row.mark.end..]);
                                    })
                                    .text_size(12)
                                    .text_color(t.muted_foreground)
                                    .w_fill()
                                    .truncate();
                                }
                            });
                            if selected && wide {
                                ui.icon(I::ChevronRight).size(14).text_color(t.ring);
                            }
                        });
                    if moved && r.hovered() {
                        active = n;
                    }
                    if hit(ui, r) {
                        active = n;
                        open = true;
                    }
                });
            });
        if active != self.index {
            self.index = active;
            ui.request_repaint();
        }
        if reveal && !self.rows.is_empty() {
            ui.scroll_to_row(&area, self.index);
        }
        open
    }
}

impl Deck {
    pub fn search_dialog(&mut self, ui: &mut Ui<'_>) {
        let (ww, wh) = ui.window_size();
        let (w, h) = ((ww - 64.).min(880.), (wh - 64.).min(560.));
        let wide = w >= 754.;
        let list_width = if wide { (w * 0.4).round() } else { w - 2. };
        let l = self.data.lang;
        let agent = self.agent();
        let s = &mut self.search;
        let chats = &self.data.chats;
        let mut pick = None;
        preferences::panel(ui, "find", w, h, |ui| {
            let t = ui.theme();
            let can_navigate = ui.input().preedit.is_empty() && ui.is_dialog_open("find");
            let down = can_navigate && ui.take_key(Key::Down);
            let up = can_navigate && ui.take_key(Key::Up);
            let mut open = false;
            ui.row()
                .w_fill()
                .h(60)
                .pl(18)
                .pr(14)
                .gap(10)
                .children(|ui| {
                    ui.icon(I::Search).size(20).text_color(t.muted_foreground);
                    let input = ui
                        .text_input(&mut s.query)
                        .placeholder(l.t("search_hint"))
                        .aria_label(l.t("find"))
                        .unframed()
                        .autofocus()
                        .clearable()
                        .w_fill()
                        .h(38)
                        .response();
                    open = can_navigate && input.submitted();
                    if ui
                        .button(l.t("search_esc"))
                        .outline()
                        .small()
                        .tooltip(l.t("close"))
                        .clicked()
                    {
                        ui.close_dialog("find");
                    }
                });
            line(ui);
            let reset = s.refresh(chats, agent);
            if reset {
                for row in &mut s.rows {
                    let path = &chats[row.chat].cwd;
                    if row.folder.is_some() && self.workspaces.managed(path) {
                        row.folder = Some(self.workspaces.label(path, l));
                    }
                }
            }
            let moved = s.pointer != ui.input().pointer && !reset && !down && !up;
            s.pointer = ui.input().pointer;
            if s.rows.is_empty() {
                let has_history = chats.iter().any(|c| c.agent == agent);
                ui.column().fill().items_center().gap(10).children(|ui| {
                    ui.spacer();
                    ui.icon(I::Search).size(32).text_color(t.muted_foreground);
                    ui.text(l.t(if !has_history {
                        "no_history"
                    } else {
                        "no_match"
                    }))
                    .font_semibold();
                    if has_history {
                        ui.text(l.t("search_retry")).muted().text_size(13);
                    }
                    ui.spacer();
                });
            } else {
                if down {
                    s.index = (s.index + 1).min(s.rows.len() - 1);
                }
                if up {
                    s.index = s.index.saturating_sub(1);
                }
                ui.row().fill().items_stretch().children(|ui| {
                    ui.column().w(list_width).h_fill().children(|ui| {
                        open |= s.results(ui, chats, l, wide, moved, down || up || reset);
                    });
                    if wide {
                        ui.column().w(1).h_fill().bg(t.border);
                        let row = &s.rows[s.index];
                        ui.key(
                            (row.chat, row.turn, row.prompt_start, row.answer_start),
                            |ui| {
                                row.preview(
                                    ui,
                                    &chats[row.chat],
                                    l,
                                    w - list_width - 3.,
                                    &self.workspaces,
                                )
                            },
                        );
                    }
                });
            }
            line(ui);
            ui.row().w_fill().h(54).px(16).gap(8).children(|ui| {
                for (key, label) in [
                    ("search_navigate", "search_jump"),
                    ("prefs_enter", "search_open"),
                ] {
                    ui.row()
                        .px(6)
                        .h(21)
                        .rounded(5)
                        .border(1, t.border)
                        .bg(crate::chrome::panel_fill(t))
                        .children(|ui| {
                            ui.text(l.t(key)).text_size(11);
                        });
                    ui.text(l.t(label)).muted().text_size(12);
                    ui.row().w(4);
                }
                ui.spacer();
                open |= ui
                    .button(l.t("search_open"))
                    .primary()
                    .disabled(s.rows.is_empty())
                    .clicked();
            });
            if open && let Some(row) = s.rows.get(s.index) {
                pick = Some((row.chat, row.body_hit.then_some(row.turn)));
                ui.close_dialog("find");
            }
        });
        if let Some((i, jump)) = pick {
            if self.selected == Some(i) {
                self.open_group(i);
                self.hub.page = "";
                self.focus = true;
            } else {
                self.switch(Some(i));
            }
            self.data.chats[i].live.jump = jump;
            self.end = jump.is_none();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use state::Turn;

    #[test]
    fn latest_match_and_cache_invalidation() {
        let mut chats = vec![Chat {
            local_pin: false,
            live: Default::default(),
            title: "发布日程".into(),
            cwd: "docs/Project".into(),
            stamp: 1,
            provider: String::new(),
            agent: Default::default(),
            external: false,
            session: None,
            turns: vec![
                Turn {
                    prompt: "版本".into(),
                    ..Default::default()
                },
                Turn {
                    answer: format!("{}İ😀 **版本**", "备".repeat(300)),
                    ..Default::default()
                },
                Turn {
                    prompt: "正在整理".into(),
                    ..Default::default()
                },
            ],
        }];
        let mut search = Search {
            query: "版本".into(),
            ..Default::default()
        };
        assert!(search.refresh(&chats, Agent::CodeWhale));
        assert!(!search.refresh(&chats, Agent::CodeWhale));
        let row = &search.rows[0];
        assert_eq!(row.turn, 1);
        assert_eq!(&row.snippet[row.mark.clone()], "版本");
        for q in ["发布", "PROJECT", "DOCS", "整理"] {
            search.query = q.into();
            assert!(search.refresh(&chats, Agent::CodeWhale));
            assert_eq!(search.rows[0].turn, 2);
        }
        assert!(search.refresh(&chats, Agent::Claude));
        assert!(search.rows.is_empty());
        assert!(search.refresh(&chats, Agent::CodeWhale));
        assert_eq!(search.rows.len(), 1);
        chats.clear();
        search.invalidate();
        assert!(search.refresh(&chats, Agent::CodeWhale));
        assert!(search.rows.is_empty());
        let s = "İ 😀";
        assert_eq!(&s[locate(s, "😀").unwrap()], "😀");
    }
}
