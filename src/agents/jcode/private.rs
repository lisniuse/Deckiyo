//! A temporary Jcode session has its own home. Rebuild only the selected
//! profile, without comments, inline credentials or application-wide tools.
use super::*;
use credentials::field;
use std::io::Write;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value, value};

const KEY: &str = "DECKIYO_JCODE_SESSION_KEY";
const INVALID: &str = "jc_private_profile";

fn project_model(row: &dyn toml_edit::TableLike) -> Result<Value, &'static str> {
    let mut model = InlineTable::new();
    for k in ["id", "reasoning_effort", "reasoning-effort"] {
        if let Some(s) = row.get(k).and_then(Item::as_str) {
            model.insert(k, Value::from(s));
        }
    }
    if !model.contains_key("id") {
        return Err(INVALID);
    }
    for k in [
        "context_window",
        "context_limit",
        "context-length",
        "context-window",
        "context_length",
    ] {
        if let Some(n) = row.get(k).and_then(Item::as_integer) {
            model.insert(k, Value::from(n));
        }
    }
    if let Some(b) = row.get("reasoning").and_then(Item::as_bool) {
        model.insert("reasoning", Value::from(b));
    }
    if let Some(inputs) = row.get("input").and_then(Item::as_array) {
        let mut a = Array::new();
        for v in inputs {
            a.push(v.as_str().ok_or(INVALID)?);
        }
        model.insert("input", Value::Array(a));
    }
    Ok(Value::InlineTable(model))
}

fn profile(entry: &Item, home: &Path, cmd: &mut Command) -> Result<Table, &'static str> {
    // Headers, arbitrary body extensions and credential-bearing URLs cannot
    // be safely projected into a directory that the model can inspect.
    let url = field(entry, "base_url");
    if url.is_empty()
        || url.contains(['@', '?', '#', '\\'])
        || entry
            .get("headers")
            .and_then(Item::as_table_like)
            .is_some_and(|t| !t.is_empty())
        || entry.get("extra_body").is_some()
        || entry.get("extra-body").is_some()
    {
        return Err(INVALID);
    }
    let mut out = Table::new();
    for k in [
        "type",
        "base_url",
        "api",
        "auth",
        "auth_header",
        "default_model",
    ] {
        if let Some(s) = entry.get(k).and_then(Item::as_str) {
            out[k] = value(s);
        }
    }
    for k in [
        "requires_api_key",
        "provider_routing",
        "model_catalog",
        "allow_provider_pinning",
        "supports_reasoning_effort",
        "supports-reasoning-effort",
        "reasoning_effort",
        "disable_reasoning_heuristics",
        "disable-reasoning-heuristics",
    ] {
        if let Some(v) = entry.get(k).and_then(Item::as_bool) {
            out[k] = value(v);
        }
    }
    if let Some(rows) = entry.get("models") {
        let mut models = Array::new();
        if let Some(rows) = rows.as_array() {
            for row in rows {
                models.push(project_model(row.as_inline_table().ok_or(INVALID)?)?);
            }
        } else if let Some(rows) = rows.as_array_of_tables() {
            for row in rows {
                models.push(project_model(row)?);
            }
        } else {
            return Err(INVALID);
        }
        out["models"] = value(models);
    }
    if !field(entry, "auth").eq_ignore_ascii_case("none") {
        let key = credentials::profile_key(entry, home).ok_or("jc_private_key")?;
        cmd.env(KEY, key);
        out["api_key_env"] = value(KEY);
    }
    Ok(out)
}

// In Jcode 1.11 the Anthropic-compatible profile selects Auto during
// dispatch, which can use unrelated Claude OAuth credentials. Pin the API
// transport and both the endpoint and credential in the child instead.
fn pin_anthropic(cmd: &mut Command, entry: &Item, home: &Path) -> Result<bool, &'static str> {
    if !matches!(
        field(entry, "type"),
        "anthropic-compatible" | "anthropic_compatible"
    ) {
        return Ok(false);
    }
    let url = field(entry, "base_url");
    let uri = url.parse::<ureq::http::Uri>().map_err(|_| INVALID)?;
    let host = uri.host().filter(|h| !h.is_empty()).ok_or(INVALID)?;
    if !(uri.scheme_str() == Some("https")
        || (uri.scheme_str() == Some("http")
            && (host == "localhost"
                || host.ends_with(".local")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok())))
        || url.contains(['@', '?', '#', '\\'])
        || entry
            .get("headers")
            .and_then(Item::as_table_like)
            .is_some_and(|t| !t.is_empty())
    {
        return Err(INVALID);
    }
    let key = credentials::profile_key(entry, home).ok_or("jc_private_key")?;
    let auth = field(entry, "auth").to_ascii_lowercase();
    let header = field(entry, "auth_header");
    if !matches!(auth.as_str(), "" | "bearer" | "header")
        || (auth == "header" && !header.is_empty() && !header.eq_ignore_ascii_case("x-api-key"))
    {
        return Err("jc_profile_header");
    }
    for name in [
        "JCODE_PROVIDER_PROFILE_NAME",
        "JCODE_NAMED_PROVIDER_PROFILE",
        "JCODE_PROVIDER_PROFILE_ACTIVE",
        "JCODE_ANTHROPIC_HEADERS",
        "JCODE_ANTHROPIC_ENV_FILE",
        "JCODE_ANTHROPIC_AUTH_HEADER",
    ] {
        cmd.env_remove(name);
    }
    cmd.env("ANTHROPIC_BASE_URL", url)
        .env("JCODE_ANTHROPIC_API_BASE", url)
        .env("ANTHROPIC_API_KEY", &key)
        .env("JCODE_ANTHROPIC_API_KEY_NAME", "ANTHROPIC_API_KEY");
    if auth == "header" {
        cmd.env("JCODE_ANTHROPIC_AUTH", "header")
            .env_remove("ANTHROPIC_AUTH_TOKEN");
    } else {
        cmd.env("JCODE_ANTHROPIC_AUTH", "bearer")
            .env("ANTHROPIC_AUTH_TOKEN", key);
    }
    if !field(entry, "default_model").is_empty() {
        cmd.env("JCODE_ANTHROPIC_MODEL", field(entry, "default_model"));
    }
    Ok(true)
}

fn setup(
    cmd: &mut Command,
    route: &str,
    home: Option<&Path>,
    private: &Path,
) -> Result<(), &'static str> {
    if private.is_symlink() {
        return Err(INVALID);
    }
    std::fs::create_dir_all(private).map_err(|_| INVALID)?;
    cmd.env("JCODE_HOME", private)
        .env("JCODE_NO_TELEMETRY", "1")
        .env_remove(KEY);
    let mut cfg = DocumentMut::new();
    let mut effective = route.to_owned();
    if route.is_empty() || route.starts_with("profile:") {
        let source = home
            .map(|h| h.join("config.toml"))
            .filter(|p| p.is_file())
            .map(|p| {
                std::fs::read_to_string(p)
                    .ok()
                    .and_then(|s| s.parse::<DocumentMut>().ok())
                    .ok_or(INVALID)
            })
            .transpose()?
            .unwrap_or_default();
        let providers = source.get("providers");
        let default = source
            .get("provider")
            .map_or("", |p| field(p, "default_provider"));
        let name = route.strip_prefix("profile:").unwrap_or(default);
        if let Some(entry) = providers.and_then(|p| p.get(name)) {
            let projected = profile(entry, home.ok_or(INVALID)?, cmd)?;
            let mut table = Table::new();
            table.insert(name, Item::Table(projected));
            cfg["providers"] = Item::Table(table);
            effective = if pin_anthropic(cmd, entry, home.ok_or(INVALID)?)? {
                "anthropic-api".to_owned()
            } else {
                format!("profile:{name}")
            };
            if route.is_empty() {
                cfg["provider"]["default_provider"] = value(name);
                if let Some(model) = source
                    .get("provider")
                    .and_then(|p| p.get("default_model"))
                    .and_then(Item::as_str)
                {
                    cfg["provider"]["default_model"] = value(model);
                }
            }
        } else if !route.is_empty() {
            return Err("jc_private_unknown");
        }
    }
    let file = private.join("config.toml");
    if file.is_symlink() {
        return Err(INVALID);
    }
    let content = cfg.to_string();
    if !content.is_empty() || file.exists() {
        // Replace the file atomically. Never follow or truncate a link.
        let mut tmp = tempfile::NamedTempFile::new_in(private).map_err(|_| INVALID)?;
        tmp.write_all(content.as_bytes()).map_err(|_| INVALID)?;
        tmp.persist(file).map_err(|_| INVALID)?;
    }
    provider(cmd, &effective);
    Ok(())
}

pub(in crate::agents) fn configure(
    cmd: &mut Command,
    route: &str,
    private: Option<&Path>,
) -> Result<(), &'static str> {
    // Honor a caller-provided home (including isolated integrations) before
    // setting the child-only home. Never resolve it relative to a project.
    let home = cmd
        .get_envs()
        .find(|(k, _)| *k == "JCODE_HOME")
        .map(|(_, p)| p.map(PathBuf::from).filter(|p| p.is_absolute()))
        .unwrap_or_else(|| history::home(Agent::Jcode));
    if let Some(dir) = private {
        setup(cmd, route, home.as_deref(), dir)
    } else {
        if let Some(name) = route.strip_prefix("profile:") {
            let home = home.ok_or("jc_private_unknown")?;
            let doc = std::fs::read_to_string(home.join("config.toml"))
                .ok()
                .and_then(|s| s.parse::<DocumentMut>().ok())
                .ok_or("jc_private_unknown")?;
            let entry = doc
                .get("providers")
                .and_then(|p| p.get(name))
                .ok_or("jc_private_unknown")?;
            if pin_anthropic(cmd, entry, &home)? {
                provider(cmd, "anthropic-api");
                return Ok(());
            }
            if field(entry, "base_url").is_empty() {
                return Err(INVALID);
            }
            if !field(entry, "auth").eq_ignore_ascii_case("none")
                && credentials::profile_key(entry, &home).is_none()
            {
                return Err("jc_private_key");
            }
        }
        provider(cmd, route);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn custom(root: &Path, body: &str) {
        std::fs::write(
            root.join("config.toml"),
            format!(
                r#"
[provider]
default_provider = "studio"
default_model = "demo"
[providers.unrelated]
api_key = "other-secret"
[providers.studio]
base_url = "https://example.invalid/v1" # do not copy this secret comment
default_model = "demo"
models = [{{id="demo",context_window=8192,reasoning=true}}]
{body}
"#
            ),
        )
        .unwrap()
    }

    #[test]
    fn inline_and_file_credentials_stay_out_of_projected_toml() {
        let root = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let home = root.path();
        std::fs::create_dir_all(home.join("config/jcode")).unwrap();
        std::fs::write(
            home.join("config/jcode/studio.env"),
            "OTHER=other-secret\nDECKIYO_TEST_STUDIO_FIXTURE=\"file-secret\"\n",
        )
        .unwrap();
        for (route, source, expected) in [
            ("profile:studio", "api_key='inline-secret'", "inline-secret"),
            (
                "",
                "api_key_env='DECKIYO_TEST_STUDIO_FIXTURE'\nenv_file='studio.env'",
                "file-secret",
            ),
        ] {
            custom(home, source);
            let mut cmd = Command::new("fixture");
            setup(&mut cmd, route, Some(home), workspace.path()).unwrap();
            let text = std::fs::read_to_string(workspace.path().join("config.toml")).unwrap();
            assert!(
                !text.contains("secret")
                    && !text.contains("unrelated")
                    && !text.contains("env_file")
            );
            let doc = text.parse::<DocumentMut>().unwrap();
            let p = &doc["providers"]["studio"];
            assert_eq!(field(p, "api_key_env"), KEY);
            assert_eq!(p["models"][0]["context_window"].as_integer(), Some(8192));
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == KEY && v == Some(std::ffi::OsStr::new(expected)))
            );
            assert!(
                !cmd.get_args()
                    .any(|arg| arg.to_string_lossy().contains(expected))
            );
            assert!(cmd.get_args().any(|arg| arg == "studio"));
            assert!(
                std::fs::read_to_string(home.join("config.toml"))
                    .unwrap()
                    .contains(source)
            );
        }
    }

    #[test]
    fn no_fallback_for_unknown_unsafe_or_uncredentialed_profiles() {
        let root = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("fixture");
        for (source, expected) in [
            (
                "api_key='fixture'\nheaders={Authorization='secret'}",
                INVALID,
            ),
            (
                "api_key_env='DECKIYO_MISSING_FIXTURE'\nenv_file='../other.env'",
                "jc_private_key",
            ),
            ("api_key='fixture'\nextra_body={token='secret'}", INVALID),
        ] {
            custom(root.path(), source);
            assert_eq!(
                setup(
                    &mut cmd,
                    "profile:studio",
                    Some(root.path()),
                    workspace.path()
                ),
                Err(expected)
            );
            assert!(!workspace.path().join("config.toml").exists());
        }
        assert_eq!(
            setup(
                &mut cmd,
                "profile:missing",
                Some(root.path()),
                workspace.path()
            ),
            Err("jc_private_unknown")
        );
    }
}
