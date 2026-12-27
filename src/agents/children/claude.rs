use super::*;
use crate::agents::transport::s;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Children {
    root: String,
    calls: BTreeSet<String>,
    // Result receipts often arrive after task_notification retired a grant.
    // A matching result must never be evidence for issuing a new stop ticket.
    awaiting_usage: BTreeSet<String>,
    pending: BTreeMap<String, (u64, Instant)>,
}

impl Children {
    pub(super) fn request(&mut self, ch: &mut Channel<'_>, task: &str, ticket: u64) -> bool {
        if self.root.is_empty() || !clean(task) || task == self.root {
            return false;
        }
        let id = format!("deckiyo-stop-{}", next());
        if ch
            .send(json!({
                "type":"control_request","request_id":id,
                "request":{"subtype":"stop_task","task_id":task}
            }))
            .is_err()
        {
            return false;
        }
        self.pending.insert(id, (ticket, Instant::now()));
        true
    }
    pub(super) fn expire(&mut self) {
        self.pending.retain(|_, (_, start)| start.elapsed() < ACK);
    }
}

impl Tracker {
    pub(in crate::agents) fn claude_owner(&self, v: &V) -> bool {
        !self.claude.root.is_empty()
            && v["session_id"] == self.claude.root.as_str()
            && v["parent_tool_use_id"].is_null()
    }
    pub(in crate::agents) fn claude_result<'a>(
        &mut self,
        v: &'a V,
    ) -> Option<(&'a str, usage::Usage)> {
        if !self.claude_owner(v) {
            return None;
        }
        let (id, receipt) = usage::claude_result(v)?;
        self.claude
            .awaiting_usage
            .remove(id)
            .then_some((id, receipt))
    }
    pub(in crate::agents) fn claude(&mut self, c: &Context<'_>, v: &V) {
        let kind = s(v, "type");
        let sub = s(v, "subtype");
        if kind == "system" && sub == "init" {
            let root = s(v, "session_id");
            if root != self.claude.root {
                for (_, target) in std::mem::take(&mut self.targets) {
                    c.emit(Event::ChildControl(Change::Remove(target.ticket)));
                }
                self.claude = Children {
                    root: root.into(),
                    ..Default::default()
                };
            }
            return;
        }
        if kind == "control_response" {
            let response = &v["response"];
            if let Some((ticket, _)) = self.claude.pending.remove(s(response, "request_id"))
                && response["subtype"] != "success"
            {
                self.refuse(c, ticket);
            }
            // Even a successful reply only acknowledges the request. Wait
            // for task_notification to report the task's actual outcome.
            return;
        }
        let owner = s(v, "session_id");
        if !self.claude_owner(v) {
            return;
        }
        if kind == "assistant" {
            for part in v["message"]["content"].as_array().into_iter().flatten() {
                let id = s(part, "id");
                if self.claude.calls.len() < MAX_CHILDREN
                    && part["type"] == "tool_use"
                    && matches!(s(part, "name"), "Task" | "Agent")
                    && clean(id)
                {
                    self.claude.calls.insert(id.into());
                    if self.claude.awaiting_usage.len() < MAX_CHILDREN {
                        self.claude.awaiting_usage.insert(id.into());
                    }
                }
            }
            return;
        }
        if kind != "system" {
            return;
        }
        let task = s(v, "task_id");
        let call = s(v, "tool_use_id");
        if !clean(task) || task == owner {
            return;
        }
        if sub == "task_notification" {
            self.retire(c, task);
            return;
        }
        if sub != "task_started" {
            return;
        }
        if let Some(Target {
            id: TargetId::Claude { call: known },
            ..
        }) = self.targets.get(task)
        {
            if known != call || v["task_type"] != "local_agent" {
                self.retire(c, task);
            }
            return;
        }
        let direct = match v.get("spawn_depth") {
            Some(depth) => depth.as_u64() == Some(1),
            None => self.claude.calls.contains(call),
        };
        if v["task_type"] == "local_agent" && clean(call) && direct {
            self.claude.calls.remove(call);
            self.register(
                c,
                owner,
                task.into(),
                TargetId::Claude { call: call.into() },
            );
        }
    }
}
