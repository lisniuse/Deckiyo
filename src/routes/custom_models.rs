//! CodeWhale's custom_models entries are scoped to an exact provider and endpoint.
use super::*;
use std::collections::HashSet;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

const KEY: &str = "custom_models";
const DIALOG: &str = "add-provider-models";

#[derive(Clone, Default)]
pub(super) struct ModelList {
    pub(super) ids: Vec<String>,
    original_url: String,
    changed: bool,
}

#[derive(Default)]
pub(super) struct ModelInput {
    pub(super) text: String,
    focus: bool,
}

// Match CodeWhale's catalog normalization, preserving path and model ID case.
fn endpoint(url: &str) -> String {
    let raw = url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = raw.split_once("://") else {
        return raw.to_owned();
    };
    let scheme = scheme.to_ascii_lowercase();
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.to_ascii_lowercase();
    let port = if scheme == "https" { ":443" } else { ":80" };
    format!(
        "{scheme}://{}{path}",
        host.strip_suffix(port).unwrap_or(&host)
    )
}

fn belongs(row: &Table, provider: &str, url: &str) -> bool {
    row.get("provider").and_then(Item::as_str) == Some(provider)
        && row
            .get("base_url")
            .and_then(Item::as_str)
            .is_some_and(|v| endpoint(v) == url)
}

fn records(doc: &DocumentMut) -> Option<ArrayOfTables> {
    doc.get(KEY)?.clone().into_array_of_tables().ok()
}

fn model_id(row: &Table) -> &str {
    row.get("id").and_then(Item::as_str).unwrap_or_default()
}

const MODEL_SEPARATORS: [char; 8] = ['\n', '\r', ',', '，', ';', '；', '、', '\t'];

pub(crate) fn valid_model_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('-')
        && !id.eq_ignore_ascii_case("auto")
        && !id.contains(MODEL_SEPARATORS)
        && !id.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub(crate) fn parse<'a>(
    text: &'a str,
    existing: &'a [String],
) -> Result<(Vec<&'a str>, usize), ()> {
    let mut seen: HashSet<_> = existing.iter().map(String::as_str).collect();
    let mut ids = Vec::new();
    let mut duplicates = 0;
    for id in text
        .split(MODEL_SEPARATORS)
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        if !valid_model_id(id) {
            return Err(());
        }
        if seen.insert(id) {
            ids.push(id);
        } else {
            duplicates += 1;
        }
    }
    Ok((ids, duplicates))
}

impl Provider {
    pub(super) fn supports_models(&self) -> bool {
        self.custom || self.id == "custom"
    }

    pub(super) fn read_models(&mut self, doc: &DocumentMut) {
        if !self.supports_models() {
            return;
        }
        self.manual.original_url = endpoint(&self.url);
        if let Some(rows) = records(doc) {
            let mut known: HashSet<_> = self.models.iter().cloned().collect();
            for row in rows
                .iter()
                .filter(|row| belongs(row, &self.id, &self.manual.original_url))
            {
                let id = model_id(row);
                if !id.is_empty() {
                    self.manual.ids.push(id.to_owned());
                    if known.insert(id.to_owned()) {
                        self.models.push(id.to_owned());
                    }
                }
            }
        }
    }

    pub(super) fn snapshot_models(&self, doc: &DocumentMut, snapshot: &mut DocumentMut) {
        if self.supports_models()
            && let Some(mut rows) = records(doc)
        {
            rows.retain(|row| belongs(row, &self.id, &self.manual.original_url));
            if !rows.is_empty() {
                snapshot[KEY] = Item::ArrayOfTables(rows);
            }
        }
    }

    pub(super) fn add_models(&mut self, mut ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let default = self.model.trim();
        if default.is_empty() {
            self.model.clone_from(&ids[0]);
        } else if !ids.iter().chain(&self.manual.ids).any(|id| id == default)
            && parse(default, &[]).is_ok_and(|(v, _)| v == [default])
        {
            // The old single-model input may be the only record of this ID.
            // Keep it selectable after the user chooses a different default.
            ids.insert(0, default.to_owned());
        }
        let mut known: HashSet<_> = self.models.iter().cloned().collect();
        for id in ids {
            if known.insert(id.clone()) {
                self.models.push(id.clone());
            }
            self.manual.ids.push(id);
        }
        self.manual.changed = true;
    }

    pub(super) fn remove_model(&mut self, id: &str) {
        self.manual.ids.retain(|m| m != id);
        self.models.retain(|m| m != id);
        if self.model.trim() == id {
            self.model = self.manual.ids.first().cloned().unwrap_or_default();
        }
        self.manual.changed = true;
    }

    pub(super) fn moving_models(&self) -> bool {
        !self.manual.ids.is_empty()
            && !self.manual.original_url.is_empty()
            && endpoint(&self.url) != self.manual.original_url
    }

    pub(super) fn prepare_models(&mut self) {
        self.manual.changed |= self.moving_models();
    }

    pub(super) fn stage_models(&self, doc: &mut DocumentMut, l: Lang) -> Result<(), String> {
        if !self.manual.changed {
            return Ok(());
        }
        let mut rows = match doc.get(KEY) {
            None => ArrayOfTables::new(),
            Some(v) if v.as_array().is_some_and(|a| a.is_empty()) => ArrayOfTables::new(),
            Some(_) => records(doc).ok_or(l.t("route_error"))?,
        };
        let target = endpoint(&self.url);
        let source = &self.manual.original_url;
        let wanted: HashSet<_> = self.manual.ids.iter().map(String::as_str).collect();
        let mut retained = HashSet::new();
        // Keep all metadata for retained models and never replace another endpoint's rows.
        rows.retain(|row| !belongs(row, &self.id, source) || wanted.contains(model_id(row)));
        for row in rows.iter_mut() {
            if belongs(row, &self.id, source) && *source != target {
                row.insert("base_url", value(&self.url));
            }
            if belongs(row, &self.id, &target) && !retained.insert(model_id(row).to_owned()) {
                return Err(l.t("route_model_collision").into());
            }
        }
        for id in &self.manual.ids {
            if retained.insert(id.clone()) {
                let mut row = Table::new();
                row.insert("provider", value(&self.id));
                row.insert("base_url", value(&self.url));
                row.insert("id", value(id));
                rows.push(row);
            }
        }
        if rows.is_empty() {
            doc.remove(KEY);
        } else {
            doc[KEY] = Item::ArrayOfTables(rows);
        }
        Ok(())
    }

    pub(super) fn model_note(&self, l: Lang) -> String {
        let mut note = String::new();
        if self.manual.changed {
            note.push_str("\n\n");
            note.push_str(
                &l.t("route_models_summary")
                    .replace("{count}", &self.manual.ids.len().to_string()),
            );
            if self.moving_models() {
                note.push('\n');
                note.push_str(l.t("route_models_move"));
            }
        }
        note
    }
}

impl ModelInput {
    pub(super) fn open(&mut self, ui: &mut Ui<'_>) {
        self.text.clear();
        self.focus = true;
        ui.open_dialog(DIALOG);
    }
}

impl Routes {
    pub(super) fn add_models_dialog(&mut self, ui: &mut Ui<'_>, l: Lang) {
        if !ui.is_dialog_open(DIALOG) {
            return;
        }
        ui.dialog(DIALOG)
            .title(l.t("route_add_models"))
            .children(|ui| {
                ui.text(l.t("route_models_help"))
                    .w_fill()
                    .muted()
                    .text_size(13);
                let field = ui
                    .textarea(&mut self.model_input.text)
                    .multiline(5)
                    .max_rows(7)
                    .aria_label(l.t("route_models_ids"))
                    .placeholder(l.t("route_models_example"))
                    .w_fill()
                    .response();
                if std::mem::take(&mut self.model_input.focus) {
                    ui.focus(&field);
                }
                let parsed = parse(&self.model_input.text, &self.form.manual.ids);
                let t = ui.theme();
                let valid = parsed.is_ok();
                let (ids, duplicates) = parsed.unwrap_or_default();
                let msg = if !valid {
                    l.t("route_models_invalid").to_owned()
                } else if ids.is_empty() && duplicates == 0 {
                    l.t("route_models_default").to_owned()
                } else {
                    l.t("route_models_count")
                        .replace("{count}", &ids.len().to_string())
                        .replace("{skipped}", &duplicates.to_string())
                };
                ui.text(msg)
                    .text_size(13)
                    .text_color(if !valid { t.danger } else { t.muted_foreground })
                    .w_fill();
                let mut add = false;
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.spacer();
                    if ui.button(l.t("cancel")).ghost().clicked() {
                        ui.close_dialog(DIALOG);
                    }
                    add = ui
                        .button(l.t("route_models_add"))
                        .primary()
                        .disabled(ids.is_empty())
                        .clicked();
                });
                if add {
                    let ids = ids.into_iter().map(str::to_owned).collect();
                    self.form.add_models(ids);
                    self.search.clear();
                    self.error.clear();
                    self.dirty = true;
                    self.test.reset();
                    self.model_input.text.clear();
                    ui.close_dialog(DIALOG);
                    ui.request_repaint();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_preserve_case_and_reject_bad_batches() {
        let existing = vec!["first".into()];
        assert_eq!(
            parse("first, A-x; a-x，A-x\r\n lab/a.3:4；first", &existing),
            Ok((vec!["A-x", "a-x", "lab/a.3:4"], 3))
        );
        for id in ["ok, bad id", "AUTO", "-x", &"x".repeat(257)] {
            assert!(parse(id, &[]).is_err());
        }
    }

    #[test]
    fn scope_and_metadata_survive_updates() {
        let mut doc = r#"
[providers.gateway]
kind="openai-compatible"
base_url="https://example.com/V1"
model="one"
[[custom_models]]
provider="gateway"
base_url="https://EXAMPLE.COM:443/V1/"
id="one"
cost_currency="CNY"
[custom_models.limit]
context=8000
[[custom_models]]
provider="gateway"
base_url="https://example.com/V1"
id="two"
[[custom_models]]
provider="gateway"
base_url="https://example.com/v1"
id="two"
[[custom_models]]
provider="other"
base_url="https://example.com/V1"
id="two"
"#
        .parse::<DocumentMut>()
        .unwrap();
        let mut p = Provider {
            custom: true,
            id: "gateway".into(),
            url: "https://example.com/V1".into(),
            model: "one".into(),
            ..Default::default()
        };
        p.read_models(&doc);
        assert_eq!(p.manual.ids, ["one", "two"]);
        let rev = p.fingerprint(&doc);
        p.remove_model("two");
        p.add_models(vec!["three".into()]);
        p.stage_models(&mut doc, Lang::En).unwrap();
        assert_ne!(rev, p.fingerprint(&doc));
        let rows = records(&doc).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows.get(0).unwrap()["limit"]["context"].as_integer(),
            Some(8000)
        );
        assert_eq!(rows.get(0).unwrap()["cost_currency"].as_str(), Some("CNY"));
        assert_eq!(
            rows.get(1).unwrap()["base_url"].as_str(),
            Some("https://example.com/v1")
        );
        assert_eq!(rows.get(2).unwrap()["provider"].as_str(), Some("other"));
        p.remove_model("one");
        assert_eq!(p.model, "three");
        p.url = "https://example.com/V2".into();
        p.prepare_models();
        p.stage_models(&mut doc, Lang::En).unwrap();
        let mut q = Provider {
            custom: true,
            id: p.id,
            url: p.url,
            ..Default::default()
        };
        q.read_models(&doc);
        assert_eq!(q.manual.ids, ["three"]);
    }

    #[test]
    fn keep_typed_default_when_adding_more_models() {
        let mut p = Provider {
            model: "old".into(),
            ..Default::default()
        };
        p.add_models(vec!["new".into()]);
        p.model = "new".into();
        assert_eq!(p.manual.ids, ["old", "new"]);
        assert_eq!(p.models, p.manual.ids);
    }

    #[test]
    fn inline_custom_models_round_trip() {
        let mut doc=r#"custom_models=[{provider="gw",base_url="http://localhost",id="demo",reasoning=true}]"#.parse::<DocumentMut>().unwrap();
        let mut p = Provider {
            custom: true,
            id: "gw".into(),
            url: "http://localhost".into(),
            ..Default::default()
        };
        p.read_models(&doc);
        assert_eq!(p.manual.ids, ["demo"]);
        p.add_models(vec!["demo2".into()]);
        p.stage_models(&mut doc, Lang::En).unwrap();
        let saved = doc.to_string().parse::<DocumentMut>().unwrap();
        let rows = records(&saved).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.get(0).unwrap()["reasoning"].as_bool(), Some(true));
    }
}
