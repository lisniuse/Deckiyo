//! Jcode checkpoints the session JSON and appends messages to a sibling
//! JSONL journal between checkpoints. This reader never repairs native files.
use super::*;
use serde::Deserialize;
use std::{collections::HashSet, time::SystemTime};

const LIMIT: u64 = 128 * 1024 * 1024;

fn regular(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    m.is_file()
}

fn sibling(path: &Path) -> PathBuf {
    path.with_extension("journal.jsonl")
}

pub(crate) fn revision(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::symlink_metadata(sibling(path)).ok()?;
    regular(&meta).then_some((meta.modified().ok()?, meta.len()))
}

#[derive(Deserialize)]
struct Meta {
    id: Option<String>,
    session_id: Option<String>,
    parent_id: Option<String>,
    short_name: Option<String>,
    working_dir: Option<PathBuf>,
    title: Option<String>,
    custom_title: Option<String>,
    model: Option<String>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    session_id: Option<String>,
    meta: Meta,
    #[serde(default)]
    append_messages: Vec<V>,
}

pub(super) struct Snapshot {
    pub cwd: PathBuf,
    pub title: String,
    pub model: String,
    pub messages: Vec<V>,
    pub modified: SystemTime,
}

fn timestamp(s: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(s).ok()
}

fn message_id(msg: &V) -> Option<&str> {
    msg["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 1024)
}

pub(super) fn load(path: &Path, meta: &fs::Metadata, id: &str) -> Option<Snapshot> {
    if !regular(meta) || meta.len() > LIMIT {
        return None;
    }
    let revision = Revision::transcript(Agent::Jcode, path, meta)?;
    let file = fs::File::open(path).ok()?;
    let mut snap: V = serde_json::from_reader(BufReader::new(file.take(LIMIT + 1))).ok()?;
    if snap["id"] != id || !snap["parent_id"].is_null() {
        return None;
    }
    let mut data = Snapshot {
        cwd: snap["working_dir"].as_str()?.into(),
        title: snap["custom_title"]
            .as_str()
            .or_else(|| snap["title"].as_str())
            .unwrap_or_default()
            .into(),
        model: snap["model"].as_str().unwrap_or_default().into(),
        messages: std::mem::take(snap["messages"].as_array_mut()?),
        modified: meta.modified().ok()?,
    };
    if !data.cwd.is_absolute() {
        return None;
    }
    if path.file_stem()?.to_str()? == id
        && path.extension().is_some_and(|ext| ext == "json")
        && let Some((modified, len)) = self::revision(path)
        && len > 0
        && len <= LIMIT - meta.len()
    {
        let file = fs::File::open(sibling(path)).ok()?;
        let mut seen = HashSet::new();
        data.messages
            .retain(|msg| message_id(msg).is_none_or(|id| seen.insert(id.to_owned())));
        let checkpoint = snap["updated_at"].as_str().and_then(timestamp);
        let name = snap["short_name"].as_str();
        let mut prefix = true;
        for bytes in BufReader::new(file.take(len)).split(b'\n') {
            let bytes = bytes.ok()?;
            if bytes.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            // A writer can have only part of the last row on disk. Keep
            // the complete prefix and let the next revision finish it.
            let Ok(mut row) = serde_json::from_slice::<Entry>(&bytes) else {
                break;
            };
            let m = &row.meta;
            // Native journals have no session ID in some versions. In that
            // format the sibling filename and matching workspace bind it.
            let ids = [&row.session_id, &m.session_id, &m.id];
            let has_id = ids.iter().any(|v| v.is_some());
            if m.parent_id.is_some()
                || ids.into_iter().flatten().any(|value| value != id)
                || m.working_dir.as_ref().map_or(!has_id, |dir| {
                    !dir.is_absolute()
                        || crate::history::identity(dir) != crate::history::identity(&data.cwd)
                })
                || name
                    .zip(m.short_name.as_deref())
                    .is_some_and(|(a, b)| a != b)
                || row.append_messages.iter().any(|msg| {
                    message_id(msg).is_none()
                        || !msg["role"].is_string()
                        || msg["content"].is_null()
                        || (!msg["session_id"].is_null() && msg["session_id"] != id)
                })
            {
                break;
            }
            // A completed snapshot can coexist with its journal until the
            // CLI removes the latter. Do not reapply stale metadata either.
            let empty = row.append_messages.is_empty();
            row.append_messages
                .retain(|msg| message_id(msg).is_some_and(|v| seen.insert(v.to_owned())));
            if prefix
                && row.append_messages.is_empty()
                && (!empty
                    || m.updated_at
                        .as_deref()
                        .and_then(timestamp)
                        .zip(checkpoint)
                        .is_none_or(|(updated, saved)| updated <= saved))
            {
                continue;
            }
            prefix = false;
            data.messages.extend(row.append_messages);
            if let Some(title) = row.meta.custom_title.or(row.meta.title) {
                data.title = title;
            }
            if let Some(model) = row.meta.model {
                data.model = model;
            }
            data.modified = data.modified.max(modified);
        }
    }
    // A checkpoint can replace the snapshot and remove the journal during
    // this read. A mixed pair must never become an authoritative transcript.
    let after = fs::symlink_metadata(path).ok()?;
    (Revision::transcript(Agent::Jcode, path, &after)? == revision).then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    const ID: &str = "session_test";
    const T1: &str = "2026-01-01T12:00:00Z";
    const T2: &str = "2026-01-01T12:01:00Z";
    fn create(root: &Path, messages: V) -> PathBuf {
        let path = root.join(format!("{ID}.json"));
        fs::create_dir_all(root).unwrap();
        fs::write(
            &path,
            json!({
                "id":ID, "working_dir":root,"short_name":"test","title":"snapshot",
                "updated_at":T1,"messages":messages
            })
            .to_string(),
        )
        .unwrap();
        path
    }
    fn row(root: &Path, messages: V) -> V {
        json!({"meta":{"working_dir":root,"short_name":"test","updated_at":T2,
            "title":"journal","model":"fixture-model","parent_id":null},"append_messages":messages})
    }
    fn pair() -> V {
        json!([{"role":"user","id":"q","content":"Question"},
            {"role":"assistant","id":"reply","content":"Answer"}])
    }
    fn chat(path: &Path, details: bool) -> Option<Chat> {
        parse(Agent::Jcode, ID, path, &path.metadata().unwrap(), details)
    }
    fn rev(path: &Path) -> Revision {
        Revision::transcript(Agent::Jcode, path, &path.metadata().unwrap()).unwrap()
    }
    #[test]
    fn replays_complete_journal_rows_without_mutating_or_repeating_the_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = create(root, pair());
        let initial = rev(&path);
        let mut stale = row(root, pair());
        stale["meta"]["title"] = json!("stale");
        let mut metadata_only = row(root, json!([]));
        metadata_only
            .as_object_mut()
            .unwrap()
            .remove("append_messages");
        metadata_only["meta"]["title"] = json!("outdated");
        metadata_only["meta"]["updated_at"] = json!(T1);
        let journal = sibling(&path);
        let prefix = format!("{stale}\n{metadata_only}\n");
        fs::write(&journal, &prefix).unwrap();
        assert_eq!(chat(&path, false).unwrap().title, "snapshot");
        let checkpoint = rev(&path);
        assert_ne!(initial, checkpoint);
        let mut next = pair();
        next.as_array_mut().unwrap().extend([
            json!({"role":"user","id":"q2","content":"Second"}),
            json!({"role":"assistant","id":"call","content":[{"type":"tool_use","name":"read","id":"r","input":{"path":"item"}}]}),
            json!({"role":"user","id":"result","content":[{"type":"tool_result","tool_use_id":"r","content":"contents"}]}),
            json!({"role":"assistant","id":"answer2","content":"Reply"})
        ]);
        let snap = fs::read(&path).unwrap();
        let complete = format!("{}{}\n", prefix, row(root, next));
        let final_row = row(
            root,
            json!([
                {"id":"q3","role":"user","content":"Third"},
                {"id":"a3","role":"assistant","content":"Done"}
            ]),
        )
        .to_string();
        let half = final_row.len() / 2;
        let text = format!("{}{}", complete, &final_row[..half]);
        fs::write(&journal, &text).unwrap();
        let pending = rev(&path);
        assert_ne!(checkpoint, pending);
        for details in [false, true] {
            let c = chat(&path, details).unwrap();
            assert_eq!(c.title, "journal");
            assert_eq!(c.turns.len(), 2);
            assert_eq!(c.turns[0].answer, "Answer");
            assert_eq!(c.turns[1].answer, "Reply");
            assert_eq!(c.turns[1].tools, ["read"]);
            if details {
                assert!(c.turns[1].activity.tools[0].output.contains("contents"));
            }
        }
        assert_eq!(fs::read_to_string(&journal).unwrap(), text);
        fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .unwrap()
            .write_all(&final_row.as_bytes()[half..])
            .unwrap();
        assert_ne!(pending, rev(&path));
        let c = chat(&path, true).unwrap();
        assert_eq!(c.turns.len(), 3);
        assert_eq!(c.turns[2].answer, "Done");
        assert_eq!(fs::read(&path).unwrap(), snap);
        fs::remove_file(&journal).unwrap();
        assert_eq!(initial, rev(&path));
        assert_eq!(chat(&path, false).unwrap().turns.len(), 1);
    }
    #[test]
    fn empty_snapshot_can_be_recovered_only_from_its_own_journal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = create(root, json!([]));
        assert!(chat(&path, false).is_none());
        for (key, value) in [
            ("/meta/working_dir", json!(root.join("elsewhere"))),
            ("/meta/parent_id", json!("parent")),
            ("/meta/short_name", json!("foreign")),
            ("/meta/id", json!("another_session")),
            ("/session_id", json!("another_session")),
            ("/append_messages/0/session_id", json!("another_session")),
            ("/append_messages/0/id", V::Null),
        ] {
            let mut entry = row(root, pair());
            let (prefix, field) = key.rsplit_once('/').unwrap();
            entry.pointer_mut(prefix).unwrap()[field] = value;
            fs::write(sibling(&path), entry.to_string()).unwrap();
            assert!(chat(&path, false).is_none(), "{key}");
        }
        let entry = row(root, pair()).to_string();
        fs::write(sibling(&path), &entry).unwrap();
        let c = chat(&path, false).unwrap();
        assert_eq!(c.turns[0].prompt, "Question");
        assert_eq!(c.turns[0].answer, "Answer");
        assert_eq!(fs::read_to_string(sibling(&path)).unwrap(), entry);
    }

    #[cfg(unix)]
    #[test]
    fn linked_journal_is_not_imported() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = create(root, json!([]));
        let other = root.join("foreign");
        fs::write(&other, row(root, pair()).to_string()).unwrap();
        std::os::unix::fs::symlink(other, sibling(&path)).unwrap();
        assert!(revision(&path).is_none());
        assert!(chat(&path, true).is_none());
    }

    #[test]
    #[ignore = "requires an isolated Jcode home and loopback workspace"]
    fn journal_import_loopback() {
        use std::time::{Duration, Instant};
        assert_eq!(env::var("DECKIYO_ISOLATED").as_deref(), Ok("1"));
        let home = super::super::home(Agent::Jcode).unwrap();
        let cwd = PathBuf::from(env::var_os("TEST_WORKSPACE").unwrap());
        assert_eq!(home.parent(), cwd.parent());
        assert!(cwd.join(".deckiyo-loopback").is_file());
        let sessions = home.join("sessions");
        assert!(!sessions.join(format!("{ID}.json")).exists());
        let path = create(&sessions, json!([]));
        let snap = fs::read(&path).unwrap();
        let mut app = Deck::new();
        app.data.agents.import.insert(Agent::Jcode);
        let mut scan = |text: &str, expected: usize| {
            fs::write(sibling(&path), text).unwrap();
            app.sync_history();
            let start = Instant::now();
            while app.syncing.is_some() {
                app.poll();
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(10));
            }
            let c = app
                .data
                .chats
                .iter()
                .find(|c| c.session.as_deref() == Some(&Agent::Jcode.key(ID)))
                .unwrap();
            assert_eq!(c.turns.len(), expected);
            assert_eq!(fs::read_to_string(sibling(&path)).unwrap(), text);
            assert_eq!(fs::read(&path).unwrap(), snap);
        };
        let first = row(&sessions, pair()).to_string();
        scan(&first, 1);
        let next = row(
            &sessions,
            json!([
                {"role":"user","content":"Next","id":"q2"},
                {"role":"assistant","content":"Done","id":"a2"}
            ]),
        );
        let second = format!("{first}\n{next}\n");
        scan(&second, 2);
        scan(&second, 2);
    }
}
