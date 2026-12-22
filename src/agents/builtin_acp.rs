//! Native ACP launchers. Never inherit arguments from a custom ACP endpoint.
use super::transport::s;
pub(crate) mod history;
use super::*;
use serde_json::{Value as V, json};
use std::process::Command;

pub(super) fn environment(cmd: &mut Command, agent: Agent) {
    match agent {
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
        if opts.is_empty() {
            return ch.result(v, json!({"outcome":{"outcome":"cancelled"}}));
        }
        return ch.ask(v,json!([{"id":"question","question":p["toolCall"]["title"],"options":opts,"allow_free_text":false}]));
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
