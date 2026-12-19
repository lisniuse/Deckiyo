//! Native GitHub-flavored Markdown for assistant replies, including partial streams.
use crate::{I, Lang, Ui, icon, line};
use cpui::{Align, RichTextUi};
use markdown::{
    ParseOptions,
    mdast::{AlignKind, Node, Table},
};
use std::{collections::HashMap, rc::Rc};

struct Document {
    root: Node,
    refs: HashMap<String, String>,
}

impl Document {
    fn parse(text: &str) -> Option<Self> {
        let root = markdown::to_mdast(text, &ParseOptions::gfm()).ok()?;
        let mut refs = HashMap::new();
        fn collect(node: &Node, refs: &mut HashMap<String, String>) {
            if let Node::Definition(d) = node {
                refs.entry(d.identifier.clone())
                    .or_insert_with(|| d.url.clone());
            }
            if let Some(children) = node.children() {
                for child in children {
                    collect(child, refs);
                }
            }
        }
        collect(&root, &mut refs);
        Some(Self { root, refs })
    }
}

pub fn draw(ui: &mut Ui<'_>, text: &str, l: Lang) {
    // Each turn is keyed by the conversation view. Reparse only when its source changes.
    let doc = ui.local(("markdown", text), || Document::parse(text).map(Rc::new));
    let Some(doc) = doc else {
        ui.text(text).w_fill().selectable();
        return;
    };
    let view = View { l, refs: &doc.refs };
    ui.column()
        .gap(10)
        .w_fill()
        .children(|ui| view.blocks(ui, &doc.root));
}

#[derive(Default, Clone, Copy)]
struct Style<'a> {
    bold: bool,
    italic: bool,
    strike: bool,
    url: Option<&'a str>,
}
struct View<'a> {
    l: Lang,
    refs: &'a HashMap<String, String>,
}

fn safe_url(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://"))
        && !s
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\\'))
}

impl View<'_> {
    fn inline<'a>(
        &'a self,
        spans: &mut RichTextUi<'_, '_, String>,
        n: &'a Node,
        mut style: Style<'a>,
    ) {
        match n {
            Node::Strong(_) => style.bold = true,
            Node::Emphasis(_) => style.italic = true,
            Node::Delete(_) => style.strike = true,
            Node::Link(link) => style.url = Some(&link.url),
            Node::LinkReference(link) => {
                style.url = self.refs.get(&link.identifier).map(String::as_str)
            }
            _ => {}
        }
        if let Some(children) = n.children() {
            for child in children {
                self.inline(spans, child, style);
            }
            return;
        }
        let mut code = false;
        let s = match n {
            Node::Text(text) => text.value.as_str(),
            Node::Break(_) => "\n",
            Node::Html(tag)
                if matches!(
                    tag.value.to_ascii_lowercase().as_str(),
                    "<br>" | "<br/>" | "<br />"
                ) =>
            {
                "\n"
            }
            Node::InlineCode(text) => {
                code = true;
                &text.value
            }
            Node::Image(img) => {
                style.url = Some(&img.url);
                if img.alt.is_empty() {
                    &img.url
                } else {
                    &img.alt
                }
            }
            Node::ImageReference(img) => {
                style.url = self.refs.get(&img.identifier).map(String::as_str);
                &img.alt
            }
            Node::FootnoteReference(note) => {
                spans.text(format!("[{}]", note.identifier));
                return;
            }
            _ => {
                spans.text(n.to_string());
                return;
            }
        };
        let mut run = if let Some(url) = style.url.filter(|s| safe_url(s)) {
            spans.link(s, url.to_owned())
        } else if code {
            spans.code(s)
        } else {
            spans.text(s)
        };
        if style.bold {
            run = run.font_bold();
        }
        if style.italic {
            run = run.italic();
        }
        if style.strike {
            run.line_through();
        }
    }

    fn paragraph(&self, ui: &mut Ui<'_>, node: &Node, bold: bool, size: f32, align: Align) {
        let link = ui
            .rich_text::<String>(|s| {
                self.inline(
                    s,
                    node,
                    Style {
                        bold,
                        ..Default::default()
                    },
                )
            })
            .text_size(size)
            .line_height(size + 8.)
            .text_align(align)
            .w_fill()
            .selectable()
            .clicked_key();
        if let Some(url) = link
            && open::that_detached(&url).is_err()
        {
            ui.copy_text(&url);
            ui.toast(self.l.t("open_link_error"));
        }
    }
    fn blocks(&self, ui: &mut Ui<'_>, parent: &Node) {
        let t = ui.theme();
        for (index, node) in parent.children().into_iter().flatten().enumerate() {
            ui.key(index, |ui| match node {
                Node::Definition(_) => {}
                Node::Paragraph(_) => self.paragraph(ui, node, false, t.font_size, Align::Start),
                Node::Heading(h) => {
                    let extra = [8., 6., 4., 2., 1., 0.][h.depth as usize - 1];
                    self.paragraph(ui, node, true, t.font_size + extra, Align::Start);
                }
                Node::ThematicBreak(_) => line(ui),
                Node::Table(table) => self.table(ui, table),
                Node::Blockquote(_) => {
                    ui.row().w_fill().items_stretch().gap(12).children(|ui| {
                        ui.column().w(3).rounded(2).bg(t.ring.alpha(0.55));
                        ui.column()
                            .w_fill()
                            .gap(6)
                            .py(2)
                            .text_color(t.muted_foreground)
                            .children(|ui| self.blocks(ui, node));
                    });
                }
                Node::List(list) => {
                    ui.column()
                        .w_fill()
                        .gap(if list.spread { 9 } else { 4 })
                        .children(|ui| {
                            for (i, child) in list.children.iter().enumerate() {
                                let Node::ListItem(item) = child else {
                                    continue;
                                };
                                ui.row().w_fill().items_start().gap(7).children(|ui| {
                                    if let Some(done) = item.checked {
                                        ui.column().w(18).pt(3).children(|ui| {
                                            if done {
                                                ui.icon(I::SquareCheck)
                                                    .size(16)
                                                    .text_color(t.success);
                                            } else {
                                                ui.row()
                                                    .size(14, 14)
                                                    .rounded(3)
                                                    .border(1, t.muted_foreground);
                                            }
                                        });
                                    } else {
                                        let label = if list.ordered {
                                            format!("{}.", list.start.unwrap_or(1) as usize + i)
                                        } else {
                                            "•".to_owned()
                                        };
                                        ui.text(&label)
                                            .w((label.chars().count() as f32 * 8.).max(16.))
                                            .text_align(Align::End)
                                            .line_height(t.font_size + 8.)
                                            .text_color(t.muted_foreground);
                                    }
                                    ui.column()
                                        .w_fill()
                                        .gap(5)
                                        .children(|ui| self.blocks(ui, child));
                                });
                            }
                        });
                }
                Node::Code(code) => {
                    ui.column()
                        .w_fill()
                        .p(12)
                        .gap(5)
                        .rounded(9)
                        .bg(t.muted)
                        .children(|ui| {
                            ui.row().w_fill().children(|ui| {
                                ui.text(code.lang.as_deref().unwrap_or_default())
                                    .muted()
                                    .text_size(12);
                                ui.spacer();
                                if icon(ui, I::Copy, self.l.t("copy")) {
                                    ui.copy_text(&code.value);
                                    ui.toast(self.l.t("copied"));
                                }
                            });
                            ui.text(&code.value)
                                .mono()
                                .text_size(13)
                                .line_height(20)
                                .selectable()
                                .w_fill();
                        });
                }
                Node::FootnoteDefinition(note) => {
                    ui.row().w_fill().items_start().gap(6).children(|ui| {
                        ui.text(format!("[{}]", note.identifier))
                            .muted()
                            .text_size(12);
                        ui.column()
                            .w_fill()
                            .gap(4)
                            .children(|ui| self.blocks(ui, node));
                    });
                }
                _ => {
                    ui.text(node.to_string()).w_fill().selectable();
                }
            });
        }
    }

    fn table(&self, ui: &mut Ui<'_>, table: &Table) {
        let t = ui.theme();
        let columns = table.align.len();
        if columns == 0 {
            return;
        }
        let available = ui.available_width();
        let min_width = columns as f32 * 96.;
        let width = available.max(min_width);
        let draw = |ui: &mut Ui<'_>| {
            ui.column().w(width).rounded(9).bordered().children(|ui| {
                for (r, row) in table.children.iter().enumerate() {
                    let Some(cells) = row.children() else {
                        continue;
                    };
                    if r != 0 {
                        line(ui);
                    }
                    let bg = if r == 0 {
                        t.muted
                    } else if r % 2 == 0 {
                        t.background.mix(t.foreground, 0.018)
                    } else {
                        t.background
                    };
                    ui.row().w_fill().items_stretch().bg(bg).children(|ui| {
                        for (col, alignment) in table.align.iter().enumerate() {
                            if col > 0 {
                                ui.column().w(1).bg(t.border);
                            }
                            let align = match alignment {
                                AlignKind::Center => Align::Center,
                                AlignKind::Right => Align::End,
                                _ => Align::Start,
                            };
                            ui.column()
                                .w_fill()
                                .min_h(36)
                                .px(12)
                                .py(7)
                                .justify_center()
                                .children(|ui| {
                                    if let Some(cell) = cells.get(col) {
                                        self.paragraph(ui, cell, r == 0, t.font_size, align);
                                    }
                                });
                        }
                    });
                }
            });
        };
        if min_width > available {
            ui.scroll().flex_row().w_fill().pb(10).children(draw);
        } else {
            draw(ui);
        }
    }
}

#[test]
fn gfm_structures() {
    let source = "| 项目 | 数值 |\n|:---|---:|\n|苹果|3|\n|香蕉|5|\n|橙子|2|\n|葡萄|8|\n\n> **测试**\n\n- [x] Done\n- [ ] More\n\n~~~sh\nprintf '|'\n~~~";
    let d = Document::parse(source).unwrap();
    let nodes = d.root.children().unwrap();
    let Node::Table(table) = &nodes[0] else {
        panic!("missing table")
    };
    assert_eq!(table.align, [AlignKind::Left, AlignKind::Right]);
    assert_eq!(table.children.len(), 5);
    assert_eq!(table.children[1].children().unwrap()[0].to_string(), "苹果");
    assert!(matches!(nodes[1], Node::Blockquote(_)));
    assert!(matches!(nodes[2], Node::List(_)));
    assert!(matches!(nodes[3], Node::Code(_)));
    for (i, _) in source.char_indices() {
        assert!(Document::parse(&source[..i]).is_some());
    }
    assert!(safe_url("https://example.org/"));
    assert!(!safe_url("file:///not-opened"));
    assert!(!safe_url("javascript:alert(1)"));
}
