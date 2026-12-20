use super::*;
use std::sync::LazyLock;
// The manifest describes which rows exist. These resources only translate them.
static ENGINE_CHOICES: LazyLock<BTreeMap<String, BTreeMap<String, String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../locales/engine-options.json")).unwrap()
});
type Labels = BTreeMap<String, [String; 5]>;
static LABELS: LazyLock<Labels> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../locales/codewhale.json")).unwrap());
static VALUES: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../locales/values.zh-CN.json")).unwrap()
});
const GROUPS: [(&str, I); 10] = [
    ("models", I::Cube),
    ("access", I::ShieldCheck),
    ("display", I::Palette),
    ("input", I::Keyboard),
    ("history", I::History),
    ("layout", I::SplitView),
    ("alerts", I::Bell),
    ("network", I::Globe),
    ("extensions", I::Plug),
    ("other", I::Info),
];
pub(super) fn describe(key: &str, l: Lang) -> (&str, &str, &str) {
    let Some(parts) = LABELS.get(key) else {
        return ("other", key, "");
    };
    let i = if l == Lang::Zh { 1 } else { 2 };
    (&parts[0], &parts[i], &parts[i + 2])
}
pub(super) fn localized(v: &str, l: Lang) -> String {
    if v.is_empty() {
        return l.t("unset").into();
    }
    if l == Lang::Zh {
        VALUES.get(v).cloned().unwrap_or_else(|| v.to_owned())
    } else if v.starts_with("zh-") || v == "en" {
        VALUES.get(v).cloned().unwrap_or_else(|| v.to_owned())
    } else if v.contains('/') || v.contains('\\') || v.contains('.') || v.contains('#') {
        v.into()
    } else {
        let mut out = v.replace('-', " ");
        if let Some(ch) = out.get_mut(0..1) {
            ch.make_ascii_uppercase();
        }
        out
    }
}
fn clean(v: &V) -> String {
    let text = label(v);
    serde_json::from_str::<String>(&text).unwrap_or(text)
}
fn is_secret(key: &str) -> bool {
    let key = key.to_lowercase();
    [
        "api_key",
        "apikey",
        "password",
        "secret",
        "bearer",
        "auth_token",
        "access_token",
        "refresh_token",
        "private_key",
    ]
    .iter()
    .any(|word| key.contains(word))
}
fn editable(row: &V, kind: &str) -> bool {
    let k = val(row, "key");
    if matches!(k, "model" | "provider" | "base_url") {
        return true;
    }
    !k.starts_with("features.")
        && !is_secret(k)
        && !matches!(kind, "diagnostic" | "action" | "session")
        && !val(row, "file").is_empty()
        && !k.starts_with("managed_")
}
fn editor(
    ui: &mut Ui<'_>,
    row: &V,
    meta: &V,
    data: &V,
    store: &state::Store,
    models: &[String],
    value: &mut String,
) {
    let l = store.lang;
    let key = val(row, "key");
    let title = describe(key, l).1;
    let typ = val(row, "type");
    if typ == "bool" {
        let mut v = value == "true";
        if ui.switch(&mut v, "").aria_label(title).changed() {
            *value = v.to_string();
        }
        return;
    }
    if matches!(typ, "int" | "float") {
        let lower = meta["minimum"].as_f64().unwrap_or(0.);
        let upper = meta["maximum"].as_f64().unwrap_or(2_147_483_647.);
        let mut n = value.parse::<f64>().unwrap_or(lower);
        if upper <= 100.
            && ui.window_size().0 > 1080.
            && ui
                .slider(&mut n, lower..=upper)
                .step(1.)
                .w(86)
                .aria_label(title)
                .changed()
        {
            *value = n.to_string();
        }
        if ui
            .number_input(&mut n, lower..=upper)
            .decimals(if typ == "int" { 0 } else { 1 })
            .step(1.)
            .w(100)
            .aria_label(title)
            .changed()
        {
            *value = n.to_string();
        }
        let suffix = if key.ends_with("_secs") {
            l.t("unit_sec")
        } else if key.ends_with("_ms") {
            l.t("unit_ms")
        } else if key.ends_with("_mb") {
            "MB"
        } else if key.ends_with("_percent") {
            "%"
        } else {
            ""
        };
        if !suffix.is_empty() {
            ui.text(suffix).text_size(12).muted();
        }
        return;
    }
    let mut choices = array(&row["allowed_values"])
        .iter()
        .map(label)
        .collect::<Vec<_>>();
    if choices.is_empty() {
        choices = array(&meta["enum"]).iter().map(label).collect();
    }
    if key == "locale" {
        let languages = &ENGINE_CHOICES["locale"];
        let mut opts = languages
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    if k == "auto" {
                        l.t("auto").to_string()
                    } else {
                        v.clone()
                    },
                )
            })
            .collect::<Vec<_>>();
        if !languages.contains_key(value) {
            opts.push((value.clone(), value.clone()));
        }
        ui.select(value, &opts).w(159).aria_label(title);
        return;
    }
    if key == "approval_policy" {
        choices = [
            "ask",
            "on-request",
            "untrusted",
            "auto-review",
            "suggest",
            "accept-edits",
            "auto",
            "never",
        ]
        .map(String::from)
        .into();
    }
    if key == "sandbox_mode" {
        choices = [
            "read-only",
            "workspace-write",
            "external-sandbox",
            "danger-full-access",
        ]
        .map(String::from)
        .into();
    }
    if !choices.is_empty() {
        let mut opts = choices
            .into_iter()
            .map(|v| {
                let text = localized(&v, l);
                (v, text)
            })
            .collect::<Vec<_>>();
        if !opts.iter().any(|(v, _)| v == value) {
            opts.insert(0, (value.clone(), localized(value, l)));
        }
        ui.select(value, &opts).w(159).aria_label(title);
        return;
    }
    if matches!(key, "whale_color" | "background_color") {
        let hex = u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(0x3874ca);
        let mut color = c(hex);
        if ui.color_picker(&mut color).changed() {
            let byte = |v: f32| (v * 255.).round() as u8;
            *value = format!(
                "#{:02X}{:02X}{:02X}",
                byte(color.r),
                byte(color.g),
                byte(color.b)
            );
        }
        ui.text_input(value)
            .w(105)
            .placeholder("#RRGGBB")
            .aria_label(title);
        return;
    }
    let file = matches!(key, "mcp_config_path" | "notifications.sound_file");
    let suggestions = match key {
        "model" | "fast_model" | "default_model" => models
            .iter()
            .map(|s| (s.clone(), s.clone()))
            .collect::<Vec<_>>(),
        "provider" | "default_provider" => array(&data["providers"])
            .iter()
            .map(|p| (val(p, "id").to_string(), val(p, "label").to_owned()))
            .collect(),
        "theme" => ENGINE_CHOICES["theme"]
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        _ => vec![],
    };
    if file && let Some(path) = ui.file_dialog_result(("cfg", key)).and_then(|v| v.first()) {
        *value = path.to_string_lossy().into_owned();
    }
    ui.text_input(value)
        .w(if file || !suggestions.is_empty() {
            142
        } else {
            175
        })
        .aria_label(title)
        .placeholder(l.t("unset"));
    if file && icon(ui, I::FolderOpen, l.t("pick_file")) {
        ui.show_file_dialog(("cfg", key), FileDialog::open_file().title(title));
    }
    if !suggestions.is_empty() {
        let button = ui
            .button(l.t("choose"))
            .icon(I::ChevronDown)
            .ghost()
            .icon_only()
            .response();
        ui.dropdown_menu(&button).children(|ui| {
            for (id, name) in &suggestions {
                if ui
                    .menu_item(name)
                    .icon(if id == value { I::Check } else { I::Cube })
                    .clicked()
                {
                    value.clone_from(id);
                }
            }
        });
    }
}
impl Hub {
    pub(super) fn preferences(&mut self, ui: &mut Ui<'_>, store: &state::Store, models: &[String]) {
        let l = store.lang;
        let t = ui.theme();
        let entries = array(&self.data["effective"]);
        let busy = self.loading.is_some() || store.any_running();
        if !val(&self.data, "cfg_error").is_empty() {
            ui.text(val(&self.data, "cfg_error")).selectable().w_fill();
        }
        if self.data["skill_scan_error"] == true {
            ui.text(l.t("toml_failed")).text_color(t.danger).w_fill();
        }
        let mut next = None;
        let query = self.query.trim().to_lowercase();
        let narrow = ui.window_size().0 < 995.;
        if self.group.is_empty() {
            self.group = "models";
        }
        ui.row().fill().items_start().children(|ui| {
            ui.scroll()
                .h_fill()
                .w(if narrow { 145 } else { 174 })
                .px(10)
                .gap(4)
                .children(|ui| {
                    for (group, i) in GROUPS {
                        let active = self.group == group && query.is_empty();
                        let fg = if active {
                            if store.dark { t.ring } else { t.accent }
                        } else {
                            t.foreground
                        };
                        let r = ui
                            .row()
                            .gap(9)
                            .w_fill()
                            .px(10)
                            .h(36)
                            .rounded(7)
                            .bg(if active {
                                t.accent.alpha(0.105)
                            } else {
                                t.background
                            })
                            .hover(|s| s.bg(t.muted))
                            .children_with_response(|ui| {
                                ui.icon(i).size(16).text_color(fg);
                                ui.text(l.t(if group == "history" { "memory" } else { group }))
                                    .text_color(fg)
                                    .text_size(13)
                                    .w_fill()
                                    .truncate();
                            })
                            .1;
                        if hit(ui, r) {
                            self.group = group;
                            self.query.clear();
                        }
                    }
                });
            ui.column().w(1).h_fill().bg(t.border);
            let mut rows = entries
                .iter()
                .filter(|v| {
                    let key = val(v, "key");
                    let (group, name, help) = describe(key, l);
                    if query.is_empty() {
                        return group == self.group;
                    }
                    [key, name, help, group]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
                })
                .collect::<Vec<_>>();
            rows.sort_by_key(|r| ORDER.get(val(r, "key")).copied().unwrap_or(usize::MAX));
            ui.key(("group", self.group, query.as_str()), |ui| {
                ui.scroll()
                    .fill()
                    .px(if narrow { 12 } else { 22 })
                    .pb(20)
                    .children(|ui| {
                        if rows.is_empty() && self.loading.is_none() {
                            ui.text(l.t("no_match")).muted();
                        }
                        let mut prev = "";
                        for row in rows {
                            let key = val(row, "key");
                            let (group, title, desc) = describe(key, l);
                            let kind = array(&self.data["config"])
                                .iter()
                                .find(|v| val(v, "key") == key)
                                .map(|v| val(v, "row_kind"))
                                .unwrap_or_default();
                            let can = editable(row, kind);
                            let change = |value: Option<String>| {
                                if key == SKILL_SCAN {
                                    Change::SkillScan {
                                        file: val(row, "file").into(),
                                        expected: row["stored"].as_bool(),
                                        value: value.map(|s| s == "true"),
                                    }
                                } else {
                                    Change::Setting {
                                        key: key.into(),
                                        value,
                                    }
                                }
                            };
                            let base = if is_secret(key) {
                                "••••".into()
                            } else {
                                clean(&row["effective_value"])
                            };
                            let meta = &self.data["schema"][key];
                            if prev != group {
                                prev = group;
                                let g = GROUPS
                                    .iter()
                                    .find(|(k, _)| *k == group)
                                    .map(|g| g.0)
                                    .unwrap_or("other");
                                ui.row().w_fill().pt(5).pb(13).gap(8).children(|ui| {
                                    ui.text(l.t(if g == "history" { "memory" } else { g }))
                                        .font_semibold()
                                        .text_size(18);
                                });
                            } else {
                                line(ui);
                            }
                            ui.key(key, |ui| {
                                let mut value =
                                    self.edits.get(key).cloned().unwrap_or_else(|| base.clone());
                                ui.row().w_fill().py(13).gap(8).children(|ui| {
                                    ui.column().w_fill().gap(5).children(|ui| {
                                        ui.text(title).font_medium().w_fill();
                                        if !desc.is_empty() {
                                            ui.text(desc)
                                                .text_size(12)
                                                .line_height(17)
                                                .muted()
                                                .w_fill();
                                        }
                                    });
                                    if can {
                                        editor(
                                            ui, row, meta, &self.data, store, models, &mut value,
                                        );
                                    } else {
                                        let info = if base.is_empty() {
                                            l.t("readonly").into()
                                        } else {
                                            base.clone()
                                        };
                                        ui.column().max_w(if narrow { 115 } else { 192 }).children(
                                            |ui| {
                                                ui.text(info)
                                                    .muted()
                                                    .text_size(12)
                                                    .line_clamp(2)
                                                    .selectable();
                                            },
                                        );
                                    }
                                    if icon(ui, I::Info, l.t("view_metadata")) {
                                        if self.item == key {
                                            self.item.clear();
                                        } else {
                                            self.item = key.to_owned();
                                        }
                                    }
                                });
                                if self.item == key {
                                    ui.column()
                                        .p(10)
                                        .gap(6)
                                        .w_fill()
                                        .rounded(8)
                                        .bg(crate::chrome::panel_fill(t))
                                        .children(|ui| {
                                            ui.text(key).mono().text_size(12).selectable().w_fill();
                                            ui.text(format!(
                                                "{}  {}   ·   {}  {}",
                                                l.t("source"),
                                                localized(val(row, "source"), l),
                                                l.t("default"),
                                                localized(&clean(&row["default"]), l)
                                            ))
                                            .text_size(12)
                                            .w_fill();
                                            ui.text(format!("{}  {}", l.t("current"), base))
                                                .w_fill()
                                                .selectable()
                                                .text_size(12);
                                            if can
                                                && row["modified"] == true
                                                && ui
                                                    .button(l.t("reset"))
                                                    .icon(I::RotateCcw)
                                                    .small()
                                                    .disabled(busy)
                                                    .clicked()
                                            {
                                                next = Some(change(None));
                                            }
                                        });
                                }
                                if value != base {
                                    ui.row().w_fill().pb(8).gap(6).children(|ui| {
                                        ui.text(format!(
                                            "{} → {}",
                                            short(&localized(&base, l), 19),
                                            short(&localized(&value, l), 19)
                                        ))
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .truncate();
                                        if ui.button(l.t("discard")).ghost().small().clicked() {
                                            value = base.clone();
                                        }
                                        if ui
                                            .button(l.t("apply"))
                                            .primary()
                                            .small()
                                            .disabled(busy)
                                            .clicked()
                                        {
                                            next = Some(change(Some(value.clone())));
                                        }
                                    });
                                }
                                if base == value {
                                    self.edits.remove(key);
                                } else {
                                    self.edits.insert(key.into(), value);
                                }
                            });
                        }
                    })
            });
        });
        if let Some(a) = next {
            self.confirm(ui, a);
        }
    }
}
static ORDER: LazyLock<BTreeMap<&str, usize>> = LazyLock::new(|| {
    let keys: Vec<&str> =
        serde_json::from_str(include_str!("../../locales/settings-order.json")).unwrap();
    keys.into_iter().enumerate().map(|(n, k)| (k, n)).collect()
});
