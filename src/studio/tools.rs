use super::*;
use crate::manage::{runtime::Api, segment};
pub(super) enum Report {
    Files(Vec<PathBuf>),
    Review(review::Review),
    Pull(Box<review::pulls::Event>),
    Trees(Vec<team::Tree>),
    Created(PathBuf),
    Include(team::include::Plan),
    Metrics(Vec<Signal>),
    Balance(Vec<String>),
    Compacted(Vec<Signal>),
}
pub(super) struct Worker {
    pub cwd: PathBuf,
    pub mutating: bool,
    roots: Vec<PathBuf>,
    live: Option<u64>,
    agent: Agent,
    rx: Receiver<Result<Report, String>>,
}
fn overlaps(roots: &[PathBuf], path: &Path) -> bool {
    let related = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
    if roots.iter().any(|r| related(r, path)) {
        return true;
    }
    let resolve = |p: &Path| {
        PathBuf::from(history::identity(
            &p.canonicalize().unwrap_or_else(|_| p.to_owned()),
        ))
    };
    let path = resolve(path);
    roots.iter().any(|r| related(&resolve(r), &path))
}
impl Worker {
    pub(super) fn busy(&self, path: &Path) -> bool {
        self.mutating && overlaps(&self.roots, path)
    }
}
pub(super) fn plain_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        m.is_dir() && !m.is_symlink()
    })
}
fn scan(root: &Path) -> Vec<PathBuf> {
    let mut todo = vec![PathBuf::new()];
    let mut out = vec![];
    let start = Instant::now();
    while let Some(dir) = todo.pop() {
        let Ok(iter) = fs::read_dir(root.join(&dir)) else {
            continue;
        };
        for ent in iter.flatten() {
            if out.len() >= 25000 || start.elapsed() > Duration::from_secs(3) {
                break;
            }
            let name = ent.file_name();
            let Some(s) = name.to_str() else { continue };
            if s.starts_with('.')
                || s.contains(['"', '\r', '\n'])
                || matches!(
                    s,
                    "node_modules" | "target" | "dist" | "vendor" | "build" | "__pycache__"
                )
            {
                continue;
            }
            let rel = dir.join(s);
            if plain_dir(&ent.path()) {
                if rel.components().count() < 30 {
                    todo.push(rel.clone());
                }
            } else if !ent.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            out.push(rel);
        }
        if out.len() >= 25000 || start.elapsed() > Duration::from_secs(3) {
            break;
        }
    }
    out.sort();
    out
}
impl Deck {
    pub(super) fn background(
        &mut self,
        mutating: bool,
        work: impl FnOnce(PathBuf, Lang) -> Result<Report, String> + Send + 'static,
    ) {
        self.background_in(mutating, vec![], work);
    }
    pub(super) fn background_in(
        &mut self,
        mutating: bool,
        mut roots: Vec<PathBuf>,
        work: impl FnOnce(PathBuf, Lang) -> Result<Report, String> + Send + 'static,
    ) {
        if self.studio.worker.is_some() {
            return;
        }
        let cwd = self.data.cwd.clone();
        if mutating && !roots.contains(&cwd) {
            roots.push(cwd.clone());
        }
        if mutating
            && (self.rewind.applying()
                || self
                    .data
                    .chats
                    .iter()
                    .any(|c| c.live.run.is_some() && overlaps(&roots, &c.cwd)))
        {
            self.studio.note = self.data.lang.t("rewind_files_busy").into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.studio.worker = Some(Worker {
            live: self.current().map(|c| c.live.id),
            agent: self.agent(),
            cwd: cwd.clone(),
            mutating,
            roots,
            rx,
        });
        let wake = self.desktop.waker.clone();
        self.studio.note.clear();
        let lang = self.data.lang;
        thread::spawn(move || {
            let _ = tx.send(work(cwd, lang));
            if let Some(w) = wake {
                w.wake();
            }
        });
    }
    pub(super) fn scan_files(&mut self) {
        self.studio.paths.clear();
        self.background(false, |cwd, _| Ok(Report::Files(scan(&cwd))));
    }
    pub(super) fn poll_desk_worker(&mut self) {
        let Some(job) = &self.studio.worker else {
            return;
        };
        let l = self.data.lang;
        let result = match job.rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(l.t("interrupted").into()),
        };
        let job = self.studio.worker.take().unwrap();
        let matches = job.cwd == self.data.cwd && self.agent() == job.agent;
        match result {
            Ok(Report::Files(paths)) if matches => self.studio.paths = paths,
            Ok(Report::Review(v)) if matches && job.live == self.current().map(|c| c.live.id) => {
                self.studio.reviews = v
            }
            Ok(Report::Pull(event)) => self.accept_pull_event(*event),
            Ok(Report::Trees(v)) if matches => self.studio.team.trees = v,
            Ok(Report::Include(v)) if matches => self.studio.team.include = Some(v),
            Ok(Report::Created(p)) => {
                self.studio.note = format!("{}  {}", l.t("desk_created"), p.display());
                if matches {
                    self.list_trees();
                }
                self.notice = format!("{}  {}", l.t("desk_created"), p.display());
            }
            Ok(Report::Balance(v)) => self.studio.settings.balance = v,
            Ok(report @ (Report::Metrics(_) | Report::Compacted(_))) => {
                let compact = matches!(report, Report::Compacted(_));
                let (Report::Metrics(signals) | Report::Compacted(signals)) = report else {
                    unreachable!()
                };
                if let Some(c) = self
                    .data
                    .chats
                    .iter_mut()
                    .find(|c| Some(c.live.id) == job.live)
                    && let Some(t) = c.turns.last_mut()
                {
                    if compact {
                        if t.trace.compactions.is_empty() && t.trace.previous.is_some() {
                            t.trace.compactions.push((t.trace.previous, t.trace.used));
                        }
                        t.trace.previous = t.trace.used;
                        t.trace.used = None;
                    }
                    for s in signals {
                        c.live.flow.apply(t, s, l, &mut self.notice);
                    }
                    if compact {
                        t.trace.compactions.push((t.trace.previous, t.trace.used));
                        self.notice = l.t("desk_compacted").into();
                        self.studio.note = self.notice.clone();
                        self.save();
                    }
                }
            }
            Err(e) => {
                self.studio.note = e.clone();
                self.notice = e;
            }
            _ => {}
        }
    }
    pub(super) fn measure(&mut self, compact: bool) {
        let Some(i) = self.selected else { return };
        let c = &self.data.chats[i];
        let Some(id) = c.session.clone() else { return };
        if self.workspaces.temporary(&c.cwd) || c.live.run.is_some() {
            return;
        }
        let agent = c.agent;
        if agent.native() {
            let Some(api) = self.chat_api() else { return };
            self.background(compact, move |cwd, l| whale(api, &id, &cwd, l, compact));
        } else if matches!(agent, Agent::Codex | Agent::Pi | Agent::Muse) && compact {
            if self.provider_switch(i, self.agent_model())
                || !self.chat_origin_matches(i, &self.current_provider_binding(agent))
            {
                self.studio.note = self.data.lang.t("origin_changed").into();
                return;
            }
            let mut launch = self.agent_launch(agent, vec![]);
            launch.profile.compact = true;
            let exe = self.agent_path(agent).to_owned();
            let model = self.agent_model().to_owned();
            self.background(true, move |cwd, lang| {
                use crate::engine::{Event, Request};
                let req = Request {
                    temporary: false,
                    extra_dirs: vec![],
                    lang,
                    exe,
                    cwd,
                    model,
                    mode: Mode::Read,
                    effort: None,
                    session: Some(id),
                    provider: String::new(),
                    prompt: String::new(),
                };
                let (tx, rx) = mpsc::channel();
                let (_answers, input) = mpsc::channel();
                let stop = std::sync::atomic::AtomicBool::new(false);
                crate::agents::run(crate::agents::Context {
                    req: &req,
                    launch: &launch,
                    tx: &tx,
                    stop: &stop,
                    input: &input,
                    wake: None,
                    capture: None,
                })?;
                Ok(Report::Compacted(
                    rx.try_iter()
                        .filter_map(|e| match e {
                            Event::Signal(s) if matches!(*s, Signal::Window(..)) => Some(*s),
                            _ => None,
                        })
                        .collect(),
                ))
            });
        }
    }
}
fn whale(api: Api, id: &str, cwd: &Path, l: Lang, compact: bool) -> Result<Report, String> {
    let bad = || l.t("desk_unconfirmed").to_owned();
    let sid = segment(id).map_err(|_| bad())?;
    let resume = api.request(
        "POST",
        &format!("sessions/{sid}/resume-thread"),
        &json!({"mode":"agent"}),
        l,
    )?;
    if resume["session_id"] != id {
        return Err(bad());
    }
    let raw = resume["thread_id"].as_str().ok_or_else(bad)?;
    let key = segment(raw).map_err(|_| bad())?;
    let path = format!("threads/{key}");
    let info = api.request("GET", &path, &V::Null, l)?;
    if info["thread"]["session_id"] != id
        || !info["thread"]["workspace"]
            .as_str()
            .is_some_and(|s| history::identity(Path::new(s)) == history::identity(cwd))
    {
        return Err(bad());
    }
    if compact {
        let start = api.request("POST", &format!("{path}/compact"), &json!({}), l)?;
        let turn = start["turn"]["id"].as_str().ok_or_else(bad)?;
        let clock = Instant::now();
        loop {
            thread::sleep(Duration::from_millis(400));
            let detail = api.request("GET", &path, &V::Null, l)?;
            let record = detail["turns"]
                .as_array()
                .and_then(|r| r.iter().find(|v| v["id"] == turn))
                .ok_or_else(bad)?;
            match record["status"].as_str() {
                Some("completed") => break,
                Some("failed" | "interrupted" | "canceled" | "cancelled") => return Err(bad()),
                _ if clock.elapsed() > Duration::from_secs(180) => return Err(bad()),
                _ => {}
            }
        }
        let saved = api.request("PUT", "sessions", &json!({"thread_id":raw}), l)?;
        if saved["session_id"] != id {
            return Err(bad());
        }
    }
    let mut data = vec![];
    if let Ok(info) = api.request("GET", &format!("{path}/context"), &V::Null, l) {
        data.push(Signal::window(&info));
    }
    if let Ok(info) = api.request("GET", "apps/mcp/servers", &V::Null, l)
        && let Some(servers) = info["servers"].as_array()
    {
        data.push(Signal::servers(servers));
    }
    if compact {
        Ok(Report::Compacted(data))
    } else if data.is_empty() {
        Err(bad())
    } else {
        Ok(Report::Metrics(data))
    }
}
