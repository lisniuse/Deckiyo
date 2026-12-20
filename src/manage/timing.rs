//! Recover timing and missing image references without resuming a session.
//! Journal timestamps can be assigned in a single batch when saving a chat.
use super::*;
use crate::state::Chat;

pub(super) struct Record {
    answer: String,
    images: Vec<(usize, activity::Tool)>,
    ms: u64,
    usage: Option<(u64, u64)>,
}
type Records = Vec<Option<Record>>;

#[derive(Default)]
pub(super) struct Lookup {
    checked: Option<(u64, u64, usize)>,
    pending: Option<(String, Receiver<Records>)>,
}

pub(super) fn records(snap: &V) -> Records {
    let messages = delivery::messages(snap);
    // A failed checkpoint leaves the reply and tool names in PilotDeck, but the
    // saved session may lack that turn. Only recover visible, successful reads.
    let mut indices = std::collections::HashMap::new();
    let mut images = std::collections::HashMap::<_, Vec<_>>::new();
    for item in rows(&snap["items"])
        .iter()
        .filter(|i| i["kind"] == "tool_call")
    {
        let id = val(item, "turn_id");
        let index = indices.entry(id).or_insert(0usize);
        let position = *index;
        *index += 1;
        if let Some(tool) = engine::completed_image(item) {
            images.entry(id).or_default().push((position, tool));
        }
    }
    rows(&snap["turns"])
        .iter()
        .filter(|turn| turn["routing_settlement"] != true)
        .map(|turn| {
            if turn["status"] != "completed" || turn["imported_history"] == true {
                return None;
            }
            let ms = turn["duration_ms"].as_u64()?;
            let parts = messages.get(val(turn, "id"))?;
            let usage = &turn["usage"];
            Some(Record {
                answer: history::fingerprint(&parts.join("\n\n")),
                images: images.remove(val(turn, "id")).unwrap_or_default(),
                ms,
                usage: usage["input_tokens"]
                    .as_u64()
                    .zip(usage["output_tokens"].as_u64()),
            })
        })
        .collect()
}
pub(super) fn apply(chat: &mut Chat, records: Records) {
    // A different branch, a withdrawn message or an in-flight reply can
    // change the mapping. Never borrow elapsed time from another answer.
    if records.len() != chat.turns.len() {
        return;
    }
    for (turn, record) in chat.turns.iter_mut().zip(records) {
        if !turn.accounting_failed()
            && (!turn.error.is_empty() || (turn.duration_ms.is_some() && turn.usage.is_some()))
        {
            continue;
        }
        let Some(record) = record else { continue };
        if turn.answer.trim().is_empty() || history::fingerprint(&turn.answer) != record.answer {
            continue;
        }
        if turn.accounting_failed()
            && !record.images.is_empty()
            && turn.usage.is_some()
            && turn.usage == record.usage
        {
            if turn.activity.tools.is_empty() {
                turn.activity.tools = turn
                    .tools
                    .iter()
                    .map(|name| activity::Tool {
                        name: name.clone(),
                        status: activity::Status::Unknown,
                        ..Default::default()
                    })
                    .collect();
            }
            for (index, image) in record.images {
                if let Some(old) = turn.activity.tools.get_mut(index)
                    && old.status == activity::Status::Unknown
                    && old.name == image.name
                {
                    *old = image;
                }
            }
        }
        if turn.error.is_empty() {
            turn.duration_ms = turn.duration_ms.or(Some(record.ms));
            turn.usage = turn.usage.or(record.usage);
        }
    }
}

impl Deck {
    pub(super) fn restore_durations(&mut self, wake: &cpui::Waker) {
        if let Some((id, rx)) = &self.center.timing.pending {
            match rx.try_recv() {
                Ok(data) => {
                    if let Some(chat) = self
                        .data
                        .chats
                        .iter_mut()
                        .find(|c| c.session.as_ref() == Some(id))
                    {
                        apply(chat, data);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => {}
            }
            self.center.timing.pending = None;
        }
        let Some(i) = self.selected else {
            return;
        };
        let chat = &self.data.chats[i];
        let key = (chat.live.id, chat.stamp, chat.turns.len());
        if chat.live.needs_details
            || self.center.timing.checked == Some(key)
            || chat.live.run.is_some()
            || self.syncing.is_some()
        {
            return;
        }
        let Some(api) = self.chat_api() else {
            return;
        };
        self.center.timing.checked = Some(key);
        let Some(id) = chat.session.as_deref() else {
            return;
        };
        if !id
            .strip_prefix("thr_")
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            || !chat.turns.iter().any(|t| {
                !t.answer.is_empty()
                    && ((t.error.is_empty() && (t.duration_ms.is_none() || t.usage.is_none()))
                        || (t.accounting_failed() && !t.tools.is_empty()))
            })
        {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let id = id.to_owned();
        self.center.timing.pending = Some((id.clone(), rx));
        let wake = wake.clone();
        thread::spawn(move || {
            let data = api
                .request("GET", &format!("threads/{id}"), &V::Null, Lang::En)
                .ok()
                .filter(|s| s["thread"]["id"] == id)
                .map(|snap| records(&snap))
                .unwrap_or_default();
            let _ = tx.send(data);
            wake.wake();
        });
    }
}

#[test]
fn only_restore_matching_completed_turns() {
    let snap = json!({"turns":[
        {"id":"a","status":"completed","duration_ms":1400,"usage":{"input_tokens":122,"output_tokens":78}},
        {"id":"b","status":"completed","duration_ms":2300,"usage":{"input_tokens":9,"output_tokens":11}},
        {"id":"c","status":"completed","duration_ms":3200},
        {"id":"d","status":"completed","duration_ms":4000,"imported_history":true}],
        "items":[
            {"turn_id":"a","kind":"agent_message","detail":"first"},
            {"turn_id":"b","kind":"agent_message","detail":"replacement"},
            {"turn_id":"c","kind":"agent_message","detail":"same"},
            {"turn_id":"d","kind":"agent_message","detail":"imported"}]});
    let mut chat: Chat =
        serde_json::from_value(json!({"cwd":"fixture","title":"fixture","turns":[]})).unwrap();
    chat.turns = ["first", "second", "same", "imported"]
        .into_iter()
        .map(|answer| state::Turn {
            answer: answer.into(),
            ..Default::default()
        })
        .collect();
    chat.turns[2].duration_ms = Some(10);
    apply(&mut chat, records(&snap));
    assert_eq!(chat.turns[0].usage, Some((122, 78)));
    assert!(chat.turns[1].usage.is_none());
    assert_eq!(
        chat.turns.iter().map(|t| t.duration_ms).collect::<Vec<_>>(),
        [Some(1400), None, Some(10), None]
    );
}

#[test]
fn failed_checkpoint_restores_visible_images_only_for_matching_turns() {
    let snap = json!({"turns":[{"id":"a","status":"completed","duration_ms":1250,"usage":{"input_tokens":300,"output_tokens":22}}],
    "items":[
        {"turn_id":"a","kind":"agent_message","detail":"reply"},
        {"turn_id":"a","kind":"tool_call","status":"completed","metadata":{"tool_name":"read","tool_input":{"path":"first.png"}}},
        {"turn_id":"a","kind":"tool_call","status":"completed","metadata":{"tool_name":"read","tool_input":{"path":"second.png"},"response_redacted":true}}
    ]});
    let mut chat: Chat =
        serde_json::from_value(json!({"title":"test","cwd":"fixture","turns":[]})).unwrap();
    chat.turns.push(state::Turn{
        error:"Failed to reconcile thread source accounting: session cost has no exact legacy/source decomposition".into(),
        answer:"different".into(),usage:Some((300,22)),tools:vec!["read".into(),"read".into()],..Default::default()
    });
    apply(&mut chat, records(&snap));
    assert!(chat.turns[0].activity.tools.is_empty());
    chat.turns[0].answer = "reply".into();
    apply(&mut chat, records(&snap));
    let tools = &chat.turns[0].activity.tools;
    assert_eq!(tools[0].image.as_deref(), Some(Path::new("first.png")));
    assert!(tools[1].image.is_none());
    assert!(chat.turns[0].accounting_failed());
}
