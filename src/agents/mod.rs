//! Desktop/backend boundary. Only CodeWhale owns the shared scheduler.
mod acp;
pub(crate) mod builtin_acp;
pub(crate) mod children;
pub(crate) mod credentials;
mod features;
mod muse;
mod native;
pub(crate) use acp::Capabilities;
pub(crate) mod bridge;
mod claude;
mod codex;
mod controls;
pub(crate) mod history;
pub(crate) mod jcode;
mod limits;
mod origin;
pub(crate) mod pi;
mod picker;
pub(crate) use origin::{Pending, ProviderBinding};
mod maintenance;
mod releases;
mod routine;
pub(crate) use routine::ScheduleDraft;
#[cfg(test)]
mod tests;
mod transport;
mod ui;

use crate::{
    Deck, Lang,
    engine::{Event, Mode, Request},
    questions::Reply,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    sync::{
        atomic::AtomicBool,
        mpsc::{Receiver, Sender},
    },
};
use transport::{Channel, Protocol};

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    #[default]
    CodeWhale,
    Codex,
    Claude,
    Jcode,
    Antigravity,
    #[serde(rename = "opencode")]
    OpenCode,
    Pi,
    Muse,
    Acp,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub default: Agent,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) cli_updates: BTreeMap<Agent, maintenance::Policy>,
    pub import: std::collections::BTreeSet<Agent>,
    pub routines: Vec<routine::Routine>,
    pub profiles: BTreeMap<Agent, controls::Profile>,
    pub paths: BTreeMap<Agent, PathBuf>,
    pub models: BTreeMap<Agent, String>,
    pub session_models: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub session_origins: BTreeMap<String, ProviderBinding>,
    pub session_providers: BTreeMap<String, String>,
    pub disabled: std::collections::BTreeSet<Agent>,
    pub args: Vec<String>,
}

#[derive(Default)]
pub struct Manager {
    pub draft: Option<Agent>,
    cli_updates: maintenance::Service,
    pub draft_provider: String,
    pub(crate) pending_origin: Option<Pending>,
    pub(crate) show_origin: bool,
    destinations: origin::Destinations,
    picker: picker::Picker,
    pub panel: controls::Panel,
    pub scheduler: routine::Scheduler,
    pub stop_confirm: Option<u64>,
    detected: BTreeMap<Agent, PathBuf>,
    pub editors: BTreeMap<Agent, ui::Editor>,
    configs: BTreeMap<Agent, controls::Panel>,
}

impl Agent {
    pub const ALL: [Self; 9] = [
        Self::CodeWhale,
        Self::Codex,
        Self::Claude,
        Self::Jcode,
        Self::Antigravity,
        Self::OpenCode,
        Self::Pi,
        Self::Muse,
        Self::Acp,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::CodeWhale => "CodeWhale",
            Self::Codex => "Codex CLI",
            Self::Claude => "Claude Code",
            Self::Jcode => "Jcode",
            Self::Antigravity => "Antigravity CLI",
            Self::OpenCode => "OpenCode",
            Self::Pi => "Pi",
            Self::Muse => "Muse Code",
            Self::Acp => "ACP",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Self::CodeWhale => "CW",
            Self::Codex => "CX",
            Self::Claude => "CC",
            Self::Jcode => "J",
            Self::Antigravity => "AG",
            Self::OpenCode => "OC",
            Self::Pi => "PI",
            Self::Muse => "MU",
            Self::Acp => "ACP",
        }
    }
    pub(crate) fn builtin_acp(self) -> bool {
        matches!(self, Self::Antigravity | Self::OpenCode | Self::Muse)
    }
    pub(crate) fn managed_acp(self) -> bool {
        self == Self::Acp || self.builtin_acp()
    }
    pub fn native(self) -> bool {
        self == Self::CodeWhale
    }
    pub fn key(self, id: &str) -> String {
        if self.native() {
            id.to_owned()
        } else {
            format!("deckiyo:{}:{id}", self.short())
        }
    }
    // Pi permits the same user-supplied ID in different workspaces. Only the
    // raw ID crosses the CLI boundary. Every desktop index uses the scoped key.
    pub(crate) fn session_key(self, cwd: &Path, id: &str) -> String {
        if self == Self::Pi {
            use sha2::{Digest, Sha256};
            let scope = Sha256::digest(crate::history::identity(cwd).as_bytes());
            return self.key(&format!("{scope:x}:{id}"));
        }
        self.key(id)
    }
    pub(crate) fn raw_in<'a>(self, cwd: &Path, key: &'a str) -> Option<&'a str> {
        if self == Self::Pi {
            return key
                .strip_prefix(&self.session_key(cwd, ""))
                .filter(|id| pi::valid_id(id));
        }
        self.raw(key)
    }
    pub(crate) fn raw(self, key: &str) -> Option<&str> {
        if self.native() {
            return (!key.starts_with("deckiyo:")).then_some(key);
        }
        key.strip_prefix(&self.key("")).filter(|id| {
            !id.is_empty()
                && !id.starts_with('-')
                && id.len() <= 1024
                && !id.contains(char::is_control)
        })
    }
    pub fn discover(self) -> PathBuf {
        let program = match self {
            Self::CodeWhale => return crate::state::locate(),
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Jcode => "jcode",
            Self::Antigravity => "agy",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Muse => "muse",
            Self::Acp => return PathBuf::new(),
        };
        let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| p.is_absolute())
            .collect();
        if let Some(h) = env::home_dir() {
            dirs.extend([
                h.join(".local/bin"),
                h.join(".cargo/bin"),
                h.join(".jcode/bin"),
            ]);
            if self.builtin_acp() {
                dirs.push(h.join(format!(".{program}/bin")));
            }
        }
        if self == Self::Muse
            && let Some(dir) = env::var_os("MUSE_INSTALL_DIR")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        {
            dirs.insert(0, dir);
        }
        #[cfg(windows)]
        if let Some(local) = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            dirs.extend([
                local.join("jcode/bin"),
                local.join("Microsoft/WinGet/Links"),
            ]);
            if self == Self::Muse {
                dirs.push(local.join("Programs/muse"));
            }
            if self.builtin_acp() {
                dirs.push(local.join(program).join("bin"));
            }
        }
        #[cfg(unix)]
        dirs.extend(["/usr/local/bin".into(), "/opt/homebrew/bin".into()]);
        for dir in dirs {
            let bin = dir.join(format!("{program}{}", env::consts::EXE_SUFFIX));
            if bin.is_file() {
                return bin;
            }
            #[cfg(windows)]
            {
                let arch = if cfg!(target_arch = "aarch64") {
                    "arm64"
                } else {
                    "x64"
                };
                let target = if arch == "arm64" { "aarch64" } else { "x86_64" };
                if matches!(self, Self::Pi | Self::Muse) {
                    let shim = dir.join(format!("{program}.cmd"));
                    if self.valid_path(&shim) {
                        return shim;
                    }
                }
                let modules = dir.join("node_modules");
                if self == Self::OpenCode {
                    for file in [modules.join("@opencode/cli/bin/opencode.exe"),
                        modules.join("opencode-ai/bin/opencode.exe"),
                        modules.join("opencode-ai/node_modules").join(format!("opencode-windows-{arch}/bin/opencode.exe")),
                        modules.join(format!("opencode-windows-{arch}/bin/opencode.exe")),
                        modules.join("opencode-ai/node_modules/opencode-windows-x64-baseline/bin/opencode.exe")]{
                        if file.is_file(){return file}
                    }
                }
                if self == Self::Claude {
                    for candidate in [modules.join("@anthropic-ai/claude-code/bin/claude.exe"),modules.join(format!("@anthropic-ai/claude-code/node_modules/@anthropic-ai/claude-code-win32-{arch}/claude.exe"))]{
                        if candidate.is_file(){return candidate}
                    }
                }
                if self == Self::Codex {
                    for root in [
                        modules.join("@openai/codex/node_modules"),
                        modules.clone(),
                        modules.join("@openai/codex"),
                    ] {
                        for sub in ["bin", "codex"] {
                            let suffix = format!("vendor/{target}-pc-windows-msvc/{sub}/codex.exe");
                            let file = root
                                .join(format!("@openai/codex-win32-{arch}"))
                                .join(&suffix);
                            if file.is_file() {
                                return file;
                            }
                            let file = root.join(suffix);
                            if file.is_file() {
                                return file;
                            }
                        }
                    }
                }
            }
        }
        PathBuf::new()
    }
}
impl Manager {
    pub fn detect(&mut self) {
        self.detected = Agent::ALL
            .into_iter()
            .filter(|a| !a.native())
            .map(|a| (a, a.discover()))
            .collect();
    }
}
impl Deck {
    pub fn agent(&self) -> Agent {
        if let Some(i) = self.selected {
            return self.data.chats[i].agent;
        }
        let picked = self.agents.draft.unwrap_or(self.data.agents.default);
        if self.workspaces.temporary(&self.data.cwd) && !picked.features().temporary {
            Agent::CodeWhale
        } else {
            picked
        }
    }
    pub fn agent_path(&self, a: Agent) -> &Path {
        if a.native() {
            return &self.data.exe;
        }
        self.data
            .agents
            .paths
            .get(&a)
            .or_else(|| self.agents.detected.get(&a))
            .map_or(Path::new(""), PathBuf::as_path)
    }
    pub fn agent_model(&self) -> &str {
        if let Some(i) = self.selected
            && let Some(next) = &self.data.chats[i].live.next_model
        {
            return &next.model;
        }
        if !self.data.model.is_empty() {
            return &self.data.model;
        }
        if let Some(i) = self.selected
            && let Some(turn) = self.data.chats[i].turns.last()
        {
            return turn.resume_model.as_deref().unwrap_or(&turn.model);
        }
        self.agent_default_model()
    }
    fn agent_default_model(&self) -> &str {
        if let Some(profile) = self
            .data
            .agents
            .profiles
            .get(&self.agent())
            .and_then(controls::Profile::active)
            .filter(|p| !p.model.is_empty())
        {
            return &profile.model;
        }
        self.data
            .agents
            .models
            .get(&self.agent())
            .map_or("", String::as_str)
    }
    pub fn select_agent(&mut self, a: Agent) {
        if a == self.agent() {
            return;
        }
        if self.selected.is_some() {
            self.switch(None)
        }
        let previous = self.agent();
        self.agents.draft = Some(a);
        self.restore_backend_draft(previous);
        self.agents.draft_provider.clear();
        self.data.model.clear();
        self.effort = None;
        self.mode_override = None;
        self.notice.clear();
        self.focus = true;
    }
}
pub struct Launch {
    pub agent: Agent,
    pub acp_mode: Option<String>,
    pub images: Vec<PathBuf>,
    pub profile: controls::Profile,
    pub args: Vec<String>,
}
pub struct Context<'a> {
    pub capture: Option<&'a std::cell::RefCell<crate::rewind::files::Capture>>,
    pub req: &'a Request,
    pub launch: &'a Launch,
    pub tx: &'a Sender<Event>,
    pub stop: &'a AtomicBool,
    pub input: &'a Receiver<Reply>,
    pub wake: Option<&'a cpui::Waker>,
}
pub(crate) fn acp_prefix(exe: &Path, args: &[String]) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(exe.as_os_str().as_encoded_bytes());
    for arg in args {
        digest.update([0]);
        digest.update(arg.as_bytes())
    }
    format!("{}{:x}:", Agent::Acp.key(""), digest.finalize())
}
impl Context<'_> {
    fn lang(&self) -> Lang {
        self.req.lang
    }
    fn mode(&self) -> Mode {
        self.req.mode
    }
    fn prefix(&self) -> String {
        if self.launch.agent == Agent::Acp {
            acp_prefix(&self.req.exe, &self.launch.args)
        } else {
            self.launch.agent.session_key(&self.req.cwd, "")
        }
    }
    fn session(&self) -> Result<Option<&str>, String> {
        if self.req.temporary
            && matches!(
                self.launch.agent,
                Agent::Claude | Agent::Codex | Agent::Pi | Agent::Muse
            )
        {
            return Ok(None);
        }
        let Some(k) = self.req.session.as_deref() else {
            return Ok(None);
        };
        let raw = if self.launch.agent == Agent::Acp {
            k.strip_prefix(&self.prefix()).filter(|id| !id.is_empty())
        } else {
            self.launch.agent.raw_in(&self.req.cwd, k)
        };
        raw.map(Some)
            .ok_or_else(|| self.lang().t("agent_invalid_session").into())
    }
    fn emit(&self, event: Event) {
        if let (Some(capture), Event::Tool(tool)) = (self.capture, &event) {
            capture.borrow_mut().observe(tool);
        }
        let _ = self.tx.send(event);
        if let Some(w) = self.wake {
            w.wake()
        }
    }
}
pub fn run(cx: Context<'_>) -> Result<bool, String> {
    match cx.launch.agent {
        Agent::Pi => Channel::run(cx, pi::Pi::default()),
        Agent::Claude => Channel::run(cx, claude::Claude::default()),
        Agent::Codex => Channel::run(cx, codex::Codex::default()),
        Agent::Jcode | Agent::Antigravity | Agent::OpenCode | Agent::Muse | Agent::Acp => {
            Channel::run(cx, acp::Acp::default())
        }
        Agent::CodeWhale => unreachable!(),
    }
}
