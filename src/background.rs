//! Backend-reported work, scoped to the containing turn. IDs here are
//! protocol identifiers, never local PIDs or permission to manage a process.
use crate::{
    Lang,
    activity::{Status, Tool, pretty},
    short,
};
use serde_json::Value as V;

const NAME: &str = "background_task";
const PREFIX: &str = "deckiyo:bg:";

fn field<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

pub(crate) fn task(id: &str, label: &str, status: Status, detail: &str) -> Option<Tool> {
    if id.is_empty()
        || id.len() > 160
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return None;
    }
    let title = label
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches('`');
    Some(Tool {
        id: format!("{PREFIX}{id}"),
        name: NAME.into(),
        status,
        target: short(&pretty(V::String(title.into())), 120),
        output: short(&pretty(V::String(detail.into())), 8000),
        ..Default::default()
    })
}
impl Tool {
    pub(crate) fn background_id(&self) -> Option<&str> {
        if self.name != NAME {
            return None;
        }
        self.id.strip_prefix(PREFIX)
    }
    pub(crate) fn background_title(&self, l: Lang) -> String {
        let id = self.background_id().unwrap_or_default();
        if id == "runtime:wait" {
            return l.t("bg_wait_share").replace("{n}", &self.target);
        }
        if id == "runtime:todo" {
            return l.t("bg_todo").into();
        }
        let key = match self.status {
            Status::Running => "bg_running",
            Status::Success => "bg_done",
            Status::Stopped => "bg_stopped",
            Status::Failed | Status::Denied => "bg_failed",
            Status::Unknown => "bg_unknown",
        };
        if let Some(thread) = id.strip_prefix("agent:") {
            return format!("{} · {} {}", l.t(key), l.t("bg_agent"), short(thread, 10));
        }
        let label = if self.target.is_empty() {
            id
        } else {
            &self.target
        };
        format!("{} · {}", l.t(key), short(label, 48))
    }
}

pub(crate) fn summary(tools: &[Tool], l: Lang) -> String {
    let mut counts = [0usize; 4];
    for t in tools {
        if t.background_id()
            .is_none_or(|id| id.starts_with("runtime:"))
        {
            continue;
        }
        counts[match t.status {
            Status::Success => 0,
            Status::Failed | Status::Denied => 1,
            Status::Stopped => 2,
            _ => 3,
        }] += 1;
    }
    let total = counts.iter().sum::<usize>();
    if total == 0 {
        return String::new();
    }
    let mut parts = vec![l.t("bg_total").replace("{n}", &total.to_string())];
    for (key, n) in [
        "bg_total_ok",
        "bg_total_failed",
        "bg_total_stopped",
        "bg_total_unknown",
    ]
    .into_iter()
    .zip(counts)
    {
        if n > 0 {
            parts.push(l.t(key).replace("{n}", &n.to_string()));
        }
    }
    parts.join(" · ")
}

fn status(value: &str) -> Option<Status> {
    Some(match value.trim().to_ascii_lowercase().as_str() {
        "running" | "still running" | "queued" | "pendinginit" | "in_progress" => Status::Running,
        "completed" | "✓ completed" | "succeeded" | "success" => Status::Success,
        "failed" | "timed out" | "✗ failed" | "errored" | "error" => Status::Failed,
        "killed" | "stopped" | "cancelled" | "canceled" | "interrupted" | "shutdown"
        | "↻ superseded" => Status::Stopped,
        "notfound" => Status::Unknown,
        _ => return None,
    })
}

const START_BODY: &str = "Jcode is running this in the background. Progress, checkpoints, and completion will appear here.";
pub(crate) fn jcode(title: &str, body: &str) -> Option<Tool> {
    let body = body.trim();
    if title == "Runtime" {
        if body.starts_with("👉 ") && body.contains("incomplete todo") && body.contains("Auto-poke")
        {
            return task("runtime:todo", "", Status::Success, body);
        }
        if let Some(n) = body
            .strip_prefix("⏳ Sync wait flag injected: ")?
            .strip_suffix("% of recent working time spent waiting on tools.")
        {
            let percent = n.parse::<u8>().ok().filter(|n| *n <= 100)?;
            return task("runtime:wait", &percent.to_string(), Status::Success, body);
        }
        return None;
    }
    if title != "Background task" {
        return None;
    }
    let mut lines = body.lines();
    let header = lines.next()?.replace("**", "").replace('`', "");
    let detail = lines.collect::<Vec<_>>().join("\n");
    let header = header.trim();
    let (main, signal) = ["started", "progress", "stalled", "elapsed review"]
        .into_iter()
        .find_map(|kind| {
            header
                .strip_prefix(&format!("Background task {kind} "))
                .map(|rest| (rest, kind))
        })
        .unwrap_or((
            header.strip_prefix("Background task ").unwrap_or(header),
            "",
        ));
    let (id, rest) = main.split_once(" · ")?;
    if !signal.is_empty() {
        let label = if signal == "started" {
            rest
        } else {
            rest.split(" · ").next()?
        };
        let output = if signal == "started" && detail.trim() == START_BODY {
            ""
        } else {
            body
        };
        return task(id, label, Status::Running, output);
    }
    let mut parts = rest.rsplitn(4, " · ");
    let exit = parts.next()?;
    let elapsed = parts.next()?.strip_suffix('s')?.parse::<f64>().ok()?;
    let state = status(parts.next()?)?;
    let label = parts.next()?;
    if !exit.starts_with("exit ") || !elapsed.is_finite() || elapsed < 0. {
        return None;
    }
    let mut event = task(id, label, state, body)?;
    event.ms = Some((elapsed * 1000.).round() as u64);
    Some(event)
}

// Older Jcode releases deliver a whole notification as a Markdown chunk.
// Consume only messages with known delimiters so adjacent prose survives.
pub(crate) fn legacy(text: &str) -> Option<(Tool, usize)> {
    let (title, body) = text.strip_prefix("[Jcode: ")?.split_once("] ")?;
    let header = body.lines().next()?;
    let content = if title == "Runtime" {
        header
    } else if title == "Background task" {
        if header.starts_with("**Background task started** `") {
            let rest = body.strip_prefix(header)?.trim_start();
            let end = rest.strip_prefix(START_BODY)?;
            &body[..body.len() - end.len()]
        } else if header.starts_with('`') || header.starts_with("**Background task** `") {
            let id = header.split('`').nth(1)?;
            let footer = format!("_Full output:_ `bg action=\"output\" task_id=\"{id}\"`");
            let end = body.find(&footer)? + footer.len();
            &body[..end]
        } else if header.starts_with("**Background task elapsed review**")
            || header.starts_with("**Background task stalled**")
        {
            let marker = if header.starts_with("**Background task stalled**") {
                "The watchdog re-arms if output resumes."
            } else {
                "Leave healthy work running without restarting it."
            };
            &body[..body.find(marker)? + marker.len()]
        } else {
            return None;
        }
    } else {
        return None;
    };
    let len = text.len() - body.len() + content.len();
    let event = jcode(title, content)?;
    Some((event, len))
}

pub(crate) fn claude(v: &V) -> Option<Tool> {
    let state = match field(v, "subtype") {
        "task_started" | "task_progress" => Status::Running,
        "task_notification" => status(field(v, "status"))?,
        _ => return None,
    };
    let detail = if state == Status::Running {
        field(v, "last_tool_name")
    } else {
        field(v, "summary")
    };
    let mut t = task(field(v, "task_id"), field(v, "description"), state, detail)?;
    t.ms = v["usage"]["duration_ms"].as_u64();
    t.child_usage = crate::agents::children::usage::claude_task(v).map(Box::new);
    if let Some(model) = v["model"].as_str() {
        t.input = pretty(serde_json::json!({"model":short(model,84)}));
    }
    Some(t)
}

pub(crate) fn codex_agents(item: &V) -> Vec<Tool> {
    let mut events = Vec::new();
    if let Some(states) = item["agentsStates"].as_object() {
        for (id, v) in states {
            if let Some(state) = status(field(v, "status"))
                && let Some(t) = task(&format!("agent:{id}"), "", state, field(v, "message"))
            {
                events.push(t);
            }
        }
    }
    if item["tool"] == "spawnAgent" && item["status"] == "completed" {
        for id in item["receiverThreadIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(V::as_str)
        {
            if events
                .iter()
                .all(|t| t.background_id().and_then(|v| v.strip_prefix("agent:")) != Some(id))
                && let Some(t) = task(&format!("agent:{id}"), "", Status::Running, "")
            {
                events.push(t);
            }
        }
    }
    if item["tool"] == "spawnAgent" {
        let prompt = pretty(V::String(field(item, "prompt").into()));
        let model = pretty(V::String(field(item, "model").into()));
        for t in &mut events {
            if !prompt.is_empty() {
                t.target = short(prompt.lines().next().unwrap_or(""), 100);
            }
            if !prompt.is_empty() || !model.is_empty() {
                t.input = pretty(
                    serde_json::json!({"prompt":short(&prompt,4000),"model":short(&model,84)}),
                );
            }
        }
    }
    events
}

pub(crate) fn codewhale(name: &str, output: &str) -> Option<Tool> {
    if !matches!(
        name,
        "task_create"
            | "task_read"
            | "task_cancel"
            | "bash"
            | "shell"
            | "task"
            | "task_shell_wait"
            | "exec_shell_wait"
            | "exec_command"
    ) {
        return None;
    }
    if matches!(
        name,
        "bash" | "shell" | "exec_command" | "task_shell_wait" | "exec_shell_wait"
    ) {
        let first = output.lines().next()?;
        if let Some(id) = first
            .strip_prefix("Background task started: ")
            .and_then(|line| line.strip_suffix('.'))
            .or_else(|| {
                first
                    .strip_prefix("Still running after ")
                    .and_then(|line| line.split_once("moved to the background as "))
                    .and_then(|(_, tail)| tail.strip_suffix(" (not killed)."))
            })
            && id.starts_with("shell_")
        {
            return task(id, "", Status::Running, first);
        }
        if let Some((id, tail)) = first
            .strip_prefix("Task ")
            .and_then(|line| line.split_once(' '))
            && id.starts_with("shell_")
            && let Some((state, _)) = tail.split_once(" after ")
        {
            return task(id, "", status(state)?, output);
        }
    }
    let result: V = serde_json::from_str(output).ok()?;
    let record = &result["task"];
    if record.is_object() {
        return task(
            field(record, "id"),
            field(record, "name"),
            status(field(record, "status"))?,
            field(&result, "summary"),
        );
    }
    let id = field(&result, "task_id");
    if !id.starts_with("shell_") {
        return None;
    }
    task(
        id,
        field(&result, "description"),
        status(field(&result, "status"))?,
        field(&result, "summary"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{Activity, Stream},
        agents::Agent,
        state::Turn,
    };
    use serde_json::json;

    #[test]
    fn task_updates_are_correlated_without_claiming_completion() {
        let mut t = Turn::default();
        let a = &mut t.activity;
        a.append(
            jcode(
                "Background task",
                "Background task started t1 · Check changes",
            )
            .unwrap(),
        );
        a.append(jcode("Background task", "Background task started t2 · Review").unwrap());
        a.append(
            jcode(
                "Background task",
                "Background task progress t1 · shell\n\n42%",
            )
            .unwrap(),
        );
        assert!(a.tools[0].output.contains("42%"));
        a.append(
            jcode(
                "Background task",
                "t1 · shell · ✓ completed · 2.7s · exit 0\n\nOK",
            )
            .unwrap(),
        );
        a.append(
            jcode(
                "Background task",
                "Background task progress t1 · shell\n\n43%",
            )
            .unwrap(),
        );
        a.append(
            jcode(
                "Runtime",
                "⏳ Sync wait flag injected: 88% of recent working time spent waiting on tools.",
            )
            .unwrap(),
        );
        a.finish(false);
        assert_eq!(a.tools.len(), 3);
        assert_eq!(a.tools[0].target, "Check changes");
        assert_eq!(a.tools[0].status, Status::Success);
        assert_eq!(a.tools[0].ms, Some(2700));
        assert_eq!(a.tools[1].status, Status::Unknown);
        assert!(a.tools[2].background_title(Lang::Zh).contains("88%"));
        a.text(&mut t.answer, "Done");
        t.save_calls(Agent::Jcode);
        let mut restored: Turn = serde_json::from_value(json!(t)).unwrap();
        restored.restore_calls(Agent::Jcode);
        assert_eq!(restored.activity.tools, t.activity.tools);
        assert_eq!(restored.answer, "Done");
        assert_eq!(
            summary(&restored.activity.tools, Lang::Zh),
            "后台任务 2 个 · 1 个完成 · 1 个结果未确认"
        );
    }

    #[test]
    fn legacy_notices_stay_out_of_final_reply_without_rewriting_history() {
        let answer = format!(
            "Before\n[Jcode: Background task] **Background task started** \x60b3\x60 · \x60Build\x60\n\n{START_BODY}\n[Jcode: Background task] \x60b3\x60 · \x60bash\x60 · ✗ failed · 0.8s · exit 1\n\n_Full output:_ \x60bg action=\"output\" task_id=\"b3\"\x60\n\nFinal reply\n[Jcode: Runtime] ⏳ Sync wait flag injected: 88% of recent working time spent waiting on tools.\n"
        );
        let mut t = Turn {
            answer: answer.clone(),
            ..Default::default()
        };
        t.restore_calls(Agent::Jcode);
        assert_eq!(t.answer, answer);
        assert_eq!(t.activity.tools.len(), 2);
        assert_eq!(t.activity.tools[0].status, Status::Failed);
        let shown = t
            .activity
            .parts
            .iter()
            .filter(|p| p.stream == Stream::Text)
            .map(|p| &answer[p.range.clone()])
            .collect::<String>();
        assert!(!shown.contains("Jcode:"));
        assert!(shown.contains("Final reply"));
        assert_eq!(t.activity.copy_answer(&t.answer), shown);
        let mut copy = Turn {
            answer: format!("\x60\x60\x60text\n{answer}\x60\x60\x60"),
            ..Default::default()
        };
        copy.restore_calls(Agent::Jcode);
        assert!(copy.activity.tools.is_empty());
        assert!(legacy("[Jcode: Background task] not an event").is_none());
    }
    #[test]
    fn native_events_require_task_evidence() {
        let mut a = Activity::default();
        for item in [
            json!({"task_id":"a","subtype":"task_started","description":"Search"}),
            json!({"task_id":"a","subtype":"task_progress","last_tool_name":"Grep"}),
            json!({"task_id":"a","subtype":"task_notification","status":"completed","summary":"found","usage":{"duration_ms":901}}),
        ] {
            a.append(claude(&item).unwrap());
        }
        assert_eq!(a.tools.len(), 1);
        assert_eq!(a.tools[0].target, "Search");
        assert_eq!(a.tools[0].output, "found");
        assert_eq!(a.tools[0].ms, Some(901));
        for item in [
            json!({"tool":"spawnAgent","status":"completed","receiverThreadIds":["t1"]}),
            json!({"tool":"wait","agentsStates":{"t1":{"status":"errored","message":"failed"}}}),
        ] {
            for task in codex_agents(&item) {
                a.append(task);
            }
        }
        assert_eq!(a.tools.len(), 2);
        assert_eq!(a.tools[1].status, Status::Failed);
        assert!(codewhale("read", "Background task started: shell_a.").is_none());
        assert!(codewhale("bash", "ok").is_none());
        a.append(codewhale("bash", "Background task started: shell_a.").unwrap());
        a.append(codewhale("task_shell_wait", "Task shell_a completed after 5s.").unwrap());
        assert_eq!(a.tools.len(), 3);
        assert_eq!(a.tools[2].status, Status::Success);
        assert_eq!(
            codewhale(
                "task_read",
                r#"{"task":{"name":"build","id":"t","status":"failed"}}"#
            )
            .unwrap()
            .status,
            Status::Failed
        );
    }
}
