//! CodeWhale runs a bound automation under its destination thread's permissions.
//! Never change a shared conversation to grant scheduled access.
use super::*;

pub(super) fn posture(auto: bool) -> &'static str {
    if auto { "full_access" } else { "ask" }
}
pub(super) fn permission(auto: bool) -> &'static str {
    if auto {
        "task_auto_approve"
    } else {
        "task_ask"
    }
}

pub(super) fn missed_policy(row: &V) -> &'static str {
    match val(&row["_missed"], "policy") {
        "ask" => "ask",
        "skip" => "skip",
        "run_once" => "run_once",
        _ => "",
    }
}
pub(super) fn policy_label(policy: &str) -> &'static str {
    match policy {
        "ask" => "task_missed_ask",
        "skip" => "task_missed_skip",
        "run_once" => "task_missed_once",
        _ => "task_missed_default",
    }
}

pub(super) fn enrich(api: &Api, row: &mut V, l: Lang) {
    let Ok(id) = segment(val(row, "id")) else {
        return;
    };
    if let Ok(state) = api.request("GET", &format!("automations/{id}/missed"), &V::Null, l)
        && state["automation_id"] == row["id"]
    {
        row["_missed"] = json!({"policy":state["policy"],"owed":state["owed"]});
    }
}

pub(super) fn resolve(api: &Api, a: &Action, l: Lang) -> Result<(), String> {
    let fail = || l.t("task_missed_changed").to_owned();
    let id = segment(val(&a.item, "id")).map_err(|_| fail())?;
    let path = format!("automations/{id}/missed");
    let state = api.request("GET", &path, &V::Null, l)?;
    if !state["owed"]["due_at"].is_string()
        || state["owed"] != a.item["_missed"]["owed"]
        || state["automation_id"] != a.item["id"]
    {
        return Err(fail());
    }
    let task = api.request("GET", &format!("automations/{id}"), &V::Null, l)?;
    if task["revision"] != a.item["revision"] || task["status"] != "active" {
        return Err(fail());
    }
    let op = if a.verb == "task_catch_up" {
        "run"
    } else {
        "skip"
    };
    api.request("POST", &format!("{path}/{op}"), &json!({}), l)?;
    Ok(())
}

pub(super) fn exclusive(api: &Api, item: &V, l: Lang) -> Result<String, String> {
    let err = || l.t("task_shared").to_owned();
    let thread = val(item, "destination_thread_id");
    let id = segment(thread).map_err(|_| err())?;
    if !delivery::marker(api, thread).is_some_and(|p| p.is_file()) {
        return Err(err());
    }
    let all = api.request("GET", "automations", &V::Null, l)?;
    let mut owners = rows(&all)
        .iter()
        .filter(|v| v["destination_thread_id"] == thread);
    if !owners
        .next()
        .is_some_and(|v| v["id"] == item["id"] && v["revision"] == item["revision"])
        || owners.next().is_some()
    {
        return Err(err());
    }
    let snap = api.request("GET", &format!("threads/{id}"), &V::Null, l)?;
    let t = &snap["thread"];
    if t["id"] != thread
        || t["archived"] == true
        || t["workspace"] != item["cwds"][0]
        || !rows(&snap["pending_approvals"]).is_empty()
    {
        return Err(err());
    }
    Ok(id)
}

pub(super) fn update_thread(
    api: &Api,
    id: &str,
    root: &Path,
    auto: bool,
    l: Lang,
) -> Result<(), String> {
    let data = json!({"expected_workspace":root,"expected_idle":true,"permission_posture":posture(auto),"auto_approve":auto});
    let t = api.request("PATCH", &format!("threads/{id}"), &data, l)?;
    if t["id"] != id || t["permission_posture"] != posture(auto) || t["auto_approve"] != auto {
        return Err(l.t("task_permission_error").into());
    }
    Ok(())
}

pub(super) fn save_missed(api: &Api, item: &V, saved: &V, l: Lang) -> Result<(), String> {
    let Some(policy) = item["_new_policy"].as_str() else {
        return Ok(());
    };
    let err = || l.t("task_policy_error").to_owned();
    let id = segment(val(saved, "id")).map_err(|_| err())?;
    if !matches!(policy, "ask" | "skip" | "run_once") {
        return Err(err());
    }
    let path = format!("automations/{id}/missed");
    if item["id"].is_string() && !missed_policy(item).is_empty() {
        let current = api.request("GET", &path, &V::Null, l).map_err(|_| err())?;
        if current["policy"] != missed_policy(item) {
            return Err(err());
        }
    }
    let result = api
        .request(
            "PUT",
            &format!("{path}/policy"),
            &json!({"policy":policy}),
            l,
        )
        .map_err(|_| err())?;
    if result["policy"] != policy {
        return Err(err());
    }
    Ok(())
}
