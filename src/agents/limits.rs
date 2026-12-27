//! Per-backend overrides for Deckiyo's child processes. Never replay a turn.
use super::*;
use crate::{
    Ui, line,
    preferences::{field, group},
};
use std::{num::NonZeroU32, process::Command};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Limits {
    tokens: Option<NonZeroU32>,
    retries: Option<u32>,
    stream_retries: Option<u32>,
    backoff: Option<NonZeroU32>,
    handshake: Option<NonZeroU32>,
}

impl Limits {
    pub(super) fn timeout(self) -> u64 {
        self.handshake.map_or(60, |n| n.get() as u64)
    }
    pub(super) fn apply(self, cmd: &mut Command, a: Agent, custom: bool) {
        let env = |cmd: &mut Command, key: &str, value: Option<u32>| {
            if let Some(n) = value {
                cmd.env(key, n.to_string());
            }
        };
        let tokens = self.tokens.map(NonZeroU32::get);
        match a {
            Agent::Codex => {
                if let Some(n) = tokens {
                    cmd.args(["-c", &format!("tool_output_token_limit={n}")]);
                }
                // Only modify the provider table installed by apply_provider.
                if custom {
                    for (key, value) in [
                        ("request_max_retries", self.retries),
                        ("stream_max_retries", self.stream_retries),
                    ] {
                        if let Some(n) = value {
                            cmd.args(["-c", &format!("model_providers.deckiyo_custom.{key}={n}")]);
                        }
                    }
                }
            }
            Agent::Claude => {
                env(cmd, "CLAUDE_CODE_MAX_OUTPUT_TOKENS", tokens);
                env(cmd, "CLAUDE_CODE_MAX_RETRIES", self.retries);
            }
            Agent::Jcode => {
                for key in [
                    "JCODE_ANTHROPIC_MAX_TOKENS",
                    "JCODE_OPENAI_MAX_OUTPUT_TOKENS",
                    "JCODE_OPENROUTER_MAX_TOKENS",
                    "JCODE_BEDROCK_MAX_TOKENS",
                ] {
                    env(cmd, key, tokens);
                }
                env(cmd, "JCODE_MAX_RETRIES", self.retries);
                env(
                    cmd,
                    "JCODE_RETRY_BACKOFF_CAP_SECS",
                    self.backoff.map(NonZeroU32::get),
                );
            }
            Agent::Pi
            | Agent::Antigravity
            | Agent::OpenCode
            | Agent::Muse
            | Agent::Acp
            | Agent::CodeWhale => {}
        }
    }
}

#[derive(Default)]
pub(super) struct Form {
    tokens: String,
    retries: String,
    stream_retries: String,
    backoff: String,
    handshake: String,
}

impl From<Limits> for Form {
    fn from(s: Limits) -> Self {
        fn show(n: Option<impl ToString>) -> String {
            n.map(|n| n.to_string()).unwrap_or_default()
        }
        Self {
            tokens: show(s.tokens),
            retries: show(s.retries),
            stream_retries: show(s.stream_retries),
            backoff: show(s.backoff),
            handshake: show(s.handshake),
        }
    }
}

impl Form {
    fn parse(&self) -> Result<Limits, &'static str> {
        fn optional<T: std::str::FromStr>(
            s: &str,
            error: &'static str,
        ) -> Result<Option<T>, &'static str> {
            let s = s.trim();
            (!s.is_empty())
                .then(|| s.parse().map_err(|_| error))
                .transpose()
        }
        Ok(Limits {
            tokens: optional(&self.tokens, "output_invalid")?,
            retries: optional(&self.retries, "output_retry_invalid")?,
            stream_retries: optional(&self.stream_retries, "output_retry_invalid")?,
            backoff: optional(&self.backoff, "backend_seconds_invalid")?,
            handshake: optional(&self.handshake, "backend_seconds_invalid")?,
        })
    }

    fn save(&self, deck: &mut Deck, a: Agent) -> Result<(), &'static str> {
        let mut profile = deck.profile(a);
        profile.limits = self.parse()?;
        let profiles = &mut deck.data.agents.profiles;
        let old = profiles.insert(a, profile);
        if !deck.save_preferences() {
            let profiles = &mut deck.data.agents.profiles;
            if let Some(old) = old {
                profiles.insert(a, old);
            } else {
                profiles.remove(&a);
            }
            return Err("agent_save_error");
        }
        deck.reset_model_check(a);
        Ok(())
    }

    pub(super) fn draw(&mut self, ui: &mut Ui<'_>, deck: &mut Deck, a: Agent) {
        let l = deck.data.lang;
        let current = deck.data.agents.profiles.get(&a);
        let custom = current.is_some_and(|p| p.providers.iter().any(|v| !v.value.is_empty()));
        let saved = current.map(|p| p.limits).unwrap_or_default();
        let input = |ui: &mut Ui<'_>, key, help, value: &mut String| {
            field(ui, l.t(key), l.t(help), |ui| {
                ui.text_input(value)
                    .w(108)
                    .aria_label(l.t(key))
                    .placeholder(if key == "backend_timeout" {
                        "60"
                    } else {
                        l.t("backend_inherit")
                    });
            });
            line(ui);
        };
        group(ui, l.t("output_group"), |ui| {
            match a {
                Agent::Pi | Agent::Antigravity | Agent::OpenCode | Agent::Muse | Agent::Acp => {
                    ui.row().w_fill().py(10).children(|ui| {
                        ui.text(l.t(if a == Agent::Pi {
                            "pi_limits"
                        } else {
                            "backend_acp_limits"
                        }))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    });
                    line(ui);
                }
                Agent::Codex => {
                    input(
                        ui,
                        "backend_tool_tokens",
                        "backend_tool_help",
                        &mut self.tokens,
                    );
                    if custom || saved.retries.is_some() || saved.stream_retries.is_some() {
                        input(
                            ui,
                            "backend_request_retries",
                            "backend_codex_retry",
                            &mut self.retries,
                        );
                        input(
                            ui,
                            "backend_stream_retries",
                            "backend_codex_retry",
                            &mut self.stream_retries,
                        );
                    } else {
                        ui.row().w_fill().py(10).children(|ui| {
                            ui.text(l.t("backend_codex_inherit"))
                                .text_size(12)
                                .muted()
                                .w_fill();
                        });
                        line(ui);
                    }
                }
                Agent::Claude | Agent::Jcode => {
                    input(
                        ui,
                        "output_limit",
                        if a == Agent::Jcode {
                            "backend_jc_limit"
                        } else {
                            "backend_claude_limit"
                        },
                        &mut self.tokens,
                    );
                    input(
                        ui,
                        "backend_request_retries",
                        "backend_retries_help",
                        &mut self.retries,
                    );
                    if a == Agent::Jcode {
                        input(
                            ui,
                            "backend_backoff",
                            "backend_backoff_help",
                            &mut self.backoff,
                        );
                    }
                }
                Agent::CodeWhale => return,
            }
            input(
                ui,
                "backend_timeout",
                "backend_timeout_help",
                &mut self.handshake,
            );
            let parsed = self.parse();
            let dirty = parsed != Ok(saved);
            ui.row()
                .w_fill()
                .py(9)
                .gap(8)
                .items_center()
                .children(|ui| {
                    if let Err(key) = parsed {
                        let danger = ui.theme().danger;
                        ui.text(l.t(key)).text_color(danger).w_fill().text_size(12);
                    } else {
                        ui.text(l.t("backend_limits_help"))
                            .w_fill()
                            .muted()
                            .text_size(12);
                    }
                    if ui
                        .button(l.t("output_save"))
                        .primary()
                        .disabled(!dirty || parsed.is_err())
                        .clicked()
                    {
                        let result = self.save(deck, a);
                        ui.toast(l.t(result.err().unwrap_or("agent_saved")));
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_are_opt_in_and_scoped_to_the_cli_and_provider() {
        let limits = Form {
            tokens: "8192".into(),
            retries: "0".into(),
            stream_retries: "2".into(),
            backoff: "18".into(),
            handshake: "91".into(),
        }
        .parse()
        .unwrap();
        assert_eq!(limits.timeout(), 91);
        for a in Agent::ALL {
            let mut cmd = Command::new("fixture");
            Limits::default().apply(&mut cmd, a, true);
            assert_eq!(cmd.get_args().count() + cmd.get_envs().count(), 0);
            limits.apply(&mut cmd, a, false);
            let args = cmd
                .get_args()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>();
            let envs = cmd
                .get_envs()
                .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
                .collect::<BTreeMap<_, _>>();
            match a {
                Agent::Codex => {
                    assert_eq!(args, ["-c", "tool_output_token_limit=8192"]);
                    let mut custom = Command::new("fixture");
                    limits.apply(&mut custom, a, true);
                    let args = custom
                        .get_args()
                        .map(|s| s.to_str().unwrap())
                        .collect::<Vec<_>>();
                    assert!(args.contains(&"model_providers.deckiyo_custom.request_max_retries=0"));
                    assert!(args.contains(&"model_providers.deckiyo_custom.stream_max_retries=2"));
                }
                Agent::Claude => {
                    assert_eq!(envs["CLAUDE_CODE_MAX_RETRIES"], "0");
                    assert_eq!(envs["CLAUDE_CODE_MAX_OUTPUT_TOKENS"], "8192");
                    assert_eq!(envs.len(), 2);
                }
                Agent::Jcode => {
                    assert_eq!(envs["JCODE_MAX_RETRIES"], "0");
                    assert_eq!(envs["JCODE_RETRY_BACKOFF_CAP_SECS"], "18");
                    assert_eq!(envs["JCODE_OPENAI_MAX_OUTPUT_TOKENS"], "8192");
                    assert_eq!(envs.len(), 6);
                }
                _ => assert!(args.is_empty() && envs.is_empty()),
            }
        }
    }

    #[test]
    fn limits_validate_and_preserve_current_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(dir.path().into());
        let mut form = Form::default();
        assert_eq!(form.parse().unwrap().timeout(), 60);
        for invalid in ["0", "-1", "abc", "10000000000000"] {
            form.handshake = invalid.into();
            assert!(form.save(&mut app, Agent::Claude).is_err());
        }
        form.handshake = " 90 ".into();
        form.retries = "-1".into();
        assert!(form.parse().is_err());
        form.retries.clear();
        form.tokens = "0".into();
        assert!(form.parse().is_err());
        form.tokens = "1000".into();
        assert!(app.save_agent_instructions(Agent::Claude, "Hello".into()));
        form.save(&mut app, Agent::Claude).unwrap();
        let settings: Settings =
            serde_json::from_value(serde_json::to_value(&app.data.agents).unwrap()).unwrap();
        let profile = &settings.profiles[&Agent::Claude];
        assert!(profile.delivery);
        assert_eq!(profile.instructions, "Hello");
        assert_eq!(profile.limits.timeout(), 90);
        assert_eq!(Form::from(profile.limits).parse(), form.parse());
        assert_eq!(app.profile(Agent::Jcode).limits, Limits::default());
        Form::default().save(&mut app, Agent::Claude).unwrap();
        assert_eq!(app.profile(Agent::Claude).limits, Limits::default());
    }
}
