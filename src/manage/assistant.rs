//! In-memory tool definitions for interactive turns. The only executable
//! operations here are the desktop's own typed management actions.
use super::*;
use crate::engine::Request;
use crate::routes::ModelChange;

pub const TOOLS: [&str; 4] = [
    "pilotdeck_schedule",
    "pilotdeck_skill",
    "pilotdeck_mcp",
    "pilotdeck_model",
];
pub fn specs() -> V {
    let string = json!({"type":"string"});
    let strings = json!({"type":"array","items":string});
    let schema = |i: usize, description: &str, ops: &[&str], mut props: V| {
        props["operation"] = json!({"type":"string","enum":ops});
        json!({"name":TOOLS[i],"description":format!("{description} Use for explicit PilotDeck / CodeWhale management requests. Ask for missing details with request_user_input. Never ask for secrets or put them in arguments. Changes require local confirmation. Do not use shell or edit config files. Report success only after the tool succeeds."),"input_schema":{"type":"object","required":["operation"],"properties":props,"additionalProperties":false}})
    };
    json!([
        schema(
            0,
            "Manage CodeWhale scheduled tasks in PilotDeck. Create with name, prompt, frequency and local HH:MM time in this chat workspace (a separate persistent folder for temporary chats). Weekly needs days (MO..SU), once needs YYYY-MM-DD date, hourly needs interval hours, cron needs cron expression. Defaults to paused unless active=true. Delivery defaults to dedicated (reuse a separate chat), current (append here) and new (one per run) are opt-in. Temporary chats always create dedicated targets. Omit delivery on edits to retain it. List for id before editing.",
            &[
                "list", "create", "edit", "enable", "disable", "run", "delete"
            ],
            json!({
                "id":string,"name":string,"prompt":string,"active":{"type":"boolean"},
                "delivery":{"type":"string","enum":["dedicated","current","new"]},"frequency":{"type":"string","enum":["once","hourly","daily","weekly","cron"]},
                "time":string,"days":strings,"date":string,"interval":{"type":"integer"},"cron":string
            })
        ),
        schema(
            1,
            "Manage skills. Install from a registry name, github:owner/repo or HTTPS source. Other changes require exact name. Project skills belong to the service workspace.",
            &["list", "install", "enable", "disable", "update", "remove"],
            json!({
                "name":string,"source":string,"scope":{"type":"string","enum":["global","project"]}
            })
        ),
        schema(
            2,
            "Manage MCP servers by name. Add with transport, target (URL or executable), args array for stdio, or optional token_env variable NAME for HTTP.",
            &["list", "add", "enable", "disable", "check", "remove"],
            json!({
                "name":string,"transport":{"type":"string","enum":["http","sse","stdio"]},"target":string,"args":strings,"token_env":string
            })
        ),
        schema(
            3,
            "Configure CodeWhale providers and models. List optionally filtered by provider ID. Save or activate with provider and model ID. New providers need base_url. API keys can be entered only in the local confirmation field. Activate sets defaults for new conversations. Remove only inactive custom providers.",
            &["list", "save", "activate", "remove"],
            json!({
                "provider":string,"model":string,"base_url":string,"protocol":{"type":"string","enum":["openai","anthropic","responses","generate-content"]}
            })
        )
    ])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub page: &'static str,
    pub verb: &'static str,
    pub fields: Vec<(&'static str, String)>,
    pub warning: &'static str,
    pub key: bool,
}
impl Review {
    pub fn new(page: &'static str, verb: &'static str, warning: &'static str) -> Self {
        Self {
            page,
            verb,
            warning,
            key: false,
            fields: vec![],
        }
    }
    pub fn add(&mut self, label: &'static str, value: impl Into<String>) {
        let v = value.into();
        if !v.is_empty() {
            self.fields.push((label, v));
        }
    }
}
pub enum Plan {
    List(V),
    Change(Review, Action),
    Model(Review, Box<ModelChange>),
}
impl Plan {
    pub fn review(&self) -> Option<&Review> {
        match self {
            Self::List(_) => None,
            Self::Change(r, _) | Self::Model(r, _) => Some(r),
        }
    }
    pub fn execute(&self, api: &Api, req: &Request, key: &str) -> Result<V, String> {
        match self {
            Self::List(list) => return Ok(list.clone()),
            Self::Model(_, change) => change.apply(&req.exe, key, req.lang)?,
            Self::Change(r, a) if r.page == MCP => {
                mcp(&req.exe, &req.cwd, a, req.lang)?;
            }
            Self::Change(r, a) => {
                managed(api, r.page, a, &req.cwd, req.lang)?;
            }
        }
        Ok(json!({"applied":true}))
    }
}
fn clean(v: &V) -> bool {
    match v {
        V::String(s) => {
            s.len() <= 16384
                && !s.chars().any(|c| {
                    (c.is_control() && c != '\n')
                        || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        }
        V::Array(a) => a.len() <= 64 && a.iter().all(clean),
        V::Bool(_) | V::Number(_) => true,
        _ => false,
    }
}

fn item_workspace_differs(item: &V, cwd: &Path) -> bool {
    item["cwds"][0]
        .as_str()
        .is_some_and(|s| history::identity(Path::new(s)) != history::identity(cwd))
}
pub fn plan(api: &Api, req: &Request, call: &V) -> Result<Plan, String> {
    let l = req.lang;
    let err = || l.t("review_invalid").to_owned();
    let tool = val(call, "tool");
    let idx = TOOLS.iter().position(|t| *t == tool).ok_or_else(err)?;
    let a = &call["arguments"];
    let op = val(a, "operation");
    let specs = specs();
    let props = &specs[idx]["input_schema"]["properties"];
    if !call["namespace"].is_null()
        || !rows(&props["operation"]["enum"]).iter().any(|s| s == op)
        || !a.as_object().is_some_and(|o| {
            o.iter().all(|(k, v)| {
                let p = &props[k];
                clean(v)
                    && match val(p, "type") {
                        "string" => {
                            v.is_string()
                                && (p["enum"].is_null() || rows(&p["enum"]).contains(v))
                                && (k == "prompt" || !val(a, k).contains('\n'))
                        }
                        "boolean" => v.is_boolean(),
                        "integer" => v.as_u64().is_some(),
                        "array" => v.is_array() && rows(v).iter().all(V::is_string),
                        _ => false,
                    }
            })
        })
    {
        return Err(err());
    }
    if idx == 3 {
        return crate::routes::model_plan(&req.exe, a, l);
    }
    let page = [TASKS, SKILLS, MCP][idx];
    let list = || {
        let load = action("load", &V::Null);
        if page == MCP {
            mcp(&req.exe, &req.cwd, &load, l)
        } else {
            managed(api, page, &load, &req.cwd, l)
        }
    };
    if op == "list" {
        let data = list()?;
        // Only names, identifiers and scheduling state leave the computer.
        let items = rows(&data)
            .iter()
            .take(200)
            .map(|v| match page {
                TASKS => {
                    json!({"name":v["name"],"id":v["id"],"status":v["status"],"rrule":v["rrule"]})
                }
                SKILLS => {
                    json!({"name":v["name"],"enabled":v["enabled"],"bundled":v["is_bundled"],"scope":v["managed_scope"],"preview_only":v["local_scope"].is_string()})
                }
                _ => json!({"name":v["name"],"enabled":v["enabled"]}),
            })
            .collect();
        return Ok(Plan::List(V::Array(items)));
    }
    let add = matches!(op, "create" | "install" | "add");
    let item = if add {
        V::Null
    } else {
        let data = list()?;
        let k = if page == TASKS { "id" } else { "name" };
        let name = val(a, k);
        segment(name).map_err(|_| err())?;
        let mut matches = rows(&data).iter().filter(|r| val(r, k) == name);
        let row = matches.next().ok_or_else(err)?;
        if matches.next().is_some()
            || (page == SKILLS
                && matches!(op, "remove" | "update")
                && (row["is_bundled"] == true || row["plugin_id"].is_string()))
        {
            return Err(err());
        }
        row.clone()
    };
    if page == SKILLS && item["local_scope"].is_string() {
        return Err(l.t("review_workspace").into());
    }
    if page == SKILLS
        && val(a, "scope") == "project"
        && crate::history::identity(&api.root) != crate::history::identity(&req.cwd)
    {
        return Err(l.t("review_workspace").into());
    }
    let mut mutation = match op {
        "create" | "edit" | "add" | "install" => {
            let root = crate::workspaces::task_root(&req.cwd, req.temporary && page == TASKS);
            editor::Editor::proposal(page, a, item, &root).ok_or_else(err)?
        }
        "enable" => action("manage_on", &item),
        "disable" => action("manage_off", &item),
        "update" => action("skill_update", &item),
        "check" => action("mcp_check", &item),
        "remove" | "delete" => action("delete_now", &item),
        "run" => action("task_run", &item),
        _ => return Err(err()),
    };
    if page == TASKS && matches!(op, "create" | "edit") {
        if req.temporary && add {
            mutation.item["_delivery"] = delivery::FIXED.into();
        }
        if delivery::label(&mutation.item) == delivery::CURRENT {
            if req.temporary
                || val(call, "thread_id").is_empty()
                || (!add && item_workspace_differs(&mutation.item, &req.cwd))
            {
                return Err(l.t("task_target_error").into());
            }
            mutation.item["_thread"] = call["thread_id"].clone();
        }
    }
    let warning = match (page, op) {
        (SKILLS, "remove") => "skill_remove_hint",
        (SKILLS, _) => "skill_note",
        (MCP, "remove") => "mcp_remove_hint",
        (MCP, _) => "mcp_note",
        (_, "delete") => "task_remove_hint",
        (_, "run") => "task_run_hint",
        _ => "task_note",
    };
    let mut r = Review::new(page, mutation.verb, warning);
    let item = &mutation.item;
    let data = &mutation.data;
    if op != "install" {
        r.add("manage_name", val(item, "name"));
    }
    match page {
        TASKS => {
            r.add("task_delivery", l.t(delivery::label(item)));
            let task = if data.is_object() { data } else { item };
            if op == "edit" && val(task, "name") != val(item, "name") {
                r.add("review_new", val(task, "name"));
            }
            let dirs = if add { &task["cwds"] } else { &item["cwds"] };
            r.add(
                "task_directory",
                rows(dirs)
                    .iter()
                    .filter_map(V::as_str)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            r.add("task_frequency", editor::summary(val(task, "rrule"), l));
            if data.is_object() {
                r.add(
                    "task_activate",
                    l.t(if task["status"] == "active" {
                        "manage_on"
                    } else {
                        "manage_off"
                    }),
                );
            }
            r.add("task_prompt", val(task, "prompt"));
            r.add("review_id", val(item, "id"));
        }
        SKILLS => {
            r.add("skill_source", val(data, "source"));
            if val(data, "scope") == "global"
                || item["managed_scope"] == "global"
                || item["is_bundled"] == true
            {
                r.add("skill_scope", l.t("skill_global"));
            } else {
                r.add("workspace_title", api.root.display().to_string());
            }
        }
        _ => {
            r.add("mcp_type", val(data, "transport"));
            r.add(
                if data["transport"] == "stdio" {
                    "mcp_exe"
                } else {
                    "endpoint"
                },
                val(data, "target"),
            );
            r.add("mcp_args", val(data, "args"));
            r.add("mcp_env", val(data, "env"));
        }
    }
    Ok(Plan::Change(r, mutation))
}
