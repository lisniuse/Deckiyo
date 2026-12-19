use super::*;
use std::{
    fs,
    io::{Error, ErrorKind, Write},
    sync::LazyLock,
};
static LABELS: LazyLock<BTreeMap<String, [String; 2]>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../locales/features.json")).unwrap());
pub(super) fn title(key: &str, l: Lang) -> &str {
    LABELS
        .get(key)
        .map(|names| names[usize::from(l == Lang::En)].as_str())
        .unwrap_or(key)
}
pub(super) fn flags(exe: &Path, cwd: &Path) -> Result<V, String> {
    let list = raw(exe, cwd, &["features", "list"])?;
    let mut items = Vec::new();
    for line in list.lines() {
        let mut fields = line.split_whitespace();
        let (Some(key), Some(stage), Some(value)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if let Ok(enabled) = value.parse::<bool>() {
            items.push(serde_json::json!({"key":key,"stage":stage,"enabled":enabled}));
        }
    }
    Ok(V::Array(items))
}
// config set rejects [features] entries. Preserve the other tables and comments.
fn set_flag(file: &Path, key: &str, on: bool) -> std::io::Result<()> {
    use toml_edit::{DocumentMut, Item, Table};
    if !file.is_absolute()
        || file.file_name() != Some(std::ffi::OsStr::new("config.toml"))
        || file.is_symlink()
        || key.is_empty()
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let old = match fs::read_to_string(file) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut doc = old
        .as_deref()
        .unwrap_or_default()
        .parse::<DocumentMut>()
        .map_err(|_| Error::from(ErrorKind::InvalidData))?;
    if !doc.contains_key("features") {
        doc["features"] = Item::Table(Table::new());
    }
    let features = doc
        .get_mut("features")
        .and_then(Item::as_table_like_mut)
        .ok_or(ErrorKind::InvalidData)?;
    if features.get(key).is_some_and(|v| !v.is_bool()) {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut new_value = toml_edit::Value::from(on);
    if let Some(old) = features.get(key).and_then(Item::as_value) {
        *new_value.decor_mut() = old.decor().clone();
    }
    features.insert(key, Item::Value(new_value));
    let tmp = file.with_extension(format!("pilotdeck-{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut output = opts.open(&tmp)?;
    let write = || -> std::io::Result<()> {
        output.write_all(doc.to_string().as_bytes())?;
        output.sync_all()?;
        drop(output);
        match &old {
            Some(expected) if fs::read_to_string(file)? == *expected => fs::rename(&tmp, file),
            None if !file.exists() => fs::rename(&tmp, file),
            _ => Err(ErrorKind::AlreadyExists.into()),
        }
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
pub(super) fn apply(exe: &Path, cwd: &Path, key: &str, value: &str, l: Lang) -> Result<(), String> {
    let err = l.t("toml_failed").to_owned();
    let value = value.parse::<bool>().map_err(|_| err.clone())?;
    let list = flags(exe, cwd)?;
    if !array(&list).iter().any(|r| r["key"] == key) {
        return Err(err);
    }
    let path = raw(exe, cwd, &["config", "path"])?;
    set_flag(Path::new(&path), key, value).map_err(|_| err)
}
impl Hub {
    pub(super) fn features(&mut self, ui: &mut Ui<'_>, l: Lang) {
        let mut pending = None;
        let query = self.query.to_lowercase();
        ui.scroll().fill().px(22).gap(4).children(|ui| {
            ui.text(l.t("edit_feature")).w_fill().text_size(13).muted();
            for item in array(&self.data["live_flags"]) {
                let key = val(item, "key");
                let label = title(key, l);
                if !query.is_empty()
                    && !label.to_lowercase().contains(&query)
                    && !key.contains(&query)
                {
                    continue;
                }
                let stage = match val(item, "stage") {
                    "stable" => l.t("stable"),
                    "beta" => l.t("beta"),
                    "experimental" => l.t("experimental"),
                    s => s,
                };
                ui.key(key, |ui| {
                    ui.row().w_fill().py(10).gap(12).children(|ui| {
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(label).font_medium();
                            ui.text(key).mono().muted().text_size(12);
                        });
                        ui.text(stage).text_size(12).muted();
                        let mut enabled = item["enabled"] == true;
                        if ui
                            .switch(&mut enabled, "")
                            .aria_label(label)
                            .disabled(self.loading.is_some())
                            .changed()
                        {
                            pending = Some(Action::Set(vec![
                                "features".into(),
                                "set".into(),
                                key.into(),
                                enabled.to_string(),
                            ]));
                        }
                    });
                    line(ui);
                });
            }
        });
        if let Some(action) = pending {
            self.confirm(ui, action, l);
        }
    }
}
#[test]
fn change_only_requested_flag() {
    let dir = std::env::temp_dir().join(format!(
        "pdeck-flags-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("config.toml");
    fs::write(
        &file,
        "# note\n[features]\nmcp = true # local\n\n[other]\nkey = 42\n",
    )
    .unwrap();
    set_flag(&file, "mcp", false).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# note\n[features]\nmcp = false # local\n\n[other]\nkey = 42\n"
    );
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}
