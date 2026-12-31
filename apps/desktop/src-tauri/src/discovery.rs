//! Only inspect user-level client configuration. A suggestion is not an
//! authorization grant. Re-open the selected source when the user connects.
use crate::service;
use jsonc_parser::{ParseOptions, Scanner, tokens::Token};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const CODEX: &str = "Codex";
const OPENCODE: &str = "OpenCode";
const MAX_CONFIG: u64 = 4 * 1024 * 1024;

fn absolute(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn paths(source: &str) -> Vec<PathBuf> {
    let home = env::home_dir();
    match source {
        CODEX => absolute("CODEX_HOME")
            .or_else(|| home.map(|p| p.join(".codex")))
            .map(|p| p.join("config.toml"))
            .into_iter()
            .collect(),
        OPENCODE => {
            if let Some(file) = absolute("OPENCODE_CONFIG") {
                return vec![file];
            }
            let dir = absolute("OPENCODE_CONFIG_DIR")
                .or_else(|| absolute("XDG_CONFIG_HOME").map(|p| p.join("opencode")))
                .or_else(|| home.map(|p| p.join(".config/opencode")));
            dir.map(|p| vec![p.join("opencode.jsonc"), p.join("opencode.json")])
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

pub(crate) fn read(path: &Path) -> Option<Zeroizing<String>> {
    // Do not open network shares, devices, or project-relative files.
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Component::Prefix(prefix) = path.components().next()? else {
            return None;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            return None;
        }
    }
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let mut text = Zeroizing::new(String::new());
    File::open(path)
        .ok()?
        .take(MAX_CONFIG + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_CONFIG).then_some(text)
}

pub(crate) fn parse(source: &str, text: &str) -> Option<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if source == CODEX {
        return toml::from_str(text).ok();
    }
    // JSONC supports comments and trailing commas. Bound nesting before the
    // recursive parser and reject syntax that isn't valid OpenCode JSONC.
    let mut scanner = Scanner::new(text);
    let mut depth = 0u8;
    while let Some(token) = scanner.scan().ok()? {
        match token {
            Token::OpenBracket | Token::OpenBrace if depth == 64 => return None,
            Token::OpenBracket | Token::OpenBrace => depth += 1,
            Token::CloseBracket | Token::CloseBrace => depth = depth.checked_sub(1)?,
            Token::String(_) if text.as_bytes()[scanner.token_start()] != b'"' => return None,
            _ => {}
        }
    }
    jsonc_parser::parse_to_serde_value(
        text,
        &ParseOptions {
            allow_loose_object_property_names: false,
            ..Default::default()
        },
    )
    .ok()?
}

fn matches_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('_', "-");
    matches!(
        name.strip_suffix("-lite").unwrap_or(&name),
        "mijia"
            | "mijia-mcp"
            | "mijia-geek"
            | "mijia-geek-mcp"
            | "oh-my-sage"
            | "oh-my-sage-mcp"
            | "ohmysage"
    )
}

// Only a static Bearer header. Never dereference environment variables, files,
// shell expressions, OAuth providers, or credential helpers.
fn bearer(row: &Value, source: &str) -> Option<Zeroizing<String>> {
    let headers = if source == CODEX {
        if row.get("bearer_token_env_var").is_some() || row.get("env_http_headers").is_some() {
            return None;
        }
        &row["http_headers"]
    } else {
        if row.get("oauth").is_some_and(|x| x != false) {
            return None;
        }
        &row["headers"]
    };
    let mut entries = headers
        .as_object()?
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"));
    let (scheme, value) = entries.next()?.1.as_str()?.split_once(' ')?;
    let plain = value.trim_end_matches('=');
    if entries.next().is_some()
        || !scheme.eq_ignore_ascii_case("Bearer")
        || plain.is_empty()
        || value.len() > 4096
        || !plain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
    {
        return None;
    }
    Some(Zeroizing::new(value.to_owned()))
}

type Key = (&'static str, String);
#[derive(Default)]
pub(super) struct Configured(BTreeMap<Key, Option<Zeroizing<String>>>);

impl Configured {
    pub(super) fn load(source: Option<&str>) -> Self {
        let mut result = Self::default();
        for client in [CODEX, OPENCODE] {
            if source.is_none_or(|s| s == client) {
                for path in paths(client) {
                    if let Some(text) = read(&path) {
                        result.add(client, &text);
                    }
                }
            }
        }
        result
    }

    fn add(&mut self, source: &'static str, text: &str) {
        let Some(config) = parse(source, text) else {
            return;
        };
        let section = if source == CODEX {
            "mcp_servers"
        } else {
            "mcp"
        };
        let Some(rows) = config[section].as_object() else {
            return;
        };
        for (name, row) in rows {
            if !matches_name(name)
                || row.get("enabled").is_some_and(|v| v != true)
                || row.get("command").is_some()
                || source == OPENCODE && row["type"] != "remote"
            {
                continue;
            }
            let Some(raw) = row["url"].as_str() else {
                continue;
            };
            let Ok(mut url) = service::trusted_url(raw) else {
                continue;
            };
            let path = raw
                .split_once("://")
                .and_then(|(_, rest)| rest.split_once('/'))
                .map(|(_, path)| path);
            if !service::local_host(&url)
                || !matches!(path, Some("mcp" | "mcp/" | "mcp/lite" | "mcp/lite/"))
            {
                continue;
            }
            // No path rewriting is allowed when a token is involved.
            let token = if path == Some("mcp") {
                bearer(row, source)
            } else {
                None
            };
            url.set_path("/mcp");
            self.0
                .entry((source, url.to_string()))
                .and_modify(|previous| {
                    // A source and URL must identify one unambiguous credential.
                    if *previous != token {
                        *previous = None;
                    }
                })
                .or_insert(token);
        }
    }

    pub(super) fn take(self, source: &str, endpoint: &str) -> Option<Zeroizing<String>> {
        self.0
            .into_iter()
            .find(|((s, e), _)| *s == source && e == endpoint)?
            .1
    }

    pub(super) fn suggestions(
        self,
        explicit: Option<String>,
        lan: BTreeSet<String>,
        hosts: BTreeSet<String>,
    ) -> Value {
        let mut services = Vec::new();
        let mut configured = Vec::new();
        for ((source, endpoint), token) in self.0 {
            configured.push(
                json!({"endpoint": endpoint, "source": source, "canConnect": token.is_some()}),
            );
            if !services.contains(&endpoint) {
                services.push(endpoint);
            }
        }
        for url in explicit.into_iter().chain(lan) {
            if !services.contains(&url) {
                services.push(url);
            }
        }
        json!({"services":services, "hosts":hosts, "configured":configured})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "http://192.168.1.10:7788/mcp";
    const TOML: &str = r#"
        # [mcp_servers.mijia]
        # url = "http://127.0.0.1/mcp"
        [mcp_servers.mijia_geek_mcp]
        url = "http://192.168.1.10:7788/mcp"
        [mcp_servers.mijia_geek_mcp.http_headers]
        Authorization = "Bearer example.only"
    "#;
    const JSONC: &str = r#"{
        "mcp": {
            // "mijia": { "type": "remote", "url": "http://127.0.0.1/mcp" },
            "oh-my-sage": {
                "url": "https://[::1]:5959/mcp", "type": "remote",
                "headers": {"authorization": "bearer example2",},
            },
            /* "mijia-geek": { "type": "remote", "url": "http://10.0.0.1/mcp" }, */
            "mijia-lite": {
                "type": "remote", "url": "http://192.168.1.10:7788/mcp/lite",
                "headers": {"authorization": "Bearer lite-only"}
            }
        }
    }"#;
    fn configs() -> Configured {
        let mut rows = Configured::default();
        rows.add(OPENCODE, JSONC);
        rows.add(CODEX, TOML);
        rows
    }

    #[test]
    fn suggestions_are_distinct_ordered_and_never_contain_credentials() {
        let lan = "http://10.0.0.1:3790/mcp";
        let loopback = "https://[::1]:5959/mcp";
        let view = configs().suggestions(
            Some(URL.to_owned()),
            BTreeSet::from([URL.to_owned(), lan.to_owned()]),
            BTreeSet::new(),
        );
        assert_eq!(
            view,
            json!({
                "services":[URL, loopback, lan],
                "hosts":[],
                "configured":[
                    {"source":"Codex","endpoint":URL,"canConnect":true},
                    {"source":"OpenCode","endpoint":URL,"canConnect":false},
                    {"source":"OpenCode","endpoint":loopback,"canConnect":true}
                ]
            })
        );
    }

    #[test]
    fn credentials_are_bound_to_source_and_full_original_endpoint() {
        assert_eq!(configs().take(CODEX, URL).unwrap().as_str(), "example.only");
        assert_eq!(
            configs()
                .take(OPENCODE, "https://[::1]:5959/mcp")
                .unwrap()
                .as_str(),
            "example2"
        );
        assert!(configs().take(OPENCODE, URL).is_none());
        assert!(configs().take("unknown", URL).is_none());
        for changed in [
            URL.replace("http:", "https:"),
            URL.replace("7788", "7789"),
            URL.replace(".10:", ".11:"),
            format!("{URL}/lite"),
            format!("{URL}?q=test"),
        ] {
            assert!(configs().take(CODEX, &changed).is_none());
        }
        let mut ambiguous = configs();
        ambiguous.add(CODEX, &TOML.replace("example.only", "other"));
        assert!(ambiguous.take(CODEX, URL).is_none());
    }

    #[test]
    fn unresolved_or_noncanonical_credentials_are_suggestions_only() {
        for text in [
            TOML.replace("example.only", "{env:TOKEN}"),
            TOML.replace("example.only", "{file:secret}"),
            TOML.replace("example.only", "$(helper)"),
            TOML.replace("example.only", "$TOKEN"),
            TOML.replace("Bearer", "Basic"),
            TOML.replace("url =", "bearer_token_env_var = 'TOKEN'\nurl ="),
            TOML.replace(
                "url =",
                "env_http_headers = { Authorization = 'TOKEN' }\nurl =",
            ),
            TOML.replace(URL, &format!("{URL}/")),
            TOML.replace(URL, &format!("{URL}/lite")),
        ] {
            let mut rows = Configured::default();
            rows.add(CODEX, &text);
            assert_eq!(rows.0.len(), 1);
            assert!(rows.take(CODEX, URL).is_none());
        }
    }

    #[test]
    fn ignore_disabled_stdio_nonlocal_and_unrelated_configurations() {
        let mut rows = Configured::default();
        for url in [
            "https://example.invalid/mcp",
            "https://8.8.8.8/mcp",
            "http://localhost:0/mcp",
            "http://localhost/../mcp",
            "http://localhost/mcp?token=example",
            "http://localhost/mcp#example",
            "http://user@localhost/mcp",
            "http://10.0.0.1/other",
        ] {
            rows.add(CODEX, &TOML.replace(URL, url));
        }
        rows.add(OPENCODE, &JSONC.replace("\"remote\"", "\"local\""));
        rows.add(CODEX, &TOML.replace("mijia_geek_mcp", "other"));
        rows.add(CODEX, &TOML.replace("url =", "enabled = false\nurl ="));
        rows.add(CODEX, &TOML.replace("url =", "command = 'helper'\nurl ="));
        rows.add(OPENCODE, &"[".repeat(4096));
        rows.add(OPENCODE, &format!("/* {JSONC}"));
        assert!(rows.0.is_empty());
    }
}
