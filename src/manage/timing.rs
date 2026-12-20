//! Read timing for an opened CodeWhale thread without resuming the session.
//! Journal timestamps can be assigned in a single batch when saving a chat.
use super::*;
use crate::state::Chat;

type Records = Vec<Option<(String, u64)>>;

#[derive(Default)]
pub(super) struct Lookup {
    checked: Option<(u64, u64, usize)>,
    pending: Option<(String, Receiver<Records>)>,
}

pub(super) fn records(snap: &V) -> Records {
    let messages = delivery::messages(snap);
    rows(&snap["turns"])
        .iter()
        .filter(|turn| turn["routing_settlement"] != true)
        .map(|turn| {
            if turn["status"] != "completed" || turn["imported_history"] == true {
                return None;
            }
            let ms = turn["duration_ms"].as_u64()?;
            let parts = messages.get(val(turn, "id"))?;
            Some((history::fingerprint(&parts.join("\n\n")), ms))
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
        if turn.duration_ms.is_none()
            && let Some((answer, ms)) = record
            && !turn.answer.trim().is_empty()
            && history::fingerprint(&turn.answer) == answer
        {
            turn.duration_ms = Some(ms);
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
                t.duration_ms.is_none() && (!t.tools.is_empty() || !t.activity.thinking.is_empty())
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
        {"id":"a","status":"completed","duration_ms":1400},
        {"id":"b","status":"completed","duration_ms":2300},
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
    assert_eq!(
        chat.turns.iter().map(|t| t.duration_ms).collect::<Vec<_>>(),
        [Some(1400), None, Some(10), None]
    );
}
