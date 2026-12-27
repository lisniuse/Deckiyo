//! Fast history refresh. Only parse new or changed files. Read the searchable
//! messages first and resolve reasoning and tool payloads on selection.
use super::*;
use std::{collections::HashSet, time::SystemTime};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Revision(SystemTime, u64, Option<(SystemTime, u64)>);
impl Revision {
    pub(crate) fn from(m: &fs::Metadata) -> Option<Self> {
        m.is_file()
            .then_some(Self(m.modified().ok()?, m.len(), None))
    }
    pub(crate) fn transcript(agent: Agent, path: &Path, m: &fs::Metadata) -> Option<Self> {
        let mut revision = Self::from(m)?;
        if agent == Agent::Jcode {
            revision.2 = crate::agents::history::journal::revision(path);
        }
        Some(revision)
    }
}
#[derive(Default)]
pub(crate) struct Scan {
    changed: Vec<Chat>,
    retained: HashSet<String>,
    owned: HashMap<String, (Revision, PathBuf)>,
    failed_backends: Vec<Agent>,
}

#[derive(Deserialize)]
struct Summary {
    metadata: Metadata,
    messages: Vec<BriefMessage>,
}
#[derive(Deserialize)]
struct BriefMessage {
    role: String,
    #[serde(default)]
    content: Vec<BriefPart>,
}
#[derive(Deserialize)]
struct BriefPart {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    visibility: Option<String>,
    #[serde(default)]
    redacted: bool,
}

pub(super) fn brief(path: &Path, metadata: &fs::Metadata) -> Option<Chat> {
    from_summary(path, metadata, decode(path, metadata)?)
}
fn from_summary(path: &Path, metadata: &fs::Metadata, snap: Summary) -> Option<Chat> {
    // Use the same turn boundaries, prompt filters and separators as a full
    // import. Keep block positions for leading/trailing provenance checks.
    // BriefPart never deserializes tool payloads.
    let messages = snap.messages.into_iter().map(|m| Message {
        role: m.role,
        content: m
            .content
            .into_iter()
            .map(|b| Part {
                kind: b.kind,
                text: b.text,
                redacted: b.redacted,
                visibility: b.visibility,
                ..Default::default()
            })
            .collect(),
    });
    let mut chat = assemble(path, metadata, snap.metadata, messages, &[])?;
    chat.live.revision = Revision::from(metadata);
    chat.live.needs_details = true;
    Some(chat)
}
fn scan_changes(
    dir: &Path,
    known: HashMap<String, Revision>,
    hidden: HashSet<String>,
) -> std::io::Result<Scan> {
    let mut result = Scan::default();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(result),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| session_id(s))
        else {
            continue;
        };
        if hidden.contains(id) {
            continue;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let Some(revision) = Revision::from(&metadata) else {
            continue;
        };
        if known.get(id) == Some(&revision) {
            result.retained.insert(id.to_owned());
        } else if let Some(summary) = decode(&path, &metadata) {
            if let Some(chat) = from_summary(&path, &metadata, summary) {
                result.changed.push(chat);
            }
        } else if known.contains_key(id) {
            // A concurrent write can briefly leave incomplete JSON. Retry next scan.
            result.retained.insert(id.to_owned());
        }
    }
    Ok(result)
}
pub(crate) struct Details {
    session: String,
    live: u64,
    revision: Revision,
    rx: mpsc::Receiver<Option<Chat>>,
}
impl Deck {
    pub(super) fn start_scan(&mut self, dir: PathBuf) {
        let known: HashMap<_, _> = self
            .data
            .chats
            .iter()
            .filter_map(|c| Some((c.session.clone()?, c.live.revision?)))
            .collect();
        let external_keys: Vec<_> = self
            .data
            .chats
            .iter()
            .filter(|chat| chat.external && chat.agent.builtin_acp())
            .filter_map(|chat| chat.session.clone())
            .collect();
        let hidden: HashSet<_> = self.data.hidden.iter().cloned().collect();
        let (tx, rx) = mpsc::channel();
        // Resolve only known session IDs when library import is off.
        let owned: HashSet<_> = self
            .data
            .chats
            .iter()
            .filter(|c| !c.external && !c.agent.native())
            .filter_map(|c| c.session.clone())
            .collect();
        let mut settings = self.data.agents.clone();
        let imported = settings.import.clone();
        settings.import.extend(
            self.data
                .chats
                .iter()
                .filter(|c| !c.external && !c.agent.native())
                .map(|c| c.agent),
        );
        let roots = crate::agents::history::roots(&settings);
        let acp: Vec<_> = imported
            .iter()
            .copied()
            .filter(|a| {
                a.builtin_acp()
                    && !settings.disabled.contains(a)
                    && !roots.iter().any(|(agent, _)| agent == a)
            })
            .map(|a| (a, self.agent_path(a).to_owned()))
            .collect();
        self.sessions_dir.clone_from(&dir);
        self.syncing = Some(rx);
        thread::spawn(move || {
            let batch = scan_changes(&dir, known.clone(), hidden.clone()).map(|mut batch| {
                let readers: Vec<_> = acp
                    .into_iter()
                    .map(|(agent, exe)| {
                        (
                            agent,
                            thread::spawn(move || {
                                crate::agents::builtin_acp::history::list(agent, &exe)
                            }),
                        )
                    })
                    .collect();
                for (agent, root) in roots {
                    crate::agents::history::visit_indexed(
                        &root,
                        agent,
                        4,
                        &mut |id, path, meta, index| {
                            let Some(key) = crate::agents::history::index_key(agent, id, path)
                            else {
                                return;
                            };
                            if hidden.contains(&key)
                                || (!imported.contains(&agent) && !owned.contains(&key))
                            {
                                return;
                            }
                            let Some(revision) = Revision::transcript(agent, path, meta) else {
                                return;
                            };
                            if known.get(&key) == Some(&revision) {
                                batch.retained.insert(key);
                            } else if !imported.contains(&agent) {
                                batch.owned.insert(key, (revision, path.into()));
                            } else if let Some(mut chat) = crate::agents::history::parse_indexed(
                                agent, id, path, meta, false, index,
                            ) {
                                if chat.session.as_ref() != Some(&key) {
                                    return;
                                }
                                chat.live.revision = Some(revision);
                                chat.live.transcript = Some(path.into());
                                chat.live.needs_details = agent == Agent::Pi
                                    || chat.turns.iter().any(|t| {
                                        !t.tools.is_empty() || !t.runtime_splits.is_empty()
                                    });
                                batch.changed.push(chat);
                            } else if known.contains_key(&key) {
                                batch.retained.insert(key);
                            }
                        },
                    );
                }
                for (agent, worker) in readers {
                    let Some(chats) = worker.join().ok().flatten() else {
                        batch.failed_backends.push(agent);
                        batch.retained.extend(
                            external_keys
                                .iter()
                                .filter(|k| agent.raw(k).is_some())
                                .cloned(),
                        );
                        continue;
                    };
                    for mut chat in chats {
                        let Some(key) = &chat.session else { continue };
                        if owned.contains(key) || hidden.contains(key) {
                            continue;
                        }
                        let revision = Revision(SystemTime::UNIX_EPOCH, chat.stamp, None);
                        if chat.stamp != 0 && known.get(key) == Some(&revision) {
                            batch.retained.insert(key.clone());
                        } else {
                            chat.live.revision = Some(revision);
                            batch.changed.push(chat);
                        }
                    }
                }
                batch
            });
            let _ = tx.send(batch);
        });
    }
    // Bound the heavy, recoverable payloads. Never discard a stream, a
    // PilotDeck-owned turn or a schedule that lacks a backing file.
    fn keep_recent_details(&mut self, live: u64) {
        const LIMIT: usize = 4;
        if self.recent_details.back() == Some(&live) {
            return;
        }
        self.recent_details.retain(|&id| id != live);
        self.recent_details.push_back(live);
        if self.recent_details.len() > LIMIT
            && let Some(old) = self.recent_details.pop_front()
            && let Some(c) = self.data.chats.iter_mut().find(|c| c.live.id == old)
            && c.external
            && c.live.run.is_none()
            && c.live.revision.is_some()
            && c.turns.iter().all(|t| t.imported)
        {
            for turn in &mut c.turns {
                turn.activity = Default::default();
            }
            c.live.needs_details = true;
        }
    }
    pub(crate) fn poll_history(&mut self) {
        if let Some(job) = &self.local_history {
            if !job.is_finished() {
                return;
            }
            self.finish_local_history();
        }
        if !self.any_running()
            && self.history_action.is_none()
            && let Some(rx) = &self.syncing
        {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {}
                result => {
                    self.syncing = None;
                    if let Ok(Ok(mut batch)) = result {
                        if !batch.failed_backends.is_empty() {
                            self.notice = self.data.lang.t("acp_history_error").replace(
                                "{agent}",
                                &batch
                                    .failed_backends
                                    .iter()
                                    .map(|a| a.name())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                            );
                        }
                        for chat in &mut self.data.chats {
                            if !chat.external
                                && let Some(id) = &chat.session
                                && let Some((revision, path)) = batch.owned.remove(id)
                            {
                                batch.retained.insert(id.clone());
                                chat.live.revision = Some(revision);
                                chat.live.transcript = Some(path);
                                chat.live.needs_details = true;
                            }
                        }
                        let removed = self.data.chats.iter().any(|chat| {
                            (chat.external || chat.live.revision.is_some())
                                && chat
                                    .session
                                    .as_ref()
                                    .is_none_or(|s| !batch.retained.contains(s))
                        });
                        if !batch.changed.is_empty() || batch.retained.is_empty() || removed {
                            self.merge_scan(batch.changed, &batch.retained);
                            self.attach_saved(false);
                        }
                    } else {
                        self.notice = self.data.lang.t("history_read_failed").into();
                    }
                }
            }
        }
        if let Some(job) = &self.details {
            let foreground = self
                .selected
                .and_then(|i| self.data.chats.get(i))
                .is_some_and(|c| c.live.id == job.live);
            match job.rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                result => {
                    if let Some(chat) = self.data.chats.iter_mut().find(|c| {
                        c.live.id == job.live
                            && c.session.as_ref() == Some(&job.session)
                            && c.live.revision == Some(job.revision)
                    }) {
                        if chat.agent.builtin_acp() && chat.live.transcript.is_none() {
                            chat.live.needs_details = false;
                            if let Ok(Some(mut full)) = result {
                                remove_withdrawn(&mut full, &self.data.withdrawn);
                                if chat.external && chat.live.run.is_none() {
                                    chat.turns = full.turns;
                                    chat.live.acp = full.live.acp;
                                    self.search.invalidate();
                                    if foreground {
                                        self.end = true;
                                    }
                                }
                            } else {
                                chat.live.revision = None;
                                self.notice = self
                                    .data
                                    .lang
                                    .t("acp_history_error")
                                    .replace("{agent}", chat.agent.name());
                            }
                        } else if let Ok(Some(mut full)) = result {
                            remove_withdrawn(&mut full, &self.data.withdrawn);
                            for (turn, data) in chat.turns.iter_mut().zip(full.turns) {
                                if !same_prompt(chat.agent, turn, &data)
                                    || (chat.agent.native()
                                        && turn.answer.trim() != data.answer.trim())
                                {
                                    continue;
                                }
                                if turn.error.is_empty() {
                                    turn.completed_ms = turn.completed_ms.or(data.completed_ms);
                                }
                                if !chat.agent.native() && !data.activity.tools.is_empty() {
                                    if turn.activity.tools.iter().all(|tool| tool.id.is_empty()) {
                                        turn.activity = data.activity;
                                        // Keep previously verified file receipts available.
                                        if !turn.delivered.is_empty()
                                            && let Some(t) = turn
                                                .activity
                                                .tools
                                                .iter_mut()
                                                .find(|t| t.name.ends_with("deckiyo_present"))
                                        {
                                            t.name = "present".into();
                                            t.presented = turn.delivered.clone();
                                        }
                                    } else {
                                        turn.activity.supplement(data.activity, &turn.answer);
                                    }
                                } else if turn.answer == data.answer
                                    && (turn.activity.parts.is_empty() || chat.external)
                                {
                                    turn.activity = data.activity;
                                } else {
                                    turn.activity.supplement(data.activity, &turn.answer);
                                }
                                if turn.trace.plan.is_empty() {
                                    for tool in &turn.activity.tools {
                                        turn.trace.observe(tool);
                                    }
                                }
                                if turn.tools.is_empty() {
                                    turn.tools = data.tools;
                                }
                            }
                        } else {
                            chat.live.revision = None;
                        }
                        chat.live.needs_details = false;
                    }
                    self.details = None;
                }
            }
        }
        let visible = [self.selected, self.other_chat()];
        for index in visible.into_iter().flatten() {
            if let Some(c) = self.data.chats.get(index)
                && !c.live.needs_details
                && c.external
                && c.live.revision.is_some()
            {
                self.keep_recent_details(c.live.id);
            }
        }
        let Some(chat) = visible
            .into_iter()
            .flatten()
            .filter_map(|i| self.data.chats.get(i))
            .find(|c| c.live.needs_details)
        else {
            return;
        };
        if self.syncing.is_some() || self.details.is_some() {
            return;
        }
        let (Some(session), Some(revision)) = (chat.session.as_ref(), chat.live.revision) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let session = session.clone();
        self.details = Some(Details {
            session: session.clone(),
            live: chat.live.id,
            revision,
            rx,
        });
        let agent = chat.agent;
        let cwd = chat.cwd.clone();
        if agent.builtin_acp() && chat.live.transcript.is_none() {
            let exe = self.agent_path(agent).to_owned();
            thread::spawn(move || {
                let _ = tx.send(crate::agents::builtin_acp::history::load(
                    agent, &exe, &cwd, &session,
                ));
            });
            return;
        }
        let path = chat
            .live
            .transcript
            .clone()
            .unwrap_or_else(|| self.sessions_dir.join(format!("{session}.json")));
        if chat.external {
            self.keep_recent_details(chat.live.id);
        }
        thread::spawn(move || {
            let data = if agent.native() {
                parse(&path)
            } else {
                fs::symlink_metadata(&path)
                    .ok()
                    .filter(|m| Revision::transcript(agent, &path, m) == Some(revision))
                    .and_then(|m| {
                        crate::agents::history::parse(
                            agent,
                            agent.raw_in(&cwd, &session)?,
                            &path,
                            &m,
                            true,
                        )
                        .filter(|chat| chat.session.as_ref() == Some(&session))
                    })
            }
            .filter(|_| {
                fs::symlink_metadata(&path)
                    .ok()
                    .and_then(|m| Revision::transcript(agent, &path, &m))
                    == Some(revision)
            });
            let _ = tx.send(data);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fixture(root: &Path, id: &str, answer: &str) -> PathBuf {
        let path = root.join(format!("{id}.json"));
        let data = serde_json::json!({
            "metadata":{"id":id,"workspace":root},
            "messages":[
                {"role":"user","content":[{"type":"text","text":"hello"},
                    {"type":"text","text":"<image path=sample>"},{"type":"image_url"},
                    {"type":"text","text":"private","visibility":"internal"}]},
                {"role":"assistant","content":[{"type":"thinking","thinking":"checking"},
                    {"type":"tool_use","id":"x","name":"read","input":{"path":"demo"}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"x","content":"demo output"}]},
                {"role":"assistant","content":[{"type":"text","text":answer},
                    {"type":"text","text":"secret","redacted":true}]}
            ]
        });
        fs::write(&path, data.to_string()).unwrap();
        path
    }
    fn drain(app: &mut Deck) {
        let start = Instant::now();
        loop {
            app.poll_history();
            if app.syncing.is_none() && app.details.is_none() && app.local_history.is_none() {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn runtime_notices_keep_tool_results_and_do_not_split_replies() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("12345678.json");
        let notice = r#"{"type":"current_deferred_toolbox","active_deferred_tools":["read"]}"#;
        let meta = "<turn_meta>\nInput provenance: runtime (non-authoritative)\n</turn_meta>";
        let legacy = "<turn_meta>\nInput provenance: runtime\nInput authority: non_authoritative\n</turn_meta>";
        let data = serde_json::json!({
            "metadata":{"id":"12345678","workspace":root.path()},
            "messages":[
                {"role":"user","content":[{"type":"text","text":"inspect"}]},
                {"role":"assistant","content":[{"type":"tool_use","id":"x","name":"read"}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"x","content":"result"},
                    {"type":"text","text":notice},{"type":"text","text":meta}]},
                {"role":"user","content":[{"type":"text","text":legacy},{"type":"text","text":notice}]},
                {"role":"assistant","content":[{"type":"text","text":"done"}]},
                {"role":"user","content":[{"type":"text","text":notice},
                    {"type":"text","text":"<turn_meta>\nCurrent local date: today\n</turn_meta>"}]},
                {"role":"assistant","content":[{"type":"text","text":"user JSON"}]}
            ]
        });
        fs::write(&path, data.to_string()).unwrap();
        let full = parse(&path).unwrap();
        let summary = brief(&path, &fs::metadata(&path).unwrap()).unwrap();
        for chat in [&full, &summary] {
            assert_eq!(chat.turns.len(), 2);
            assert_eq!(chat.turns[0].prompt, "inspect");
            assert_eq!(chat.turns[0].answer, "done");
            assert_eq!(chat.turns[1].prompt, notice);
            assert_eq!(chat.turns[1].answer, "user JSON");
        }
        assert_eq!(full.turns[0].activity.tools[0].output, "result");
        let mut cached = full.turns;
        repair_cached_splits(&mut cached, &summary.turns);
        assert_eq!(cached.len(), 2);
        assert_eq!(cached[1].prompt, notice);
    }
    #[test]
    fn scheduled_prompts_are_visible_even_with_runtime_provenance() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("12345678.json");
        let meta = "<turn_meta>\nCurrent local date: today\nInput provenance: runtime (non-authoritative)\n</turn_meta>";
        let notice = r#"{"type":"current_deferred_toolbox","active_deferred_tools":[]}"#;
        let data = serde_json::json!({
            "metadata":{"id":"12345678","workspace":root.path()},
            "messages":[
                {"role":"user","content":[{"type":"text","text":"Daily report"},{"type":"text","text":meta}]},
                {"role":"assistant","content":[{"type":"text","text":"First"}]},
                {"role":"user","content":[{"type":"text","text":"Next report"},{"type":"text","text":notice},{"type":"text","text":meta}]},
                {"role":"assistant","content":[{"type":"text","text":"Second"}]}
            ]
        });
        fs::write(&path, data.to_string()).unwrap();
        for chat in [
            parse(&path).unwrap(),
            brief(&path, &fs::metadata(&path).unwrap()).unwrap(),
        ] {
            assert_eq!(chat.turns.len(), 2);
            assert_eq!(chat.turns[0].prompt, "Daily report");
            assert_eq!(chat.turns[0].answer, "First");
            assert_eq!(chat.turns[1].prompt, "Next report");
            assert_eq!(chat.turns[1].answer, "Second");
        }
    }

    #[test]
    fn stale_local_split_rejoins_before_history_length_comparison() {
        let root = tempfile::tempdir().unwrap();
        let path = fixture(root.path(), "12345678", "finished");
        let notice = r#"{"type":"current_deferred_toolbox","active_deferred_tools":[]}"#;
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let messages = data["messages"].as_array_mut().unwrap();
        messages.insert(
            3,
            serde_json::json!({"role":"user","content":[{"type":"text","text":notice}]}),
        );
        messages.push(
            serde_json::json!({"role":"user","content":[{"type":"text","text":"follow-up"}]}),
        );
        fs::write(&path, data.to_string()).unwrap();
        let mut local = parse(&path).unwrap();
        local.stamp = u64::MAX;
        local.external = false;
        local.turns[2].imported = false;
        local.turns[2].duration_ms = Some(42);
        assert_eq!(local.turns.len(), 3);
        data["messages"][3]["content"].as_array_mut().unwrap().push(serde_json::json!({
            "type":"text","text":"<turn_meta>\nInput provenance: runtime (non-authoritative)\n</turn_meta>"
        }));
        fs::write(&path, data.to_string()).unwrap();
        let mut app = Deck::new();
        app.data.chats.push(local);
        app.start_scan(root.path().into());
        drain(&mut app);
        app.switch(Some(0));
        drain(&mut app);
        let turns = &app.data.chats[0].turns;
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].prompt, "hello");
        assert_eq!(turns[0].answer, "finished");
        assert_eq!(turns[0].activity.tools[0].output, "demo output");
        assert_eq!(turns[1].prompt, "follow-up");
        assert_eq!(turns[1].duration_ms, Some(42));
        assert!(!turns[1].imported);
    }
    #[test]
    fn incremental_history_hydrates_only_selected_and_keeps_drafts() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = fixture(dir, "12345678", "first");
        fixture(dir, "12345679", "other");
        fixture(dir, "12345680", "hidden");
        let mut app = Deck::new();
        app.data.hidden.push("12345680".into());
        app.start_scan(dir.into());
        drain(&mut app);
        assert_eq!(app.data.chats.len(), 2);
        let i = app
            .data
            .chats
            .iter()
            .position(|c| c.session.as_deref() == Some("12345678"))
            .unwrap();
        let turn = &app.data.chats[i].turns[0];
        assert_eq!(turn.prompt, "hello");
        assert_eq!(turn.answer, "first");
        assert!(turn.activity.thinking.is_empty() && turn.tools.is_empty());
        let known = app
            .data
            .chats
            .iter()
            .map(|c| (c.session.clone().unwrap(), c.live.revision.unwrap()))
            .collect();
        let delta = scan_changes(dir, known, app.data.hidden.iter().cloned().collect()).unwrap();
        assert!(delta.changed.is_empty());
        assert_eq!(delta.retained.len(), 2);
        app.switch(Some(i));
        drain(&mut app);
        let turn = &app.data.chats[i].turns[0];
        assert_eq!(turn.activity.thinking, "checking");
        assert_eq!(turn.activity.tools[0].output, "demo output");
        assert!(app.data.chats[1 - i].live.needs_details);
        app.draft = "unsent".into();
        let live = app.data.chats[i].live.id;
        app.start_scan(dir.into());
        drain(&mut app);
        assert!(!app.data.chats[i].live.needs_details);
        fs::write(&path, b"{").unwrap();
        app.start_scan(dir.into());
        drain(&mut app);
        assert_eq!(app.data.chats[i].turns[0].answer, "first");
        fixture(dir, "12345678", "new answer");
        app.start_scan(dir.into());
        drain(&mut app);
        let current = &app.data.chats[app.selected.unwrap()];
        assert_eq!(current.live.id, live);
        assert_eq!(current.turns[0].answer, "new answer");
        assert_eq!(current.turns[0].tools, ["read"]);
        assert_eq!(app.draft, "unsent");
        app.switch(None);
        fs::remove_file(path).unwrap();
        app.start_scan(dir.into());
        drain(&mut app);
        assert_eq!(app.data.chats.len(), 1);
        assert_eq!(app.data.chats[0].turns[0].answer, "other");
    }
    #[test]
    fn native_summary_preserves_local_metadata_and_supplements_on_open() {
        let root = tempfile::tempdir().unwrap();
        let path = fixture(root.path(), "12345678", "saved");
        let mut local = parse(&path).unwrap();
        local.stamp = 1;
        local.external = false;
        let turn = &mut local.turns[0];
        turn.imported = false;
        turn.duration_ms = Some(4500);
        turn.completed_ms = Some(3001);
        turn.activity = Default::default();
        turn.attachments = serde_json::from_str(r#"[{"label":"demo.png"}]"#).unwrap();
        let mut app = Deck::new();
        app.data.chats.push(local);
        app.start_scan(root.path().into());
        drain(&mut app);
        let t = &app.data.chats[0].turns[0];
        assert!(!t.imported);
        assert_eq!(t.tools, ["read"]);
        assert_eq!(t.attachments.len(), 1);
        assert_eq!(t.duration_ms, Some(4500));
        assert_eq!(t.completed_ms, Some(3001));
        app.switch(Some(0));
        drain(&mut app);
        assert_eq!(
            app.data.chats[0].turns[0].activity.tools[0].output,
            "demo output"
        );
    }
    #[test]
    fn imported_image_turn_reconciles_picker_links_and_hydrates_matching_tools() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("session_image.json");
        let id = "session_image";
        let agent = Agent::Jcode;
        let data = serde_json::json!({"id":id, "working_dir":root.path().join("other"), "messages":[
            {"role":"user","content":[{"type":"image","source":{"data":"private"}},
                {"type":"text","text":"check\n@\"spec.txt\""}]},
            {"role":"assistant","content":[{"type":"tool_use","id":"x","name":"read","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"x","content":"extracted"}]},
            {"role":"assistant","content":"answer"},
            {"role":"user","content":"follow-up"}
        ]});
        fs::write(&path, data.to_string()).unwrap();
        let meta = path.metadata().unwrap();
        let mut imported = crate::agents::history::parse(agent, id, &path, &meta, false).unwrap();
        imported.live.revision = Revision::from(&meta);
        imported.live.needs_details = true;
        imported.live.transcript = Some(path);
        let mut app = Deck::new();
        let prompt = "check\n[Attached image: image.png]\n@\"spec.txt\"";
        let local = Turn {
            prompt: prompt.into(),
            answer: "answer".into(),
            attachments: serde_json::from_str(r#"[{"label":"image.png"},{"label":"spec.txt"}]"#)
                .unwrap(),
            delivered: vec!["report.md".into()],
            duration_ms: Some(500),
            ..Default::default()
        };
        assert_eq!(log_prompt(agent, &local), "check\n@\"spec.txt\"\n🖼");
        app.data.chats.push(Chat {
            agent,
            live: Default::default(),
            stamp: 0,
            title: "original".into(),
            provider: "route".into(),
            cwd: root.path().into(),
            session: Some(agent.key(id)),
            external: false,
            local_pin: true,
            turns: vec![local],
        });
        app.merge_history(vec![imported]);
        app.switch(Some(0));
        drain(&mut app);
        let chat = &app.data.chats[0];
        assert_eq!(chat.cwd, root.path());
        assert_eq!(chat.provider, "route");
        assert_eq!(chat.title, "original");
        assert!(chat.local_pin && !chat.external);
        assert_eq!(chat.turns.len(), 2);
        let turn = &chat.turns[0];
        assert_eq!(turn.prompt, prompt);
        assert_eq!(turn.attachments.len(), 2);
        assert_eq!(turn.delivered, [PathBuf::from("report.md")]);
        assert_eq!(turn.activity.tools[0].output, "extracted");
        assert_eq!(turn.duration_ms, Some(500));
        assert_eq!(crate::attachments::user_text(turn), "check");
    }

    #[test]
    fn image_only_native_turn_is_preserved_in_summary_and_details() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("12345678.json");
        let data = serde_json::json!({
            "metadata":{"id":"12345678","workspace":root.path()},
            "messages":[
                {"role":"user","content":[{"type":"text","text":"<image path=external.png>"},
                    {"type":"image_url"},{"type":"text","text":"</image>"}]},
                {"role":"assistant","content":[{"type":"text","text":"a drawing"}]}
            ]
        });
        fs::write(&path, data.to_string()).unwrap();
        for chat in [
            parse(&path).unwrap(),
            brief(&path, &path.metadata().unwrap()).unwrap(),
        ] {
            assert_eq!(chat.turns.len(), 1);
            assert_eq!(chat.turns[0].prompt, "🖼");
            assert_eq!(chat.turns[0].answer, "a drawing");
        }
    }

    #[test]
    fn old_native_details_can_be_evicted_and_reopened() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..6 {
            fixture(root.path(), &format!("1234567{i}"), "searchable");
        }
        let mut app = Deck::new();
        app.start_scan(root.path().into());
        drain(&mut app);
        for i in 0..6 {
            app.switch(Some(i));
            drain(&mut app);
            assert_eq!(app.data.chats[i].turns[0].activity.thinking, "checking");
        }
        let first = &app.data.chats[0].turns[0];
        assert!(first.activity.thinking.is_empty());
        assert_eq!(first.answer, "searchable");
        app.switch(Some(0));
        drain(&mut app);
        assert_eq!(
            app.data.chats[0].turns[0].activity.tools[0].output,
            "demo output"
        );
    }
    #[test]
    fn early_save_preserves_existing_history_and_refuses_corruption() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history.json");
        let mut old = parse(&fixture(root.path(), "12345678", "saved")).unwrap();
        old.external = false;
        fs::write(&path, serde_json::to_vec(&[old]).unwrap()).unwrap();
        let mut app = Deck::new();
        app.file = Some(root.path().into());
        app.start_local_history(path.clone());
        let mut new = parse(&fixture(root.path(), "12345679", "new")).unwrap();
        new.external = false;
        app.data.chats.push(new);
        app.selected = Some(0);
        app.save();
        let saved: Vec<Chat> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].turns[0].answer, "new");
        assert_eq!(saved[1].turns[0].answer, "saved");
        fs::write(&path, b"{").unwrap();
        app.start_local_history(path.clone());
        app.save();
        assert!(app.file.is_none());
        assert_eq!(fs::read(path).unwrap(), b"{");
    }
}
