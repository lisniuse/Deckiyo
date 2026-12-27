//! Model presets are scoped to the selected settings page. They never
//! change credentials in the CLI account or another backend.
use super::*;
use crate::routes::valid_model_id;

const MAX_MODELS: usize = 512;

fn valid_endpoint(url: &str) -> bool {
    if url.len() > 2048
        || url.contains(['@', '?', '#', '"', '\\'])
        || url.contains(char::is_control)
    {
        return false;
    }
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let Some(host) = uri.host().filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(authority) = uri.authority() else {
        return false;
    };
    if authority.as_str() != host && uri.port_u16().is_none_or(|p| p == 0) {
        return false;
    }
    match uri.scheme_str() {
        Some("https") => true,
        Some("http") => matches!(host, "localhost" | "127.0.0.1" | "[::1]"),
        _ => false,
    }
}

impl Entry {
    pub(super) fn valid_provider(&self, a: Agent) -> bool {
        if (!self.model.is_empty() && !valid_model_id(&self.model))
            || self.models.len() > MAX_MODELS
            || !self.models.iter().all(|s| valid_model_id(s))
        {
            return false;
        }
        match a {
            Agent::Codex | Agent::Claude => {
                self.value.is_empty() && self.extra.is_empty()
                    || (valid_endpoint(&self.value)
                        && self.extra.len() <= 255
                        && self
                            .extra
                            .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                        && self
                            .extra
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            }
            Agent::Jcode => {
                let id = self.value.strip_prefix("profile:").unwrap_or(&self.value);
                !id.is_empty()
                    && !id.starts_with('-')
                    && id.len() <= 255
                    && !id.contains(char::is_control)
                    && !id.contains(char::is_whitespace)
                    && !id.contains(':')
            }
            Agent::Acp | Agent::Pi | Agent::Antigravity | Agent::OpenCode | Agent::Muse => {
                !self.model.is_empty()
            }
            Agent::CodeWhale => false,
        }
    }

    // Before multiple IDs were supported, only the default was persisted.
    pub(in crate::agents) fn model_ids(&self) -> Vec<String> {
        let mut models = self.models.clone();
        if !self.model.is_empty() && !models.contains(&self.model) {
            models.insert(0, self.model.clone());
        }
        models
    }

    fn set_models(&mut self, batch: &str) -> Result<(), &'static str> {
        let (ids, _) =
            crate::routes::parse_model_ids(batch, &[]).map_err(|_| "route_models_invalid")?;
        if ids.len() > MAX_MODELS {
            return Err("mb_limit");
        }
        if !ids.contains(&self.model.as_str()) {
            self.model = ids.first().copied().unwrap_or_default().into();
        }
        self.models = ids.into_iter().map(String::from).collect();
        Ok(())
    }
}

impl Profile {
    fn save_preset(&mut self, a: Agent, index: usize, mut item: Entry) -> Result<(), &'static str> {
        item.name = item.name.trim().into();
        item.value = item.value.trim().into();
        item.extra = item.extra.trim().into();
        if item.name.is_empty()
            || self
                .providers
                .iter()
                .enumerate()
                .any(|(i, e)| i != index && e.name == item.name)
        {
            return Err("mb_bad_name");
        }
        if !item.valid("config", a) {
            return Err(
                if matches!(a, Agent::Codex | Agent::Claude) && !item.valid_provider(a) {
                    "mb_bad_provider"
                } else {
                    "multi_invalid"
                },
            );
        }
        if item.enabled {
            for p in &mut self.providers {
                p.enabled = false;
            }
        }
        if index < self.providers.len() {
            self.providers[index] = item
        } else {
            self.providers.push(item)
        }
        Ok(())
    }
}

impl Deck {
    // The active preset has a single identity in the panel. Saving, removing
    // or reordering presets invalidates all checks before indexes can change.
    pub(in crate::agents) fn model_checks(&mut self, a: Agent) -> BTreeMap<String, &'static str> {
        let private = a == Agent::Jcode && self.workspaces.temporary(&self.data.cwd);
        let panel = self.agents.configs.get_mut(&a);
        let checks = panel.map(|p| {
            p.probe.poll();
            &p.probe
        });
        let active = self
            .data
            .agents
            .profiles
            .get(&a)
            .and_then(|p| p.providers.iter().enumerate().find(|(_, v)| v.enabled));
        let (index, mut models) =
            active.map_or_else(|| (0, vec![]), |(i, p)| (i + 1, p.model_ids()));
        if models.is_empty()
            && let Some(id) = self.data.agents.models.get(&a)
        {
            models.push(id.clone());
        }
        if (a.builtin_acp() || a == Agent::Pi)
            && let Some(probe) = checks
        {
            models.extend(probe.checked_models(index, private));
        }
        models
            .into_iter()
            .map(|id| {
                let status =
                    checks.map_or("mb_unverified", |probe| probe.status(index, &id, private));
                (id, status)
            })
            .collect()
    }
    fn store_providers(&mut self, a: Agent, profile: Profile, panel: &mut Panel) -> bool {
        if !self.store_profile(a, profile, "config", panel) {
            return false;
        }
        panel.confirm = None;
        panel.probe = Default::default();
        if a == self.agent() {
            self.agents.picker = Default::default();
        }
        true
    }
    fn preset_editor(
        &mut self,
        ui: &mut Ui<'_>,
        a: Agent,
        panel: &mut Panel,
        mut profile: Profile,
        index: usize,
        mut item: Entry,
    ) {
        let l = self.data.lang;
        let mut save = false;
        let mut cancel = false;
        let mut model_error = None;
        let fill = crate::preferences::group_fill(ui.theme());
        ui.column()
            .w_fill()
            .gap(8)
            .p(14)
            .rounded(9)
            .bg(fill)
            .children(|ui| {
                ui.text(l.t("mb_name")).font_medium().text_size(13);
                ui.text_input(&mut item.name)
                    .placeholder(l.t("multi_name"))
                    .aria_label(l.t("mb_name"))
                    .w_fill();
                if !a.managed_acp() && a != Agent::Pi {
                    let label = if a == Agent::Jcode {
                        "multi_provider_id"
                    } else {
                        "multi_url"
                    };
                    ui.text(l.t(label)).text_size(13);
                    ui.text_input(&mut item.value)
                        .aria_label(l.t(label))
                        .w_fill();
                }
                if matches!(a, Agent::Codex | Agent::Claude) {
                    ui.text(l.t("multi_key")).text_size(13);
                    ui.text_input(&mut item.extra)
                        .aria_label(l.t("multi_key"))
                        .w_fill();
                    ui.text(l.t("mb_credentials"))
                        .text_size(12)
                        .w_fill()
                        .muted();
                }
                ui.text(l.t("route_models_ids")).text_size(13).font_medium();
                ui.text(l.t("route_models_help"))
                    .text_size(12)
                    .w_fill()
                    .muted();
                ui.textarea(&mut panel.batch)
                    .aria_label(l.t("route_models_ids"))
                    .placeholder(l.t("route_models_example"))
                    .multiline(3)
                    .max_rows(6)
                    .w_fill();
                if let Err(key) = item.set_models(&panel.batch) {
                    model_error = Some(key);
                    ui.text(l.t(key)).text_size(12).w_fill();
                } else if !item.models.is_empty() {
                    choose_model(ui, l.t("route_model"), &mut item.model, &item.models);
                    ui.text(l.t("mb_batch")).text_size(12).w_fill().muted();
                } else {
                    ui.text(l.t("route_models_default"))
                        .text_size(12)
                        .w_fill()
                        .muted();
                }
                ui.checkbox(&mut item.enabled, l.t("mb_switch"));
                ui.row().w_fill().gap(7).children(|ui| {
                    save = ui
                        .button(l.t("save"))
                        .primary()
                        .disabled(model_error.is_some())
                        .clicked();
                    cancel = ui.button(l.t("cancel")).ghost().clicked();
                });
            });
        if cancel {
            panel.note.clear();
            panel.batch.clear();
            return;
        }
        if save {
            match profile.save_preset(a, index, item.clone()) {
                Err(key) => panel.note = l.t(key).into(),
                Ok(()) => {
                    if self.store_providers(a, profile, panel) {
                        panel.batch.clear();
                        return;
                    }
                }
            }
        }
        panel.edit = Some((index, item));
    }

    pub(super) fn providers_panel(&mut self, ui: &mut Ui<'_>, a: Agent, panel: &mut Panel) {
        let l = self.data.lang;
        let mut profile = self.profile(a);
        let title = match a {
            Agent::Codex => format!("{} · {}", l.t("mb_presets"), l.t("protocol_responses")),
            Agent::Claude => format!("{} · {}", l.t("mb_presets"), l.t("protocol_messages")),
            Agent::Acp | Agent::Pi | Agent::Antigravity | Agent::OpenCode | Agent::Muse => {
                l.t("mb_acp_presets").to_string()
            }
            _ => l.t("mb_presets").to_string(),
        };
        let mut edit = None;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(title).font_semibold().w_fill().truncate();
            if panel.edit.is_none()
                && ui
                    .button(l.t("multi_add"))
                    .small()
                    .primary()
                    .icon(I::Plus)
                    .disabled(panel.probe.running())
                    .clicked()
            {
                edit = Some((
                    usize::MAX,
                    Entry {
                        enabled: profile.active().is_none(),
                        ..Default::default()
                    },
                ))
            }
        });
        ui.text(l.t(match a {
            Agent::Jcode => "multi_jcode_provider",
            Agent::Acp => "multi_acp_provider",
            Agent::Pi | Agent::Antigravity | Agent::OpenCode | Agent::Muse => {
                "backend_own_providers"
            }
            _ => "multi_provider_hint",
        }))
        .w_fill()
        .muted()
        .text_size(13);
        if a == Agent::Jcode {
            ui.text(l.t("mb_temp_profile"))
                .w_fill()
                .muted()
                .text_size(12);
        }
        if let Some((index, item)) = panel.edit.take() {
            self.preset_editor(ui, a, panel, profile, index, item);
            return;
        }
        let mut change = None;
        let fallback = self.data.agents.models.get(&a).cloned().unwrap_or_default();
        let default = Entry {
            name: l.t("mb_default").into(),
            enabled: profile.active().is_none(),
            model: fallback.clone(),
            ..Default::default()
        };
        panel.probe.poll();
        let busy = panel.probe.running();
        if a.features().model_probe && !profile.providers.is_empty() {
            ui.text(l.t("mb_manual_status"))
                .w_fill()
                .muted()
                .text_size(12);
        }
        let fill = crate::preferences::group_fill(ui.theme());
        for (index, p) in std::iter::once(&default)
            .chain(profile.providers.iter())
            .enumerate()
        {
            let idx = index.wrapping_sub(1);
            ui.key(index, |ui| {
                ui.column()
                    .w_fill()
                    .gap(7)
                    .p(14)
                    .rounded(9)
                    .bg(fill)
                    .children(|ui| {
                        ui.row().w_fill().gap(7).items_center().children(|ui| {
                            ui.text(&p.name).font_medium().w_fill().truncate();
                            if p.enabled {
                                ui.text(l.t("mb_active")).muted().text_size(12);
                            }
                            if index > 0 {
                                let mut enabled = p.enabled;
                                if ui
                                    .switch(&mut enabled, "")
                                    .aria_label(l.t("multi_enabled"))
                                    .disabled(busy)
                                    .changed()
                                {
                                    change = Some((idx, Some(enabled)));
                                }
                                if panel.confirm == Some(idx) {
                                    if ui
                                        .button(l.t("multi_remove"))
                                        .small()
                                        .danger()
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        change = Some((idx, None))
                                    }
                                    if ui.button(l.t("cancel")).small().ghost().clicked() {
                                        panel.confirm = None
                                    }
                                } else {
                                    if ui
                                        .button(l.t("multi_edit"))
                                        .small()
                                        .ghost()
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        edit = Some((idx, p.clone()))
                                    }
                                    if ui
                                        .button(l.t("multi_delete"))
                                        .small()
                                        .ghost()
                                        .disabled(busy)
                                        .clicked()
                                    {
                                        panel.confirm = Some(idx)
                                    }
                                }
                            }
                        });
                        if !p.value.is_empty() {
                            ui.text(&p.value).muted().text_size(12).w_fill().truncate();
                        }
                        if !p.extra.is_empty() {
                            let state = if credentials::has_env(&p.extra) {
                                "mb_env_ready"
                            } else {
                                "mb_env_missing"
                            };
                            ui.text(l.t(state)).muted().text_size(12).w_fill();
                        }
                        if p.models.len() > 1 {
                            ui.text(format!(
                                "{} ({}) · {}",
                                l.t("route_models_ids"),
                                p.models.len(),
                                p.models.join(", ")
                            ))
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                        }
                        let chosen = if p.model.is_empty() {
                            &fallback
                        } else {
                            &p.model
                        };
                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                            let label = if chosen.is_empty() {
                                l.t("auto")
                            } else {
                                chosen
                            };
                            let missing = !p.extra.is_empty() && !credentials::has_env(&p.extra);
                            let state = if missing {
                                "mb_unavailable"
                            } else {
                                panel.probe.status(
                                    index,
                                    chosen,
                                    a == Agent::Jcode && self.workspaces.temporary(&self.data.cwd),
                                )
                            };
                            let caption = if a == Agent::Acp {
                                format!("{} · {label}", l.t("route_model"))
                            } else {
                                format!("{} · {label} · {}", l.t("route_model"), l.t(state))
                            };
                            ui.text(caption).text_size(13).w_fill().truncate();
                            if a.builtin_acp()
                                && index == 0
                                && ui
                                    .button(l.t("mb_acp_test"))
                                    .small()
                                    .ghost()
                                    .disabled(busy)
                                    .clicked()
                            {
                                panel.note.clear();
                                panel.confirm = None;
                                panel.probe.handshake();
                            }
                            if a.features().model_probe || index == 0 {
                                let key = if a == Agent::Acp {
                                    "mb_acp_test"
                                } else {
                                    "route_test"
                                };
                                if ui
                                    .button(l.t(key))
                                    .aria_label(l.t(if index == 0 {
                                        key
                                    } else {
                                        "route_test_model"
                                    }))
                                    .small()
                                    .outline()
                                    .disabled(busy)
                                    .clicked()
                                {
                                    panel.note.clear();
                                    panel.confirm = None;
                                    panel.probe.confirm(index, chosen.clone());
                                }
                            }
                        });
                        panel.probe.render(ui, self, a, index, p);
                    });
            });
        }
        if let Some((idx, item)) = edit {
            panel.batch = item.model_ids().join("\n");
            panel.edit = Some((idx, item));
            panel.note.clear();
            panel.confirm = None;
            panel.probe.dismiss();
            ui.request_repaint();
        }
        if let Some((idx, on)) = change {
            match on {
                Some(true) => {
                    let mut item = profile.providers[idx].clone();
                    item.enabled = true;
                    if let Err(key) = profile.save_preset(a, idx, item) {
                        panel.note = l.t(key).into();
                        return;
                    }
                }
                Some(false) => profile.providers[idx].enabled = false,
                None => {
                    profile.providers.remove(idx);
                }
            }
            self.store_providers(a, profile, panel);
        }
    }
}

pub(super) fn choose_model(ui: &mut Ui<'_>, label: &str, model: &mut String, models: &[String]) {
    let items = models
        .iter()
        .map(|s| (s.as_str(), s.as_str()))
        .collect::<Vec<_>>();
    let mut selected = model.as_str();
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(label).text_size(13);
        ui.select(&mut selected, &items).aria_label(label).w_fill();
    });
    if model != selected {
        *model = selected.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_models_preserves_chosen_default_and_handles_legacy_profiles() {
        let mut p: Entry = serde_json::from_value(json!({"name":"demo","model":"legacy"})).unwrap();
        assert_eq!(p.model_ids(), ["legacy"]);
        p.set_models("alpha\nlegacy，ALPHA；lab/model,alpha")
            .unwrap();
        assert_eq!(p.models, ["alpha", "legacy", "ALPHA", "lab/model"]);
        assert_eq!(p.model, "legacy");
        p.set_models("alpha,lab/model").unwrap();
        assert_eq!(p.model, "alpha");
        for invalid in ["--help", "a b", "auto", "alpha,beta,\0", "bad\u{2028}id"] {
            assert_eq!(p.set_models(invalid), Err("route_models_invalid"));
            assert_eq!(p.models, ["alpha", "lab/model"]);
        }
    }

    #[test]
    fn saved_presets_are_exclusive_and_do_not_overwrite_other_settings() {
        let mut profile = Profile {
            instructions: "keep".into(),
            delivery: true,
            ..Default::default()
        };
        let mut p = Entry {
            name: "alpha".into(),
            enabled: true,
            ..Default::default()
        };
        p.set_models("a,b").unwrap();
        profile
            .save_preset(Agent::Codex, usize::MAX, p.clone())
            .unwrap();
        p.name = "beta".into();
        p.set_models("c,d").unwrap();
        profile
            .save_preset(Agent::Codex, usize::MAX, p.clone())
            .unwrap();
        assert_eq!(
            profile.save_preset(Agent::Codex, 0, p.clone()),
            Err("mb_bad_name")
        );
        let roundtrip: Profile =
            serde_json::from_value(serde_json::to_value(&profile).unwrap()).unwrap();
        assert_eq!(roundtrip.active().unwrap().model_ids(), ["c", "d"]);
        assert!(!roundtrip.providers[0].enabled);
        assert_eq!(roundtrip.instructions, "keep");
        assert!(roundtrip.delivery);
        p.enabled = false;
        profile.save_preset(Agent::Codex, 1, p).unwrap();
        assert!(profile.active().is_none());
    }

    #[test]
    fn testing_another_backends_saved_model_requires_confirmation() {
        use crate::tests::{click_control, click_named, preview};
        use cpui::{Context, Offscreen};
        let temp = tempfile::tempdir().unwrap();
        let mut app = Deck::new();
        app.file = Some(temp.path().into());
        app.data.cwd = temp.path().into();
        app.data.lang = Lang::Zh;
        let exe = temp.path().join("example.exe");
        std::fs::write(&exe, []).unwrap();
        let a = Agent::Claude;
        app.data.agents.paths.insert(a, exe);
        let mut profile = Profile::default();
        let mut preset = Entry {
            name: "Atlas".into(),
            enabled: true,
            ..Default::default()
        };
        preset.set_models("demo-small,demo-large").unwrap();
        profile.save_preset(a, usize::MAX, preset).unwrap();
        app.data.agents.profiles.insert(a, profile);
        let mut theme = crate::theme(false);
        theme.motion = 0.;
        let mut ctx = Context::new(theme);
        let mut canvas = Offscreen::new(1180., 790., 1.).unwrap();
        ctx.frame(&mut canvas, &mut app);
        ctx.input.push_shortcut(crate::Shortcut::command(','));
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        click_named(
            &mut ctx,
            &mut canvas,
            &mut app,
            &format!("{} · {}", Lang::Zh.t("settings"), a.name()),
        );
        click_control(&mut ctx, &mut canvas, &mut app, "manage");
        click_control(&mut ctx, &mut canvas, &mut app, "route_test_model");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        ctx.input.pointer = None;
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-model-confirm");
        app.data.lang = Lang::En;
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-model-confirm-en");
        app.data.lang = Lang::Zh;
        for _ in 0..4 {
            ctx.frame(&mut canvas, &mut app);
        }
        assert!(
            ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some(Lang::Zh.t("mb_test")))
        );
        assert!(!app.agents.configs[&a].probe.running());
        assert_eq!(app.agent(), Agent::CodeWhale);
        click_control(&mut ctx, &mut canvas, &mut app, "cancel");
        click_control(&mut ctx, &mut canvas, &mut app, "multi_edit");
        for _ in 0..3 {
            ctx.frame(&mut canvas, &mut app);
        }
        preview(&canvas, "prefs-model-edit");
        assert_eq!(app.agents.configs[&a].batch, "demo-small\ndemo-large");
        assert_eq!(app.agent_profile_summary(a), "Atlas · demo-small");
    }

    #[test]
    fn endpoints_and_provider_ids_are_validated_before_launch() {
        let mut entry = Entry {
            name: "provider".into(),
            extra: "EXAMPLE_KEY".into(),
            ..Default::default()
        };
        for valid in [
            "https://provider.example/v1",
            "http://127.0.0.1:9001",
            "http://localhost:123/v1",
            "http://[::1]:8080/v1",
        ] {
            entry.value = valid.into();
            assert!(entry.valid("config", Agent::Codex), "{valid}");
        }
        for invalid in [
            "https://",
            "https://name:key@host",
            "http://localhost.example:443",
            "http://example.org",
            "https://host/?token=secret",
            "https://host/#secret",
            "https://host:65536",
            "http://localhost:bad",
        ] {
            entry.value = invalid.into();
            assert!(!entry.valid("config", Agent::Claude), "{invalid}");
        }
        entry.value = "https://provider.example".into();
        for key in ["sk-fake", "a=b", "123", "KEY NAME", ""] {
            entry.extra = key.into();
            assert!(!entry.valid("config", Agent::Codex));
        }
        for id in ["profile:", "profile:--flag", "--flag", "bad\nname"] {
            entry.value = id.into();
            assert!(!entry.valid("config", Agent::Jcode))
        }
        entry.value = "profile:team".into();
        assert!(entry.valid("config", Agent::Jcode));
        assert!(!entry.valid("config", Agent::Acp));
    }
}
