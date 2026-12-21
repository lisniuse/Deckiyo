//! Read only the attached runtime's background jobs. Never stop by PID or port.
use super::*;
use cpui::{Align, Side};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    thread: String,
    job: String,
    started: String,
}

struct Process {
    id: Identity,
    name: String,
    cwd: PathBuf,
    session: String,
    elapsed: u64,
    port: Option<(u16, bool)>,
}

fn number(s: &str) -> Option<u16> {
    s.trim_matches(['\'', '"', ',', ';'])
        .parse::<u16>()
        .ok()
        .filter(|p| *p > 0)
}

// Only construct a loopback URL with a numeric port. Never open arbitrary
// URLs, paths, credentials or query parameters from process output.
fn endpoint(row: &V) -> Option<(u16, bool)> {
    for output in [val(row, "stdout_tail"), val(row, "stderr_tail")] {
        for word in output.split_whitespace().rev() {
            let word = word.trim_start_matches(['(', '[', '\'', '"']);
            let Some((scheme, rest)) = word.split_once("://") else {
                continue;
            };
            if !matches!(scheme, "http" | "https") {
                continue;
            }
            let Some((host, port)) = rest.split('/').next()?.rsplit_once(':') else {
                continue;
            };
            if matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0")
                && let Some(port) = number(port)
            {
                return Some((port, scheme == "https"));
            }
        }
    }
    let mut prev = "";
    for arg in val(row, "command").split_whitespace() {
        let arg = arg.trim_matches(['\'', '"']);
        let port = if matches!(prev, "--port" | "-p" | "http.server" | "--server.port") {
            number(arg)
        } else {
            ["--port=", "--server.port=", "PORT=", "$env:PORT="]
                .iter()
                .find_map(|prefix| arg.strip_prefix(prefix).and_then(number))
        };
        if let Some(port) = port {
            return Some((port, false));
        }
        prev = arg;
    }
    None
}

fn process(row: &V) -> Option<Process> {
    if !matches!(val(row, "owner"), "agent" | "subagent")
        || row["status"] != "Running"
        || row["stale"] != false
        || row["background"] != true
    {
        return None;
    }
    let thread = val(row, "thread_id");
    let job = val(row, "job_id");
    segment(thread).ok()?;
    segment(job).ok()?;
    // Keep only the executable name, never command arguments or log tails.
    let command = val(row, "command");
    let program = command
        .split_whitespace()
        .find(|s| !s.contains('=') && *s != "&")
        .unwrap_or_default()
        .trim_matches(['\'', '"'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    let name = if program.is_empty()
        || !program
            .chars()
            .all(|c| c.is_alphanumeric() || "._-".contains(c))
    {
        String::new()
    } else if program.starts_with("python") && command.contains("-m http.server") {
        format!("{program} · http.server")
    } else {
        short(program, 40)
    };
    Some(Process {
        id: Identity {
            thread: thread.into(),
            job: job.into(),
            started: val(row, "started_at").into(),
        },
        cwd: PathBuf::from(val(row, "cwd")),
        session: val(row, "owner_session_id").into(),
        name,
        elapsed: row["elapsed_ms"].as_u64().unwrap_or_default(),
        port: endpoint(row),
    })
}

fn list(api: &Api, l: Lang) -> Result<Vec<Process>, ()> {
    let data = api.request("GET", "jobs", &V::Null, l).map_err(|_| ())?;
    let mut jobs = data["jobs"]
        .as_array()
        .ok_or(())?
        .iter()
        .filter_map(process)
        .collect::<Vec<_>>();
    jobs.sort_by_cached_key(|p| (std::cmp::Reverse(p.id.started.clone()), p.id.job.clone()));
    Ok(jobs)
}

fn stop(api: &Api, id: &Identity, l: Lang) -> Result<(), ()> {
    let path = format!(
        "threads/{}/jobs/{}",
        segment(&id.thread)?,
        segment(&id.job)?
    );
    let live = api.request("GET", &path, &V::Null, l).map_err(|_| ())?;
    if process(&live["job"]).as_ref().map(|p| &p.id) != Some(id) {
        return Err(());
    }
    let result = api
        .request("POST", &format!("{path}/kill"), &json!({}), l)
        .map_err(|_| ())?;
    let row = &result["job"];
    if row["thread_id"] == id.thread
        && row["job_id"] == id.job
        && matches!(
            val(row, "status"),
            "Killed" | "Completed" | "Failed" | "TimedOut"
        )
    {
        Ok(())
    } else {
        Err(())
    }
}

struct Update {
    jobs: Result<Vec<Process>, ()>,
    stopped: Option<bool>,
}
#[derive(Default)]
pub(super) struct Panel {
    items: Vec<Process>,
    pending: Option<Receiver<Update>>,
    confirm: Option<Identity>,
    last: Option<Instant>,
    failed: bool,
}
impl Panel {
    fn request(&mut self, api: Api, id: Option<Identity>, l: Lang, wake: cpui::Waker) {
        if self.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        thread::spawn(move || {
            let stopped = id.map(|key| stop(&api, &key, l).is_ok());
            let jobs = list(&api, l);
            let _ = tx.send(Update { jobs, stopped });
            wake.wake();
        });
    }
    fn poll(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let Some(rx) = &self.pending else { return };
        let update = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Update {
                jobs: Err(()),
                stopped: None,
            },
        };
        self.pending = None;
        self.last = Some(Instant::now());
        self.failed = update.jobs.is_err();
        self.items = update.jobs.unwrap_or_default();
        if !self
            .items
            .iter()
            .any(|p| Some(&p.id) == self.confirm.as_ref())
        {
            self.confirm = None;
        }
        if let Some(ok) = update.stopped {
            ui.toast(l.t(if ok {
                "jobs_stopped"
            } else {
                "jobs_stop_failed"
            }));
        }
    }
}

impl Deck {
    pub(crate) fn jobs_button(&mut self, ui: &mut Ui<'_>) {
        let l = self.data.lang;
        let t = ui.theme();
        self.center.jobs.poll(ui, l);
        let trigger = ui
            .button(l.t("jobs_title"))
            .icon(I::Server)
            .icon_only()
            .ghost()
            .tooltip(l.t("jobs_title"))
            .response();
        let mut select = None;
        let open = ui
            .popover(&trigger)
            .side(Side::Bottom)
            .align(Align::End)
            .w(408)
            .children(|ui| {
                let api = self.chat_api();
                let status = self.runtime_status().0;
                let connected = api.is_some();
                #[cfg(test)]
                let connected = connected || self.center.fixture;
                for (i, chat) in self
                    .data
                    .chats
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !c.agent.native() && c.live.run.is_some())
                {
                    let Some(run) = chat.live.run.as_ref() else {
                        continue;
                    };
                    ui.row().w_fill().gap(6).children(|ui| {
                        ui.text(format!(
                            "{}  #{}",
                            chat.agent.name(),
                            run.pid.unwrap_or_default()
                        ))
                        .font_medium()
                        .text_size(12);
                        if ui
                            .button(crate::short(&chat.title, 15))
                            .ghost()
                            .small()
                            .tooltip(chat.cwd.display().to_string())
                            .clicked()
                        {
                            select = Some(i);
                            ui.close_popover();
                        }
                        ui.spacer();
                        if self.agents.stop_confirm == Some(chat.live.id) {
                            if ui.button(l.t("jobs_stop")).small().danger().clicked() {
                                run.job.cancel();
                                self.agents.stop_confirm = None
                            }
                            if ui.button(l.t("cancel")).small().ghost().clicked() {
                                self.agents.stop_confirm = None
                            }
                        } else if ui
                            .button(l.t("jobs_stop"))
                            .small()
                            .icon(I::Stop)
                            .ghost()
                            .disabled(run.job.stopping())
                            .clicked()
                        {
                            self.agents.stop_confirm = Some(chat.live.id)
                        }
                    });
                }
                let panel = &mut self.center.jobs;
                let mut refresh = panel
                    .last
                    .is_none_or(|time| time.elapsed() >= Duration::from_secs(4));
                let mut kill = None;
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.icon(I::Server).size(18).text_color(t.ring);
                    ui.text(l.t("jobs_title")).font_semibold().text_size(15);
                    if connected && !panel.failed && panel.last.is_some() {
                        ui.text(panel.items.len()).muted().text_size(12);
                    }
                    ui.spacer();
                    if panel.pending.is_some() {
                        ui.spinner().size(14);
                    } else if connected && icon(ui, I::Refresh, l.t("refresh")) {
                        refresh = true;
                    }
                });
                line(ui);
                if !connected {
                    ui.text(l.t(status)).muted();
                    if status != "runtime_connecting"
                        && ui.button(l.t("runtime_start")).small().clicked()
                    {
                        self.start_runtime(ui.waker());
                    }
                    return;
                }
                if panel.items.is_empty() {
                    let message = if panel.failed {
                        "jobs_unavailable"
                    } else if panel.last.is_none() {
                        "jobs_wait"
                    } else {
                        "jobs_empty"
                    };
                    ui.column().w_fill().py(20).items_center().children(|ui| {
                        ui.text(l.t(message)).muted().text_size(13);
                    });
                } else {
                    let height = panel.items.len().min(3) as f32 * 94.;
                    ui.scroll().w_fill().h(height).gap(6).children(|ui| {
                        for p in &panel.items {
                            let found = self.data.chats.iter().enumerate().find(|(_, c)| {
                                c.session
                                    .as_ref()
                                    .is_some_and(|id| id == &p.id.thread || id == &p.session)
                            });
                            let title = found
                                .map(|(_, c)| c.title.clone())
                                .unwrap_or_else(|| name(&p.cwd));
                            let confirming = panel.confirm.as_ref() == Some(&p.id);
                            ui.key((&p.id.thread, &p.id.job), |ui| {
                                ui.column()
                                    .w_fill()
                                    .h(88)
                                    .p(9)
                                    .gap(5)
                                    .rounded(10)
                                    .bg(crate::chrome::panel_fill(t))
                                    .children(|ui| {
                                        ui.row().w_fill().gap(7).children(|ui| {
                                            ui.row().size(7, 7).rounded(4).bg(t.success);
                                            ui.text(if p.name.is_empty() {
                                                l.t("jobs_service")
                                            } else {
                                                &p.name
                                            })
                                            .w_fill()
                                            .truncate()
                                            .font_semibold()
                                            .text_size(13);
                                            ui.text(l.t("jobs_running"))
                                                .text_size(11)
                                                .text_color(t.success);
                                            ui.text(crate::activity::duration_label(
                                                Some(p.elapsed),
                                                l,
                                            ))
                                            .muted()
                                            .text_size(11);
                                        });
                                        ui.text(&title).w_fill().truncate().muted().text_size(12);
                                        ui.row().w_fill().gap(4).children(|ui| {
                                            if confirming {
                                                ui.text(l.t("jobs_confirm")).w_fill().text_size(12);
                                                if ui
                                                    .button(l.t("cancel"))
                                                    .ghost()
                                                    .small()
                                                    .clicked()
                                                {
                                                    panel.confirm = None;
                                                }
                                                if ui
                                                    .button(l.t("jobs_stop"))
                                                    .small()
                                                    .danger()
                                                    .disabled(panel.pending.is_some())
                                                    .clicked()
                                                {
                                                    kill = panel.confirm.take();
                                                    refresh = true;
                                                }
                                            } else {
                                                if let Some((port, tls)) = p.port {
                                                    let scheme = if tls { "https" } else { "http" };
                                                    let url =
                                                        format!("{scheme}://127.0.0.1:{port}/");
                                                    if ui
                                                        .button(format!(
                                                            "{} {port}",
                                                            l.t("jobs_port")
                                                        ))
                                                        .icon(I::ExternalLink)
                                                        .small()
                                                        .ghost()
                                                        .tooltip(format!(
                                                            "{}\n{url}",
                                                            l.t("jobs_browser")
                                                        ))
                                                        .clicked()
                                                        && open::that_detached(&url).is_err()
                                                    {
                                                        ui.toast(l.t("jobs_open_error"));
                                                    }
                                                    if icon(ui, I::Copy, l.t("copy")) {
                                                        ui.copy_text(url);
                                                        ui.toast(l.t("copied"));
                                                    }
                                                }
                                                ui.spacer();
                                                if let Some((i, _)) = found
                                                    && icon(ui, I::MessageCircle, l.t("jobs_chat"))
                                                {
                                                    select = Some(i);
                                                    ui.close_popover();
                                                }
                                                if ui
                                                    .button(l.t("jobs_stop"))
                                                    .icon(I::Stop)
                                                    .ghost()
                                                    .small()
                                                    .disabled(panel.pending.is_some())
                                                    .clicked()
                                                {
                                                    panel.confirm = Some(p.id.clone());
                                                }
                                            }
                                        });
                                    });
                            });
                        }
                    });
                }
                ui.text(l.t("jobs_scope")).w_fill().text_size(11).muted();
                if refresh && let Some(api) = api {
                    panel.request(api, kill, l, ui.waker());
                }
                ui.request_repaint_after(Duration::from_secs(4));
            });
        if open.is_none() {
            self.agents.stop_confirm = None;
            self.center.jobs.confirm = None;
            self.center.jobs.last = None;
        }
        if let Some(index) = select {
            if self.selected != Some(index) {
                self.switch(Some(index));
            }
            self.hub.page = "";
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{click_control, preview};
    use cpui::{Context, Offscreen};

    fn sample() -> V {
        json!({"owner":"agent","thread_id":"thr_demo","job_id":"job-a","status":"Running",
        "background":true,"stale":false,"command":"python -m http.server 8080 --bind 127.0.0.1",
        "cwd":"Demo","elapsed_ms":162125,"started_at":"2026-12-20T00:00:00Z"})
    }

    impl Deck {
        pub(crate) fn preview_background_jobs(&mut self) {
            self.center.fixture = true;
            self.data.chats[1].session = Some("thr_demo".into());
            self.data.chats[2].session = Some("thr_dev".into());
            let mut dev = sample();
            dev["thread_id"] = json!("thr_dev");
            dev["job_id"] = json!("job-b");
            dev["command"] = json!("npm run dev -- --port 5173");
            dev["elapsed_ms"] = json!(27000);
            self.center.jobs.items = vec![process(&sample()).unwrap(), process(&dev).unwrap()];
        }
    }

    #[test]
    fn only_live_agent_jobs_and_local_endpoints() {
        let mut row = sample();
        assert_eq!(process(&row).unwrap().port, Some((8080, false)));
        for (key, value) in [
            ("owner", json!("client")),
            ("stale", json!(true)),
            ("status", json!("Killed")),
            ("background", json!(false)),
            ("job_id", json!("../other")),
            ("thread_id", json!("..")),
        ] {
            let mut other = row.clone();
            other[key] = value;
            assert!(process(&other).is_none());
        }
        row["command"] = json!("npm run dev -- --port 5173 --token SECRET");
        row["stdout_tail"] = json!("https://example.org:9999/test?token=other");
        assert_eq!(process(&row).unwrap().name, "npm");
        assert_eq!(endpoint(&row), Some((5173, false)));
        row["stdout_tail"] = json!("Local: https://localhost:5174/private");
        assert_eq!(endpoint(&row), Some((5174, true)));
        row["command"] = json!("demo --port 99999");
        row["stdout_tail"] = json!("http://127.0.0.1:4321@somewhere.example");
        assert_eq!(endpoint(&row), None);
    }
    #[test]
    fn panel_actions_require_confirmation() {
        let mut app = Deck::new();
        app.version = "0.10.5".into();
        app.data.dark = true;
        app.data.lang = Lang::Zh;
        app.center.fixture = true;
        app.data.chats.push(
            serde_json::from_value(
                json!({"session":"thr_demo","title":"预览本地页面","cwd":"Demo","turns":[]}),
            )
            .unwrap(),
        );
        let mut node = sample();
        node["job_id"] = json!("job-b");
        node["command"] = json!("npm run dev -- --port 5173");
        node["elapsed_ms"] = json!(27000);
        app.center.jobs.items = vec![process(&sample()).unwrap(), process(&node).unwrap()];
        let mut theme = chrome::chosen(&app.data, true).skin();
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(940., 690., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_title");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "jobs");
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_stop");
        assert!(app.center.jobs.confirm.is_some());
        assert!(app.center.jobs.pending.is_none());
        preview(&canvas, "jobconfirm");
        click_control(&mut ctx, &mut canvas, &mut app, "cancel");
        assert!(app.center.jobs.confirm.is_none());
        click_control(&mut ctx, &mut canvas, &mut app, "jobs_chat");
        assert_eq!(app.selected, Some(0));
    }

    #[test]
    #[ignore = "requires scripts/test-questions.py --jobs and an isolated server"]
    fn native_job() {
        let root = PathBuf::from(std::env::var_os("PILOTDECK_WORK").unwrap());
        assert!(root.join("isolated-questions").is_file());
        assert_eq!(crate::history::home().unwrap(), root.join("state"));
        assert!(
            std::env::var("PILOTDECK_STUB")
                .unwrap()
                .starts_with("http://127.0.0.1:")
        );
        let port: u16 = std::env::var("PILOTDECK_JOB_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let mut app = Deck::new();
        app.data.exe = std::env::var_os("PILOTDECK_CLI").unwrap().into();
        app.file = Some(root.join("pilot"));
        app.data.cwd = root.join("project");
        app.routes.active = "deepseek".into();
        app.mode_override = Some(Mode::Yolo);
        let wake = cpui::Waker::new(|| {});
        for _ in 0..400 {
            app.manage_tick(wake.clone());
            if app.chat_api().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let api = app.chat_api().unwrap();
        app.draft = "job-fixture".into();
        app.send();
        for _ in 0..800 {
            app.poll();
            if !app.any_running() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let turn = &app.data.chats[0].turns[0];
        assert_eq!(turn.answer, "started", "{} {:?}", turn.error, turn.tools);
        let jobs = list(&api, Lang::En).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].port, Some((port, false)));
        assert_eq!(app.data.chats[0].session.as_ref(), Some(&jobs[0].id.thread));
        let listening =
            || std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_ok();
        for _ in 0..20 {
            if listening() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert!(listening());
        assert!(!api.scheduler_idle());
        let mut mismatched = jobs[0].id.clone();
        mismatched.started.push('X');
        assert!(stop(&api, &mismatched, Lang::En).is_err());
        assert!(listening());
        stop(&api, &jobs[0].id, Lang::En).unwrap();
        assert!(list(&api, Lang::En).unwrap().is_empty());
        assert!(!listening());
    }
}
