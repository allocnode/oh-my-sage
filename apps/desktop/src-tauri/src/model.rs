//! HTTP transport only. The shared TypeScript agent owns the model protocol.
use std::{collections::HashMap, sync::Mutex, time::Duration};

use reqwest::{Client, RequestBuilder, Response, Url};
use serde_json::Value;
use tauri::{State, ipc::Channel};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::{Reply, service};

const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const INVALID: &str = "invalid_request";
const LIMIT: &str = "stream_limit";
const CANCELLED: &str = "stream_cancelled";
const UNREACHABLE: &str = "model_unavailable";

#[derive(Default)]
pub struct Streams(Mutex<HashMap<String, watch::Sender<bool>>>);

// No registry lock lives across an await. The lease also removes its key if
// the caller goes away or the upstream body fails midway through a response.
pub(crate) struct Lease<'a> {
    streams: &'a Streams,
    id: String,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.streams.0.lock() {
            map.remove(&self.id);
        }
    }
}

impl Streams {
    pub(crate) fn register(&self, id: String) -> Reply<(Lease<'_>, watch::Receiver<bool>)> {
        if id.is_empty() || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(INVALID);
        }
        let mut map = self.0.lock().map_err(|_| UNREACHABLE)?;
        if map.len() >= 4 || map.contains_key(&id) {
            return Err(LIMIT);
        }
        let (sender, receiver) = watch::channel(false);
        map.insert(id.clone(), sender);
        Ok((Lease { streams: self, id }, receiver))
    }

    fn cancel(&self, id: &str) -> Reply<()> {
        if let Some(sender) = self.0.lock().map_err(|_| UNREACHABLE)?.get(id) {
            sender.send_replace(true);
        }
        Ok(())
    }
}

fn endpoint(base_url: &str, route: &[&str]) -> Reply<Url> {
    let mut url = service::trusted_url(base_url)?;
    if url
        .path()
        .trim_end_matches('/')
        .ends_with("/chat/completions")
    {
        return Err("invalid_endpoint");
    }
    url.path_segments_mut()
        .map_err(|_| "invalid_endpoint")?
        .pop_if_empty()
        .extend(route);
    Ok(url)
}

fn valid_name(model: &str) -> bool {
    !model.trim().is_empty() && model.len() <= 512 && !model.chars().any(char::is_control)
}

#[tauri::command]
pub fn validate_model(base_url: String, model: String, api_key: String) -> Reply<()> {
    if !valid_name(&model) {
        return Err("invalid_model");
    }
    endpoint(&base_url, &["chat", "completions"])?;
    service::validate_token(Some(api_key))?;
    Ok(())
}

fn valid_parameters(data: &Value) -> bool {
    let in_range = |key: &str, max: f64| {
        data.get(key)
            .is_none_or(|v| v.as_f64().is_some_and(|n| (0.0..=max).contains(&n)))
    };
    in_range("temperature", 2.0)
        && in_range("top_p", 1.0)
        && data
            .get("max_tokens")
            .is_none_or(|v| matches!(v.as_u64(), Some(1..=1_000_000)))
        && data.get("reasoning_effort").is_none_or(|v| {
            matches!(
                v.as_str(),
                Some("none" | "minimal" | "low" | "medium" | "high" | "xhigh")
            )
        })
}

fn validate_body(body: &str) -> Reply<()> {
    if body.len() > MAX_BODY {
        return Err(LIMIT);
    }
    let data: Value = serde_json::from_str(body).map_err(|_| INVALID)?;
    let model = data["model"].as_str().ok_or(INVALID)?;
    let messages = data["messages"].as_array().ok_or(INVALID)?;
    if data["stream"] != true
        || !valid_name(model)
        || !valid_parameters(&data)
        || !(1..=2048).contains(&messages.len())
        || !messages.iter().all(|msg| {
            matches!(
                msg["role"].as_str(),
                Some("system" | "developer" | "user" | "assistant" | "tool" | "function")
            )
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

fn request(base_url: &str, api_key: String, body: Option<String>) -> Reply<RequestBuilder> {
    let key = service::validate_token(Some(api_key))?.map(Zeroizing::new);
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(90))
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|_| UNREACHABLE)?;
    let mut request = if let Some(body) = body {
        validate_body(&body)?;
        http.post(endpoint(base_url, &["chat", "completions"])?)
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .body(body)
    } else {
        http.get(endpoint(base_url, &["models"])?)
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(15))
    };
    if let Some(key) = key {
        request = request.bearer_auth(key.as_str());
    }
    Ok(request)
}

async fn send(request: RequestBuilder) -> Reply<Response> {
    // Do not forward errors, redirects, provider headers or error bodies to
    // the webview. Any of these could include credentials or request content.
    let response = request.send().await.map_err(|_| UNREACHABLE)?;
    if !response.status().is_success() {
        return Err("model_rejected");
    }
    Ok(response)
}

fn model_names(bytes: &[u8]) -> Reply<Vec<String>> {
    let list: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let mut names = list["data"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter_map(|item| item["id"].as_str())
        .map(str::trim)
        .filter(|id| valid_name(id))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

#[tauri::command]
pub async fn api_models(base_url: String, api_key: String) -> Reply<Vec<String>> {
    let mut response = send(request(&base_url, api_key, None)?).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNREACHABLE)? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err(LIMIT);
        }
        bytes.extend_from_slice(&chunk);
    }
    model_names(&bytes)
}

async fn forward(request: RequestBuilder, channel: Channel<Vec<u8>>) -> Reply<()> {
    let mut response = send(request).await?;
    let mut remaining = MAX_RESPONSE;
    // A provider can fragment a small response into many tiny packets.
    let mut chunks_left = 131_072usize;
    while let Some(bytes) = response.chunk().await.map_err(|_| UNREACHABLE)? {
        remaining = remaining.checked_sub(bytes.len()).ok_or(LIMIT)?;
        for block in bytes.chunks(16 * 1024) {
            chunks_left = chunks_left.checked_sub(1).ok_or(LIMIT)?;
            channel.send(block.to_vec()).map_err(|_| CANCELLED)?;
        }
    }
    // The command promise may resolve before an asynchronous channel fetch.
    // End on the same ordered channel so a slow final block cannot be lost.
    channel.send(Vec::new()).map_err(|_| CANCELLED)
}

#[tauri::command]
pub async fn model_stream(
    streams: State<'_, Streams>,
    id: String,
    base_url: String,
    api_key: String,
    body: String,
    channel: Channel<Vec<u8>>,
) -> Reply<()> {
    let (_lease, mut cancelled) = streams.register(id)?;
    let request = request(&base_url, api_key, Some(body))?;
    tokio::select! {
        biased;
        _ = cancelled.changed() => Err(CANCELLED),
        result = forward(request, channel) => result,
    }
}

#[tauri::command]
pub fn cancel_stream(streams: State<'_, Streams>, id: String) -> Reply<()> {
    streams.cancel(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_endpoint_appends_to_valid_model_base_only() {
        for url in [
            "https://provider.example/v1",
            "http://127.0.0.1:11434/v1/",
            "http://192.168.1.2:8080/v1",
        ] {
            assert_eq!(
                endpoint(url, &["chat", "completions"]).unwrap().path(),
                "/v1/chat/completions"
            );
            assert_eq!(endpoint(url, &["models"]).unwrap().path(), "/v1/models");
        }
        for url in [
            "http://example.org",
            "http://169.254.169.254",
            "https://me@example.org",
            "https://example.org/v1?key=example",
            "https:///example.org",
            "https://example.org/v1/chat/completions/",
        ] {
            assert!(endpoint(url, &["chat", "completions"]).is_err());
            assert!(endpoint(url, &["models"]).is_err());
        }
    }

    #[test]
    fn list_request_is_read_only_and_uses_the_same_optional_bearer() {
        let url = "https://provider.example/api/v1/";
        let anonymous = request(url, String::new(), None).unwrap().build().unwrap();
        assert_eq!(anonymous.method(), "GET");
        assert_eq!(
            anonymous.url().as_str(),
            "https://provider.example/api/v1/models"
        );
        assert!(anonymous.body().is_none());
        assert!(anonymous.headers().get("authorization").is_none());
        let login = request(url, "test-key".into(), None)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(login.headers()["authorization"], "Bearer test-key");
        assert!(request(url, "not valid".into(), None).is_err());
    }

    #[test]
    fn model_list_exposes_only_unique_nonempty_ids() {
        let response = br#"{"data":[{"id":"z"} ,{"id":" "},{"id":"z"},{"name":"not a model ID"},{"id":"a/model","owner":"private"}]}"#;
        assert_eq!(model_names(response).unwrap(), ["a/model", "z"]);
        assert!(model_names(br#"{"data":[]}"#).unwrap().is_empty());
        for invalid in [
            r#"{"data":"text"}"#,
            r#"{"error":{"message":"private"}}"#,
            "<html>",
        ] {
            assert_eq!(model_names(invalid.as_bytes()), Err(INVALID));
        }
    }

    #[test]
    fn custom_model_options_are_optional_and_sent_without_injecting_defaults() {
        let mut data = serde_json::json!({"stream":true,"model":"example","messages":[{"role":"user","content":"hi"}]});
        let check = |data: &Value| {
            let body = data.to_string();
            let model = request("https://example.org/v1", String::new(), Some(body.clone()))
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(model.method(), "POST");
            assert_eq!(model.body().unwrap().as_bytes().unwrap(), body.as_bytes());
        };
        check(&data);
        data["temperature"] = serde_json::json!(0);
        data["top_p"] = serde_json::json!(0.5);
        data["max_tokens"] = serde_json::json!(1500);
        data["reasoning_effort"] = serde_json::json!("xhigh");
        check(&data);
        for (field, value) in [
            ("temperature", serde_json::json!(2.1)),
            ("temperature", serde_json::json!(-1)),
            ("top_p", serde_json::json!(1.1)),
            ("max_tokens", serde_json::json!(0)),
            ("max_tokens", serde_json::json!(1.5)),
            ("max_tokens", serde_json::json!(1_000_001)),
            ("reasoning_effort", serde_json::json!("bad")),
        ] {
            let mut invalid = data.clone();
            invalid[field] = value;
            assert_eq!(validate_body(&invalid.to_string()), Err(INVALID));
        }
    }

    #[test]
    fn require_bounded_streaming_chat_body() {
        let mut data = serde_json::json!({"stream":true,"model":"example","messages":[{"role":"user","content":"hi"}]});
        assert!(validate_body(&data.to_string()).is_ok());
        data["stream"] = Value::Bool(false);
        assert!(validate_body(&data.to_string()).is_err());
        data["stream"] = Value::Bool(true);
        data["messages"] = serde_json::json!([{}]);
        assert!(validate_body(&data.to_string()).is_err());
        assert_eq!(validate_body(&" ".repeat(MAX_BODY + 1)), Err(LIMIT));
    }

    #[test]
    fn cancellation_is_scoped_and_dropped_registrations_release_the_id() {
        let streams = Streams::default();
        let (first, cancelled) = streams.register("first".into()).unwrap();
        let (_other, unaffected) = streams.register("other".into()).unwrap();
        assert!(streams.register("first".into()).is_err());
        streams.cancel("first").unwrap();
        assert!(*cancelled.borrow());
        assert!(!*unaffected.borrow());
        drop(first);
        assert!(streams.register("first".into()).is_ok());
    }
}
