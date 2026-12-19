//! A private, authenticated CodeWhale runtime. CodeWhale owns the scheduler.
use super::*;
use engine::TurnProcess;
use std::{
    io::{BufRead, BufReader},
    process::Stdio,
    sync::mpsc::RecvTimeoutError,
};

pub struct Server {
    process: TurnProcess,
    pub root: PathBuf,
    pub exe: PathBuf,
    pub api: Option<Api>,
    pub events: Receiver<Event>,
}
pub enum Event {
    Ready(Api),
    Snapshot(V, Vec<crate::notifications::Completion>),
    Failed,
}
#[derive(Clone)]
pub struct Api {
    base: String,
    auth: String,
    agent: ureq::Agent,
}
impl Drop for Server {
    fn drop(&mut self) {
        if matches!(self.process.child.try_wait(), Ok(None)) {
            let _ = self.process.interrupt();
            let _ = self.process.child.wait();
        }
    }
}
impl Server {
    pub fn start(exe: &Path, root: &Path, wake: cpui::Waker) -> std::io::Result<Self> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| std::io::Error::other("random"))?;
        let token = key.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let mut cmd = engine::command(exe);
        cmd.current_dir(root)
            .args(["app-server", "--http", "--host", "127.0.0.1", "--port", "0"])
            .env("CODEWHALE_RUNTIME_TOKEN", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = TurnProcess::spawn(cmd)?;
        #[cfg(windows)]
        process.kill_with_owner();
        let out = process.child.stdout.take().unwrap();
        let (port_tx, port_rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let ended = tx.clone();
        let signal = wake.clone();
        thread::spawn(move || {
            let mut out = BufReader::new(out);
            let mut line = String::new();
            if out.read_line(&mut line).is_ok()
                && let Some(port) = line
                    .trim()
                    .strip_prefix("Runtime API listening on http://127.0.0.1:")
                    .and_then(|n| n.parse::<u16>().ok())
            {
                let _ = port_tx.send(port);
                let _ = std::io::copy(&mut out, &mut std::io::sink());
            }
            let _ = ended.send(Event::Failed);
            signal.wake();
        });
        thread::spawn(move || {
            let Ok(port) = port_rx.recv_timeout(Duration::from_secs(15)) else {
                let _ = tx.send(Event::Failed);
                wake.wake();
                return;
            };
            let config = ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(35)))
                .build();
            let api = Api {
                base: format!("http://127.0.0.1:{port}/v1/"),
                auth: format!("Bearer {token}"),
                agent: ureq::Agent::new_with_config(config),
            };
            if tx.send(Event::Ready(api)).is_err() {
                return;
            }
            wake.wake();
        });
        Ok(Self {
            process,
            root: root.into(),
            exe: exe.into(),
            api: None,
            events,
        })
    }
}
impl Api {
    pub fn request(&self, method: &str, path: &str, body: &V, l: Lang) -> Result<V, String> {
        let url = format!("{}{path}", self.base);
        let fail = |_| l.t("runtime_error").to_owned();
        let mut response = match method {
            "GET" => self
                .agent
                .get(&url)
                .header("Authorization", &self.auth)
                .call(),
            "DELETE" => self
                .agent
                .delete(&url)
                .header("Authorization", &self.auth)
                .call(),
            "PATCH" => self
                .agent
                .patch(&url)
                .header("Authorization", &self.auth)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
            "POST" => self
                .agent
                .post(&url)
                .header("Authorization", &self.auth)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
            _ => unreachable!(),
        }
        .map_err(fail)?;
        let ok = response.status().is_success();
        let raw = response
            .body_mut()
            .with_config()
            .limit(8 * 1024 * 1024)
            .read_to_string()
            .map_err(fail)?;
        let data = serde_json::from_str::<V>(&raw).unwrap_or(V::Null);
        if ok {
            Ok(data)
        } else {
            Err(short(
                data["error"]["message"].as_str().unwrap_or(&raw),
                270,
            ))
        }
    }
}

// Prime the
// baseline before accepting new work so a restart cannot replay old alerts.
pub struct Watch {
    stop: mpsc::Sender<()>,
    pub events: Receiver<Event>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.stop.send(());
    }
}
impl Watch {
    pub fn new(api: Api, wake: cpui::Waker) -> Self {
        let (tx, events) = mpsc::channel();
        let (stop, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut seen = std::collections::HashMap::<String, Vec<String>>::new();
            let mut last = V::Null;
            loop {
                if let Ok(list) = api.request("GET", "automations", &V::Null, Lang::En) {
                    let mut completed = vec![];
                    for row in rows(&list) {
                        if rx.try_recv().is_ok() {
                            return;
                        }
                        let id = val(row, "id");
                        let Ok(path) = segment(id) else { continue };
                        if let Ok(runs) = api.request(
                            "GET",
                            &format!("automations/{path}/runs?limit=30"),
                            &V::Null,
                            Lang::En,
                        ) {
                            let ids = rows(&runs)
                                .iter()
                                .filter(|r| val(r, "status") == "completed")
                                .map(|r| val(r, "id").to_owned())
                                .collect::<Vec<_>>();
                            // A newly created schedule can finish before its first poll.
                            let new_schedule =
                                last.is_array() && !rows(&last).iter().any(|r| val(r, "id") == id);
                            for run in rows(&runs)
                                .iter()
                                .filter(|r| val(r, "status") == "completed")
                            {
                                if seen.get(id).map_or(new_schedule, |prior| {
                                    !prior.iter().any(|k| k == val(run, "id"))
                                }) {
                                    let prompt = val(row, "prompt");
                                    completed.push(crate::notifications::Completion::scheduled(
                                        run["thread_id"].as_str().map(str::to_owned),
                                        if prompt.is_empty() {
                                            val(row, "name")
                                        } else {
                                            prompt
                                        },
                                    ));
                                }
                            }
                            seen.insert(id.to_owned(), ids);
                        }
                    }
                    if !completed.is_empty() || list != last {
                        last = list.clone();
                        if tx.send(Event::Snapshot(list, completed)).is_err() {
                            return;
                        }
                        wake.wake();
                    }
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_secs(12)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    return;
                }
            }
        });
        Self { stop, events }
    }
}
