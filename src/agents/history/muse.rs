//! Local Muse transcripts. Only committed, visible records from this session
//! enter the history. Nested retained frames encode each child as JSON text.
use super::*;

#[derive(Default)]
struct Log {
    latest_input: Option<u64>,
    pending: Option<String>,
}

fn prompt(blocks: &V) -> String {
    let mut texts = Vec::new();
    let mut images = 0;
    for b in blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| visible(v))
    {
        match b["kind"].as_str().or_else(|| b["type"].as_str()) {
            Some("text") => texts.push(s(b, "text")),
            Some("image" | "input_image") => images += 1,
            _ => {}
        }
    }
    crate::history::image_prompt(texts.join("\n"), images)
}

impl Log {
    fn input(&mut self, t: &mut Transcript, value: String, row: &V, intent: bool) {
        if value.trim().is_empty() {
            return;
        }
        if !intent && self.pending.take().is_some_and(|p| value == p) {
            return;
        }
        self.pending = intent.then(|| value.clone());
        self.latest_input = row["recorded_at"].as_u64().map(|v| v / 1000);
        t.add("user", value);
    }
    fn event(&mut self, t: &mut Transcript, row: &V, p: &V) {
        let event = &p["event"];
        if p["kind"] == "task" || !visible(event) {
            return;
        }
        match s(event, "kind") {
            "started" => self.input(t, s(event, "prompt").into(), row, false),
            "assistant_message_committed" => {
                self.pending = None;
                t.add("assistant", s(event, "text").into());
            }
            "assistant_tool_calls_committed" => {
                for item in event["tool_calls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| visible(v))
                {
                    let input = serde_json::from_str::<V>(s(item, "args")).ok();
                    t.call(
                        s(item, "call_id"),
                        s(item, "name"),
                        input.as_ref().unwrap_or(&item["args"]),
                    );
                }
            }
            "tool_result_batch_committed" => {
                for item in event["results"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|v| visible(v))
                {
                    let data = serde_json::from_str::<V>(s(item, "text")).ok();
                    let result = data.as_ref().unwrap_or(&item["text"]);
                    let status = if s(item, "text").starts_with("tool denied:") {
                        Status::Denied
                    } else if item["is_error"] == true
                        || result["exit_code"].as_i64().is_some_and(|n| n != 0)
                        || result["terminal_status"] == "failed"
                    {
                        Status::Failed
                    } else {
                        Status::Success
                    };
                    t.result(
                        s(item, "tool_call_id"),
                        result,
                        status,
                        item["duration_ms"].as_u64(),
                    );
                }
            }
            "terminal" => {
                if let Some(turn) = t.turns.last_mut() {
                    turn.duration_ms = event["turn_duration_ms"].as_u64();
                    turn.completed_ms = row["recorded_at"].as_i64().map(|v| v / 1000);
                }
            }
            "model_completed" => {
                if let Some(model) = event["model"].as_str() {
                    t.model = model.to_owned();
                    if let Some(turn) = t.turns.last_mut() {
                        turn.model = model.to_owned();
                    }
                }
            }
            _ => {}
        }
    }
    fn consume(&mut self, t: &mut Transcript, id: &str, row: &V, depth: u8) -> Option<()> {
        if !visible(row) {
            return Some(());
        }
        if let Some(children) = row["children"].as_array() {
            if depth >= 4 {
                return None;
            }
            for child in children {
                let record = &child["record_json"];
                if let Some(text) = record.as_str() {
                    self.consume(t, id, &serde_json::from_str(text).ok()?, depth + 1)?;
                } else {
                    self.consume(t, id, record, depth + 1)?;
                }
            }
            return Some(());
        }
        if row["stream"]["id"].as_str().is_some_and(|raw| raw != id) {
            return Some(());
        }
        let p = &row["payload"];
        if !visible(p) {
            return Some(());
        }
        match s(row, "payload_type") {
            "runtime.session.metadata" | "runtime.session.route_facts" => {
                if let Some(root) = p["record"]["workspace_root"]
                    .as_str()
                    .or_else(|| p["record"]["cwd"].as_str())
                    && t.cwd.as_os_str().is_empty()
                {
                    t.cwd = PathBuf::from(root);
                }
            }
            "run.model.configured" => t.model = s(&p["record"], "model_id").into(),
            "runtime.user_intent.accepted" if p["surface"].is_null() || p["surface"] == "main" => {
                let mut text = prompt(&p["refill_blocks"]);
                if text.is_empty() {
                    text = p["model_messages"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|msg| msg["role"] == "user" && visible(msg))
                        .map(|msg| prompt(&msg["content"]))
                        .unwrap_or_default();
                }
                self.input(t, text, row, true);
            }
            "runtime.session" => self.event(t, row, p),
            _ => {}
        }
        Some(())
    }
}

pub(super) fn read(
    t: &mut Transcript,
    path: &Path,
    meta: &fs::Metadata,
    id: &str,
) -> Option<Option<u64>> {
    if meta.len() > 128 * 1024 * 1024
        || path.parent()?.file_name()?.to_str()? != id
        || !meta.is_file()
    {
        return None;
    }
    let mut log = Log::default();
    let reader = BufReader::new(fs::File::open(path).ok()?);
    for bytes in reader.split(b'\n') {
        let bytes = bytes.ok()?;
        if !bytes.is_empty()
            && bytes.len() < 32 * 1024 * 1024
            && let Ok(row) = serde_json::from_slice(&bytes)
        {
            log.consume(t, id, &row, 0)?;
        }
    }
    Some(log.latest_input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn transcript_reads_visible_intents_and_committed_tools_without_loading_files() {
        let root = tempfile::tempdir().unwrap();
        let id = "12345678-1234-7000-bbbb-123456789abc";
        let path = root
            .path()
            .join("2026/12/23")
            .join(id)
            .join("session.jsonl");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let event = |v: V| json!({"stream":{"id":id},"payload_type":"runtime.session","payload":{"kind":"run","event":v}});
        let rows = [
            json!({"payload_type":"runtime.session.metadata","payload":{"record":{"workspace_root":root.path()}}}),
            json!({"payload_type":"runtime.user_intent.accepted","payload":{"surface":"main","refill_blocks":[{"kind":"text","text":"Search"},{"kind":"text","text":"hidden","visibility":"hidden"}]}}),
            event(json!({"kind":"started","prompt":"Search"})),
            event(
                json!({"kind":"assistant_tool_calls_committed","tool_calls":[{"call_id":"a","name":"read","args":"{\"path\":\"sensitive.png\"}"}]}),
            ),
            event(
                json!({"kind":"tool_result_batch_committed","results":[{"tool_call_id":"a","text":"tool denied: permission"}]}),
            ),
            json!({"children":[{"record_json":event(json!({"kind":"assistant_message_committed","text":"Finished"})).to_string()}]}),
            event(json!({"kind":"terminal","turn_duration_ms":638})),
            json!({"stream":{"id":"other"},"payload_type":"runtime.session","payload":{"event":{"kind":"assistant_message_committed","text":"other session"}}}),
        ];
        fs::write(
            &path,
            rows.iter().map(V::to_string).collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        let mut ids = Vec::new();
        visit(root.path(), Agent::Muse, 4, &mut |id, _, _| {
            ids.push(id.to_string())
        });
        assert_eq!(ids, [id]);
        let chat = parse(Agent::Muse, id, &path, &path.metadata().unwrap(), true).unwrap();
        assert_eq!(chat.cwd, root.path());
        assert_eq!(chat.turns.len(), 1);
        assert_eq!(chat.turns[0].prompt, "Search");
        assert_eq!(chat.turns[0].answer, "Finished");
        assert_eq!(chat.turns[0].duration_ms, Some(638));
        let tool = &chat.turns[0].activity.tools[0];
        assert_eq!(tool.status, Status::Denied);
        assert!(tool.image.is_none());
    }
}
