//! Join local credential metadata to the backend's model catalog. Never keep
//! credential values in the UI, the model catalog or diagnostic messages.
use super::*;
use serde_json::Value;
use std::collections::HashSet;

pub(crate) fn has_env(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['=', '\0'])
        && env::var_os(name).is_some_and(|v| !v.to_string_lossy().trim().is_empty())
}

// Match Jcode's app_config_dir and env_file lookup. Read only the exact
// variable referenced by the profile. Never keep its value in the catalog.
fn config_dir(home: &Path) -> Option<PathBuf> {
    if env::var_os("JCODE_HOME").is_some()
        || !env::home_dir().is_some_and(|h| h.join(".jcode") == home)
    {
        return Some(home.join("config/jcode"));
    }
    #[cfg(windows)]
    let base = env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = env::home_dir().map(|p| p.join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|p| p.join(".config")));
    base.filter(|p| p.is_absolute()).map(|p| p.join("jcode"))
}

pub(super) fn field<'a>(entry: &'a toml_edit::Item, key: &str) -> &'a str {
    entry
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or_default()
}

pub(super) fn profile_key(entry: &toml_edit::Item, home: &Path) -> Option<String> {
    fn clean(s: &str) -> Option<String> {
        let s = s.trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"' | '\u{feff}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}'
                )
        });
        (!s.is_empty() && !s.contains(['\0', '\n', '\r'])).then(|| s.to_owned())
    }
    if field(entry, "auth").eq_ignore_ascii_case("none") {
        return None;
    }
    let var = field(entry, "api_key_env");
    if var.is_empty() {
        return clean(field(entry, "api_key"));
    }
    if !var
        .bytes()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    if let Some(key) = env::var(var).ok().and_then(|s| clean(&s)) {
        return Some(key);
    }
    let file = field(entry, "env_file");
    if file.is_empty()
        || matches!(file, "." | "..")
        || !file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    let file = config_dir(home)?.join(file);
    let meta = std::fs::symlink_metadata(&file).ok()?;
    if !meta.is_file() || meta.len() > 1024 * 1024 {
        return None;
    }
    let prefix = format!("{var}=");
    std::fs::read_to_string(file)
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix(&prefix).and_then(clean))
}

fn present(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "" | "none" | "unknown" | "missing" | "not_configured"
        )
    })
}

pub(super) fn claude(account: &Value) -> bool {
    present(&account["apiKeySource"])
        || present(&account["tokenSource"])
        || present(&account["subscriptionType"])
        || [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ]
        .iter()
        .any(|k| has_env(k))
}

pub(super) fn codex(config: &Value, account: &Value) -> bool {
    let id = config["model_provider"].as_str().unwrap_or("openai");
    let provider = &config["model_providers"][id];
    if let Some(key) = provider["env_key"].as_str() {
        return has_env(key);
    }
    if present(&provider["experimental_bearer_token"]) {
        return true;
    }
    if id != "openai" && provider["requires_openai_auth"] != true {
        return false;
    }
    matches!(
        account["type"].as_str(),
        Some("apiKey" | "chatgpt" | "chatgptAuthTokens")
    )
}

fn normalized(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

// Zen's catalog includes free chat models that require the OpenCode
// client, even for authenticated API keys. Keep other providers independent.
pub(super) fn zen_client_only(provider: &str, model: &str) -> bool {
    let model = model.trim();
    matches!(provider, "opencode" | "opencode-zen" | "zen")
        && (model.ends_with("-free") || model == "big-pickle")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Source {
    pub id: String,
    pub provider: String,
    pub auth: &'static str,
}
pub(super) type Sources = BTreeMap<String, Vec<Source>>;

#[derive(Default)]
pub(super) struct Jcode {
    providers: BTreeMap<String, String>,
    profiles: HashSet<String>,
    pub(super) models: BTreeMap<String, Vec<String>>,
}
impl Jcode {
    pub(super) fn new(
        status: &Value,
        home: Option<&Path>,
        agy_signed_in: impl Fn() -> bool,
    ) -> Self {
        let mut result = Self::default();
        for p in status["providers"].as_array().into_iter().flatten() {
            if p["status"] != "available" || !present(&p["credential_source"]) {
                continue;
            }
            // Jcode 1.11 reports Antigravity as available if agy is installed,
            // even before the first login.
            if p["id"] == "antigravity" && !agy_signed_in() {
                continue;
            }
            let Some(id) = p["id"].as_str().filter(|s| {
                !s.is_empty()
                    && !s.starts_with('-')
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            }) else {
                continue;
            };
            for field in ["id", "display_name"] {
                if let Some(name) = p[field].as_str().filter(|s| !s.is_empty()) {
                    result.providers.insert(normalized(name), id.to_owned());
                }
            }
        }
        if let Some(home) = home
            && let Ok(text) = std::fs::read_to_string(home.join("config.toml"))
            && let Ok(doc) = text.parse::<toml_edit::DocumentMut>()
            && let Some(entries) = doc.get("providers").and_then(|p| p.as_table_like())
        {
            for (name, entry) in entries.iter() {
                if profile_key(entry, home).is_some() {
                    result.profiles.insert(name.to_owned());
                    let mut ids = vec![];
                    let mut add = |id: &str| {
                        if crate::routes::valid_model_id(id) && !ids.iter().any(|s| s == id) {
                            ids.push(id.to_owned());
                        }
                    };
                    add(field(entry, "default_model"));
                    if let Some(models) = entry.get("models") {
                        if let Some(list) = models.as_array() {
                            for row in list {
                                if let Some(id) = row
                                    .as_inline_table()
                                    .and_then(|row| row.get("id"))
                                    .and_then(|s| s.as_str())
                                {
                                    add(id)
                                }
                            }
                        } else if let Some(list) = models.as_array_of_tables() {
                            for row in list {
                                if let Some(id) = row.get("id").and_then(|s| s.as_str()) {
                                    add(id)
                                }
                            }
                        }
                    }
                    result.models.insert(format!("profile:{name}"), ids);
                }
            }
        }
        result
    }

    pub(super) fn authorized(&self, id: &str) -> bool {
        id.strip_prefix("profile:").map_or_else(
            || self.providers.values().any(|v| v == id),
            |name| self.profiles.contains(name),
        )
    }

    pub(super) fn route_id(&self, route: &Value) -> Option<String> {
        let provider = route["provider"].as_str().unwrap_or_default();
        let method = route["method"].as_str().unwrap_or_default();
        if self.profiles.contains(provider) && !provider.starts_with('-') {
            return Some(format!("profile:{provider}"));
        }
        let name = normalized(provider);
        let id = match (name.as_str(), method) {
            ("anthropic" | "claude", "api key") => "anthropicapi",
            ("anthropic" | "claude", "oauth") => "claude",
            ("openai", "api key") => "openaiapi",
            ("openai", "oauth" | "chatgpt-web") => "openai",
            (_, "openrouter") => "openrouter",
            (_, "copilot") => "copilot",
            (_, "subscription") => "jcode",
            ("gemini", "oauth") => "gemini",
            _ => &name,
        };
        self.providers.get(id).cloned()
    }

    pub(super) fn filter(&self, report: &mut Value) -> Sources {
        // A model ID alone cannot identify the provider for a Jcode daemon.
        let mut sources = Sources::new();
        for route in report["routes"].as_array().into_iter().flatten() {
            if route["available"] != true {
                continue;
            }
            let Some(id) = self.route_id(route) else {
                continue;
            };
            let (Some(model), Some(provider)) =
                (route["model"].as_str(), route["provider"].as_str())
            else {
                continue;
            };
            let provider = provider.trim();
            if provider.is_empty()
                || provider.contains(char::is_control)
                || zen_client_only(&id, model)
            {
                continue;
            }
            let auth = match route["method"].as_str() {
                Some("api key") => "api key",
                Some("oauth") => "OAuth",
                Some("acp") if provider.eq_ignore_ascii_case("Antigravity") => "OAuth",
                _ => "",
            };
            let routes = sources.entry(model.trim().into()).or_default();
            let source = Source {
                id,
                provider: provider.into(),
                auth,
            };
            if !routes.contains(&source) {
                routes.push(source);
            }
        }
        if let Some(models) = report["models"].as_array_mut() {
            models.retain(|m| m.as_str().is_some_and(|s| sources.contains_key(s.trim())));
        }
        sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn credentials_and_model_routes_must_both_match() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            "[providers.team]\napi_key='fixture'\n[providers.local]\nauth='none'\n",
        )
        .unwrap();
        let credentials = Jcode::new(
            &json!({"providers":[
                {"id":"opencode","display_name":"OpenCode Zen","status":"available","credential_source":"environment variable"},
                {"id":"antigravity","status":"available","credential_source":"local CLI session"},
                {"id":"openai","status":"not_configured","credential_source":"none"},
                {"id":"openai-api","status":"available","credential_source":"environment variable"}
            ]}),
            Some(home.path()),
            || true,
        );
        let mut report = json!({"models":["public","alpha","beta","unknown","gamma","hidden","paid","local"],"routes":[
            {"provider":"OpenAI","method":"oauth","available":true,"model":"public"},
            {"provider":"OpenAI","method":"api key","available":true,"model":"paid"},
            {"provider":"not-signed-in","available":true,"model":"alpha"},
            {"provider":"OpenCode Zen","method":"api key","available":true,"model":"alpha"},
            {"provider":"Antigravity","method":"acp","available":true,"model":"beta"},
            {"provider":"team","method":"api key","available":true,"model":"gamma"},
            {"provider":"team","method":"api key","available":false,"model":"hidden"},
            {"provider":"local","method":"api key","available":true,"model":"local"}
        ]});
        let sources = credentials.filter(&mut report);
        assert_eq!(sources["alpha"][0].provider, "OpenCode Zen");
        assert_eq!(sources["alpha"].len(), 1);
        assert_eq!(sources["alpha"][0].id, "opencode");
        assert_eq!(sources["beta"][0].id, "antigravity");
        assert_eq!(sources["gamma"][0].id, "profile:team");
        assert_eq!(sources["paid"][0].id, "openai-api");
        assert_eq!(sources["beta"][0].auth, "OAuth");
        assert_eq!(report["models"], json!(["alpha", "beta", "gamma", "paid"]));
    }
    #[test]
    fn zen_client_only_models_do_not_hide_other_providers_or_paid_variants() {
        let auth = json!({"providers":[
            {"id":"opencode","display_name":"OpenCode Zen","status":"available","credential_source":"environment variable"},
            {"id":"other","status":"available","credential_source":"environment variable"}
        ]});
        let mut report = json!({"models":["demo-free","shared-free","big-pickle","demo"],"routes":[
            {"provider":"OpenCode Zen","method":"api key","available":true,"model":"demo-free"},
            {"provider":"OpenCode Zen","method":"api key","available":true,"model":"shared-free"},
            {"provider":"Other","method":"api key","available":true,"model":"shared-free"},
            {"provider":"OpenCode Zen","method":"api key","available":true,"model":"big-pickle"},
            {"provider":"OpenCode Zen","method":"api key","available":true,"model":"demo"}
        ]});
        let sources = Jcode::new(&auth, None, || false).filter(&mut report);
        assert_eq!(report["models"], json!(["shared-free", "demo"]));
        assert_eq!(sources["shared-free"].len(), 1);
        assert_eq!(sources["shared-free"][0].id, "other");
        assert_eq!(sources["demo"][0].id, "opencode");
        assert!(!zen_client_only("profile:zen", "demo-free"));
        assert!(!zen_client_only("opencode-go", "demo-free"));
    }

    #[test]
    fn agy_installation_alone_does_not_prove_login() {
        let auth = json!({"providers":[
            {"id":"antigravity","status":"available","credential_source":"local CLI session"},
            {"id":"opencode","display_name":"OpenCode Zen","status":"available","credential_source":"environment variable"}
        ]});
        for logged_in in [false, true] {
            let mut report = json!({"models":["shared","exclusive"],"routes":[
                {"provider":"OpenCode Zen","method":"api key","available":true,"model":"shared"},
                {"provider":"OpenCode Zen","method":"api key","available":true,"model":"shared"},
                {"provider":"Antigravity","method":"acp","available":true,"model":"shared"},
                {"provider":"Antigravity","method":"acp","available":true,"model":"exclusive"}
            ]});
            let sources = Jcode::new(&auth, None, || logged_in).filter(&mut report);
            assert_eq!(sources["shared"].len(), if logged_in { 2 } else { 1 });
            assert_eq!(
                report["models"].as_array().unwrap().len(),
                if logged_in { 2 } else { 1 }
            );
            assert_eq!(sources.contains_key("exclusive"), logged_in);
        }
    }

    #[test]
    fn codex_does_not_apply_a_login_to_unrelated_custom_endpoints() {
        let login = json!({"type":"chatgpt"});
        assert!(codex(&Value::Null, &login));
        assert!(codex(&Value::Null, &json!({"type":"apiKey"})));
        assert!(!codex(&Value::Null, &Value::Null));
        assert!(!codex(&json!({"model_provider":"custom"}), &login));
        assert!(!codex(
            &json!({"model_provider":"custom","model_providers":{"custom":{"env_key":""}}}),
            &login
        ));
    }
}
