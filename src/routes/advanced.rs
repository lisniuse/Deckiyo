//! Provider-scoped fields from CodeWhale's ProviderConfigToml.
use super::*;
use std::collections::HashSet;
use toml_edit::{DocumentMut, Item, Table, TableLike, value};

const WINDOW: &[&str] = &[
    "context_window",
    "contextWindow",
    "context_window_tokens",
    "contextWindowTokens",
    "context_length",
    "contextLength",
];
const WINDOWS: &[&str] = &["model_context_windows", "modelContextWindows"];

#[derive(Default, Clone, PartialEq)]
struct Pair {
    name: String,
    value: String,
    // Existing header values stay on disk. An empty edit keeps the stored value.
    stored: bool,
}
#[derive(Default, Clone, PartialEq)]
pub(super) struct Advanced {
    window: String,
    windows: Vec<Pair>,
    headers: Vec<Pair>,
    env: String,
    auth: String,
    suffix: String,
    vendor: String,
    mode: String,
    profile: String,
    http: bool,
    tls: bool,
}

fn lookup<'a>(item: &'a Item, keys: &[&str]) -> Option<&'a Item> {
    keys.iter().find_map(|k| item.get(k))
}
fn pairs(item: Option<&Item>, headers: bool) -> Vec<Pair> {
    item.and_then(Item::as_table_like)
        .into_iter()
        .flat_map(|v| v.iter())
        .map(|(key, value)| Pair {
            name: key.into(),
            value: if headers {
                String::new()
            } else {
                value
                    .as_integer()
                    .map(|n| n.to_string())
                    .unwrap_or_default()
            },
            stored: headers,
        })
        .collect()
}

impl Advanced {
    pub(super) fn read(item: &Item) -> Self {
        let string = |s: &str| {
            item.get(s)
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let flag = |s: &str| item.get(s).and_then(Item::as_bool) == Some(true);
        Self {
            window: lookup(item, WINDOW)
                .and_then(Item::as_integer)
                .map(|n| n.to_string())
                .unwrap_or_default(),
            windows: pairs(lookup(item, WINDOWS), false),
            headers: pairs(item.get("http_headers"), true),
            env: string("api_key_env"),
            auth: string("auth_mode"),
            suffix: string("path_suffix"),
            vendor: string("vendor"),
            mode: string("mode"),
            profile: string("responses_profile"),
            http: flag("allow_insecure_http"),
            tls: flag("insecure_skip_tls_verify"),
        }
    }
    pub(super) fn models(&self) -> impl Iterator<Item = &String> {
        self.windows.iter().map(|row| &row.name)
    }
    pub(super) fn uses_env(&self) -> bool {
        !self.env.trim().is_empty()
    }
    pub(super) fn keyless(&self) -> bool {
        self.auth == "none"
    }
    pub(super) fn insecure(&self) -> bool {
        self.http || self.tls
    }
    pub(super) fn validate(&self, l: Lang) -> Result<(), String> {
        let number = |s: &str| s.trim().parse::<std::num::NonZeroU32>().is_ok();
        let mut seen = HashSet::new();
        if (!self.window.trim().is_empty() && !number(&self.window))
            || self.windows.iter().any(|r| {
                let id = r.name.trim();
                id.is_empty()
                    || id.eq_ignore_ascii_case("auto")
                    || id.chars().any(|c| c.is_control() || c.is_whitespace())
                    || !seen.insert(id)
                    || !number(&r.value)
            })
        {
            return Err(l.t("route_bad_limit").into());
        }
        let env = self.env.trim();
        if env
            .bytes()
            .enumerate()
            .any(|(i, c)| !(c.is_ascii_alphabetic() || c == b'_' || i > 0 && c.is_ascii_digit()))
        {
            return Err(l.t("route_bad_env").into());
        }
        let suffix = self.suffix.trim();
        if !suffix.is_empty()
            && (!suffix.starts_with('/')
                || suffix.starts_with("//")
                || suffix.contains(['?', '#', '\\'])
                || suffix.chars().any(|c| c.is_control() || c.is_whitespace()))
        {
            return Err(l.t("route_bad_suffix").into());
        }
        if self
            .vendor
            .trim()
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(l.t("route_bad_vendor").into());
        }
        let mut names = HashSet::new();
        for h in &self.headers {
            let k = h.name.trim();
            if k.is_empty()
                || !names.insert(k.to_ascii_lowercase())
                || !k
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
                || (!h.stored && h.value.trim().is_empty())
                || h.value.chars().any(char::is_control)
            {
                return Err(l.t("route_bad_header").into());
            }
        }
        Ok(())
    }
    pub(super) fn write(&self, table: &mut dyn TableLike, l: Lang) -> Result<(), String> {
        self.validate(l)?;
        for (k, s) in [
            ("api_key_env", &self.env),
            ("auth_mode", &self.auth),
            ("path_suffix", &self.suffix),
            ("vendor", &self.vendor),
            ("mode", &self.mode),
            ("responses_profile", &self.profile),
        ] {
            if s.trim().is_empty() {
                table.remove(k);
            } else {
                table.insert(k, value(s.trim()));
            }
        }
        for (k, b) in [
            ("allow_insecure_http", self.http),
            ("insecure_skip_tls_verify", self.tls),
        ] {
            if b || table.contains_key(k) {
                table.insert(k, value(b));
            }
        }
        for &k in WINDOW.iter().chain(WINDOWS) {
            table.remove(k);
        }
        if let Ok(n) = self.window.trim().parse::<u32>() {
            table.insert(WINDOW[0], value(i64::from(n)));
        }
        if !self.windows.is_empty() {
            let mut windows = Table::new();
            for p in &self.windows {
                let n = p
                    .value
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| l.t("route_bad_limit"))?;
                windows.insert(p.name.trim(), value(i64::from(n)));
            }
            table.insert(WINDOWS[0], value(windows.into_inline_table()));
        }
        let old = table.remove("http_headers");
        if !self.headers.is_empty() {
            let mut headers = Table::new();
            for p in &self.headers {
                let k = p.name.trim();
                let v = if p.stored && p.value.is_empty() {
                    old.as_ref()
                        .and_then(|t| t.get(k))
                        .and_then(Item::as_str)
                        .ok_or(l.t("route_conflict"))?
                } else {
                    p.value.trim()
                };
                headers.insert(k, value(v));
            }
            table.insert("http_headers", value(headers.into_inline_table()));
        }
        Ok(())
    }
}

pub(super) fn table_id(id: &str) -> String {
    id.to_ascii_lowercase().replace('-', "_")
}

impl Provider {
    pub(super) fn entry<'a>(&self, doc: &'a DocumentMut) -> Option<&'a Item> {
        let tables = doc.get("providers")?;
        tables.get(&self.id).or_else(|| {
            if self.custom {
                None
            } else {
                tables.get(table_id(&self.id))
            }
        })
    }
    pub(super) fn fingerprint(&self, doc: &DocumentMut) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};
        self.entry(doc).map(|item| {
            let mut snapshot = DocumentMut::new();
            snapshot["entry"] = item.clone();
            self.snapshot_models(doc, &mut snapshot);
            Sha256::digest(snapshot.to_string().as_bytes()).into()
        })
    }
    pub(super) fn stage_provider(&self, doc: &mut DocumentMut, l: Lang) -> Result<(), String> {
        let providers = doc.entry("providers").or_insert(Item::Table(Table::new()));
        let inline = providers.is_inline_table();
        let tables = providers.as_table_like_mut().ok_or(l.t("route_error"))?;
        let id = if self.custom || tables.contains_key(&self.id) {
            self.id.clone()
        } else {
            table_id(&self.id)
        };
        if !tables.contains_key(&id) {
            let item = if inline {
                value(toml_edit::InlineTable::new())
            } else {
                Item::Table(Table::new())
            };
            tables.insert(&id, item);
        }
        let entry = tables
            .get_mut(&id)
            .and_then(Item::as_table_like_mut)
            .ok_or(l.t("route_error"))?;
        // Stage dependent fields together. A new URL or profile can be invalid
        // with the previous transport settings or wire protocol.
        if self.custom {
            entry.insert("kind", value("openai-compatible"));
        }
        if self.advanced_changed {
            self.advanced.write(entry, l)?;
        }
        if self.wire_changed {
            if !self.choices().contains(&self.selected_wire.as_str()) {
                return Err(l.t("route_invalid").into());
            }
            for key in WIRE_KEYS {
                entry.remove(key);
            }
            if self.selected_wire != "responses" && entry.contains_key("responses_profile") {
                return Err(l.t("protocol_profile_conflict").into());
            }
            if !self.selected_wire.is_empty() {
                entry.insert("wire", value(&self.selected_wire));
            }
        }
        if !self.url.is_empty() && self.url != self.endpoint() {
            entry.insert("base_url", value(&self.url));
        } else if !self.custom {
            entry.remove("base_url");
        }
        entry.insert("model", value(&self.model));
        Ok(())
    }
}

fn field(ui: &mut Ui<'_>, label: &str, text: &mut String, placeholder: &str) -> bool {
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        ui.text(label).w_fill().text_size(13);
        ui.text_input(text)
            .aria_label(label)
            .placeholder(placeholder)
            .w(185)
            .clearable()
            .changed()
    })
}

fn choice(ui: &mut Ui<'_>, label: &str, text: &mut String, options: &[(&str, &str)]) -> bool {
    ui.row().w_fill().gap(10).items_center().children(|ui| {
        ui.text(label).w_fill().text_size(13);
        let mut items = options.to_vec();
        let old = text.clone();
        if !items.iter().any(|(k, _)| *k == old) {
            items.push((&old, &old));
        }
        let mut key = old.as_str();
        if ui
            .select(&mut key, &items)
            .aria_label(label)
            .w(185)
            .changed()
        {
            *text = key.into();
            true
        } else {
            false
        }
    })
}
fn rows_editor(ui: &mut Ui<'_>, l: Lang, rows: &mut Vec<Pair>, headers: bool, model: &str) -> bool {
    let mut changed = false;
    let mut remove = None;
    for (index, item) in rows.iter_mut().enumerate() {
        ui.key(index, |ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let name = l.t(if headers { "route_hname" } else { "model_id" });
                changed |= ui
                    .text_input(&mut item.name)
                    .aria_label(name)
                    .placeholder(name)
                    .disabled(item.stored)
                    .w_fill()
                    .changed();
                let label = l.t(if headers {
                    "route_hvalue"
                } else {
                    "route_limit_value"
                });
                let input = ui
                    .text_input(&mut item.value)
                    .aria_label(label)
                    .placeholder(if item.stored {
                        l.t("route_keep_header")
                    } else {
                        label
                    });
                changed |= if headers {
                    input.password().w_fill().changed()
                } else {
                    input.w(126).changed()
                };
                if icon(
                    ui,
                    I::Close,
                    l.t(if headers {
                        "route_rm_header"
                    } else {
                        "route_rm_limit"
                    }),
                ) {
                    remove = Some(index);
                }
            });
        });
    }
    if let Some(i) = remove {
        rows.remove(i);
        changed = true;
    }
    if ui
        .button(l.t(if headers {
            "route_add_header"
        } else {
            "route_new_limit"
        }))
        .icon(I::Plus)
        .small()
        .outline()
        .clicked()
    {
        let name = if !headers && !rows.iter().any(|x| x.name == model) {
            model.into()
        } else {
            String::new()
        };
        rows.push(Pair {
            name,
            ..Default::default()
        });
        changed = true;
    }
    changed
}
fn card(ui: &mut Ui<'_>, title: &str, contents: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(10)
        .p(14)
        .rounded(10)
        .bordered()
        .bg(t.surface)
        .children(|ui| {
            ui.text(title).font_semibold();
            contents(ui);
        });
}

impl Provider {
    pub(super) fn advanced_form(&mut self, ui: &mut Ui<'_>, l: Lang) -> bool {
        let a = &mut self.advanced;
        let mut changed = false;
        card(ui, l.t("route_limits"), |ui| {
            changed |= field(ui, l.t("route_default_ctx"), &mut a.window, l.t("auto"));
            ui.text(l.t("route_limits_note"))
                .muted()
                .text_size(12)
                .w_fill();
            changed |= rows_editor(ui, l, &mut a.windows, false, &self.model);
        });
        card(ui, l.t("route_auth_section"), |ui| {
            if self.api_key || self.keyless || self.custom {
                changed |= choice(
                    ui,
                    l.t("route_auth_mode"),
                    &mut a.auth,
                    &[
                        ("", l.t("default")),
                        ("api_key", l.t("route_auth_api")),
                        ("none", l.t("route_auth_off")),
                    ],
                );
                if !a.keyless() {
                    changed |= field(ui, l.t("route_env"), &mut a.env, l.t("default"));
                    ui.text(l.t("route_env_note"))
                        .text_size(12)
                        .muted()
                        .w_fill();
                }
            }
            changed |= field(ui, l.t("route_suffix"), &mut a.suffix, l.t("default"));
            if self.id == "openrouter" {
                changed |= field(ui, l.t("route_vendor"), &mut a.vendor, l.t("auto"));
            }
            if self.id == "xiaomi-mimo" {
                changed |= choice(
                    ui,
                    l.t("route_mimo"),
                    &mut a.mode,
                    &[
                        ("", l.t("default")),
                        ("token-plan-sgp", "token-plan-sgp"),
                        ("token-plan-cn", "token-plan-cn"),
                        ("token-plan-ams", "token-plan-ams"),
                        ("pay-as-you-go", "pay-as-you-go"),
                    ],
                );
            }
            if (self.custom || self.id == "custom")
                && (self.selected_wire == "responses" || !a.profile.is_empty())
            {
                changed |= choice(
                    ui,
                    l.t("route_profile"),
                    &mut a.profile,
                    &[("", l.t("default")), ("standard", "standard")],
                );
            }
        });
        card(ui, l.t("route_headers"), |ui| {
            ui.text(l.t("route_headers_help"))
                .text_size(12)
                .muted()
                .w_fill();
            changed |= rows_editor(ui, l, &mut a.headers, true, "");
        });
        card(ui, l.t("route_security"), |ui| {
            for (key, flag) in [("route_http", &mut a.http), ("route_tls", &mut a.tls)] {
                ui.row().w_fill().items_center().gap(12).children(|ui| {
                    ui.text(l.t(key)).text_size(13).w_fill();
                    changed |= ui.switch(flag, "").aria_label(l.t(key)).changed();
                });
            }
            if a.insecure() {
                let warning = ui.theme().danger;
                ui.text(l.t("route_insecure"))
                    .text_color(warning)
                    .text_size(12)
                    .w_fill();
            }
        });
        self.advanced_changed |= changed;
        changed
    }
}

#[cfg(test)]
impl Advanced {
    pub(super) fn mock_header(&mut self) {
        self.headers.push(Pair {
            name: "X-Project".into(),
            value: "original".into(),
            stored: false,
        });
    }
    pub(super) fn mock_profile(&mut self) {
        self.profile = "standard".into();
    }
}

#[test]
fn reject_duplicate_headers_and_control_characters() {
    let mut a = Advanced::default();
    a.mock_header();
    a.mock_header();
    a.headers[1].name = "x-project".into();
    assert!(a.validate(Lang::En).is_err());
    a.headers.pop();
    a.headers[0].value = "abc\r\nExample: true".into();
    assert!(a.validate(Lang::En).is_err());
}
