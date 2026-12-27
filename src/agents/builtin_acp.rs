//! Native ACP launchers. Never inherit arguments from a custom ACP endpoint.
use super::transport::s;
pub(crate) mod history;
use super::*;
use serde_json::{Value as V, json};
use std::process::Command;

pub(super) fn environment(cmd: &mut Command, agent: Agent) {
    match agent {
        Agent::Muse => {
            cmd.env("MUSE_DISABLE_APPROVAL_JUDGE", "1")
                .env("MUSE_NO_AUTO_UPDATE", "1")
                .env("MUSE_LAUNCHER_INSTALL", "0");
        }
        Agent::Antigravity => {
            cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        }
        Agent::OpenCode => {
            cmd.env("OPENCODE_DISABLE_AUTOUPDATE", "1");
        }
        _ => {}
    }
}
pub(super) fn configure(cmd: &mut Command, a: Agent, mode: Mode) {
    environment(cmd, a);
    cmd.arg("acp");
    if a == Agent::Antigravity && mode == Mode::Yolo {
        cmd.arg("--dangerously-skip-permissions");
    }
}
pub(super) fn requested(c: &Context<'_>, caps: &Capabilities) -> Result<Option<String>, String> {
    let agent = c.launch.agent;
    if !agent.builtin_acp() {
        return Ok(c.launch.acp_mode.clone());
    }
    let has = |key: &str| caps.modes.iter().any(|(id, _)| id == key);
    let key = match (agent, c.mode()) {
        (Agent::Muse, Mode::Read) => "promptUnmatched",
        (Agent::Muse, Mode::Yolo) => "allowAll",
        (_, Mode::Read) => "plan",
        (Agent::Antigravity, Mode::Edit) if has("auto_edit") && !has("accept-edits") => "auto_edit",
        (Agent::Antigravity, Mode::Edit) => "accept-edits",
        (Agent::Antigravity, Mode::Yolo) if has("yolo") => "yolo",
        (Agent::Antigravity, Mode::Yolo) => "default",
        (Agent::OpenCode, Mode::Edit | Mode::Yolo) => "build",
        _ => return Err(c.lang().t("acp_changed").into()),
    };
    if !has(key) {
        return Err(c.lang().t("acp_changed").into());
    }
    Ok(Some(key.to_string()))
}
// OpenCode can complete the launch tool while the shell itself is still running.
// The shell ID is for display/correlation only. It is never a local process handle.
pub(super) fn shell(update: &V) -> Option<crate::activity::Tool> {
    use crate::activity::Status;
    let output = &update["rawOutput"];
    let metadata = &output["metadata"];
    let id = metadata["shellID"].as_str()?.trim();
    let exit = metadata["exit"].as_i64();
    let status = match s(metadata, "status").to_ascii_lowercase().as_str() {
        "running" => Status::Running,
        "cancelled" | "killed" => Status::Stopped,
        _ if metadata["killed"] == true => Status::Stopped,
        "timeout" | "failed" => Status::Failed,
        _ if exit.is_some_and(|n| n != 0) => Status::Failed,
        "completed" | "exited" => Status::Success,
        _ if exit == Some(0) => Status::Success,
        _ => return None,
    };
    crate::background::task(
        id,
        s(&update["rawInput"], "command"),
        status,
        s(output, "output"),
    )
}
pub(super) fn interaction(v: &V) -> bool {
    v["method"] == "session/request_permission"
        && s(&v["params"]["toolCall"], "toolCallId").starts_with("interaction_")
}
pub(super) fn ask(ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
    let p = &v["params"];
    if interaction(v) {
        let mut opts = vec![];
        for o in p["options"].as_array().into_iter().flatten() {
            if !s(o, "optionId").is_empty() && !s(o, "name").is_empty() {
                opts.push(json!({"label":o["name"]}));
            }
        }
        if opts.is_empty()
            || opts.len() != p["options"].as_array().map_or(0, Vec::len)
            || opts
                .iter()
                .enumerate()
                .any(|(i, row)| opts[..i].iter().any(|o| o["label"] == row["label"]))
        {
            return ch.result(v, json!({"outcome":{"outcome":"cancelled"}}));
        }
        let title = p["toolCall"]["title"]
            .as_str()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| ch.cx.lang().t("backend_choice"));
        return ch.ask(
            v,
            json!([{"id":"question","question":title,"options":opts,"allow_free_text":false}]),
        );
    }
    let mut qs = vec![];
    let schema = &p["requestedSchema"];
    if (p["mode"].is_null() || p["mode"] == "form")
        && let Some(fields) = schema["properties"].as_object()
    {
        for (i, (key, f)) in fields.iter().enumerate() {
            let source = if f["type"] == "array" { &f["items"] } else { f };
            let mut options = vec![];
            if f["type"] == "boolean" {
                options = vec![json!({"label":"true"}), json!({"label":"false"})];
            } else if let Some(values) = source["enum"].as_array() {
                for (idx, val) in values.iter().enumerate() {
                    if let Some(text) = val.as_str() {
                        options.push(
                            json!({"label":source["enumNames"][idx].as_str().unwrap_or(text)}),
                        );
                    }
                }
            } else if let Some(choices) = source["oneOf"]
                .as_array()
                .or_else(|| source["anyOf"].as_array())
            {
                for opt in choices {
                    if let Some(text) = opt["const"].as_str() {
                        options.push(json!({"label":opt["title"].as_str().unwrap_or(text)}));
                    }
                }
            }
            if !matches!(
                s(f, "type"),
                "array" | "boolean" | "string" | "integer" | "number"
            ) || f["format"] == "password"
                || source["format"] == "password"
                || source["writeOnly"] == true
                || (f["type"] == "array" && options.is_empty())
                || f["writeOnly"] == true
            {
                return ch.result(v, json!({"action":"decline"}));
            }
            let title = f["title"]
                .as_str()
                .or_else(|| f["description"].as_str())
                .unwrap_or(key);
            qs.push(json!({"id":format!("f{i}"),"question":title,"detail":s(p,"message"),"allow_free_text":options.is_empty(),"multi_select":f["type"]=="array","options":options}));
        }
    }
    if qs.is_empty() {
        return ch.result(v, json!({"action":"decline"}));
    }
    ch.ask(v, V::Array(qs))
}
pub(super) fn response(v: &V, answers: &[V]) -> V {
    let p = &v["params"];
    if interaction(v) {
        if let Some(a) = answers.first().filter(|a| a["kind"] == "choice")
            && let Some(o) = p["options"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| o["name"] == a["value"])
        {
            return json!({"outcome":{"outcome":"selected","optionId":o["optionId"]}});
        }
        return json!({"outcome":{"outcome":"cancelled"}});
    }
    let schema = &p["requestedSchema"];
    let mut content = json!({});
    for (i, (key, f)) in schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let values = transport::choices(answers, &format!("f{i}"));
        if values.is_empty() {
            if schema["required"]
                .as_array()
                .is_some_and(|r| r.contains(&json!(key)))
            {
                return json!({"action":"cancel"});
            }
            continue;
        }
        let source = if f["type"] == "array" { &f["items"] } else { f };
        let convert = |value: &String| {
            if let Some(index) = source["enumNames"]
                .as_array()
                .and_then(|a| a.iter().position(|k| k == value))
            {
                return source["enum"][index].clone();
            }
            for option in source["oneOf"]
                .as_array()
                .or_else(|| source["anyOf"].as_array())
                .into_iter()
                .flatten()
            {
                if option["title"] == *value {
                    return option["const"].clone();
                }
            }
            match s(source, "type") {
                "boolean" => json!(value == "true"),
                "integer" => json!(value.parse::<i64>().ok()),
                "number" => json!(value.parse::<f64>().ok()),
                _ => json!(value),
            }
        };
        content[key] = if f["type"] == "array" {
            V::Array(values.iter().map(convert).collect())
        } else {
            convert(&values[0])
        };
        if content[key].is_null() {
            return json!({"action":"cancel"});
        }
    }
    json!({"action":"accept","content":content})
}

pub(super) fn failure(lang: Lang, message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    let key = if lower.contains("session")
        && (lower.contains("not found") || lower.contains("folder") || lower.contains("directory"))
    {
        "agent_no_resume"
    } else if lower.contains("model")
        && (lower.contains("not found")
            || lower.contains("unsupported")
            || lower.contains("unavailable"))
    {
        "agent_model_mismatch"
    } else {
        match controls::probe::classify(message) {
            "route_test_auth" => "backend_login",
            "route_test_network" => "backend_network",
            "mb_test_limit" => "mb_test_limit",
            "route_test_timeout" => "route_test_timeout",
            _ => "backend_unexpected",
        }
    };
    lang.t(key).into()
}

pub(super) fn isolate(cmd: &mut Command, agent: Agent, dir: &Path) {
    match agent {
        Agent::Muse => {
            cmd.arg("--no-session-log");
        }
        Agent::Antigravity => {
            cmd.arg("--gemini-dir")
                .arg(dir)
                .args(["--app-data-dir", "antigravity-cli"]);
        }
        Agent::OpenCode => {
            cmd.env("OPENCODE_DB", dir.join("opencode.db"))
                .env("XDG_STATE_HOME", dir)
                .env("OPENCODE_DISABLE_SHARE", "1");
        }
        _ => {}
    }
}

pub(super) fn client_capabilities(agent: Agent) -> V {
    let mut caps = json!({"elicitation":{"form":{}},"session":{"compaction":{}}});
    if agent == Agent::OpenCode {
        caps["_meta"] = json!({"opencode/child-session-updates":true})
    }
    caps
}
pub(super) fn compaction(update: &V) -> Option<bool> {
    let mark = if update["_meta"]["dev.muse"]["compaction"].is_object()
        || update["sessionUpdate"] == "compaction_update"
    {
        update
    } else {
        &update["_meta"]["opencode/compaction"]
    };
    match s(mark, "status") {
        "started" | "in_progress" | "running" => Some(true),
        "completed" | "failed" | "cancelled" | "aborted" | "interrupted" => Some(false),
        _ => None,
    }
}

pub(super) fn child_update(
    agent: Agent,
    session: &str,
    v: &V,
) -> Option<(String, String, Option<crate::activity::Tool>)> {
    use crate::activity::Status;
    let method = s(v, "method").trim_start_matches('_');
    if agent == Agent::Antigravity
        && method == "session/update"
        && v["params"]["sessionId"] == session
    {
        let update = &v["params"]["update"];
        let (child, tool) = s(update, "toolCallId").split_once(':')?;
        if !tool.is_empty()
            && child != session
            && child.len() == 36
            && child.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
        {
            return Some((child.into(), crate::short(s(update, "title"), 300), None));
        }
        return None;
    }
    if !matches!(
        (agent, method),
        (Agent::Antigravity, "antigravity/session/child_update")
            | (Agent::OpenCode, "opencode/session/child_update")
    ) {
        return None;
    }
    let p = &v["params"];
    let id = s(p, "childSessionId");
    if s(p, "rootSessionId") != session
        || id == session
        || id.is_empty()
        || id.len() > 150
        || id.contains(char::is_control)
    {
        return None;
    }
    let label = p["title"].as_str().unwrap_or_else(|| s(p, "label"));
    let parent = s(p, "parentSessionId");
    let title = if !parent.is_empty() && parent != session {
        format!("{} › {}", crate::short(parent, 48), label)
    } else {
        label.to_owned()
    };
    let status = p["status"].as_str().unwrap_or_else(|| s(p, "state"));
    let u = &p["update"];
    let text = match s(u, "sessionUpdate") {
        "agent_message_chunk" => crate::short(s(&u["content"], "text"), 1500),
        "tool_call" | "tool_call_update" => crate::short(s(u, "title"), 300),
        _ => crate::short(&title, 180),
    };
    let state = match status {
        "working" | "created" | "running" => Some(Status::Running),
        "completed" | "done" => Some(Status::Success),
        "interrupted" | "aborted" | "cancelled" | "stopped" | "idle" => Some(Status::Stopped),
        "failed" => Some(Status::Failed),
        _ => None,
    };
    let task =
        state.and_then(|st| crate::background::task(&format!("agent:{id}"), &title, st, &text));
    Some((id.into(), text, task))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn children_and_compaction_are_scoped() {
        let frame = json!({"method":"_opencode/session/child_update","params":{"type":"status","rootSessionId":"s","childSessionId":"worker","parentSessionId":"other","title":"Review","status":"completed"}});
        assert!(child_update(Agent::OpenCode, "other", &frame).is_none());
        let (_, title, tool) = child_update(Agent::OpenCode, "s", &frame).unwrap();
        assert!(title.contains("Review") && title.contains("other"));
        assert_eq!(tool.unwrap().status, crate::activity::Status::Success);
        assert_eq!(
            compaction(&json!({"sessionUpdate":"compaction_update","status":"in_progress"})),
            Some(true)
        );
        assert_eq!(
            compaction(&json!({"_meta":{"opencode/compaction":{"status":"completed"}}})),
            Some(false)
        );
        assert!(!failure(Lang::En, "401 SECRET").contains("SECRET"));
    }
}
