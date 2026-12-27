use crate::activity::{Activity, Status, Tool, pretty};
mod interactive;
use crate::effort::Effort;
use crate::i18n::Lang;
use crate::{
    manage::runtime::{Api, Connection},
    questions::{Form, Reply},
};
pub(crate) use interactive::completed_image;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Read,
    Edit,
    Chat,
    Yolo,
}

impl Mode {
    pub fn label(self, l: Lang) -> &'static str {
        match self {
            Self::Read => l.t("mode_read"),
            Self::Edit => l.t("mode_edit"),
            Self::Chat => l.t("mode_chat"),
            Self::Yolo => l.t("mode_yolo"),
        }
    }
    pub fn hint(self, l: Lang) -> &'static str {
        match self {
            Self::Read => l.t("read_hint"),
            Self::Edit => l.t("edit_hint"),
            Self::Chat => l.t("chat_hint"),
            Self::Yolo => l.t("yolo_hint"),
        }
    }
}
pub struct Request {
    pub temporary: bool,
    pub extra_dirs: Vec<PathBuf>,
    pub lang: Lang,
    pub exe: PathBuf,
    pub cwd: PathBuf,
    pub model: String,
    pub mode: Mode,
    pub effort: Option<Effort>,
    pub session: Option<String>,
    pub provider: String,
    pub prompt: String,
}

pub(crate) fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.env("NO_COLOR", "1").env("CODEWHALE_TELEMETRY", "0");
    cmd
}
// CodeWhale may apply a previously staged update during ordinary commands,
// including app-server and stream-json. Keep that out of managed processes
// without changing the CLI configuration or the parent environment.
pub(crate) fn codewhale_command(exe: &Path) -> Command {
    let mut cmd = command(exe);
    cmd.env("CODEWHALE_UPDATE_MODE", "off");
    cmd
}

#[test]
fn managed_codewhale_disables_staged_updates_only_in_the_child() {
    let exe = Path::new("fixture");
    let mode = |cmd: &Command| {
        cmd.get_envs()
            .find(|(key, _)| *key == "CODEWHALE_UPDATE_MODE")
            .and_then(|(_, value)| value)
            .map(|s| s.to_owned())
    };
    assert!(mode(&command(exe)).is_none());
    for cmd in [codewhale_command(exe), generation_command(exe, None)] {
        assert_eq!(mode(&cmd).as_deref(), Some(std::ffi::OsStr::new("off")));
    }
}

// The engine reads the output ceiling from its own process environment.
// Leave discovery, configuration commands and the parent process untouched.
pub(crate) fn generation_command(exe: &Path, limit: Option<std::num::NonZeroU32>) -> Command {
    let mut cmd = codewhale_command(exe);
    if let Some(n) = limit {
        cmd.env("CODEWHALE_MAX_OUTPUT_TOKENS", n.to_string());
    }
    cmd
}
#[derive(Default)]
pub struct Probe {
    pub version: String,
    pub models: Vec<String>,
    pub effort: Option<Effort>,
}
pub fn probe(exe: &Path) -> Probe {
    let run = |args: &[&str]| {
        codewhale_command(exe)
            .arg("--no-project-config")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default()
    };
    let banner = run(&["--version"]);
    let mut words = banner.split_whitespace();
    if !words
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("codewhale"))
    {
        return Probe::default();
    }
    let version = words
        .next()
        .unwrap_or_default()
        .trim_start_matches('v')
        .to_string();
    let mut models = Vec::new();
    let default = run(&["config", "get", "model"]);
    if !default.is_empty() && default.split_whitespace().count() == 1 {
        models.push(default);
    }
    for line in run(&["models"]).lines() {
        if line.starts_with("  ") || line.starts_with("* ") {
            let id = line[2..].split_whitespace().next().unwrap_or_default();
            if !id.is_empty() && !models.iter().any(|m| m == id) {
                models.push(id.into());
            }
        }
    }
    let effort = Effort::parse(run(&["config", "get", "reasoning_effort"]).trim_matches('"'));
    Probe {
        version,
        models,
        effort,
    }
}
#[cfg(test)]
fn fixture_home() -> PathBuf {
    PathBuf::from(std::env::var_os("PILOTDECK_WORK").expect("isolated test root")).join("state")
}
impl Request {
    fn build(&self, limit: Option<std::num::NonZeroU32>) -> Command {
        let mut cmd = generation_command(&self.exe, limit);
        #[cfg(test)]
        if let Ok(stub) = std::env::var("PILOTDECK_STUB") {
            assert!(stub.starts_with("http://127.0.0.1:"));
            cmd.arg("--base-url")
                .arg(stub)
                .env("DEEPSEEK_API_KEY", "test-only")
                .env("CODEWHALE_HOME", fixture_home());
        }
        cmd.current_dir(&self.cwd)
            .arg("-C")
            .arg(&self.cwd)
            .arg("--no-project-config");
        if !self.provider.is_empty() {
            cmd.arg("--provider").arg(&self.provider);
        }
        if !self.model.is_empty() {
            cmd.arg("--model").arg(&self.model);
        }
        if self.mode == Mode::Yolo {
            cmd.arg("--full-access");
        }
        cmd.args([
            "exec",
            "--output-format",
            "stream-json",
            "--prompt-file",
            "-",
        ]);
        for dir in &self.extra_dirs {
            cmd.arg("--add-dir").arg(dir);
        }
        if let Some(effort) = self.effort {
            cmd.args(["--reasoning-effort", effort.flag()]);
        }
        match self.mode {
            Mode::Read => cmd.args([
                "--sandbox",
                "read-only",
                "--allowed-tools",
                "read,list_dir,file_search,grep_files,present",
            ]),
            Mode::Edit => cmd.args([
                "--auto",
                "--sandbox",
                "workspace-write",
                "--allowed-tools",
                "read,list_dir,file_search,grep_files,edit,write,present",
            ]),
            Mode::Yolo => cmd.args(["--auto", "--sandbox", "danger-full-access"]),
            Mode::Chat => cmd.args(["--sandbox", "read-only", "--no-tools"]),
        };
        if let Some(id) = &self.session {
            cmd.arg("--resume").arg(id);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Signal(Box<crate::studio::Signal>),
    Checkpoint(String),
    Applied(bool),
    Questions(Vec<Form>),
    AnswerFailed(String),
    Text(String),
    Tool(Tool),
    Thinking(String),
    Compacting(bool),
    Snapshot(Activity),
    Session(String),
    ActualModel(String),
    AcpOptions(Box<crate::agents::Capabilities>),
    Child(u32),
    ChildControl(crate::agents::children::Change),
    Interrupted(String, usize),
    Usage(u64, u64),
    Error(String),
    End(bool),
}
fn parse(l: Lang, s: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(s).ok()?;
    if matches!(
        v["visibility"].as_str(),
        Some("internal" | "hidden" | "private")
    ) || v["redacted"] == true
    {
        return None;
    }
    let string = |k: &str| v[k].as_str().map(str::to_owned);
    match v["type"].as_str()? {
        "content" => string("content").map(Event::Text),
        "session_capture" => string("saved_session_id")
            .filter(|s| !s.is_empty())
            .map(Event::Session),
        "thinking" | "reasoning" | "reasoning_content" => string("thinking")
            .or_else(|| string("content"))
            .or_else(|| string("text"))
            .filter(|s| !s.is_empty())
            .map(Event::Thinking),
        "tool_use" => Some(Event::Tool(Tool::start(
            string("id").unwrap_or_default(),
            string("name")?,
            v["input"].clone(),
        ))),
        "tool_result" => Some(Event::Tool(Tool {
            id: string("id")
                .or_else(|| string("tool_use_id"))
                .unwrap_or_default(),
            name: string("name").unwrap_or_default(),
            output: pretty(v["output"].clone()),
            ms: v["duration_ms"].as_u64(),
            status: if v["status"] == "success" {
                Status::Success
            } else if v["error_category"] == "permission_denied" || v["status"] == "denied" {
                Status::Denied
            } else {
                Status::Failed
            },
            ..Default::default()
        })),
        "metadata" => Some(Event::Usage(
            v["meta"]["input_tokens"].as_u64()?,
            v["meta"]["output_tokens"].as_u64()?,
        )),
        "error" => Some(Event::Error(
            string("message")
                .or_else(|| string("content"))
                .or_else(|| string("error"))
                .or_else(|| v["error"]["message"].as_str().map(str::to_owned))
                .unwrap_or_else(|| l.t("run_error").into()),
        )),
        _ => None,
    }
}
pub struct Job {
    pub rx: Receiver<Event>,
    stop: Arc<AtomicBool>,
    pub replies: Sender<Reply>,
}
impl Job {
    pub fn start(
        req: Request,
        launch: crate::agents::Launch,
        api: Option<Connection>,
        limit: Option<std::num::NonZeroU32>,
        wake: Option<cpui::Waker>,
        history_hint: Option<crate::agents::history::RecallHint>,
        profile_dir: Option<PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (replies, input) = mpsc::channel();
        thread::spawn(move || {
            // Generic ACP can grant edits independently of the desktop mode.
            let read_only =
                !launch.agent.managed_acp() && matches!(req.mode, Mode::Chat | Mode::Read);
            let mut snapshot = profile_dir
                .as_deref()
                .filter(|_| !req.temporary && !read_only)
                .and_then(|dir| crate::rewind::files::begin(dir, &req.cwd));
            let result = if !launch.agent.native() {
                let capture = snapshot.map(std::cell::RefCell::new);
                let checkpoint = history_hint.map(|h| h.checkpoint(&req, launch.agent));
                let result = crate::agents::run(crate::agents::Context {
                    capture: capture.as_ref(),
                    req: &req,
                    launch: &launch,
                    tx: &tx,
                    stop: &flag,
                    input: &input,
                    wake: wake.as_ref(),
                });
                if read_only && !req.temporary {
                    let _ = tx.send(Event::Checkpoint(crate::rewind::files::NONE.to_owned()));
                } else if let Some(id) = capture.and_then(|c| c.into_inner().finish()) {
                    let _ = tx.send(Event::Checkpoint(id));
                }
                if matches!(result, Ok(true))
                    && let Some((id, index)) =
                        crate::agents::history::interrupted(&req, &launch, checkpoint)
                {
                    let _ = tx.send(Event::Interrupted(id, index));
                }
                result
            } else {
                match api {
                    Some(connection) => loop {
                        if flag.load(Ordering::Acquire) {
                            break Ok(true);
                        }
                        match connection.get() {
                            Some(Some(api)) => {
                                let result = interactive::run(
                                    api,
                                    &req,
                                    &tx,
                                    &flag,
                                    &input,
                                    wake.as_ref(),
                                    snapshot.as_mut(),
                                );
                                finish_native_snapshot(snapshot.take(), &tx);
                                break result;
                            }
                            Some(None) => break Err(req.lang.t("runtime_start_error").into()),
                            None => thread::sleep(Duration::from_millis(40)),
                        }
                    },
                    None => run(req, tx.clone(), &flag, limit, snapshot),
                }
            };
            let stopped = result.unwrap_or_else(|e| {
                let _ = tx.send(Event::Error(e));
                false
            });
            let _ = tx.send(Event::End(stopped));
            if let Some(w) = wake {
                w.wake();
            }
        });
        Self { rx, stop, replies }
    }
    #[cfg(test)]
    pub fn simulated() -> (Self, Sender<Event>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        (
            Self {
                rx,
                stop: stop.clone(),
                replies: mpsc::channel().0,
            },
            tx,
            stop,
        )
    }
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

// A cancelled turn can leave a suspended extension host or a tool
// holding inherited pipes. Group only this invocation, never the GUI.
pub(crate) struct TurnProcess {
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
    pub(crate) child: std::process::Child,
}
impl TurnProcess {
    pub(crate) fn spawn(mut command: Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let child = command.spawn()?;
        #[cfg(windows)]
        let job = {
            use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW,
            };
            // SAFETY: the unnamed job is a new, non-inherited handle. Both
            // owned handles remain live until after assignment returns.
            unsafe {
                let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if raw.is_null() {
                    None
                } else {
                    let owned = OwnedHandle::from_raw_handle(raw);
                    (AssignProcessToJobObject(raw, child.as_raw_handle()) != 0).then_some(owned)
                }
            }
        };
        Ok(Self {
            child,
            #[cfg(windows)]
            job,
        })
    }
    // The long-lived scheduler must not survive a forced GUI replacement.
    #[cfg(windows)]
    pub(crate) fn kill_with_owner(&self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::{
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        };
        if let Some(job) = &self.job {
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: this owned job and its limits buffer outlive the call.
            // If unsupported the normal Server drop path still stops the child.
            unsafe {
                SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                );
            }
        }
    }
    pub(crate) fn interrupt(&mut self) -> std::io::Result<()> {
        #[cfg(windows)]
        if let Some(job) = &self.job {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            // SAFETY: a live handle to the private job created for this turn.
            if unsafe { TerminateJobObject(job.as_raw_handle(), 1) } != 0 {
                return Ok(());
            }
        }
        #[cfg(unix)]
        {
            let id = self.child.id() as libc::pid_t;
            // SAFETY: this child started its own group and has not been reaped.
            if id > 1 && unsafe { libc::killpg(id, libc::SIGKILL) } == 0 {
                return Ok(());
            }
        }
        self.child.kill()
    }
}

// Only an interrupted child counts as stopped. A late click during
// snapshot collection must not discard a successfully completed reply.
fn finish_native_snapshot(snapshot: Option<crate::rewind::files::Capture>, tx: &Sender<Event>) {
    if let Some(id) = snapshot
        .and_then(|c| c.finish())
        .filter(|id| id != crate::rewind::files::NONE)
    {
        let _ = tx.send(Event::Checkpoint(id));
    }
}
fn run(
    req: Request,
    tx: Sender<Event>,
    stop: &AtomicBool,
    limit: Option<std::num::NonZeroU32>,
    mut snapshot: Option<crate::rewind::files::Capture>,
) -> Result<bool, String> {
    if stop.load(Ordering::Acquire) {
        return Ok(true);
    }
    let l = req.lang;
    #[cfg(test)]
    let home = if std::env::var_os("PILOTDECK_STUB").is_some() {
        Some(fixture_home())
    } else {
        crate::history::home()
    };
    #[cfg(not(test))]
    let home = crate::history::home();
    let before = home
        .as_deref()
        .zip(req.session.as_deref())
        .map_or(0, |(h, id)| crate::history::snapshot_count(h, id));
    let start = crate::history::now();
    if stop.load(Ordering::Acquire) {
        return Ok(true);
    }
    let mut process =
        TurnProcess::spawn(req.build(limit)).map_err(|e| format!("{} {e}", l.t("launch_fail")))?;
    let child = &mut process.child;
    let mut stdin = child.stdin.take().unwrap();
    let out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let prompt = req.prompt.clone();
    let input = thread::spawn(move || stdin.write_all(req.prompt.as_bytes()));
    let details_tx = tx.clone();
    let reader = thread::spawn(move || {
        let mut saved = None;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(ev) = parse(l, &line) {
                if let Event::Session(id) = &ev {
                    saved = Some(id.clone());
                }
                if let Event::Tool(tool) = &ev
                    && let Some(c) = snapshot.as_mut()
                {
                    c.observe(tool);
                }
                if tx.send(ev).is_err() {
                    break;
                }
            }
        }
        (saved, snapshot)
    });
    let errors = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).trim().to_string()
    });
    let status = loop {
        match process.child.try_wait() {
            Ok(None) if stop.load(Ordering::Acquire) => {
                if process.interrupt().is_ok() {
                    let _ = process.child.wait();
                    if let Some(home) = home.as_deref()
                        && let Some((id, index)) = crate::history::interrupted(
                            home,
                            &req.cwd,
                            req.session.as_deref(),
                            before,
                            start,
                            &prompt,
                        )
                    {
                        let _ = details_tx.send(Event::Interrupted(id, index));
                    }
                    return Ok(true);
                }
                thread::sleep(Duration::from_millis(50));
            }
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = process.interrupt();
                let _ = process.child.wait();
                return Err(e.to_string());
            }
        }
    };
    if let Ok((saved, snapshot)) = reader.join() {
        if let (Some(id), Some(home)) = (saved, home)
            && let Some(details) = crate::history::latest(&home, &id, &prompt)
        {
            let _ = details_tx.send(Event::Snapshot(details));
        }
        finish_native_snapshot(snapshot, &details_tx);
    }
    let error = errors.join().unwrap_or_default();
    if !status.success() {
        let detail = error
            .lines()
            .filter(|s| !s.starts_with("warning:"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(if detail.is_empty() {
            format!("{} {status}", l.t("exit"))
        } else {
            detail.chars().take(1300).collect()
        });
    }
    input
        .join()
        .map_err(|_| l.t("interrupted"))?
        .map_err(|e| e.to_string())?;
    Ok(false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stream_contract() {
        assert_eq!(
            parse(Lang::Zh, r#"{"type":"content","content":"你好"}"#),
            Some(Event::Text("你好".into()))
        );
        assert_eq!(
            parse(
                Lang::Zh,
                r#"{"type":"session_capture","content":"redacted","saved_session_id":"thread-1"}"#
            ),
            Some(Event::Session("thread-1".into()))
        );
        assert_eq!(
            parse(
                Lang::Zh,
                r#"{"type":"tool_use","name":"read","input":{"path":"code"}}"#
            ),
            Some(Event::Tool(Tool {
                name: "read".into(),
                input: pretty(serde_json::json!({"path":"code"})),
                target: "code".into(),
                ..Default::default()
            }))
        );
        assert_eq!(
            parse(
                Lang::Zh,
                r#"{"type":"metadata","meta":{"input_tokens":40,"output_tokens":5}}"#
            ),
            Some(Event::Usage(40, 5))
        );
        assert_eq!(parse(Lang::Zh, "unknown"), None);
        for event in [
            r#"{"type":"thinking","thinking":"private","visibility":"hidden"}"#,
            r#"{"type":"tool_result","redacted":true,"output":"private"}"#,
            r#"{"type":"content","visibility":"internal","content":"private"}"#,
        ] {
            assert_eq!(parse(Lang::Zh, event), None);
        }
    }
    #[test]
    fn permissions_and_prompt() {
        let r = Request {
            temporary: false,
            extra_dirs: vec![],
            lang: Lang::En,
            exe: "codewhale.exe".into(),
            cwd: ".".into(),
            model: String::new(),
            mode: Mode::Read,
            effort: None,
            session: Some("abc".into()),
            provider: String::new(),
            prompt: "--auto".into(),
        };
        let cmd = r.build(None);
        let args = cmd
            .get_args()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>();
        assert!(args.iter().any(|a| a == "read-only"));
        assert!(!args.iter().any(|a| a == "--reasoning-effort"));
        assert!(args.iter().any(|a| a == "abc"));
        assert!(
            !args
                .iter()
                .any(|a| a.contains("write") || a.contains("auto"))
        );
        let mut r = r;
        for e in Effort::ALL {
            assert_eq!(Effort::parse(e.flag()), Some(e));
            r.effort = Some(e);
            let cmd = r.build(None);
            let args = cmd
                .get_args()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert!(
                args.windows(2)
                    .any(|a| a[0] == "--reasoning-effort" && a[1] == e.flag())
            );
            assert!(args.iter().any(|a| a == "--resume"));
        }
    }
}

#[test]
fn full_access_is_explicit() {
    for mode in [Mode::Read, Mode::Edit, Mode::Chat, Mode::Yolo] {
        let req = Request {
            temporary: false,
            extra_dirs: vec![],
            lang: Lang::En,
            exe: "codewhale".into(),
            cwd: ".".into(),
            provider: String::new(),
            model: String::new(),
            mode,
            effort: None,
            session: None,
            prompt: "test".to_owned(),
        };
        let cmd = req.build(std::num::NonZeroU32::new(131072));
        assert!(
            cmd.get_envs()
                .any(|(k, v)| k == "CODEWHALE_MAX_OUTPUT_TOKENS"
                    && v == Some(std::ffi::OsStr::new("131072")))
        );
        assert!(
            !req.build(None)
                .get_envs()
                .any(|(k, _)| k == "CODEWHALE_MAX_OUTPUT_TOKENS")
        );
        let args = cmd
            .get_args()
            .map(|v| v.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        for flag in ["--full-access", "danger-full-access"] {
            assert_eq!(args.iter().any(|s| s == flag), mode == Mode::Yolo);
        }
        if mode == Mode::Yolo {
            assert!(
                !args
                    .iter()
                    .any(|s| s == "--allowed-tools" || s == "--no-tools")
            );
        }
    }
}
