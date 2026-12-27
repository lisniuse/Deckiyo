//! OpenCode advertises session/close separately. Generic ACP session/cancel
//! is reserved for the parent and is never a fallback for this operation.
use super::*;
use crate::agents::transport::s;

impl Tracker {
    pub(in crate::agents) fn opencode(&mut self, c: &Context<'_>, root: &str, v: &V) {
        if c.launch.agent != Agent::OpenCode || root.is_empty() {
            return;
        }
        if v["method"].is_null() {
            if let Some(id) = v["id"].as_str()
                && let Some((ticket, _)) = self.closing.remove(id)
                && (!v["error"].is_null() || !v["result"].is_object())
            {
                self.refuse(c, ticket);
            }
            // Only a subsequent child status identifies the terminal outcome.
            return;
        }
        let p = &v["params"];
        if !v["id"].is_null()
            || !matches!(
                s(v, "method"),
                "opencode/session/child_update" | "_opencode/session/child_update"
            )
            || (p["_meta"]["isReplay"] != false && !p["_meta"]["isReplay"].is_null())
            || p["type"] != "status"
            || p["rootSessionId"] != root
            || p["parentSessionId"] != root
        {
            return;
        }
        let child = s(p, "childSessionId");
        if !clean(child) || child == root {
            return;
        }
        let key = format!("agent:{child}");
        match s(p, "status") {
            "running" => self.register(c, root, key, TargetId::OpenCode { root: root.into() }),
            "created" => {}
            _ => self.retire(c, &key),
        }
    }
}
pub(super) fn close(
    ch: &mut Channel<'_>,
    root: &str,
    key: &str,
    ticket: u64,
    closing: &mut BTreeMap<String, (u64, Instant)>,
) -> bool {
    let Some(child) = key
        .strip_prefix("agent:")
        .filter(|id| clean(id) && *id != root)
    else {
        return false;
    };
    let id = format!("deckiyo-close-{}", next());
    if ch
        .send(
            json!({"jsonrpc":"2.0","id":id,"method":"session/close","params":{"sessionId":child}}),
        )
        .is_err()
    {
        return false;
    }
    closing.insert(id, (ticket, Instant::now()));
    true
}
