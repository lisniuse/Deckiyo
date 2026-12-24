//! Recheck the active branch on apply. Pi forks *before* the chosen user entry.
use super::*;
use crate::rewind::Failure;

struct Fork<'a> {
    expected: &'a [(String, String)],
    keep: usize,
    apply: bool,
    issued: bool,
    result: &'a mut Result<String, Failure>,
}
pub(crate) fn branch(
    exe: &Path,
    cwd: &Path,
    key: &str,
    expected: &[(String, String)],
    keep: usize,
    apply: bool,
    stop: &AtomicBool,
) -> Result<String, Failure> {
    if !Agent::Pi.valid_path(exe) || keep == 0 || keep >= expected.len() {
        return Err(Failure::Unsupported);
    }
    let mut result = Err(Failure::Unsupported);
    let rpc = Fork {
        expected,
        keep,
        apply,
        issued: false,
        result: &mut result,
    };
    let stopped = control(exe, cwd, "", Some(key.to_owned()), stop, rpc);
    if matches!(stopped, Ok(true)) && !matches!(result, Err(Failure::Uncertain)) {
        return Err(Failure::Cancelled);
    }
    result
}
impl Protocol for Fork<'_> {
    fn configure(&self, c: &Context<'_>, cmd: &mut Command) -> Result<(), String> {
        Pi::default().configure(c, cmd)
    }
    fn start(&mut self, ch: &mut Channel<'_>) -> Result<(), String> {
        send(ch, "get_state")
    }
    fn read(&mut self, ch: &mut Channel<'_>, v: &V) -> Result<(), String> {
        if v["type"] != "response" || v["id"] != v["command"] {
            return Ok(());
        }
        if v["success"] != true {
            return Err(ch.error());
        }
        let data = &v["data"];
        let source = ch.cx.session()?.ok_or_else(|| ch.error())?;
        match s(v, "command") {
            "get_state" if !self.issued => {
                if s(data, "sessionId") != source {
                    *self.result = Err(Failure::Mismatch);
                    return Err(ch.error());
                }
                send(ch, "get_entries")
            }
            "get_entries" if !self.issued => {
                let Some(entry) = history::pi_cut(data, self.expected, self.keep) else {
                    *self.result = Err(Failure::Mismatch);
                    return Err(ch.error());
                };
                if !self.apply {
                    *self.result = Ok(entry);
                    ch.done = true;
                    return Ok(());
                }
                self.issued = true;
                *self.result = Err(Failure::Uncertain);
                ch.send(json!({"id":"fork","type":"fork","entryId":entry}))
            }
            "fork" if self.issued => {
                if data["cancelled"] == true {
                    *self.result = Err(Failure::Cancelled);
                    return Err(ch.error());
                }
                send(ch, "get_state")
            }
            "get_state" => {
                let new_id = s(data, "sessionId");
                if !valid_id(new_id) || new_id == source {
                    return Err(ch.error());
                }
                *self.result = Ok(Agent::Pi.session_key(&ch.cx.req.cwd, new_id));
                ch.done = true;
                Ok(())
            }
            _ => Err(ch.error()),
        }
    }
    fn reply(&mut self, ch: &mut Channel<'_>, _: &V, _: &[V]) -> Result<(), String> {
        Err(ch.error())
    }
    fn cancel(&self) -> Option<V> {
        None
    }
}
