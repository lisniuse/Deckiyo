//! Commit a confirmed native result locally, or recover only that local step.
//! Never call a CLI or touch a workspace file during startup recovery.
use super::*;
use crate::state::Live;

impl Deck {
    pub(super) fn require_review(&mut self) {
        self.rewind.unresolved = true;
        self.rewind.show_recovery = true;
        self.notice = self.data.lang.t("rewind_uncertain").into();
    }
    pub(crate) fn recover_rewind(&mut self) {
        let Some(path) = self.file.as_ref().map(|d| d.join(JOURNAL)) else {
            return;
        };
        if matches!(path.try_exists(), Ok(false)) {
            return;
        }
        self.finish_local_history();
        if let Some(log) = std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice::<Journal>(&data).ok())
            && log.change.is_some()
            && self.finish_rewind(&log, None)
        {
            return;
        }
        self.require_review();
    }
    pub(super) fn clear_rewind_record(&mut self) -> bool {
        let Some(dir) = &self.file else { return false };
        let result = std::fs::remove_file(dir.join(JOURNAL));
        result.is_ok() || result.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    }
    fn transfer_settings(&mut self, old: &str, new: Option<&str>, preserve: bool, i: usize) {
        if Some(old) == new {
            return;
        }
        let c = &mut self.data.chats[i];
        let a = &mut self.data.agents;
        let pinned = self.data.pinned_sessions.contains(old);
        c.live.effort = c
            .live
            .effort
            .or_else(|| self.data.session_efforts.get(old).copied());
        if c.live.origin.is_none() {
            c.live.origin = a.session_origins.get(old).cloned();
        }
        if let Some(id) = new {
            if let Some(origin) = &c.live.origin {
                a.session_origins.insert(id.to_owned(), origin.clone());
            }
            if let Some(level) = c.live.effort {
                self.data.session_efforts.insert(id.to_owned(), level);
            }
            for map in [&mut a.session_models, &mut a.session_providers] {
                if let Some(value) = map.get(old).cloned() {
                    map.insert(id.to_owned(), value);
                }
            }
            if pinned && !preserve {
                self.data.pinned_sessions.insert(id.to_owned());
            }
            if self.titles.contains_key(old) {
                self.titles.insert(id.to_owned(), c.title.clone());
            }
        } else {
            c.local_pin |= pinned && !preserve;
        }
        if !preserve {
            self.data.pinned_sessions.remove(old);
            if !self.data.hidden.iter().any(|id| id == old) {
                self.data.hidden.push(old.to_owned());
            }
        }
    }

    pub(super) fn finish_rewind(&mut self, log: &Journal, live: Option<u64>) -> bool {
        let Some(change) = &log.change else {
            return false;
        };
        // Saving the desktop transcript and unlinking the receipt are two
        // operations. Reopening in that gap must not duplicate a local fork.
        if live.is_none()
            && self.data.chats.iter().any(|c| {
                c.turns
                    .iter()
                    .any(|t| t.rewind_id.as_ref() == Some(&log.operation))
            })
        {
            return self.clear_rewind_record();
        }
        let mut retired = Vec::new();
        let target = &log.target;
        let l = self.data.lang;
        let mut found = self
            .data
            .chats
            .iter()
            .enumerate()
            .filter(|(_, c)| live.is_none_or(|id| id == c.live.id) && target.matches(c));
        let Some((i, chat)) = found.next() else {
            return false;
        };
        if found.next().is_some() {
            return false;
        }
        let temporary = self.workspaces.temporary(&chat.cwd);
        let selected = self.selected == Some(i);
        let new = change.session.as_deref();
        if let Some(id) = new
            && (target.agent.raw_in(&target.cwd, id).is_none()
                || id.is_empty()
                || self
                    .data
                    .chats
                    .iter()
                    .enumerate()
                    .any(|(other, c)| i != other && c.session.as_deref() == Some(id))
                || log.preserve && target.session.as_deref() == Some(id))
        {
            return false;
        }
        if let Some(id) = &target.session {
            self.data.quota_waits.remove(id);
        }
        if !log.scope.chat() {
            // CodeWhale always creates a branch with patch-undo. Keep its
            // source active and hide only the verified, unused new branch.
            if let Some(id) = new {
                if target.session.as_deref() == Some(id) {
                    return false;
                }
                if !self.data.hidden.iter().any(|s| s == id) {
                    self.data.hidden.push(id.into());
                }
            }
            self.notice = l.t("rewind_files_done").into();
        } else {
            if target.keep > 0 && new.is_none() && change.continuation.is_none() {
                return false;
            }
            let turn = &chat.turns[target.keep];
            let prompt = attachments::user_text(turn).to_owned();
            let mut files = turn
                .attachments
                .iter()
                .filter_map(|a| a.recall(&mut self.uploads, l))
                .collect::<Vec<_>>();
            let incomplete = files.len() != turn.attachments.len();
            let keep = target.keep;
            let c = &mut self.data.chats[i];
            if let Some(next) = c.live.next_model.take()
                && selected
            {
                self.effort = next.prior_effort;
            }
            if log.preserve {
                let mut turns = c.turns[..keep].to_vec();
                for t in &mut turns {
                    t.trace.inherited = true;
                    for a in &mut t.attachments {
                        let Ok(copy) = a.fork(&self.uploads) else {
                            return false;
                        };
                        *a = copy;
                    }
                }
                let title = format!("{} · {}", c.title, l.t("rewind_branch"));
                let fork = Chat {
                    live: Live {
                        origin: c.live.origin.clone(),
                        effort: c.live.effort,
                        draft: std::mem::take(&mut c.live.draft),
                        files: std::mem::take(&mut c.live.files),
                        ..Default::default()
                    },
                    turns,
                    title,
                    cwd: c.cwd.clone(),
                    agent: c.agent,
                    provider: c.provider.clone(),
                    stamp: 0,
                    session: None,
                    local_pin: false,
                    external: false,
                };
                let old = std::mem::replace(c, fork);
                self.data.chats.push(old);
            } else {
                retired.extend(c.turns.drain(keep..).flat_map(|t| t.attachments));
            }
            if let Some(old) = &target.session
                && !temporary
            {
                self.transfer_settings(old, new, log.preserve, i);
            }
            let c = &mut self.data.chats[i];
            c.session = change.session.clone();
            c.external = false;
            c.stamp = history::now();
            c.live.needs_details = false;
            c.live.transcript = None;
            c.live.revision = None;
            c.live.jump = None;
            c.live.draft_only = c.turns.is_empty() && c.session.is_none();
            c.live.acp = Default::default();
            for turn in &mut c.turns {
                turn.continuation = None;
            }
            if let Some(last) = c.turns.last_mut() {
                last.continuation = change.continuation.clone();
                last.rewind_id = Some(log.operation.clone());
            }
            let (draft, attachments) = if selected {
                if log.preserve || new != target.session.as_deref() {
                    self.mode_override = None;
                }
                self.layout.jump = None;
                self.layout.reading = None;
                self.end = true;
                self.focus = true;
                (&mut self.draft, &mut self.files)
            } else {
                (&mut c.live.draft, &mut c.live.files)
            };
            let tail = std::mem::replace(draft, prompt);
            if !tail.is_empty() {
                if !draft.is_empty() {
                    draft.push_str("\n\n");
                }
                draft.push_str(&tail);
            }
            files.append(attachments);
            *attachments = files;
            self.notice = l
                .t(if incomplete {
                    "rewind_missing_attachment"
                } else if !tail.is_empty() {
                    "recall_draft"
                } else if log.scope.files() {
                    "rewind_both_done"
                } else {
                    "rewind_done"
                })
                .into();
        }
        self.syncing = None;
        self.details = None;
        self.search.invalidate();
        self.refresh_pending = true;
        let saved = temporary || self.try_save();
        if saved {
            for attachment in retired {
                attachment.forget(&self.uploads);
            }
        }
        saved && (temporary || self.clear_rewind_record())
    }
}
