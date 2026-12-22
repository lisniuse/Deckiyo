//! Claude Code forks on the next message. Only admit a verified main-line
//! assistant message, never a tool result or a sidechain's reply.
use super::Failure;
use crate::{
    agents::{Agent, history},
    history::identity,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::Command,
};

const MAX_LOG: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Fork {
    session: String,
    assistant: String,
    keep: usize,
    fingerprint: String,
}

fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

impl Fork {
    pub(crate) fn valid(&self) -> bool {
        self.keep != 0
            && uuid(&self.session)
            && uuid(&self.assistant)
            && self.fingerprint.len() == 64
            && self.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
    }

    pub(crate) fn accepts_session(&self, session: &str) -> bool {
        uuid(session) && !self.session.eq_ignore_ascii_case(session)
    }

    pub(crate) fn configure(&self, cwd: &Path, cmd: &mut Command) -> Result<(), Failure> {
        let home = history::home(Agent::Claude).ok_or(Failure::Unsupported)?;
        self.configure_in(&home, cwd, cmd)
    }

    fn configure_in(&self, home: &Path, cwd: &Path, cmd: &mut Command) -> Result<(), Failure> {
        if !self.valid() || inspect(home, cwd, &self.session, self.keep, None)? != *self {
            return Err(Failure::Mismatch);
        }
        cmd.args([
            "--resume",
            &self.session,
            "--resume-session-at",
            &self.assistant,
            "--fork-session",
        ]);
        Ok(())
    }
}

fn transcript(home: &Path, id: &str) -> Result<PathBuf, Failure> {
    let root = home.join("projects");
    let mut paths = vec![];
    history::visit(&root, Agent::Claude, 1, &mut |name, path, _| {
        if name == id {
            paths.push(path.to_path_buf());
        }
    });
    if paths.is_empty() {
        return Err(Failure::Unsupported);
    }
    if paths.len() != 1 {
        return Err(Failure::Mismatch);
    }
    let path = paths.remove(0);
    let real_root = root.canonicalize().map_err(|_| Failure::Unsupported)?;
    if !path.canonicalize().is_ok_and(|p| p.starts_with(real_root)) {
        return Err(Failure::Mismatch);
    }
    Ok(path)
}

fn text(row: &Value) -> bool {
    let content = &row["message"]["content"];
    content.as_str().is_some_and(|s| !s.trim().is_empty())
        || content.as_array().is_some_and(|items| {
            items.iter().any(|b| {
                b["type"] == "text" && b["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            })
        })
}

fn inspect(
    home: &Path,
    cwd: &Path,
    id: &str,
    keep: usize,
    expected: Option<&[(String, String)]>,
) -> Result<Fork, Failure> {
    if !uuid(id) || keep == 0 || !cwd.is_absolute() || !cwd.is_dir() {
        return Err(Failure::Mismatch);
    }
    let path = transcript(home, id)?;
    let meta = fs::symlink_metadata(&path).map_err(|_| Failure::Unsupported)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_LOG {
        return Err(Failure::Unsupported);
    }
    let stamp = meta.modified().map_err(|_| Failure::Unsupported)?;
    if let Some(expected) = expected {
        let chat =
            history::parse(Agent::Claude, id, &path, &meta, false).ok_or(Failure::Unsupported)?;
        if chat.turns.len() != expected.len()
            || identity(&chat.cwd) != identity(cwd)
            || chat
                .turns
                .iter()
                .zip(expected)
                .any(|(turn, (question, answer))| {
                    turn.prompt.trim() != question.trim() || turn.answer.trim() != answer.trim()
                })
        {
            return Err(Failure::Mismatch);
        }
    }
    let file = fs::File::open(&path).map_err(|_| Failure::Unsupported)?;
    let mut digest = Sha256::new();
    let mut parents = HashMap::<String, Option<String>>::new();
    let mut last: Option<String> = None;
    let mut assistant = None;
    let mut anchor = None;
    let mut users = 0;
    for row in BufReader::new(file.take(MAX_LOG + 1)).split(b'\n') {
        let bytes = row.map_err(|_| Failure::Mismatch)?;
        if bytes.is_empty() {
            continue;
        }
        let row: Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Mismatch)?;
        if row["isSidechain"] == true {
            continue;
        }
        if row["isCompactSummary"] == true || row["subtype"] == "compact_boundary" {
            return Err(Failure::Unsupported);
        }
        let kind = row["type"].as_str().unwrap_or_default();
        let message = matches!(kind, "user" | "assistant") && row["isMeta"] != true;
        let Some(key) = row["uuid"].as_str() else {
            if message {
                return Err(Failure::Mismatch);
            }
            continue;
        };
        let parent = row["parentUuid"].as_str().map(str::to_owned);
        if parents.insert(key.to_owned(), parent.clone()).is_some() {
            return Err(Failure::Mismatch);
        }
        if !message {
            continue;
        }
        if !uuid(key)
            || row["sessionId"] != id
            || row["message"]["role"] != kind
            || !row["cwd"]
                .as_str()
                .is_some_and(|c| identity(Path::new(c)) == identity(cwd))
        {
            return Err(Failure::Mismatch);
        }
        // Tool output is persisted with the user role. Follow the chain
        // through progress/system records, but never through a sibling answer.
        let mut edge = parent.as_deref();
        let mut remaining = parents.len();
        while edge != last.as_deref() {
            remaining = remaining.checked_sub(1).ok_or(Failure::Mismatch)?;
            edge = parents
                .get(edge.ok_or(Failure::Mismatch)?)
                .ok_or(Failure::Mismatch)?
                .as_deref();
        }
        last = Some(key.to_owned());
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(&bytes);
        if kind == "assistant" {
            assistant = text(&row).then(|| key.to_owned());
        } else if row["message"]["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|p| p["type"] == "tool_result"))
        {
            assistant = None;
        } else {
            if users == keep {
                anchor = assistant.take();
            }
            users += 1;
            assistant = None;
        }
    }
    let after = fs::symlink_metadata(&path).map_err(|_| Failure::Mismatch)?;
    if !after.is_file()
        || after.len() != meta.len()
        || after.modified().ok() != Some(stamp)
        || users <= keep
        || expected.is_some_and(|all| all.len() != users)
    {
        return Err(Failure::Mismatch);
    }
    Ok(Fork {
        session: id.to_owned(),
        assistant: anchor.ok_or(Failure::Unsupported)?,
        keep,
        fingerprint: format!("{:x}", digest.finalize()),
    })
}

pub(crate) fn prepare(
    cwd: &Path,
    session: &str,
    expected: &[(String, String)],
    keep: usize,
) -> Result<Fork, Failure> {
    if keep == 0 || keep >= expected.len() {
        return Err(Failure::Mismatch);
    }
    let home = history::home(Agent::Claude).ok_or(Failure::Unsupported)?;
    let id = Agent::Claude.raw(session).ok_or(Failure::Mismatch)?;
    inspect(&home, cwd, id, keep, Some(expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "00000000-0000-4000-8000-000000000000";
    fn key(n: u8) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }
    fn expected() -> Vec<(String, String)> {
        vec![
            ("same".into(), "first".into()),
            ("same".into(), "second".into()),
        ]
    }
    struct Fixture {
        home: tempfile::TempDir,
        path: PathBuf,
        rows: Vec<Value>,
    }
    impl Fixture {
        fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let cwd = home.path();
            let dir = cwd.join("projects").join("test");
            fs::create_dir_all(&dir).unwrap();
            let row = |n: u8, parent: Option<u8>, role: &str, content: Value| {
                json!({
                    "sessionId":ID,"uuid":key(n),"cwd":cwd,"parentUuid":parent.map(key),
                    "type":role,"message":{"role":role,"content":content}
                })
            };
            let mut side = row(6, Some(5), "assistant", json!("never a boundary"));
            side["isSidechain"] = json!(true);
            let rows = vec![
                row(1, None, "user", json!("same")),
                row(
                    2,
                    Some(1),
                    "assistant",
                    json!([{"type":"tool_use","id":"read","name":"Read"}]),
                ),
                row(
                    3,
                    Some(2),
                    "user",
                    json!([{"type":"tool_result","tool_use_id":"read","content":"done"}]),
                ),
                row(
                    4,
                    Some(3),
                    "assistant",
                    json!([{"type":"text","text":"first"}]),
                ),
                json!({"type":"system","sessionId":ID,"uuid":key(5),"parentUuid":key(4)}),
                side,
                row(7, Some(5), "user", json!("same")),
                row(8, Some(7), "assistant", json!("second")),
            ];
            let f = Self {
                home,
                path: dir.join(format!("{ID}.jsonl")),
                rows,
            };
            f.save();
            f
        }
        fn save(&self) {
            let lines = self
                .rows
                .iter()
                .map(|r| format!("{r}\n"))
                .collect::<String>();
            fs::write(&self.path, lines).unwrap();
        }
        fn inspect(&self) -> Result<Fork, Failure> {
            inspect(self.home.path(), self.home.path(), ID, 1, Some(&expected()))
        }
    }

    #[test]
    fn the_previous_assistant_uuid_is_the_only_cli_boundary() {
        let f = Fixture::new();
        let fork = f.inspect().unwrap();
        assert!(fork.valid());
        assert!(!fork.accepts_session(ID));
        assert!(fork.accepts_session(&key(9)));
        let restored: Fork = serde_json::from_value(serde_json::to_value(fork).unwrap()).unwrap();
        let mut cmd = Command::new("unexecuted");
        restored
            .configure_in(f.home.path(), f.home.path(), &mut cmd)
            .unwrap();
        let arguments = cmd
            .get_args()
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            arguments,
            [
                "--resume",
                ID,
                "--resume-session-at",
                key(4).as_str(),
                "--fork-session"
            ]
        );
    }

    #[test]
    fn foreign_branches_malformed_uuids_and_changed_content_are_refused() {
        for (field, value) in [
            ("parentUuid", json!(key(2))),
            ("parentUuid", json!(key(6))),
            ("parentUuid", json!(key(7))),
            ("uuid", json!(key(1))),
            ("uuid", json!("--fork-session")),
            ("sessionId", json!(key(3))),
            ("cwd", json!("different")),
            ("isCompactSummary", json!(true)),
        ] {
            let mut f = Fixture::new();
            f.rows[6][field] = value;
            f.save();
            assert!(f.inspect().is_err());
        }
        let mut f = Fixture::new();
        let fork = f.inspect().unwrap();
        f.rows[7]["message"]["content"] = json!("different");
        f.save();
        assert_eq!(f.inspect(), Err(Failure::Mismatch));
        let mut cmd = Command::new("unexecuted");
        assert_eq!(
            fork.configure_in(f.home.path(), f.home.path(), &mut cmd),
            Err(Failure::Mismatch)
        );
        assert_eq!(cmd.get_args().count(), 0);
    }

    #[test]
    fn invalid_serialized_forks_and_ambiguous_files_do_not_reach_cli() {
        let f = Fixture::new();
        let mut fork = f.inspect().unwrap();
        fork.assistant = "--help".into();
        assert!(!fork.valid());
        fork.assistant = key(8);
        let mut cmd = Command::new("unexecuted");
        assert!(
            fork.configure_in(f.home.path(), f.home.path(), &mut cmd)
                .is_err()
        );
        let other = f.home.path().join("projects/other");
        fs::create_dir_all(&other).unwrap();
        fs::copy(&f.path, other.join(format!("{ID}.jsonl"))).unwrap();
        assert_eq!(f.inspect(), Err(Failure::Mismatch));
        assert_eq!(cmd.get_args().count(), 0);
    }
}
