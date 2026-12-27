//! Guard the destination of existing conversations and unattended requests.
use super::*;
use sha2::{Digest, Sha256};

// Only these fields identify a destination. Never persist tokens, full native
// configuration files, or a hash of credentials in Deckiyo preferences.
fn routing_fields(agent: Agent, route: &str, text: &str) -> Option<Vec<String>> {
    if agent.builtin_acp() || agent == Agent::Pi {
        return native::document(text).map(|v| native::routing(&v));
    }
    if agent == Agent::Claude {
        let document: serde_json::Value = serde_json::from_str(text).ok()?;
        return Some(
            [
                "ANTHROPIC_BASE_URL",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
            ]
            .iter()
            .map(|key| document["env"][*key].as_str().unwrap_or_default().into())
            .collect(),
        );
    }
    let doc = text.parse::<toml_edit::DocumentMut>().ok()?;
    let get = |entry: Option<&toml_edit::Item>, key: &str| {
        entry
            .and_then(|e| e.get(key))
            .and_then(|i| i.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    match agent {
        Agent::Codex => {
            let profile = doc
                .get("profile")
                .and_then(|p| p.as_str())
                .unwrap_or_default();
            let active = doc.get("profiles").and_then(|p| p.get(profile));
            let mut id = get(active, "model_provider");
            if id.is_empty() {
                id = doc
                    .get("model_provider")
                    .and_then(|p| p.as_str())
                    .unwrap_or("openai")
                    .to_owned();
            }
            let provider = doc.get("model_providers").and_then(|table| table.get(&id));
            Some(vec![
                id,
                get(provider, "base_url"),
                get(provider, "env_key"),
                get(provider, "wire_api"),
                doc.get("openai_base_url")
                    .and_then(|p| p.as_str())
                    .unwrap_or_default()
                    .to_owned(),
            ])
        }
        Agent::Jcode => {
            let name = if route.is_empty() {
                get(doc.get("provider"), "default_provider")
            } else {
                route.strip_prefix("profile:").unwrap_or(route).into()
            };
            let p = doc.get("providers").and_then(|table| table.get(&name));
            let mut fields = vec![name];
            for key in ["type", "base_url", "auth", "api", "api_key_env", "env_file"] {
                fields.push(get(p, key));
            }
            Some(fields)
        }
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Destinations(std::cell::RefCell<BTreeMap<(Agent, PathBuf), Snapshot>>);
struct Snapshot {
    path: PathBuf,
    revision: (u64, std::time::SystemTime),
    route: String,
    fingerprint: [u8; 32],
}
impl Destinations {
    fn fingerprint(&self, a: Agent, route: &str, path: &Path) -> Option<[u8; 32]> {
        let metadata = std::fs::metadata(path).ok()?;
        if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
            return None;
        }
        let revision = (metadata.len(), metadata.modified().ok()?);
        // The scheduler draws a card per task. Avoid reparsing unchanged files.
        let key = (a, path.to_owned());
        if let Some(prev) = self.0.borrow().get(&key)
            && prev.path == path
            && prev.revision == revision
            && prev.route == route
        {
            return Some(prev.fingerprint);
        }
        let fields = routing_fields(a, route, &std::fs::read_to_string(path).ok()?)?;
        let fingerprint = Sha256::digest(serde_json::to_vec(&fields).ok()?).into();
        if self.0.borrow().len() > 128 {
            self.0.borrow_mut().clear()
        }
        self.0.borrow_mut().insert(
            key,
            Snapshot {
                path: path.to_owned(),
                revision,
                route: route.into(),
                fingerprint,
            },
        );
        Some(fingerprint)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProviderBinding {
    agent: Agent,
    preset: String,
    identity: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pending {
    chat: u64,
    before: Option<ProviderBinding>,
    after: ProviderBinding,
    model: String,
}

impl Deck {
    pub(crate) fn current_provider_binding(&self, a: Agent) -> ProviderBinding {
        self.provider_for_request(a, "")
    }

    pub(crate) fn provider_for_request(&self, a: Agent, route: &str) -> ProviderBinding {
        self.binding_at(a, route, &self.data.cwd)
    }
    pub(crate) fn binding_at(&self, a: Agent, route: &str, cwd: &Path) -> ProviderBinding {
        let entry = self
            .data
            .agents
            .profiles
            .get(&a)
            .and_then(controls::Profile::active);
        let mut preset = entry.map_or("", |p| p.name.as_str());
        let mut endpoint = entry.map_or("", |p| p.value.as_str());
        let mut variable = entry.map_or("", |p| p.extra.as_str());
        if a == Agent::Jcode && !route.is_empty() && route != endpoint {
            // An explicit choice in Jcode's model picker overrides the active preset.
            preset = route;
            endpoint = route;
            variable = "";
        }
        // Include only routing metadata. Never serialize credentials or ACP arguments in a chat.
        let mut digest = Sha256::new();
        let mut part = |data: &[u8]| {
            digest.update((data.len() as u64).to_le_bytes());
            digest.update(data);
        };
        part(self.agent_path(a).as_os_str().as_encoded_bytes());
        part(endpoint.as_bytes());
        part(variable.as_bytes());
        if a == Agent::Acp {
            for arg in &self.data.agents.args {
                part(arg.as_bytes());
            }
        }
        // Test fixtures must never consult the developer's actual CLI profile.
        let local = !cfg!(test)
            || env::var_os("DECKIYO_ISOLATED").as_deref() == Some(std::ffi::OsStr::new("1"));
        if local && (a.builtin_acp() || a == Agent::Pi) {
            part(b"native-route-v1");
            for path in native::paths(a, cwd) {
                if let Some(tag) = self.agents.destinations.fingerprint(a, endpoint, &path) {
                    part(path.as_os_str().as_encoded_bytes());
                    part(&tag);
                } else if path.exists() {
                    part(b"unreadable");
                    if let Ok(m) = std::fs::metadata(&path) {
                        part(format!("{:?}:{}", m.modified(), m.len()).as_bytes());
                    }
                }
            }
            if a == Agent::OpenCode
                && let Ok(content) = env::var("OPENCODE_CONFIG_CONTENT")
                && let Some(fields) = routing_fields(a, "", &content)
            {
                for field in fields {
                    part(field.as_bytes())
                }
            }
        }
        if local
            && (endpoint.is_empty() || a == Agent::Jcode)
            && a != Agent::Pi
            && let Some(home) = history::home(a)
        {
            let file = home.join(if a == Agent::Claude {
                "settings.json"
            } else {
                "config.toml"
            });
            part(file.as_os_str().as_encoded_bytes());
            if let Some(tag) = self.agents.destinations.fingerprint(a, endpoint, &file) {
                part(&tag);
            }
        }
        if endpoint.is_empty() || a == Agent::Jcode {
            let names: &[&str] = match a {
                Agent::Claude => &[
                    "ANTHROPIC_BASE_URL",
                    "CLAUDE_CODE_USE_BEDROCK",
                    "CLAUDE_CODE_USE_VERTEX",
                    "CLAUDE_CODE_USE_FOUNDRY",
                ],
                Agent::Codex => &["OPENAI_BASE_URL"],
                Agent::Pi => &[
                    "PI_CODING_AGENT_DIR",
                    "PI_CODING_AGENT_SESSION_DIR",
                    "ANTHROPIC_BASE_URL",
                    "OPENAI_BASE_URL",
                ],
                Agent::OpenCode => &[
                    "OPENCODE_CONFIG",
                    "OPENCODE_CONFIG_DIR",
                    "OPENCODE_DB",
                    "XDG_DATA_HOME",
                    "OPENAI_BASE_URL",
                    "ANTHROPIC_BASE_URL",
                ],
                Agent::Muse => &["XDG_CONFIG_HOME", "XDG_DATA_HOME", "MUSE_CHANNEL"],
                Agent::Antigravity => &[
                    "AGY_ADC_AUTH",
                    "AGY_LLM_GATEWAY_URL",
                    "GOOGLE_CLOUD_PROJECT",
                    "GOOGLE_CLOUD_LOCATION",
                    "GOOGLE_GEMINI_BASE_URL",
                ],
                Agent::Jcode => &[
                    "JCODE_PROVIDER",
                    "JCODE_PROVIDER_PROFILE_NAME",
                    "JCODE_ANTHROPIC_BASE_URL",
                    "JCODE_OPENAI_BASE_URL",
                    "ANTHROPIC_BASE_URL",
                    "OPENAI_BASE_URL",
                ],
                _ => &[],
            };
            for var in names {
                part(env::var_os(var).unwrap_or_default().as_encoded_bytes());
            }
        }
        ProviderBinding {
            agent: a,
            preset: preset.to_owned(),
            identity: format!("{:x}", digest.finalize()),
        }
    }

    pub(crate) fn validate_provider_binding(
        &self,
        a: Agent,
        cwd: &Path,
        expected: &ProviderBinding,
    ) -> Result<(), &'static str> {
        if a.native()
            || self.data.agents.disabled.contains(&a)
            || &self.binding_at(a, "", cwd) != expected
        {
            return Err("origin_changed");
        }
        if let Some(p) = self
            .data
            .agents
            .profiles
            .get(&a)
            .and_then(controls::Profile::active)
        {
            if !p.valid("config", a) {
                return Err("multi_invalid");
            }
            if matches!(a, Agent::Claude | Agent::Codex)
                && !p.value.is_empty()
                && !credentials::has_env(&p.extra)
            {
                return Err("multi_no_key");
            }
        }
        Ok(())
    }

    pub(crate) fn provider_binding_label(&self, origin: &ProviderBinding) -> String {
        if origin.preset.is_empty() {
            self.data.lang.t("mb_default").to_owned()
        } else {
            origin.preset.clone()
        }
    }

    fn chat_origin(&self, i: usize) -> Option<&ProviderBinding> {
        let c = self.data.chats.get(i)?;
        c.live
            .origin
            .as_ref()
            .or_else(|| self.data.agents.session_origins.get(c.session.as_ref()?))
    }

    pub(crate) fn chat_origin_matches(&self, i: usize, target: &ProviderBinding) -> bool {
        self.chat_origin(i) == Some(target)
    }

    pub(crate) fn remember_chat_origin(&mut self, i: usize, target: ProviderBinding) {
        let c = &mut self.data.chats[i];
        if let Some(id) = &c.session
            && !self.workspaces.temporary(&c.cwd)
        {
            self.data
                .agents
                .session_origins
                .insert(id.clone(), target.clone());
        }
        c.live.origin = Some(target);
    }

    pub(crate) fn provider_switch(&self, i: usize, model: &str) -> bool {
        let c = &self.data.chats[i];
        if !matches!(c.agent, Agent::OpenCode | Agent::Pi) {
            return false;
        }
        let Some(last) = c.turns.last() else {
            return false;
        };
        if model.is_empty() || model == last.model {
            return false;
        }
        match (last.model.split_once('/'), model.split_once('/')) {
            (Some((from, _)), Some((to, _))) if !from.is_empty() && !to.is_empty() => from != to,
            // A bare Pi model ID can resolve to a different signed-in provider.
            _ => c.agent == Agent::Pi,
        }
    }
    pub(crate) fn origin_needs_confirmation(&self, after: &ProviderBinding) -> Option<Pending> {
        let i = self.selected?;
        let c = &self.data.chats[i];
        if c.session.is_none() && c.turns.is_empty()
            || self.chat_origin_matches(i, after) && !self.provider_switch(i, self.agent_model())
        {
            return None;
        }
        Some(Pending {
            chat: c.live.id,
            before: self.chat_origin(i).cloned(),
            after: after.clone(),
            model: self.agent_model().to_owned(),
        })
    }

    pub(crate) fn origin_dialog(&mut self, ui: &mut crate::Ui<'_>) {
        const ID: &str = "chat-origin";
        let Some(target) = self.agents.pending_origin.as_ref() else {
            return;
        };
        if std::mem::take(&mut self.agents.show_origin) {
            ui.open_dialog(ID);
        }
        let l = self.data.lang;
        let mut from = target
            .before
            .as_ref()
            .map(|p| self.provider_binding_label(p))
            .unwrap_or_else(|| l.t("origin_unknown").into());
        let mut to = self.provider_binding_label(&target.after);
        if matches!(target.after.agent, Agent::OpenCode | Agent::Pi) {
            if let Some((name, _)) = target.model.split_once('/') {
                to.push_str(&format!(" · {name}"));
            }
            if let Some((name, _)) = self
                .data
                .chats
                .iter()
                .find(|c| c.live.id == target.chat)
                .and_then(|c| c.turns.last())
                .and_then(|t| t.model.split_once('/'))
            {
                from.push_str(&format!(" · {name}"));
            }
        }
        if let Some(p) = self
            .data
            .agents
            .profiles
            .get(&target.after.agent)
            .and_then(controls::Profile::active)
            && let Ok(uri) = p.value.parse::<ureq::http::Uri>()
            && let Some(host) = uri.host()
        {
            to.push_str(&format!(" ({host})"));
        }
        let model = if target.model.is_empty() {
            l.t("auto")
        } else {
            &target.model
        };
        let detail = l
            .t("origin_confirm_help")
            .replace("{agent}", target.after.agent.name())
            .replace("{before}", &from)
            .replace("{after}", &to)
            .replace("{model}", model);
        let yes = ui
            .alert_dialog(ID, l.t("origin_confirm"))
            .description(detail)
            .cancel(l.t("cancel"))
            .confirm(l.t("origin_send"))
            .danger()
            .confirmed();
        if yes {
            let approved = self.agents.pending_origin.take();
            self.send_to_confirmed_origin(approved);
        } else if !ui.is_dialog_open(ID) {
            self.agents.pending_origin = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Chat, Turn};
    use controls::{Entry, Profile};

    fn chat(agent: Agent, dir: &Path) -> Chat {
        let mut c: Chat = serde_json::from_value(serde_json::json!({
            "agent":agent,"cwd":dir,"session":agent.key("example"),"title":"demo","turns":[]
        }))
        .unwrap();
        c.turns.push(Turn {
            prompt: "one".into(),
            answer: "answer".into(),
            ..Default::default()
        });
        c
    }
    #[test]
    fn opencode_requires_a_new_confirmation_when_the_provider_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        let mut thread = chat(Agent::OpenCode, dir.path());
        thread.turns[0].model = "one/small".into();
        app.data.chats.push(thread);
        app.switch(Some(0));
        let origin = app.current_provider_binding(Agent::OpenCode);
        app.remember_chat_origin(0, origin.clone());
        app.data.model = "one/large".into();
        assert!(app.origin_needs_confirmation(&origin).is_none());
        app.data.model = "two/small".into();
        assert!(app.origin_needs_confirmation(&origin).is_some());
    }
    #[test]
    fn pi_requires_confirmation_before_sending_history_to_another_provider() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        let mut thread = chat(Agent::Pi, dir.path());
        thread.session = Some(Agent::Pi.session_key(dir.path(), "example"));
        thread.turns[0].model = "one/small".into();
        app.data.chats.push(thread);
        app.switch(Some(0));
        let origin = app.current_provider_binding(Agent::Pi);
        app.remember_chat_origin(0, origin.clone());
        app.data.model = "one/large".into();
        assert!(app.origin_needs_confirmation(&origin).is_none());
        for target in ["two/small", "small"] {
            app.data.model = target.into();
            assert_eq!(
                app.origin_needs_confirmation(&origin).unwrap().model,
                target
            );
            assert!(app.provider_switch(0, target));
        }
        app.data
            .agents
            .paths
            .insert(Agent::Pi, std::env::current_exe().unwrap());
        let origin = app.current_provider_binding(Agent::Pi);
        app.remember_chat_origin(0, origin);
        app.data.model = "two/small".into();
        app.draft = "do not transmit".into();
        app.send();
        assert!(app.agents.pending_origin.is_some());
        assert!(!app.any_running());
        assert_eq!(app.draft, "do not transmit");
    }
    #[test]
    fn new_drafts_and_files_are_scoped_to_agent_and_directory() {
        use crate::attachments::Attachment;
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.data.cwd = dir.path().to_owned();
        app.select_agent(Agent::Codex);
        app.draft = "codex only".into();
        let p = dir.path().join("example.txt");
        std::fs::write(&p, "synthetic").unwrap();
        app.files.push(Attachment::file(p, Lang::En).unwrap());
        app.data.chats.push(chat(Agent::Codex, dir.path()));
        app.switch(Some(0));
        assert!(app.draft.is_empty() && app.files.is_empty());
        app.draft = "follow-up".into();
        app.select_agent(Agent::Claude);
        assert!(app.draft.is_empty() && app.files.is_empty());
        app.draft = "claude only".into();
        app.select_agent(Agent::Codex);
        assert_eq!(app.draft, "codex only");
        assert_eq!(app.files.len(), 1);
        app.switch(Some(0));
        assert_eq!(app.draft, "follow-up");
        app.select_agent(Agent::Claude);
        assert_eq!(app.draft, "claude only");
        assert!(app.files.is_empty());
        let other = tempfile::tempdir().unwrap();
        app.start_at(other.path().to_owned());
        app.select_agent(Agent::Codex);
        assert!(app.files.is_empty() && app.draft.is_empty());
        app.start_at(dir.path().to_owned());
        assert_eq!(app.draft, "codex only");
        assert_eq!(app.files.len(), 1);
    }

    #[test]
    fn changed_or_unknown_origin_requires_confirmation_before_sending() {
        let dir = tempfile::tempdir().unwrap();
        let mut deck = Deck::new();
        let a = Agent::Claude;
        let exe = dir.path().join("fixture.exe");
        std::fs::write(&exe, []).unwrap();
        deck.file = Some(dir.path().into());
        deck.data.agents.paths.insert(a, exe);
        deck.data.chats.push(chat(a, dir.path()));
        deck.switch(Some(0));
        deck.draft = "keep me".into();
        deck.send();
        assert!(!deck.any_running() && deck.agents.pending_origin.is_some());
        let before = deck.current_provider_binding(a);
        deck.remember_chat_origin(0, before.clone());
        assert!(deck.origin_needs_confirmation(&before).is_none());
        deck.data.agents.profiles.insert(
            a,
            Profile {
                providers: vec![Entry {
                    enabled: true,
                    name: "team".into(),
                    value: "https://one.invalid".into(),
                    extra: "TEST_KEY".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let after = deck.current_provider_binding(a);
        assert_ne!(before, after);
        assert!(
            deck.validate_provider_binding(a, &deck.data.cwd, &before)
                .is_err()
        );
        deck.send();
        assert!(!deck.any_running());
        let confirmation = deck.agents.pending_origin.take().unwrap();
        deck.data.agents.profiles.get_mut(&a).unwrap().providers[0].value =
            "https://two.invalid".into();
        deck.send_to_confirmed_origin(Some(confirmation));
        assert!(!deck.any_running());
        assert_eq!(deck.draft, "keep me");
        assert_eq!(deck.data.chats[0].turns.len(), 1);
        assert!(deck.chat_origin_matches(0, &before));
        assert_ne!(deck.current_provider_binding(a), after);
        deck.save();
        let saved: crate::state::Store =
            crate::state::read(dir.path().join("config.json")).unwrap();
        assert_eq!(saved.agents.session_origins[&a.key("example")], before);
    }

    #[test]
    fn recalled_external_followup_stays_hidden_on_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(dir.path().into());
        app.data.cwd = dir.path().into();
        for a in [Agent::Codex, Agent::Claude, Agent::Jcode] {
            app.selected = None;
            app.data.chats.clear();
            let source = || {
                let mut c = chat(a, dir.path());
                c.turns.push(Turn {
                    prompt: "withdrawn".into(),
                    ..Default::default()
                });
                c
            };
            app.data.chats.push(source());
            app.switch(Some(0));
            let (job, tx, _) = crate::engine::Job::simulated();
            let mut run = crate::state::RunningTurn::new(job, None);
            run.recalling = true;
            app.data.chats[0].live.run = Some(run);
            tx.send(Event::Interrupted(a.key("example"), 1)).unwrap();
            tx.send(Event::End(true)).unwrap();
            app.poll();
            assert_eq!(app.data.chats[0].turns.len(), 1);
            let mut imported = source();
            imported.external = true;
            app.merge_history(vec![imported]);
            assert_eq!(app.data.chats[0].turns.len(), 1);
            assert_eq!(app.draft, "withdrawn");
        }
    }

    #[test]
    fn native_route_follows_endpoint_but_never_uses_credential_values() {
        let profile = r#"[providers.studio]
base_url="https://one.invalid/v1"
api_key="secret"
"#;
        let codex = r#"model_provider="studio"
[model_providers.studio]
base_url="https://one.invalid/v1"
experimental_bearer_token="secret"
"#;
        let claude = r#"{"env":{"ANTHROPIC_BASE_URL":"https://one.invalid/v1","ANTHROPIC_AUTH_TOKEN":"secret"}}"#;
        for (agent, route, config) in [
            (Agent::Jcode, "profile:studio", profile),
            (Agent::Codex, "", codex),
            (Agent::Claude, "", claude),
        ] {
            let first = routing_fields(agent, route, config).unwrap();
            assert!(!first.iter().any(|v| v.contains("secret")));
            assert_eq!(
                first,
                routing_fields(agent, route, &config.replace("secret", "rotated")).unwrap()
            );
            assert_ne!(
                first,
                routing_fields(
                    agent,
                    route,
                    &config.replace("one.invalid", "another.invalid")
                )
                .unwrap()
            );
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("fixture");
            std::fs::write(&path, config).unwrap();
            let sources = Destinations::default();
            let old = sources.fingerprint(agent, route, &path).unwrap();
            std::fs::write(&path, config.replace("one.invalid", "different.invalid")).unwrap();
            assert_ne!(Some(old), sources.fingerprint(agent, route, &path));
        }
    }

    #[test]
    fn acp_changed_connection_retains_draft_and_cannot_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        let exe = tmp.path().join("example.exe");
        std::fs::write(&exe, []).unwrap();
        app.data.agents.paths.insert(Agent::Acp, exe.clone());
        let mut c = chat(Agent::Acp, tmp.path());
        c.session = Some(format!("{}old", acp_prefix(&exe, &[])));
        app.data.chats.push(c);
        app.switch(Some(0));
        app.draft = "keep".into();
        app.data.agents.args.push("--another".into());
        app.send();
        assert_eq!(app.notice, app.data.lang.t("acp_other_endpoint"));
        assert_eq!(app.draft, "keep");
        assert!(app.agents.pending_origin.is_none() && !app.any_running());
    }

    #[test]
    fn destination_dialog_cancels_without_losing_the_draft() {
        use cpui::{Context, Offscreen};
        let tmp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.data.lang = Lang::Zh;
        app.file = Some(tmp.path().into());
        let a = Agent::Claude;
        let exe = tmp.path().join("example.exe");
        std::fs::write(&exe, []).unwrap();
        app.data.agents.paths.insert(a, exe);
        app.data.chats.push(chat(a, tmp.path()));
        app.switch(Some(0));
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        app.draft = "sample".into();
        app.send();
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        crate::tests::preview(&canvas, "origin-dialog");
        assert!(app.agents.pending_origin.is_some());
        crate::tests::click_control(&mut ctx, &mut canvas, &mut app, "cancel");
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(app.agents.pending_origin.is_none());
        assert_eq!(app.draft, "sample");
        assert!(!app.any_running());
    }
}
