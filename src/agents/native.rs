//! Read only the native settings needed for routing and discovery. Never
//! return key material, authentication headers or command lines to the UI.
use super::*;
use serde_json::Value as V;
pub(super) fn config_home(agent: Agent) -> Option<PathBuf> {
    let home = env::home_dir()?;
    match agent {
        Agent::Pi => history::home(agent),
        Agent::Antigravity => Some(home.join(".gemini/antigravity-cli")),
        Agent::Muse => Some(
            env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("muse"),
        ),
        Agent::OpenCode => Some(
            env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"))
                .join("opencode"),
        ),
        _ => None,
    }
}
pub(super) fn paths(a: Agent, cwd: &Path) -> Vec<PathBuf> {
    let Some(home) = config_home(a) else {
        return vec![];
    };
    if a == Agent::Muse {
        return vec![home.join("settings.json"), cwd.join(".muse/settings.json")];
    }
    if a == Agent::Pi {
        return vec![
            home.join("models.json"),
            home.join("settings.json"),
            home.join("mcp.json"),
        ];
    }
    if a == Agent::Antigravity {
        return vec![
            home.join("settings.json"),
            home.parent().unwrap().join("config/config.json"),
            home.join("mcp_config.json"),
            home.parent().unwrap().join("config/mcp_config.json"),
        ];
    }
    let mut files = vec![home.join("config.json")];
    let mut dirs = vec![home];
    if let Some(dir) = env::var_os("OPENCODE_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        dirs.push(dir);
    }
    if env::var_os("OPENCODE_DISABLE_PROJECT_CONFIG").is_none() {
        let mut projects = vec![];
        for base in cwd.ancestors().take(32) {
            projects.push(base.to_owned());
            if base.join(".git").exists() {
                break;
            }
        }
        for root in projects.into_iter().rev() {
            dirs.push(root.clone());
            dirs.push(root.join(".opencode"));
        }
    }
    for d in dirs {
        files.extend([d.join("opencode.json"), d.join("opencode.jsonc")]);
    }
    if let Some(path) = env::var_os("OPENCODE_CONFIG").map(PathBuf::from) {
        files.push(cwd.join(path));
    }
    files
}
pub(super) fn document(text: &str) -> Option<V> {
    if let Ok(v) = serde_json::from_str(text) {
        return Some(v);
    }
    // JSONC comments and trailing commas, preserving URLs and quoted strings.
    let mut bytes = text.trim_start_matches('\u{feff}').as_bytes().to_vec();
    let mut i = 0;
    let mut quoted = false;
    let mut last = None;
    while i < bytes.len() {
        let ch = bytes[i];
        if quoted {
            if ch == b'\\' {
                i += 2;
                continue;
            }
            if ch == b'"' {
                quoted = false;
            }
        } else if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                bytes[i] = b' ';
                i += 1
            }
            continue;
        } else if bytes[i..].starts_with(b"/*") {
            let n = bytes[i + 2..].windows(2).position(|w| w == b"*/")? + 4;
            bytes[i..i + n].fill(b' ');
            i += n;
            continue;
        } else if !ch.is_ascii_whitespace() {
            if ch == b'"' {
                quoted = true
            }
            if matches!(ch, b'}' | b']')
                && let Some(n) = last
                && bytes[n] == b','
            {
                bytes[n] = b' '
            }
            last = Some(i)
        }
        i += 1
    }
    serde_json::from_slice(&bytes).ok()
}
pub(super) fn read(path: &Path) -> Option<V> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > 4 * 1024 * 1024 {
        return None;
    }
    document(&std::fs::read_to_string(path).ok()?)
}
pub(super) fn routing(v: &V) -> Vec<String> {
    fn collect(v: &V, path: &str, out: &mut Vec<String>) {
        let Some(map) = v.as_object() else { return };
        for (key, value) in map {
            let name = key.to_ascii_lowercase();
            let next = format!("{path}/{key}");
            if matches!(
                name.as_str(),
                "apikey"
                    | "api_key"
                    | "token"
                    | "secret"
                    | "headers"
                    | "authorization"
                    | "env"
                    | "mcp"
                    | "mcpservers"
                    | "password"
                    | "trustedworkspaces"
            ) {
                continue;
            }
            if path.ends_with("/gateway") && key == "enabled" {
                out.push(format!("{next}={}", value.as_bool().unwrap_or_default()));
            }
            if value.is_object() {
                collect(value, &next, out);
                continue;
            }
            if matches!(
                name.as_str(),
                "baseurl"
                    | "base_url"
                    | "apiurl"
                    | "url"
                    | "endpoint"
                    | "apiendpoint"
                    | "gatewayurl"
                    | "llmgatewayurl"
                    | "modelprovider"
                    | "defaultprovider"
                    | "defaultmodel"
                    | "sessiondir"
                    | "provider"
                    | "selectedtype"
                    | "authtype"
                    | "npm"
                    | "api"
                    | "protocol"
                    | "enabled_providers"
                    | "disabled_providers"
                    | "model"
                    | "small_model"
                    | "projectid"
                    | "location"
                    | "region"
            ) {
                let mut val = value.to_string();
                if let Some(s) = value.as_str() {
                    let base = s.split(['?', '#']).next().unwrap_or_default();
                    val = if let Some((scheme, rest)) = base.split_once("://") {
                        format!("{scheme}://{}", rest.rsplit('@').next().unwrap_or_default())
                    } else {
                        base.to_owned()
                    };
                }
                out.push(format!("{next}={val}"));
            }
        }
    }
    let mut fields = Vec::new();
    collect(v, "", &mut fields);
    fields.sort();
    fields
}

pub(super) fn configs(a: Agent, cwd: &Path) -> Vec<V> {
    let mut docs: Vec<_> = paths(a, cwd).iter().filter_map(|p| read(p)).collect();
    if a == Agent::OpenCode
        && let Some(v) = env::var("OPENCODE_CONFIG_CONTENT")
            .ok()
            .and_then(|s| document(&s))
    {
        docs.push(v);
    }
    docs
}
pub(super) fn servers(a: Agent, cwd: &Path) -> Vec<(String, bool)> {
    let mut list = BTreeMap::new();
    for doc in configs(a, cwd) {
        for key in ["mcp", "mcpServers"] {
            if let Some(entries) = doc[key].as_object() {
                for (name, value) in entries {
                    list.insert(
                        crate::short(name, 100),
                        value != false && value["disabled"] != true && value["enabled"] != false,
                    );
                }
            }
        }
    }
    list.into_iter().collect()
}
#[test]
fn jsonc_endpoints_exclude_auth_and_keep_urls() {
    let v=document(r#"{"provider":{"a":{"options":{"baseURL":"https://me:SECRET@api.example/v1?k=SECRET","apiKey":"SECRET",/* hi */},}}, // comment
    "mcp":{"s":{"url":"SECRET"}}}"#).unwrap();
    assert_eq!(
        routing(&v),
        vec!["/provider/a/options/baseURL=https://api.example/v1"]
    );
}

type Providers = std::collections::BTreeSet<String>;
pub(super) fn connected(auth: Option<&V>, docs: &[V]) -> Providers {
    let mut found = Providers::new();
    for row in auth.and_then(V::as_array).into_iter().flatten() {
        if let Some(id) = row["id"].as_str()
            && row["connections"]
                .as_array()
                .is_some_and(|entries| !entries.is_empty())
        {
            found.insert(id.to_owned());
        }
    }
    for doc in docs {
        if let Some(providers) = doc["provider"].as_object() {
            for (id, p) in providers {
                let options = &p["options"];
                let key = options["apiKey"].as_str().unwrap_or_default().trim();
                let configured = if let Some(var) =
                    key.strip_prefix("{env:").and_then(|s| s.strip_suffix('}'))
                {
                    credentials::has_env(var)
                } else {
                    !key.is_empty() && !key.starts_with('{')
                };
                let local = options["baseURL"]
                    .as_str()
                    .and_then(|v| v.parse::<ureq::http::Uri>().ok())
                    .is_some_and(|uri| {
                        matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]"))
                    });
                if configured || local {
                    found.insert(id.clone());
                }
            }
        }
    }
    found
}
pub(super) fn available(model: &str, providers: &Providers) -> bool {
    model
        .split_once('/')
        .is_some_and(|(p, m)| providers.contains(p) || credentials::zen_client_only(p, m))
}
pub(super) fn agy_configured(docs: &[V]) -> bool {
    credentials::has_env("AGY_LLM_GATEWAY_URL")
        || env::var("AGY_ADC_AUTH").is_ok_and(|v| matches!(v.as_str(), "true" | "1"))
        || docs.iter().any(|doc| {
            doc["gateway"]["enabled"] != false
                && (doc["gateway"]["url"].is_string() || doc["gateway"]["baseUrl"].is_string())
                || doc["modelProvider"].is_object()
        })
}
#[test]
fn filters_nonconnected_providers_and_keeps_local_and_free_models() {
    let auth = serde_json::json!([{"id":"paid","connections":[{"type":"credential"}]},{"id":"empty","connections":[]}]);
    let doc = serde_json::json!({"provider":{"local":{"options":{"baseURL":"http://127.0.0.1:9999"}},"missing":{"options":{"apiKey":"{env:FAKE_TEST_MISSING_VARIABLE_777}"}}}});
    let routes = connected(Some(&auth), &[doc]);
    for model in [
        "paid/a",
        "opencode/big-pickle",
        "opencode/test-free",
        "local/a",
    ] {
        assert!(available(model, &routes))
    }
    for model in ["missing/a", "empty/a", "a", "other/test-free"] {
        assert!(!available(model, &routes))
    }
}
