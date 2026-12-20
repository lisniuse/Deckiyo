//! Lightweight highlighting for streamed Markdown fences. Each span ends at
//! a UTF-8 boundary and carries an index into the active Winc syntax palette.
use super::*;
use std::rc::Rc;

fn scan(lang: &str, text: &str) -> Vec<(usize, usize)> {
    let mut runs = vec![];
    let lang = lang.to_ascii_lowercase();
    let hash = matches!(
        lang.as_str(),
        "python"
            | "py"
            | "python3"
            | "sh"
            | "shell"
            | "bash"
            | "zsh"
            | "powershell"
            | "ps1"
            | "ruby"
            | "rb"
            | "yaml"
            | "yml"
            | "toml"
            | "r"
            | "perl"
            | "dockerfile"
    );
    let sql = lang == "sql";
    if !hash
        && !sql
        && !matches!(
            lang.as_str(),
            "rust"
                | "rs"
                | "c"
                | "cpp"
                | "c++"
                | "h"
                | "go"
                | "java"
                | "kotlin"
                | "kt"
                | "js"
                | "javascript"
                | "jsx"
                | "ts"
                | "typescript"
                | "tsx"
                | "json"
                | "jsonc"
                | "php"
                | "swift"
                | "scala"
                | "cs"
                | "csharp"
                | "c#"
                | "dart"
                | "css"
                | "html"
                | "xml"
                | "vue"
        )
    {
        return vec![(text.len(), 0)];
    }
    let mut pos = 0;
    let mut definition = false;
    let bytes = text.as_bytes();
    while pos < text.len() {
        let rest = &text[pos..];
        let b = bytes[pos];
        let start = pos;
        let kind = if (hash && b == b'#')
            || (sql && rest.starts_with("--"))
            || (!hash && rest.starts_with("//"))
        {
            pos += rest.find('\n').unwrap_or(rest.len());
            5
        } else if !hash && rest.starts_with("/*") {
            pos += rest[2..].find("*/").map_or(rest.len(), |n| n + 4);
            5
        } else if matches!(b, b'"' | b'\'' | b'`') {
            let triple = bytes.get(pos..pos + 3) == Some(&[b, b, b]);
            let n = if triple { 3 } else { 1 };
            let quote = &text[pos..pos + n];
            pos += n;
            while pos < bytes.len() {
                if bytes[pos..].starts_with(quote.as_bytes()) {
                    pos += n;
                    break;
                }
                if bytes[pos] == b'\\' {
                    pos = (pos + 2).min(bytes.len());
                } else if !triple && b != b'`' && bytes[pos] == b'\n' {
                    break;
                } else {
                    pos += 1;
                }
            }
            if text[pos..].trim_start().starts_with(':') {
                8
            } else {
                3
            }
        } else if b.is_ascii_digit() {
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'_' | b'.'))
            {
                pos += 1;
            }
            4
        } else if b.is_ascii_alphabetic() || matches!(b, b'_' | b'@' | b'$') {
            pos += 1;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            let word = &text[start..pos];
            let tail = text[pos..].trim_start();
            let declaring = definition;
            definition = matches!(
                word,
                "fn" | "def" | "class" | "function" | "func" | "struct" | "trait" | "enum"
            );
            if declaring {
                6
            } else if definition
                || matches!(
                    word,
                    "import"
                        | "from"
                        | "as"
                        | "async"
                        | "await"
                        | "if"
                        | "in"
                        | "not"
                        | "is"
                        | "or"
                        | "and"
                        | "else"
                        | "elif"
                        | "return"
                        | "pass"
                        | "for"
                        | "while"
                        | "continue"
                        | "break"
                        | "yield"
                        | "lambda"
                        | "with"
                        | "del"
                        | "raise"
                        | "except"
                        | "try"
                        | "finally"
                        | "assert"
                        | "global"
                        | "use"
                        | "pub"
                        | "let"
                        | "mut"
                        | "impl"
                        | "ref"
                        | "self"
                        | "mod"
                        | "match"
                        | "loop"
                        | "move"
                        | "const"
                        | "var"
                        | "new"
                        | "switch"
                        | "case"
                        | "default"
                        | "do"
                        | "export"
                        | "extends"
                        | "this"
                        | "catch"
                        | "throw"
                        | "interface"
                        | "type"
                        | "static"
                        | "public"
                        | "private"
                        | "protected"
                        | "void"
                        | "final"
                        | "package"
                        | "defer"
                        | "go"
                        | "then"
                        | "fi"
                        | "done"
                        | "echo"
                )
                || (sql
                    && matches!(
                        word.to_ascii_lowercase().as_str(),
                        "select"
                            | "from"
                            | "where"
                            | "join"
                            | "on"
                            | "group"
                            | "order"
                            | "by"
                            | "insert"
                            | "update"
                            | "table"
                            | "create"
                            | "into"
                            | "limit"
                            | "and"
                            | "as"
                            | "or"
                            | "null"
                            | "values"
                            | "set"
                            | "delete"
                    ))
            {
                1
            } else if matches!(
                word,
                "true"
                    | "false"
                    | "True"
                    | "False"
                    | "None"
                    | "null"
                    | "NULL"
                    | "nil"
                    | "undefined"
                    | "NaN"
            ) {
                4
            } else if matches!(
                word,
                "len"
                    | "range"
                    | "print"
                    | "str"
                    | "float"
                    | "int"
                    | "list"
                    | "bool"
                    | "dict"
                    | "tuple"
                    | "set"
                    | "zip"
                    | "enumerate"
                    | "sorted"
                    | "map"
                    | "filter"
                    | "input"
                    | "char"
                    | "string"
                    | "number"
                    | "double"
                    | "long"
                    | "usize"
                    | "i32"
                    | "u64"
                    | "u32"
                    | "u8"
                    | "__name__"
            ) {
                2
            } else if b == b'@' || tail.starts_with('!') {
                7
            } else if tail.starts_with('(') {
                6
            } else if tail.starts_with(':') || text[..start].ends_with('.') {
                8
            } else if b.is_ascii_uppercase() || b == b'$' {
                2
            } else {
                0
            }
        } else {
            pos += rest.chars().next().unwrap().len_utf8();
            if matches!(
                b,
                b'=' | b'+' | b'-' | b'<' | b'>' | b'%' | b'*' | b'/' | b'!'
            ) {
                9
            } else {
                0
            }
        };
        if let Some((end, last)) = runs.last_mut()
            && *last == kind
        {
            *end = pos;
        } else {
            runs.push((pos, kind));
        }
    }
    runs
}

pub fn block(ui: &mut Ui<'_>, lang: &str, text: &str, l: Lang, size: f32) {
    let line_height = size + 7.;
    let t = ui.theme();
    let palette = chrome::THEMES
        .iter()
        .find(|p| p.skin().background == t.background && p.skin().ring == t.ring)
        .unwrap_or(&chrome::THEMES[if t.is_dark() { 8 } else { 0 }]);
    let runs = ui.local(("fence", lang, text), || Rc::new(scan(lang, text)));
    let count = text.split('\n').count();
    let numbers = ui.local(("lines", count), || {
        Rc::new(
            (1..=count)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    });
    let fill = crate::chrome::panel_fill(t);
    ui.column().w_fill().rounded(10).bg(fill).children(|ui| {
        ui.row().w_fill().h(38).pl(14).pr(8).gap(7).children(|ui| {
            ui.icon(I::Code).size(15).text_color(t.muted_foreground);
            ui.text(lang).muted().text_size(12).w_fill().truncate();
            if icon(ui, I::Copy, l.t("copy")) {
                ui.copy_text(text);
                ui.toast(l.t("copied"));
            }
        });
        line(ui);
        ui.row()
            .w_fill()
            .h(count as f32 * line_height + 22.)
            .items_stretch()
            .pt(10)
            .pb(12)
            .pr(10)
            .gap(12)
            .children(|ui| {
                ui.text(numbers.as_str())
                    .w(10. + count.to_string().len() as f32 * (size * 0.7).ceil())
                    .text_align(cpui::Align::End)
                    .mono()
                    .text_size(size)
                    .line_height(line_height)
                    .muted();
                ui.column().w(1).bg(t.border_strong);
                ui.scroll()
                    .flex_row()
                    .w_fill()
                    .h(count as f32 * line_height)
                    .children(|ui| {
                        ui.rich_text::<String>(|spans| {
                            let mut start = 0;
                            for &(end, k) in runs.iter() {
                                spans
                                    .text(&text[start..end])
                                    .mono()
                                    .text_color(c(palette.syntax[k]));
                                start = end;
                            }
                        })
                        .text_size(size)
                        .line_height(line_height)
                        .selectable();
                    });
            });
    });
}

#[test]
fn code_spans_lossless() {
    let s = "def bubble_sort(值):\n    x = True  # 比较\n    print('🦀')\n";
    let mut cursor = 0;
    let parts = scan("python", s)
        .into_iter()
        .map(|(end, k)| {
            let part = &s[cursor..end];
            cursor = end;
            (part, k)
        })
        .collect::<Vec<_>>();
    assert_eq!(cursor, s.len());
    for pair in [
        ("def", 1),
        ("bubble_sort", 6),
        ("True", 4),
        ("# 比较", 5),
        ("print", 2),
        ("'🦀'", 3),
    ] {
        assert!(parts.contains(&pair));
    }
    assert_eq!(scan("plain", s), vec![(s.len(), 0)]);
}
