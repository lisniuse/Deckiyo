//! A private, authenticated CodeWhale runtime. CodeWhale owns the scheduler.
use super::*;
use engine::TurnProcess;
use std::{
    io::{BufRead, BufReader},
    process::Stdio,
    sync::mpsc::RecvTimeoutError,
};

pub(crate) type Connection = std::sync::Arc<std::sync::OnceLock<Option<Api>>>;
pub struct Server {
    pub connection: Connection,
    pub(super) output_pending: bool,
    launch: Option<thread::JoinHandle<std::io::Result<TurnProcess>>>,
    pub root: PathBuf,
    pub exe: PathBuf,
    pub api: Option<Api>,
    pub events: Receiver<Event>,
}
pub enum Event {
    Ready(Api),
    Snapshot(
        V,
        Vec<delivery::Entry>,
        Vec<approvals::Request>,
        Vec<(crate::notifications::Completion, Option<delivery::Loaded>)>,
    ),
    Failed,
}
#[derive(Clone)]
pub struct Api {
    pub(crate) can_steer: bool,
    pub(super) profile: Option<PathBuf>,
    reload: std::sync::Arc<std::sync::Mutex<Option<mpsc::Sender<bool>>>>,
    pub(crate) root: PathBuf,
    base: String,
    auth: String,
    agent: ureq::Agent,
}
impl Drop for Server {
    fn drop(&mut self) {
        // Even an immediate quit must reap a child whose launch is still in flight.
        if let Some(launch) = self.launch.take()
            && let Ok(Ok(mut process)) = launch.join()
            && matches!(process.child.try_wait(), Ok(None))
        {
            let _ = process.interrupt();
            let _ = process.child.wait();
        }
    }
}
impl Server {
    pub fn start(
        exe: &Path,
        root: &Path,
        wake: cpui::Waker,
        profile: Option<PathBuf>,
        limit: Option<std::num::NonZeroU32>,
    ) -> std::io::Result<Self> {
        if !exe.is_file() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| std::io::Error::other("random"))?;
        let token = key.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let mut cmd = engine::generation_command(exe, limit);
        #[cfg(test)]
        if let Ok(url) = std::env::var("PILOTDECK_STUB") {
            assert!(url.starts_with("http://127.0.0.1:"));
            cmd.arg("--base-url").arg(url);
        }
        cmd.arg("--no-project-config")
            .current_dir(root)
            .args(["app-server", "--http", "--host", "127.0.0.1", "--port", "0"])
            .env("CODEWHALE_RUNTIME_TOKEN", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let (port_tx, port_rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let ended = tx.clone();
        let workspace = root.to_owned();
        let connection = Connection::default();
        let ready = connection.clone();
        let signal = wake.clone();
        // Keep OS process creation off the window thread. If spawning fails,
        // dropping port_tx resolves pending chats via the same failure path.
        let launch = thread::Builder::new().spawn(move || {
            let mut process = TurnProcess::spawn(cmd)?;
            #[cfg(windows)]
            process.kill_with_owner();
            let out = process.child.stdout.take().unwrap();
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
            Ok(process)
        })?;
        thread::spawn(move || {
            let Ok(port) = port_rx.recv_timeout(Duration::from_secs(15)) else {
                let _ = ready.set(None);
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
            let mut api = Api {
                can_steer: false,
                profile,
                reload: Default::default(),
                root: workspace,
                base: format!("http://127.0.0.1:{port}/v1/"),
                auth: format!("Bearer {token}"),
                agent: ureq::Agent::new_with_config(config),
            };
            api.can_steer = api
                .request("GET", "runtime/info", &V::Null, Lang::En)
                .is_ok_and(|info| info["capabilities"]["turn_steer"] == true);
            let _ = ready.set(Some(api.clone()));
            if tx.send(Event::Ready(api)).is_err() {
                return;
            }
            wake.wake();
        });
        Ok(Self {
            connection,
            output_pending: false,
            launch: Some(launch),
            root: root.into(),
            exe: exe.into(),
            api: None,
            events,
        })
    }
}
impl Api {
    // The sidebar list can be several seconds old. Recheck before a user-
    // requested restart and leave the process alone if the check fails.
    pub(crate) fn scheduler_idle(&self) -> bool {
        if !self
            .request("GET", "jobs", &V::Null, Lang::En)
            .is_ok_and(|list| {
                list["jobs"].as_array().is_some_and(|jobs| {
                    jobs.iter()
                        .all(|job| job["stale"] == true || job["status"] != "Running")
                })
            })
        {
            return false;
        }
        let Ok(tasks) = self.request("GET", "automations", &V::Null, Lang::En) else {
            return false;
        };
        let Some(tasks) = tasks.as_array() else {
            return false;
        };
        tasks.iter().all(|task| {
            let Ok(id) = segment(val(task, "id")) else {
                return false;
            };
            self.request(
                "GET",
                &format!("automations/{id}/runs?limit=30"),
                &V::Null,
                Lang::En,
            )
            .is_ok_and(|list| {
                list.as_array().is_some_and(|runs| {
                    runs.iter().all(|run| {
                        matches!(
                            val(run, "status"),
                            "completed"
                                | "failed"
                                | "canceled"
                                | "cancelled"
                                | "skipped"
                                | "interrupted"
                        )
                    })
                })
            })
        })
    }
    // The agent timeout bounds each subscription. The worker refreshes the
    // authoritative snapshot and cursor when a subscription ends.
    pub(crate) fn events(&self, path: &str, seq: u64, turn: String) -> Receiver<V> {
        let (send, rx) = mpsc::sync_channel(128);
        let url = format!("{}{path}/events?since_seq={seq}", self.base);
        let api = self.clone();
        thread::spawn(move || {
            let Ok(response) = api
                .agent
                .get(&url)
                .header("Authorization", &api.auth)
                .header("Accept", "text/event-stream")
                .call()
            else {
                return;
            };
            if !response.status().is_success() {
                return;
            }
            let mut reader = BufReader::new(response.into_body().into_reader());
            let mut line = String::new();
            loop {
                line.clear();
                if !matches!(reader.read_line(&mut line),Ok(n) if n>0) {
                    break;
                }
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let Ok(event) = serde_json::from_str::<V>(data) else {
                    break;
                };
                if event["turn_id"] != turn {
                    continue;
                }
                let terminal = matches!(
                    event["kind"].as_str(),
                    Some("turn.completed" | "turn.failed" | "turn.interrupted")
                );
                if send.send(event).is_err() || terminal {
                    break;
                }
            }
        });
        rx
    }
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
            "PUT" => self
                .agent
                .put(&url)
                .header("Authorization", &self.auth)
                .header("Content-Type", "application/json")
                .send(body.to_string()),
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
        if method == "PUT" && path == "sessions" && ok {
            // The save receipt also includes the entire conversation, often
            // with inline images. Only the canonical session ID is needed.
            #[derive(serde::Deserialize)]
            struct Saved {
                session_id: String,
            }
            let reader = BufReader::new(response.body_mut().as_reader());
            let saved: Saved = serde_json::from_reader(reader).map_err(|_| l.t("no_session"))?;
            return Ok(json!({"session_id":saved.session_id}));
        }
        let raw = response
            .body_mut()
            .with_config()
            .limit(if path.starts_with("threads/") {
                64 * 1024 * 1024
            } else {
                8 * 1024 * 1024
            })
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

// Seed notifications once per process, while still showing earlier runs
// and persisted read markers after a restart.
pub struct Watch {
    stop: mpsc::Sender<bool>,
    pub events: Receiver<Event>,
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}
impl Api {
    pub(super) fn reload_tasks(&self) {
        if let Ok(slot) = self.reload.lock()
            && let Some(tx) = slot.as_ref()
        {
            let _ = tx.send(false);
        }
    }
}
impl Watch {
    pub fn new(api: Api, wake: cpui::Waker) -> Self {
        let (tx, events) = mpsc::channel();
        let (stop, rx) = mpsc::channel();
        if let Ok(mut slot) = api.reload.lock() {
            *slot = Some(stop.clone());
        }
        thread::spawn(move || {
            let mut seen = std::collections::HashMap::<String, Vec<String>>::new();
            let mut last = V::Null;
            let mut previous = Vec::new();
            let mut pending: Vec<approvals::Request> = Vec::new();
            loop {
                let mut fast = false;
                if let Ok(list) = delivery::list(&api, Lang::En) {
                    let mut feed = Vec::new();
                    let mut requests = Vec::new();
                    let mut done = Vec::new();
                    for task in rows(&list) {
                        let id = val(task, "id");
                        let Ok(path) = segment(id) else { continue };
                        let Ok(mut runs) = api.request(
                            "GET",
                            &format!("automations/{path}/runs?limit=30"),
                            &V::Null,
                            Lang::En,
                        ) else {
                            requests.extend(pending.iter().filter(|req| req.task == id).cloned());
                            fast = true;
                            feed.push(
                                previous
                                    .iter()
                                    .find(|e: &&delivery::Entry| e.id == id)
                                    .cloned()
                                    .unwrap_or_else(|| delivery::Entry::new(task, &V::Null)),
                            );
                            continue;
                        };
                        delivery::classify(&api, task, &mut runs);
                        let entry = delivery::Entry::new(task, &runs);
                        fast |= entry.running;
                        if entry.running {
                            match approvals::collect(&api, task, &runs) {
                                Ok(items) => requests.extend(items),
                                Err(_) => requests
                                    .extend(pending.iter().filter(|req| req.task == id).cloned()),
                            }
                        }
                        let added =
                            last.is_array() && !rows(&last).iter().any(|t| val(t, "id") == id);
                        let mut ids = vec![];
                        let mut saved = std::collections::HashSet::new();
                        for run in rows(&runs).iter().filter(|r| r["status"] == "completed") {
                            let rid = val(run, "id");
                            ids.push(rid.to_owned());
                            if !seen
                                .get(id)
                                .map_or(added, |ids| !ids.iter().any(|s| s == rid))
                            {
                                continue;
                            }
                            let target = delivery::Target::from_run(run);
                            let loaded = target
                                .clone()
                                .filter(|t| saved.insert(t.thread.clone()))
                                .and_then(|t| delivery::checkpoint(&api, t, Lang::En).ok());
                            let prompt = val(task, "prompt");
                            let notice = crate::notifications::Completion::scheduled(
                                target,
                                if prompt.is_empty() {
                                    val(task, "name")
                                } else {
                                    prompt
                                },
                            );
                            done.push((notice, loaded));
                        }
                        seen.insert(id.to_owned(), ids);
                        feed.push(entry);
                    }
                    if list != last || previous != feed || pending != requests || !done.is_empty() {
                        pending = requests.clone();
                        last = list.clone();
                        previous = feed.clone();
                        if tx
                            .send(Event::Snapshot(list, feed, requests, done))
                            .is_err()
                        {
                            return;
                        }
                        wake.wake();
                    }
                }
                match rx.recv_timeout(Duration::from_secs(if fast { 2 } else { 12 })) {
                    Ok(true) | Err(RecvTimeoutError::Disconnected) => return,
                    _ => {}
                }
            }
        });
        Self { stop, events }
    }
}
