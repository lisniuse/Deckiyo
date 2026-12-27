//! Protocol-reported child snapshots only. Never add one snapshot to another,
//! or add a child to the parent's usage. Neither text nor tool arguments are
//! usage receipts. In particular Claude's Task result describes its last
//! response, whereas task_progress has its own running token count.
use super::{V, clean};
use crate::Lang;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Scope {
    Task,
    Response,
    Thread,
    Worker,
    PartialWorker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Usage {
    scope: Scope,
    total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<Detail>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Detail {
    // Includes cache reads and writes. They are shown as a subset of input.
    input: u64,
    output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    write: Option<u64>,
}

fn optional(v: &V) -> Option<Option<u64>> {
    if v.is_null() {
        Some(None)
    } else {
        v.as_u64().map(Some)
    }
}

impl Detail {
    fn new(input: u64, output: u64, read: &V, write: &V, separate: bool) -> Option<Self> {
        let read = optional(read)?;
        let write = optional(write)?;
        let cached = read.unwrap_or(0).checked_add(write.unwrap_or(0))?;
        let input = if separate {
            input.checked_add(cached)?
        } else {
            input
        };
        (cached <= input).then_some(Self {
            input,
            output,
            read,
            write,
        })
    }
    fn total(self) -> Option<u64> {
        self.input.checked_add(self.output)
    }
}

impl Usage {
    fn new(scope: Scope, total: &V, detail: Option<Detail>) -> Option<Self> {
        // Keep an explicit total even if a CLI supplies an incompatible
        // breakdown. Missing totals are never inferred from optional parts.
        let total = total.as_u64()?;
        Some(Self {
            scope,
            total,
            detail: detail.filter(|d| d.total() == Some(total)),
        })
    }

    pub(crate) fn label(&self, l: Lang) -> String {
        let key = match self.scope {
            Scope::Task => "worker_task_tokens",
            Scope::Response => "worker_response_tokens",
            Scope::Thread => "worker_thread_tokens",
            Scope::Worker => "worker_run_tokens",
            Scope::PartialWorker => "worker_partial_tokens",
        };
        format!("{}  ·  {} {}", l.t(key), self.total, l.t("tokens"))
    }

    pub(crate) fn breakdown(&self, l: Lang) -> Option<String> {
        let d = self.detail?;
        let cache = [
            ("worker_cache_read", d.read),
            ("worker_cache_write", d.write),
        ]
        .into_iter()
        .filter_map(|(key, count)| {
            count
                .filter(|n| *n != 0)
                .map(|n| format!("{} {n}", l.t(key)))
        })
        .collect::<Vec<_>>();
        let mut input = format!("{} {}", l.t("desk_input"), d.input);
        if !cache.is_empty() {
            input.push_str(
                &l.t("worker_includes")
                    .replace("{cache}", &cache.join(" · ")),
            );
        }
        Some(format!("{input}  ·  {} {}", l.t("desk_output"), d.output))
    }
}

pub(crate) fn claude_task(row: &V) -> Option<Usage> {
    let task = row["task_id"].as_str()?;
    let session = row["session_id"]
        .as_str()
        .or_else(|| row["sessionId"].as_str())?;
    if !clean(task)
        || task == session
        || session.is_empty()
        || row["type"] != "system"
        || !matches!(
            row["subtype"].as_str(),
            Some("task_progress" | "task_notification")
        )
        || !row["parent_tool_use_id"].is_null()
        || !row["parentToolUseId"].is_null()
    {
        return None;
    }
    Usage::new(Scope::Task, &row["usage"]["total_tokens"], None)
}

// The top-level result has no tool ID of its own. A batch with multiple
// results cannot be disambiguated. Callers also verify the session and the
// actual Agent/Task call, independently of permissions to stop a child.
pub(in crate::agents) fn claude_result(row: &V) -> Option<(&str, Usage)> {
    let msg = &row["message"];
    if row["type"] != "user"
        || msg["role"] != "user"
        || !row["parent_tool_use_id"].is_null()
        || !row["parentToolUseId"].is_null()
        || row["isSidechain"] == true
        || row["isMeta"] == true
    {
        return None;
    }
    let mut parts = msg["content"]
        .as_array()?
        .iter()
        .filter(|b| b["type"] == "tool_result");
    let part = parts.next()?;
    let id = part["tool_use_id"].as_str()?;
    if parts.next().is_some() || !clean(id) || part["is_error"] == true {
        return None;
    }
    let result = row
        .get("tool_use_result")
        .or_else(|| row.get("toolUseResult"))?;
    let agent = result["agentId"].as_str()?;
    if result["status"] != "completed"
        || !clean(agent)
        || row["session_id"] == agent
        || row["sessionId"] == agent
    {
        return None;
    }
    let u = &result["usage"];
    // Claude input_tokens excludes both cache counters. cache_creation
    // also has per-TTL subcounts that must not be added a second time.
    let detail = u["input_tokens"]
        .as_u64()
        .zip(u["output_tokens"].as_u64())
        .and_then(|(i, o)| {
            Detail::new(
                i,
                o,
                &u["cache_read_input_tokens"],
                &u["cache_creation_input_tokens"],
                true,
            )
        });
    Some((
        id,
        Usage::new(Scope::Response, &result["totalTokens"], detail)?,
    ))
}

pub(crate) fn codex(token_usage: &V) -> Option<Usage> {
    // total is scoped to the child thread. last is not a delta. Cached input
    // and reasoning output are already included in the corresponding fields.
    let t = &token_usage["total"];
    let detail = t["inputTokens"]
        .as_u64()
        .zip(t["outputTokens"].as_u64())
        .and_then(|(i, o)| {
            Detail::new(
                i,
                o,
                &t["cachedInputTokens"],
                &t["cacheWriteInputTokens"],
                false,
            )
        });
    Usage::new(Scope::Thread, &t["totalTokens"], detail)
}

pub(super) fn whale(row: &V) -> Option<Usage> {
    let u = &row["usage"];
    if u["status"] != "reported" {
        return None;
    }
    let scope = if row["has_unreported_usage"] == true || row["legacy_unreported_usage"] == true {
        Scope::PartialWorker
    } else {
        Scope::Worker
    };
    let detail = u["input_tokens"]
        .as_u64()
        .zip(u["output_tokens"].as_u64())
        .and_then(|(i, o)| Detail::new(i, o, &V::Null, &V::Null, false));
    Usage::new(scope, &u["total_tokens"], detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn result() -> V {
        json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"call1","content":"<usage>total_tokens: 1000000</usage>"}
        ]}, "tool_use_result":{"agentId":"a1","status":"completed","totalTokens":103,
            "usage":{"input_tokens":11,"output_tokens":8,"cache_read_input_tokens":80,
                "cache_creation_input_tokens":4,"cache_creation":{"ephemeral_5m_input_tokens":4}}}})
    }
    #[test]
    fn claude_snapshot_includes_each_cache_bucket_once_and_ignores_trailers() {
        let row = result();
        let (id, value) = claude_result(&row).unwrap();
        assert_eq!(id, "call1");
        assert_eq!(value.scope, Scope::Response);
        assert_eq!(value.total, 103);
        let d = value.detail.unwrap();
        assert_eq!(
            (d.input, d.output, d.read, d.write),
            (95, 8, Some(80), Some(4))
        );
        for l in [Lang::Zh, Lang::En] {
            assert!(value.label(l).contains("103"));
            let line = value.breakdown(l).unwrap();
            assert!(line.contains("95") && line.contains("80") && line.contains("4"));
        }
        let mut mismatch = result();
        mismatch["tool_use_result"]["totalTokens"] = json!(40);
        assert!(claude_result(&mismatch).unwrap().1.detail.is_none());
    }
    #[test]
    fn task_receipts_must_not_alias_the_parent() {
        let mut row = json!({"type":"system","subtype":"task_progress","session_id":"parent","task_id":"parent",
            "usage":{"total_tokens":20}});
        assert!(claude_task(&row).is_none());
        row["task_id"] = json!("child");
        assert_eq!(claude_task(&row).unwrap().total, 20);
        row["parent_tool_use_id"] = json!("nested");
        assert!(claude_task(&row).is_none());
        let mut row = result();
        row["sessionId"] = json!("a1");
        assert!(claude_result(&row).is_none());
    }

    #[test]
    fn ambiguous_or_unmetered_claude_results_are_not_usage() {
        for (path, invalid) in [
            ("/tool_use_result", V::Null),
            ("/tool_use_result/status", json!("async_launched")),
            ("/tool_use_result/agentId", V::Null),
            ("/tool_use_result/totalTokens", V::Null),
            ("/tool_use_result/totalTokens", json!(-1)),
            ("/message/content/0/tool_use_id", json!("")),
            (
                "/message/content",
                json!([{"type":"tool_result","tool_use_id":"call1"},{"type":"tool_result","tool_use_id":"call2"}]),
            ),
        ] {
            let mut row = result();
            *row.pointer_mut(path).unwrap() = invalid;
            assert!(claude_result(&row).is_none(), "{path}");
        }
        let mut row = result();
        row["parent_tool_use_id"] = json!("nested");
        assert!(claude_result(&row).is_none());
    }

    #[test]
    fn codex_counts_thread_total_including_cache_and_reasoning_exactly_once() {
        let value = codex(&json!({
            "total":{"inputTokens":50, "cachedInputTokens":25, "cacheWriteInputTokens":10,
                "outputTokens":12,"reasoningOutputTokens":9,"totalTokens":62},
            "last":{"inputTokens":5,"outputTokens":3,"totalTokens":8}
        }))
        .unwrap();
        assert_eq!(value.scope, Scope::Thread);
        assert_eq!(value.total, 62);
        assert_eq!(value.detail.unwrap().input, 50);
        assert_eq!(value.detail.unwrap().output, 12);
        assert!(codex(&json!({"last":{"totalTokens":80}})).is_none());
        for (input, read) in [(1, 20), (u64::MAX, 1)] {
            let value=codex(&json!({"total":{"inputTokens":input,"cachedInputTokens":read,"outputTokens":4,"totalTokens":5}})).unwrap();
            assert!(value.detail.is_none());
        }
    }

    #[test]
    fn codewhale_excludes_estimates_and_marks_incomplete_coverage() {
        let mut row = json!({"usage":{"status":"estimated","total_tokens":120}});
        assert!(whale(&row).is_none());
        row["usage"]["status"] = json!("reported");
        assert_eq!(whale(&row).unwrap().scope, Scope::Worker);
        row["has_unreported_usage"] = json!(true);
        let partial = whale(&row).unwrap();
        assert_eq!(partial.scope, Scope::PartialWorker);
        assert_eq!(partial.total, 120);
        assert!(partial.detail.is_none());
    }
}
