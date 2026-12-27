use super::*;
use crate::activity::Status;
use std::collections::BTreeSet;
use std::fmt::Write;

pub(super) const LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Scope {
    Recent,
    Requests,
    Full,
    Custom,
}

// Keep the actual wire text in the editor. A file reference from the source must not
// turn into a fresh attachment in a destination that interprets pasted paths.
fn quote(out: &mut String, text: &str, budget: usize, l: Lang) -> bool {
    let clipped = text.len() > budget;
    for line in text[..text.floor_char_boundary(budget.min(text.len()))].lines() {
        let line = if line.contains("[Attached image: ")
            || line.contains("pilotdeck-upload-")
            || line.trim_start().starts_with("@\"")
        {
            l.t("relay_attachment")
        } else {
            line
        };
        out.push_str("│ ");
        for c in line.chars() {
            if c != '\0' {
                out.push(c);
            }
        }
        out.push('\n');
        if out.len() > LIMIT {
            return false;
        }
    }
    if clipped {
        let _ = writeln!(out, "│ {}", l.t("relay_clipped"));
    }
    true
}

pub(super) fn files(out: &mut String, c: &Chat, l: Lang) {
    let mut files = BTreeSet::new();
    for tool in c
        .turns
        .iter()
        .rev()
        .take(100)
        .flat_map(|t| t.activity.tools.iter().rev())
        .take(500)
    {
        if tool.status != Status::Success
            || !matches!(
                tool.name.to_ascii_lowercase().as_str(),
                "write"
                    | "write_file"
                    | "edit"
                    | "edit_file"
                    | "apply_patch"
                    | "multiedit"
                    | "create_file"
                    | "replace"
            )
        {
            continue;
        }
        let input = serde_json::from_str::<V>(&tool.input).ok();
        let name = input
            .as_ref()
            .and_then(|v| {
                ["path", "file_path", "filePath", "target_file", "filename"]
                    .iter()
                    .find_map(|k| v[k].as_str())
            })
            .unwrap_or(&tool.target);
        let p = Path::new(name);
        let p = p.strip_prefix(&c.cwd).unwrap_or(p);
        if !name.is_empty()
            && name.len() <= 256
            && !name.contains(char::is_control)
            && !name.contains("pilotdeck-upload-")
            && p.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
            && p.file_name().is_some()
        {
            files.insert(p.to_owned());
        }
        if files.len() == 24 {
            break;
        }
    }
    if !files.is_empty() {
        let _ = writeln!(out, "\n{}", l.t("relay_files_label"));
        for p in files {
            let _ = writeln!(out, "│ {}", p.display());
        }
    }
}

// Keep user instructions verbatim and in order. Do not infer decisions from
// earlier assistant replies, tool results or private approval forms.
fn earlier_requests(text: &mut String, c: &Chat, l: Lang) {
    let older = &c.turns[1..c.turns.len() - 3];
    let mut items = Vec::new();
    let mut space = 12 * 1024;
    let mut partial = false;
    for (n, turn) in older.iter().enumerate().rev() {
        let input = std::iter::once(crate::attachments::user_text(turn))
            .chain(turn.trace.steers.iter().map(String::as_str));
        for line in input.rev().filter(|s| !s.trim().is_empty()) {
            let mut entry = format!("{} · {}\n", l.t("relay_user"), n + 2);
            if !quote(&mut entry, line, 1400, l) || entry.len() > space {
                partial = true;
                break;
            }
            space -= entry.len();
            items.push(entry);
        }
        if partial {
            break;
        }
    }
    let _ = writeln!(text, "\n{}", l.t("relay_earlier"));
    if partial {
        let _ = writeln!(text, "{}", l.t("relay_skipped"));
    }
    for item in items.into_iter().rev() {
        text.push_str(&item);
    }
}

pub(super) fn compose(c: &Chat, scope: Scope, include_files: bool, l: Lang) -> Option<String> {
    let mut text = format!(
        "{}\n\n{}\n",
        l.t("relay_request").replace("{agent}", c.agent.name()),
        l.t("relay_rules")
    );
    if scope == Scope::Custom {
        return Some(format!("{text}\n{}\n", l.t("relay_notes")));
    }
    let recent = matches!(scope, Scope::Recent | Scope::Requests);
    let len = c.turns.len();
    let mut skipped = false;
    for (i, turn) in c.turns.iter().enumerate() {
        let first = i == 0;
        if recent && !first && i + 3 < len {
            skipped = true;
            continue;
        }
        if std::mem::take(&mut skipped) {
            if scope == Scope::Requests {
                earlier_requests(&mut text, c, l);
            } else {
                let _ = writeln!(text, "\n{}", l.t("relay_skipped"));
            }
        }
        let _ = writeln!(text, "\n{} · {}", l.t("relay_user"), i + 1);
        if !quote(
            &mut text,
            crate::attachments::user_text(turn),
            if recent { 3000 } else { LIMIT },
            l,
        ) {
            return None;
        }
        let steers = &turn.trace.steers;
        let start = if recent {
            steers.len().saturating_sub(3)
        } else {
            0
        };
        if start > 0 {
            let _ = writeln!(text, "{}", l.t("relay_skipped"));
        }
        for steer in &steers[start..] {
            if !quote(&mut text, steer, if recent { 1000 } else { LIMIT }, l) {
                return None;
            }
        }
        if !turn.answer.is_empty() && (!recent || i + 3 >= len) {
            let _ = writeln!(text, "{} · {}", c.agent.name(), i + 1);
            if !quote(
                &mut text,
                &turn.answer,
                if recent { 5000 } else { LIMIT },
                l,
            ) {
                return None;
            }
        }
        if !turn.error.is_empty() {
            let _ = writeln!(text, "│ {}", l.t("relay_incomplete"));
        }
    }
    if include_files {
        files(&mut text, c, l);
    }
    text.push('\n');
    text.push_str(l.t("relay_next"));
    (text.len() <= LIMIT).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source() -> Chat {
        serde_json::from_value(json!({"title":"Notes", "agent":"claude","cwd":"Sample","turns":[]}))
            .unwrap()
    }
    #[test]
    fn transfers_visible_text_and_confirmed_relative_edits_only() {
        let mut c = source();
        let mut t = Turn {
            prompt: "Fix chart scale\n[Attached image: private-photo.png]\n@\"report.csv\"".into(),
            answer: "I updated the scale.".into(),
            error: "private stack".into(),
            ..Default::default()
        };
        t.activity.thinking = "private notes".into();
        t.trace.steers.push("Keep labels".into());
        for (path, status) in [
            ("src/chart.rs", Status::Success),
            ("../secret", Status::Success),
            ("file.rs", Status::Denied),
        ] {
            t.activity.tools.push(Tool {
                name: "Edit".into(),
                status,
                input: json!({"file_path":path, "text":"secret token"}).to_string(),
                output: "private output".into(),
                ..Default::default()
            });
        }
        c.turns.push(t);
        let text = compose(&c, Scope::Full, true, Lang::En).unwrap();
        for included in [
            "Fix chart scale",
            "Keep labels",
            "I updated the scale.",
            "src/chart.rs",
        ] {
            assert!(text.contains(included));
        }
        for excluded in ["private", "@\"", "secret", "file.rs"] {
            assert!(!text.contains(excluded));
        }
        assert!(
            !compose(&c, Scope::Full, false, Lang::En)
                .unwrap()
                .contains("chart.rs")
        );
        assert!(
            !compose(&c, Scope::Custom, true, Lang::En)
                .unwrap()
                .contains("scale")
        );
    }
    #[test]
    fn requests_preserve_earlier_user_constraints_and_omit_old_assistant_text() {
        let mut c = source();
        for i in 0..8 {
            c.turns.push(Turn {
                prompt: format!("user {i}"),
                answer: format!("assistant {i}"),
                ..Default::default()
            });
        }
        c.turns[2].trace.steers.push("Use the local cache".into());
        c.turns[2].trace.steers.push("Do not publish".into());
        c.turns[2]
            .trace
            .steers
            .push("[Attached image: hidden.png]".into());
        let s = compose(&c, Scope::Requests, false, Lang::En).unwrap();
        let mut rest = s.as_str();
        for item in [
            "user 0",
            "user 2",
            "Use the local cache",
            "Do not publish",
            "user 3",
            "user 7",
            "assistant 7",
        ] {
            rest = rest.split_once(item).unwrap().1;
        }
        assert!(!s.contains("hidden.png") && !s.contains("assistant 2"));
        c.turns[4].trace.steers = vec!["长".repeat(550); 80];
        let s = compose(&c, Scope::Requests, false, Lang::Zh).unwrap();
        assert!(
            s.contains("user 0")
                && s.contains("user 7")
                && s.contains(Lang::Zh.t("relay_skipped"))
                && s.len() <= LIMIT
        );
    }

    #[test]
    fn long_transfer_has_explicit_bounds_and_keeps_first_and_last_requests() {
        let mut c = source();
        for i in 0..14 {
            c.turns.push(Turn {
                prompt: format!("Task [{i}]"),
                answer: "结果".repeat(3000),
                ..Default::default()
            })
        }
        assert!(compose(&c, Scope::Full, false, Lang::Zh).is_none());
        let text = compose(&c, Scope::Recent, false, Lang::Zh).unwrap();
        assert!(text.len() <= LIMIT);
        assert!(
            text.contains("Task [0]") && text.contains("Task [13]") && !text.contains("Task [3]")
        );
        assert!(text.contains(Lang::Zh.t("relay_skipped")));
    }
}
