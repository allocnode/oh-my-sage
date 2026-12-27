//! HTTP transport only. The shared TypeScript agent owns the model protocol.
use std::{collections::HashMap, sync::Mutex, time::Duration};

use reqwest::{Client, Url};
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

fn completions(base_url: &str) -> Reply<Url> {
    let mut url = service::trusted_url(base_url)?;
    url.path_segments_mut()
        .map_err(|_| "invalid_endpoint")?
        .pop_if_empty()
        .push("chat")
        .push("completions");
    Ok(url)
}

fn validate_body(body: &str) -> Reply<()> {
    if body.len() > MAX_BODY {
        return Err(LIMIT);
    }
    let data: Value = serde_json::from_str(body).map_err(|_| INVALID)?;
    let model = data["model"].as_str().ok_or(INVALID)?;
    let messages = data["messages"].as_array().ok_or(INVALID)?;
    if data["stream"] != true
        || model.trim().is_empty()
        || model.len() > 512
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

async fn forward(
    url: Url,
    api_key: Option<Zeroizing<String>>,
    body: String,
    channel: Channel<Vec<u8>>,
) -> Reply<()> {
    let http = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(90))
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|_| UNREACHABLE)?;
    let mut request = http
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .body(body);
    if let Some(key) = api_key {
        request = request.bearer_auth(key.as_str());
    }
    // Do not forward errors, redirects, provider headers or error bodies to
    // the webview. Any of these could include credentials or request content.
    let mut response = request.send().await.map_err(|_| UNREACHABLE)?;
    if !response.status().is_success() {
        return Err("model_rejected");
    }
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
    let key = service::validate_token(Some(api_key))?.map(Zeroizing::new);
    let url = completions(&base_url)?;
    validate_body(&body)?;
    tokio::select! {
        biased;
        _ = cancelled.changed() => Err(CANCELLED),
        result = forward(url, key, body, channel) => result,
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
            assert_eq!(completions(url).unwrap().path(), "/v1/chat/completions");
        }
        for url in [
            "http://example.org",
            "http://169.254.169.254",
            "https://me@example.org",
            "https://example.org/v1?key=example",
            "https:///example.org",
        ] {
            assert!(completions(url).is_err());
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
