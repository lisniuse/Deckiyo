use super::*;

/// A protocol event carries more information than a provider's localized error string.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Failure {
    Context,
    Compaction,
    Output,
    Quota,
    Billing,
    Auth,
    Offline,
    Timeout,
    Disconnected,
    Generic,
}

impl Failure {
    pub(crate) fn codex(error: &V) -> Option<Self> {
        let info = &error["codexErrorInfo"];
        match info
            .as_str()
            .or_else(|| info.as_object()?.keys().next().map(String::as_str))?
        {
            "contextWindowExceeded" => Some(Self::Context),
            "usageLimitExceeded" => Some(Self::Quota),
            "unauthorized" => Some(Self::Auth),
            _ => None,
        }
    }
    pub(crate) fn claude(frame: &V) -> Option<Self> {
        if !frame["parent_tool_use_id"].is_null() {
            return None;
        }
        match frame["api_error"]
            .as_str()
            .or_else(|| frame["error"].as_str())?
        {
            "usage_limit_reached" | "rate_limit" => Some(Self::Quota),
            "authentication_failed" | "authentication_error" => Some(Self::Auth),
            "billing_error" => Some(Self::Billing),
            "context_length_exceeded" => Some(Self::Context),
            _ => None,
        }
    }
    pub(crate) fn get(t: &Turn) -> Self {
        let message = state::short(&t.error, 4096).to_ascii_lowercase();
        let has = |items: &[&str]| items.iter().any(|s| message.contains(s));
        if has(&[
            "insufficient balance",
            "insufficient_balance",
            "insufficient_quota",
            "out of credits",
            "insufficient credits",
            "credit balance",
            "billing_error",
            "billing limit",
            "billing hard limit",
            "payment required",
            "余额不足",
            "余额已耗尽",
            "欠费",
        ]) {
            return Self::Billing;
        }
        if has(&[
            "unauthorized",
            "invalid api key",
            "invalid_api_key",
            "status: 401",
            "401 unauthorized",
            "invalid token",
            "authentication failed",
            "authentication_error",
            "not logged in",
            "login required",
            "sign in required",
            "登录已失效",
            "密钥无效",
            "认证失败",
        ]) {
            return Self::Auth;
        }
        if has(&["compact", "summarization", "上下文压缩", "压缩上下文"])
            && has(&[
                "failed",
                "failure",
                "unsuccessful",
                "could not",
                "unable",
                "失败",
                "无法",
            ])
        {
            return Self::Compaction;
        }
        if t.trace.failure == Some(Self::Context)
            || has(&[
                "context window",
                "context length",
                "context_length_exceeded",
                "contextwindowexceeded",
                "context overflow",
                "context_overflow",
                "context is full",
                "prompt is too long",
                "prompt too long",
                "too many input tokens",
                "maximum context",
                "上下文窗口",
                "上下文已满",
                "上下文长度",
                "提示词过长",
            ])
        {
            return Self::Context;
        }
        if has(&[
            "output limit",
            "max_output_tokens",
            "output length",
            "maximum output tokens",
            "max_tokens exceeded",
            "max completion tokens",
            "finish_reason: length",
            "reached the token limit",
            "输出上限",
            "输出限制",
            "最大输出",
        ]) {
            return Self::Output;
        }
        if let Some(f) = t.trace.failure {
            return f;
        }
        if has(&[
            "rate limit",
            "rate_limit",
            "too many requests",
            "status: 429",
            "http 429",
            "usage limit",
            "usagelimitexceeded",
            "usage_limit",
            "quota exhausted",
            "quota exceeded",
            "limit reached",
            "hit your limit",
            "hit your session limit",
            "reached your limit",
            "次数已用完",
            "用量已达",
            "额度已用尽",
            "额度耗尽",
            "额度超限",
            "请求过于频繁",
        ]) {
            return Self::Quota;
        }
        if has(&[
            "timed out",
            "timeout",
            "deadline exceeded",
            "time out",
            "超时",
        ]) {
            return Self::Timeout;
        }
        if has(&[
            "connection refused",
            "connection reset",
            "failed to connect",
            "could not connect",
            "network is unreachable",
            "network error",
            "network request failed",
            "connection lost",
            "dns error",
            "connection closed",
            "connect econn",
            "网络错误",
            "连接失败",
            "无法连接",
        ]) {
            return Self::Offline;
        }
        if [
            "interrupted",
            "safe_close",
            "agent_protocol",
            "no_session",
            "agent_no_reply",
            "no_reply",
        ]
        .iter()
        .any(|&key| [Lang::En, Lang::Zh].iter().any(|l| t.error == l.t(key)))
            || has(&[
                "unexpected eof",
                "broken pipe",
                "process exited",
                "exited with",
                "进程退出",
            ])
        {
            return Self::Disconnected;
        }
        Self::Generic
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Context => "relay_context",
            Self::Compaction => "relay_compaction",
            Self::Output => "relay_output",
            Self::Quota => "desk_error_limit",
            Self::Billing => "relay_billing",
            Self::Auth => "desk_error_auth",
            Self::Offline => "desk_error_offline",
            Self::Timeout => "desk_error_timeout",
            Self::Disconnected => "relay_disconnected",
            Self::Generic => "desk_error_generic",
        }
    }
}

// Keep independent windows separate. If one blocked window has no known reset,
// a date from a different window cannot authorize a background request.
#[derive(Debug, PartialEq)]
enum Meter {
    Available,
    Blocked(Option<i64>),
}
#[derive(Default, Debug, PartialEq)]
pub(crate) struct QuotaChange {
    updates: Vec<(String, Meter)>,
    clear: bool,
}
impl QuotaChange {
    pub(crate) fn read(v: &V) -> Self {
        let mut change = Self::default();
        if v["limitId"].as_str().is_some_and(|id| id != "codex") {
            return change;
        }
        for key in ["primary", "secondary"] {
            if let Some(row) = v.get(key) {
                if row.is_null() || row["usedPercent"].as_f64().is_some_and(|p| p < 100.) {
                    change.updates.push((key.into(), Meter::Available));
                } else if row["usedPercent"].as_f64().is_some_and(|p| p >= 100.) {
                    change
                        .updates
                        .push((key.into(), Meter::Blocked(reset(row))));
                }
            }
        }
        let pool = v["rateLimitType"].as_str().unwrap_or("main");
        let pool = format!("claude-{}", state::short(pool, 60));
        match v["status"].as_str() {
            Some("rejected") => change.updates.push((pool, Meter::Blocked(reset(v)))),
            Some("allowed" | "allowed_warning") => change.updates.push((pool, Meter::Available)),
            _ => {}
        }
        change
    }
    pub(crate) fn clear() -> Self {
        Self {
            clear: true,
            ..Default::default()
        }
    }
    pub(in crate::studio) fn apply(self, t: &mut Trace) {
        if self.clear {
            t.blocked.clear();
        }
        for (pool, meter) in self.updates {
            let Meter::Blocked(at) = meter else {
                t.blocked.remove(&pool);
                continue;
            };
            if t.blocked.len() < 32 || t.blocked.contains_key(&pool) {
                t.blocked.insert(pool, at);
            } else {
                t.blocked.insert("overflow".into(), None);
            }
        }
    }
}
fn reset(v: &V) -> Option<i64> {
    v["resetsAt"]
        .as_i64()
        .filter(|s| *s > 0 && chrono::DateTime::from_timestamp(*s, 0).is_some())
}
impl Trace {
    pub(crate) fn reset_time(&self) -> Option<i64> {
        self.blocked
            .values()
            .try_fold(0, |latest, t| Some(latest.max((*t)?)))
            .filter(|at| *at > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinct_failures_have_distinct_recovery_paths() {
        for (error, expected) in [
            ("429 insufficient_quota", Failure::Billing),
            ("usage limitation: invalid API key", Failure::Auth),
            ("context_length_exceeded", Failure::Context),
            (
                "context window exceeded and automatic compaction failed",
                Failure::Compaction,
            ),
            ("reached the output limit", Failure::Output),
            ("HTTP 429: too many requests", Failure::Quota),
            ("Connection reset by peer", Failure::Offline),
            ("request timed out", Failure::Timeout),
            ("Network is unreachable", Failure::Offline),
            ("process exited with 1", Failure::Disconnected),
            ("未知错误", Failure::Generic),
        ] {
            assert_eq!(
                Failure::get(&Turn {
                    error: error.into(),
                    ..Default::default()
                }),
                expected
            );
        }
        assert_eq!(
            Failure::codex(&json!({"codexErrorInfo":"usageLimitExceeded"})),
            Some(Failure::Quota)
        );
        assert_eq!(
            Failure::claude(&json!({"error":"rate_limit","parent_tool_use_id":"child"})),
            None
        );
    }

    #[test]
    fn exhausted_pools_require_explicit_times_and_cleared_limits_are_retired() {
        let mut trace = Trace::default();
        for (v, expected) in [
            (json!({"primary":{"usedPercent":5,"resetsAt":1500}}), None),
            (
                json!({"limitId":"unrelated","primary":{"usedPercent":100,"resetsAt":1500}}),
                None,
            ),
            (
                json!({"primary":{"usedPercent":100,"resetsAt":1500},"secondary":{"usedPercent":100,"resetsAt":3000}}),
                Some(3000),
            ),
            (
                json!({"secondary":{"usedPercent":1,"resetsAt":3000}}),
                Some(1500),
            ),
            (json!({"primary":null}), None),
            (
                json!({"status":"rejected","rateLimitType":"five_hour","resetsAt":4500}),
                Some(4500),
            ),
            (
                json!({"status":"rejected","rateLimitType":"seven_day"}),
                None,
            ),
            (
                json!({"status":"allowed","rateLimitType":"seven_day"}),
                Some(4500),
            ),
            (
                json!({"status":"allowed","rateLimitType":"five_hour"}),
                None,
            ),
        ] {
            QuotaChange::read(&v).apply(&mut trace);
            assert_eq!(trace.reset_time(), expected);
        }
    }
}
