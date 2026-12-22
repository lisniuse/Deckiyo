//! CodeWhale Runtime forks by *server turn ID*. A displayed conversation can
//! omit runtime messages, so a GUI row count is never a safe undo depth.
use crate::{
    Lang,
    history::identity,
    manage::{runtime::Api, segment},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

pub(super) trait Runtime: Clone {
    fn call(&self, method: &str, path: &str, body: &Value, lang: Lang) -> Result<Value, String>;
}

impl Runtime for Api {
    fn call(&self, method: &str, path: &str, body: &Value, lang: Lang) -> Result<Value, String> {
        self.request(method, path, body, lang)
    }
}

#[derive(Clone, PartialEq)]
struct UserTurn {
    at: usize,
    text: String,
    imported: bool,
}
impl UserTurn {
    fn matches(&self, prompt: &str) -> bool {
        if self.text == prompt {
            return true;
        }
        if !self.imported || prompt.is_empty() {
            return false;
        }
        // When importing a saved document, Runtime joins its separate text
        // blocks with newlines. Deckiyo hides a standalone metadata block.
        // Never match on a prompt fragment or an incomplete envelope.
        let envelope = |raw: &str| {
            raw.trim()
                .strip_prefix("<turn_meta>")
                .and_then(|s| s.strip_suffix("</turn_meta>"))
                .is_some_and(|body| !body.contains("<turn_meta>") && !body.contains("</turn_meta>"))
        };
        self.text
            .strip_prefix(prompt)
            .and_then(|tail| tail.strip_prefix('\n'))
            .is_some_and(envelope)
            || self
                .text
                .strip_suffix(prompt)
                .and_then(|head| head.strip_suffix('\n'))
                .is_some_and(envelope)
    }
}

#[derive(Clone, PartialEq)]
struct History {
    thread: String,
    session: Option<String>,
    // Include non-user turns (compactions and accounting records) in the
    // range sent back to patch-undo. Only user turns can serve as anchors.
    ids: Vec<String>,
    users: Vec<UserTurn>,
}

#[derive(Clone)]
pub(super) struct Plan<R = Api> {
    pub paths: Vec<String>,
    pub unavailable: Option<String>,
    api: R,
    lang: Lang,
    cwd: PathBuf,
    history: History,
    index: usize,
}

fn checked_id(id: &str) -> Option<&str> {
    (!id.trim().is_empty() && !id.contains(char::is_control) && segment(id).is_ok()).then_some(id)
}

fn load_detail(
    api: &impl Runtime,
    lang: Lang,
    thread: &str,
    cwd: &Path,
    parent: Option<&str>,
) -> Result<History, String> {
    let stale = || lang.t("cw_undo_changed").to_owned();
    let path = format!("threads/{}", segment(thread).map_err(|_| stale())?);
    let detail = api.call("GET", &path, &Value::Null, lang)?;
    let head = &detail["thread"];
    if head["id"] != thread
        || head["archived"] == true
        || !head["executor"].is_null()
        || !head["workspace"]
            .as_str()
            .is_some_and(|w| identity(Path::new(w)) == identity(cwd))
        || parent.is_some_and(|expected| {
            head["parent_thread_id"] != expected || head["parent_edge_kind"] != "fork"
        })
    {
        return Err(stale());
    }
    let session = match &head["session_id"] {
        Value::Null => None,
        id => Some(
            id.as_str()
                .and_then(checked_id)
                .ok_or_else(stale)?
                .to_owned(),
        ),
    };
    let turns = detail["turns"].as_array().ok_or_else(stale)?;
    let mut ids = Vec::with_capacity(turns.len());
    let mut indices = HashMap::new();
    for turn in turns {
        let id = turn["id"].as_str().and_then(checked_id).ok_or_else(stale)?;
        if turn["thread_id"] != thread || indices.insert(id, ids.len()).is_some() {
            return Err(stale());
        }
        match turn["status"].as_str() {
            Some("completed" | "interrupted" | "failed" | "canceled" | "cancelled") => {}
            Some("queued" | "in_progress") => return Err(lang.t("cw_undo_busy").into()),
            _ => return Err(stale()),
        }
        ids.push(id.to_owned());
    }
    let mut users = Vec::new();
    let mut seen = HashSet::new();
    for item in detail["items"].as_array().ok_or_else(stale)? {
        let id = item["turn_id"].as_str().ok_or_else(stale)?;
        let &at = indices.get(id).ok_or_else(stale)?;
        if item["kind"] != "user_message" {
            continue;
        }
        // Multiple prompts on one steered turn have no independent cut.
        // A truncated summary cannot prove the full original input.
        let text = item["detail"].as_str().ok_or_else(stale)?;
        if !seen.insert(at) || text.trim().is_empty() || item["redacted"] == true {
            return Err(stale());
        }
        users.push(UserTurn {
            at,
            text: text.to_owned(),
            imported: turns[at]["imported_history"] == true,
        });
    }
    users.sort_unstable_by_key(|u| u.at);
    Ok(History {
        thread: thread.into(),
        session,
        ids,
        users,
    })
}

fn resume(api: &impl Runtime, lang: Lang, session: &str, cwd: &Path) -> Result<History, String> {
    let stale = || lang.t("cw_undo_changed").to_owned();
    let key = segment(session).map_err(|_| stale())?;
    let reply = api.call(
        "POST",
        &format!("sessions/{key}/resume-thread"),
        &json!({"mode":"agent"}),
        lang,
    )?;
    if reply["session_id"] != session {
        return Err(stale());
    }
    let thread = reply["thread_id"]
        .as_str()
        .and_then(checked_id)
        .ok_or_else(stale)?;
    let history = load_detail(api, lang, thread, cwd, None)?;
    if history.session.as_deref() != Some(session) {
        return Err(stale());
    }
    Ok(history)
}

fn file_preview(
    api: &impl Runtime,
    lang: Lang,
    thread: &str,
    dropped: &[String],
) -> Result<Vec<String>, String> {
    let invalid = || lang.t("cw_undo_files_unavailable").to_owned();
    let key = segment(thread).map_err(|_| invalid())?;
    let turn = segment(&dropped[0]).map_err(|_| invalid())?;
    let preview = api.call(
        "GET",
        &format!("threads/{key}/patch-undo?turn_id={turn}"),
        &Value::Null,
        lang,
    )?;
    if preview["turn_ids"] != json!(dropped) {
        return Err(invalid());
    }
    let paths = preview["paths"].as_array().ok_or_else(invalid)?;
    let mut seen = HashSet::new();
    paths
        .iter()
        .map(|v| {
            let raw = v.as_str().ok_or_else(invalid)?;
            if raw.is_empty()
                || raw.contains(char::is_control)
                || !seen.insert(raw)
                || !Path::new(raw)
                    .components()
                    .all(|p| matches!(p, Component::Normal(_)))
            {
                return Err(invalid());
            }
            Ok(raw.to_owned())
        })
        .collect()
}

pub(super) fn prepare<R: Runtime>(
    api: &R,
    lang: Lang,
    session: &str,
    cwd: &Path,
    prompts: &[String],
    index: usize,
) -> Result<Plan<R>, String> {
    if !cwd.is_absolute() || index >= prompts.len() || checked_id(session).is_none() {
        return Err(lang.t("cw_undo_changed").into());
    }
    let info = api.call("GET", "runtime/info", &Value::Null, lang)?;
    // Older versions can silently ignore turn_id and fall back to depth zero.
    if info["capabilities"]["thread_patch_undo_turn_id"] != true {
        return Err(lang.t("cw_undo_unsupported").into());
    }
    let history = resume(api, lang, session, cwd)?;
    if history.users.len() != prompts.len()
        || !history
            .users
            .iter()
            .zip(prompts)
            .all(|(user, prompt)| user.matches(prompt))
    {
        return Err(lang.t("cw_undo_changed").into());
    }
    let dropped = &history.ids[history.users[index].at..];
    let (paths, unavailable) = match file_preview(api, lang, &history.thread, dropped) {
        Ok(paths) => (paths, None),
        Err(_) => (
            Vec::new(),
            Some(lang.t("cw_undo_files_unavailable").to_owned()),
        ),
    };
    Ok(Plan {
        paths,
        unavailable,
        api: api.clone(),
        lang,
        cwd: cwd.to_owned(),
        history,
        index,
    })
}

pub(super) fn apply<R: Runtime>(plan: &Plan<R>, restore_files: bool) -> Result<String, String> {
    let api = &plan.api;
    let lang = plan.lang;
    let history = &plan.history;
    let changed = || lang.t("cw_undo_changed").to_owned();
    let before = history.session.as_deref().ok_or_else(changed)?;
    if restore_files && (plan.unavailable.is_some() || plan.paths.is_empty()) {
        return Err(lang.t("cw_undo_files_unavailable").into());
    }
    // Re-open the saved document to detect a rebind or newly recorded turn
    // while the user was considering the preview.
    if resume(api, lang, before, &plan.cwd)? != *history {
        return Err(changed());
    }
    let target = &history.users[plan.index];
    let dropped = &history.ids[target.at..];
    let mut body = json!({"turn_id":dropped[0]});
    let operation = if restore_files {
        // Catch edits made while the preview was open before issuing any
        // mutation. Runtime then rechecks the arrays and file contents under
        // its workspace reservation to cover races after this read.
        if !file_preview(api, lang, &history.thread, dropped)
            .is_ok_and(|current| current == plan.paths)
        {
            return Err(lang.t("rewind_files_conflict").into());
        }
        body["expected_turn_ids"] = json!(dropped);
        body["expected_paths"] = json!(plan.paths);
        "patch-undo"
    } else {
        "undo"
    };
    let key = segment(&history.thread).map_err(|_| changed())?;
    let result = api.call("POST", &format!("threads/{key}/{operation}"), &body, lang);
    let uncertain = || {
        lang.t(if restore_files {
            "cw_undo_check_files"
        } else {
            "cw_undo_check_branch"
        })
        .to_owned()
    };
    // A timeout does not mean the server rolled the operation back. Never
    // replay the POST or silently fall back to conversation-only here.
    let receipt = result.map_err(|_| uncertain())?;
    let head = &receipt["thread"];
    let fork = head["id"]
        .as_str()
        .and_then(checked_id)
        .ok_or_else(uncertain)?;
    if fork == history.thread
        || receipt["original_user_text"] != target.text
        || (restore_files && receipt["patch_result"]["files_restored"] != true)
    {
        return Err(uncertain());
    }
    let branch =
        load_detail(api, lang, fork, &plan.cwd, Some(&history.thread)).map_err(|_| uncertain())?;
    if branch.ids.len() != target.at
        || branch.users != history.users[..plan.index]
        || branch.session.as_deref() == Some(before)
        || (!head["session_id"].is_null()
            && head["session_id"].as_str() != branch.session.as_deref())
    {
        return Err(uncertain());
    }
    // Current Runtime publishes a new document before returning the fork.
    // For an unbound fork only, persist by new thread ID without ever naming
    // the original session as a write target.
    if let Some(session) = branch.session {
        return Ok(session);
    }
    let saved = api
        .call("PUT", "sessions", &json!({"thread_id":fork}), lang)
        .map_err(|_| uncertain())?;
    let session = saved["session_id"]
        .as_str()
        .and_then(checked_id)
        .filter(|s| *s != before)
        .ok_or_else(uncertain)?;
    let persisted =
        load_detail(api, lang, fork, &plan.cwd, Some(&history.thread)).map_err(|_| uncertain())?;
    if persisted.session.as_deref() != Some(session)
        || persisted.users != branch.users
        || persisted.ids != branch.ids
    {
        return Err(uncertain());
    }
    Ok(session.to_owned())
}

#[cfg(test)]
mod loopback;

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    // Keep the real Runtime transport out of these tests, including on failure.
    #[derive(Clone)]
    struct Mock(Rc<RefCell<Fixture>>);
    struct Fixture {
        source: Value,
        branch: Value,
        preview: Result<Value, String>,
        receipt: Result<Value, String>,
        requests: Vec<(String, String, Value)>,
        enabled: bool,
    }

    impl Mock {
        fn new() -> Self {
            let cwd = std::env::current_dir().unwrap();
            let source = json!({
                "thread":{"id":"source","session_id":"old","workspace":cwd},
                "turns":[
                    {"id":"u1","thread_id":"source","status":"completed"},
                    {"id":"u2","thread_id":"source","status":"completed"},
                    {"id":"summary","thread_id":"source","status":"completed"},
                    {"id":"u3","thread_id":"source","status":"interrupted"}
                ],
                "items":[
                    {"turn_id":"u3","kind":"user_message","detail":"last"},
                    {"turn_id":"u1","kind":"user_message","detail":"same"},
                    {"turn_id":"u1","kind":"agent_message","detail":"first reply"},
                    {"turn_id":"summary","kind":"context_compaction"},
                    {"turn_id":"u2","kind":"user_message","detail":"same"}
                ]
            });
            let branch = json!({
                "thread":{"id":"fork","session_id":"new","workspace":cwd,"parent_thread_id":"source","parent_edge_kind":"fork"},
                "turns":[{"id":"new-1","thread_id":"fork","status":"completed"}],
                "items":[{"turn_id":"new-1","kind":"user_message","detail":"same"}]
            });
            let receipt = Ok(
                json!({"thread":branch["thread"],"original_user_text":"same","patch_result":{"files_restored":true}}),
            );
            Self(Rc::new(RefCell::new(Fixture {
                source,
                branch,
                receipt,
                preview: Ok(
                    json!({"turn_ids":["u2","summary","u3"],"paths":["docs/one.md","two.rs"]}),
                ),
                enabled: true,
                requests: vec![],
            })))
        }
        fn plan(&self) -> Result<Plan<Self>, String> {
            prepare(
                self,
                Lang::En,
                "old",
                &std::env::current_dir().unwrap(),
                &["same".into(), "same".into(), "last".into()],
                1,
            )
        }
        fn writes(&self) -> Vec<(String, Value)> {
            self.0
                .borrow()
                .requests
                .iter()
                .filter(|(m, p, _)| m == "PUT" || (m == "POST" && p.starts_with("threads/")))
                .map(|(_, p, b)| (p.clone(), b.clone()))
                .collect()
        }
    }
    impl Runtime for Mock {
        fn call(&self, method: &str, path: &str, body: &Value, _: Lang) -> Result<Value, String> {
            let mut f = self.0.borrow_mut();
            f.requests.push((method.into(), path.into(), body.clone()));
            match (method, path) {
                ("GET", "runtime/info") => {
                    Ok(json!({"capabilities":{"thread_patch_undo_turn_id":f.enabled}}))
                }
                ("POST", "sessions/old/resume-thread") => {
                    Ok(json!({"session_id":"old","thread_id":"source"}))
                }
                ("GET", "threads/source") => Ok(f.source.clone()),
                (
                    "GET",
                    "threads/source/patch-undo?turn_id=u1" | "threads/source/patch-undo?turn_id=u2",
                ) => f.preview.clone(),
                ("POST", "threads/source/undo" | "threads/source/patch-undo") => f.receipt.clone(),
                ("GET", "threads/fork") => Ok(f.branch.clone()),
                ("PUT", "sessions") => {
                    assert_eq!(body, &json!({"thread_id":"fork"}));
                    f.branch["thread"]["session_id"] = json!("new");
                    Ok(json!({"session_id":"new"}))
                }
                _ => panic!("unexpected {method} request for {path}"),
            }
        }
    }

    #[test]
    fn native_fork_targets_one_of_two_equal_prompts_and_keeps_its_own_document() {
        for files in [false, true] {
            let mock = Mock::new();
            let plan = mock.plan().unwrap();
            assert_eq!(plan.paths, ["docs/one.md", "two.rs"]);
            assert!(plan.unavailable.is_none() && mock.writes().is_empty());
            assert_eq!(apply(&plan, files).unwrap(), "new");
            let (path, body) = if files {
                (
                    "threads/source/patch-undo",
                    json!({"turn_id":"u2","expected_turn_ids":["u2","summary","u3"],"expected_paths":["docs/one.md","two.rs"]}),
                )
            } else {
                ("threads/source/undo", json!({"turn_id":"u2"}))
            };
            assert_eq!(mock.writes(), vec![(path.into(), body)]);
        }
    }
    #[test]
    fn a_verified_unbound_branch_is_saved_without_targeting_the_original_session() {
        let mock = Mock::new();
        {
            let mut f = mock.0.borrow_mut();
            f.receipt.as_mut().unwrap()["thread"]["session_id"] = Value::Null;
            f.branch["thread"]["session_id"] = Value::Null;
        }
        assert_eq!(apply(&mock.plan().unwrap(), false).unwrap(), "new");
        assert_eq!(mock.writes().len(), 2);
        assert_eq!(
            mock.writes()[1],
            ("sessions".into(), json!({"thread_id":"fork"}))
        );
    }

    #[test]
    fn preflight_fails_closed_for_drift_mixed_threads_and_ambiguous_steering() {
        for k in 0..9 {
            let mock = Mock::new();
            {
                let mut f = mock.0.borrow_mut();
                match k {
                    0 => f.enabled = false,
                    1 => f.source["thread"]["session_id"] = json!("another"),
                    2 => f.source["thread"]["workspace"] = json!("another"),
                    3 => f.source["turns"][1]["thread_id"] = json!("another"),
                    4 => f.source["turns"][1]["status"] = json!("in_progress"),
                    5 => f.source["items"][4]["detail"] = json!("same prefix"),
                    6 => f.source["items"][4]["turn_id"] = json!("u1"),
                    7 => f.source["items"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"turn_id":"u2","kind":"user_message","detail":"steer"})),
                    _ => f.source["items"][4]["detail"] = Value::Null,
                }
            }
            assert!(mock.plan().is_err());
            assert!(mock.writes().is_empty());
        }
        let mock = Mock::new();
        let plan = mock.plan().unwrap();
        mock.0.borrow_mut().source["turns"][2]["id"] = json!("replacement");
        mock.0.borrow_mut().source["items"][3]["turn_id"] = json!("replacement");
        assert!(apply(&plan, true).is_err());
        assert!(mock.writes().is_empty());
    }

    #[test]
    fn unsafe_or_unavailable_file_previews_still_allow_conversation_only() {
        for preview in [
            Err("missing restore point".into()),
            Ok(json!({"turn_ids":["u2","u3"],"paths":["a"]})),
            Ok(json!({"turn_ids":["u2","summary","u3"],"paths":["../foreign"]})),
            Ok(json!({"turn_ids":["u2","summary","u3"],"paths":["wrong","wrong"]})),
            Ok(json!({"turn_ids":["u2","summary","u3"],"paths":[null]})),
        ] {
            let mock = Mock::new();
            mock.0.borrow_mut().preview = preview;
            let plan = mock.plan().unwrap();
            assert!(plan.paths.is_empty() && plan.unavailable.is_some());
            assert!(apply(&plan, true).is_err());
            assert!(mock.writes().is_empty());
            assert_eq!(apply(&plan, false).unwrap(), "new");
            assert_eq!(mock.writes().len(), 1);
        }
    }

    #[test]
    fn file_preview_change_does_not_issue_a_mutating_request() {
        let mock = Mock::new();
        let plan = mock.plan().unwrap();
        mock.0.borrow_mut().preview =
            Ok(json!({"turn_ids":["u2","summary","u3"],"paths":["extra.rs"]}));
        assert_eq!(
            apply(&plan, true).unwrap_err(),
            Lang::En.t("rewind_files_conflict")
        );
        assert!(mock.writes().is_empty());
    }

    #[test]
    fn ambiguous_mutations_never_retry_never_report_the_original_session() {
        for k in 0..6 {
            let mock = Mock::new();
            let plan = mock.plan().unwrap();
            {
                let mut f = mock.0.borrow_mut();
                match k {
                    0 => f.receipt = Err("timeout".into()),
                    1 => f.receipt.as_mut().unwrap()["thread"]["id"] = json!("source"),
                    2 => f.branch["thread"]["session_id"] = json!("old"),
                    3 => f.branch["thread"]["parent_thread_id"] = json!("another"),
                    4 => f.branch["items"][0]["detail"] = json!("wrong prefix"),
                    _ => {
                        f.receipt.as_mut().unwrap()["patch_result"]["files_restored"] = json!(false)
                    }
                }
            }
            assert_eq!(
                apply(&plan, true).unwrap_err(),
                Lang::En.t("cw_undo_check_files")
            );
            assert_eq!(mock.writes().len(), 1);
        }
    }

    #[test]
    fn undoing_the_first_prompt_preserves_an_empty_branch_without_touching_files() {
        let mock = Mock::new();
        {
            let mut f = mock.0.borrow_mut();
            f.preview = Ok(json!({"turn_ids":["u1","u2","summary","u3"],"paths":[]}));
            f.branch["turns"] = json!([]);
            f.branch["items"] = json!([]);
        }
        let plan = prepare(
            &mock,
            Lang::En,
            "old",
            &std::env::current_dir().unwrap(),
            &["same".into(), "same".into(), "last".into()],
            0,
        )
        .unwrap();
        assert!(plan.unavailable.is_none() && plan.paths.is_empty());
        assert!(apply(&plan, true).is_err() && mock.writes().is_empty());
        assert_eq!(apply(&plan, false).unwrap(), "new");
        assert_eq!(
            mock.writes(),
            vec![("threads/source/undo".into(), json!({"turn_id":"u1"}))]
        );
    }

    #[test]
    fn imported_history_allows_only_a_complete_separate_metadata_block() {
        let mock = Mock::new();
        let detail = "same\n<turn_meta>\nprovider metadata\n</turn_meta>";
        mock.0.borrow_mut().source["items"][4]["detail"] = json!(detail);
        assert!(mock.plan().is_err());
        mock.0.borrow_mut().source["turns"][1]["imported_history"] = json!(true);
        mock.0.borrow_mut().receipt.as_mut().unwrap()["original_user_text"] = json!(detail);
        assert_eq!(apply(&mock.plan().unwrap(), false).unwrap(), "new");
        for invalid in [
            "same\n<turn_meta>",
            "same\n<turn_meta>x</turn_meta>\nother",
            "same other\n<turn_meta>x</turn_meta>",
        ] {
            mock.0.borrow_mut().source["items"][4]["detail"] = json!(invalid);
            assert!(mock.plan().is_err());
        }
    }
}
