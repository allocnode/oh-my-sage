//! A separate origin for Xiaomi's editor. The host owns the authenticated
//! session. The editor consumes the same data model over a private MessagePort.
pub(crate) mod products;
use crate::Reply;
use mijia_service::ports::Models;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};
use tauri::{
    Manager, UriSchemeContext, UriSchemeResponder, Wry,
    http::{Request, Response},
};

const CDN: &str = "//cdn.cnbj1.fds.api.mi-img.com/mijia-tob/prod/ai-config/";
const UI: &str = "ai-config-v5/ai-config-v5.014a13.js";
const GATEWAY: &str = "gateway/gateway.6cbc85.js";
const ENTRY: &str = "By.render(o.createElement(Ry,null))";
const START: &str = include_str!("mount.js");
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; base-uri 'none'; form-action 'none'; object-src 'none'; connect-src data: blob:";
const ASSET_ERROR: &str = "editor_asset";
const SPEC_ERROR: &str = "editor_spec";
const MAX: usize = 4 * 1024 * 1024;
const WEEK: Duration = Duration::from_secs(7 * 86400);
static FILES: LazyLock<BTreeMap<&'static str, &'static str>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog.json")).expect("editor asset catalog")
});

fn cache_root(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_cache_dir().ok().map(|p| p.join("geek"))
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

async fn fetch(url: &str) -> Reply<Vec<u8>> {
    fetch_limited(url, MAX).await
}
async fn fetch_limited(url: &str, limit: usize) -> Reply<Vec<u8>> {
    static HTTP: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .timeout(Duration::from_secs(20))
            .build()
            .ok()
    });
    let mut response = HTTP
        .as_ref()
        .ok_or(ASSET_ERROR)?
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ASSET_ERROR)?;
    if !response.status().is_success() {
        return Err(ASSET_ERROR);
    }
    let mut bytes = Vec::new();
    while let Some(data) = response.chunk().await.map_err(|_| ASSET_ERROR)? {
        if data.len() > limit - bytes.len() {
            return Err(ASSET_ERROR);
        }
        bytes.extend_from_slice(&data)
    }
    Ok(bytes)
}

fn store_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let Some(folder) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(folder)?;
    let mut f = tempfile::NamedTempFile::new_in(folder)?;
    f.write_all(data)?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn cached_file(path: &Path) -> Option<(Vec<u8>, bool)> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX as u64 {
        return None;
    }
    let fresh = meta
        .modified()
        .ok()
        .and_then(|v| v.elapsed().ok())
        .is_some_and(|v| v < WEEK);
    Some((std::fs::read(path).ok()?, fresh))
}

async fn resource(root: Option<&Path>, url: &str, expected: Option<&str>) -> Reply<Vec<u8>> {
    let path = root.map(|p| {
        p.join(
            expected
                .map(str::to_owned)
                .unwrap_or_else(|| digest(url.as_bytes())),
        )
    });
    let valid = |b: &[u8]| match expected {
        Some(pin) => digest(b) == pin,
        None => serde_json::from_slice::<Value>(b).is_ok_and(|v| v.is_object()),
    };
    let previous = path
        .as_deref()
        .and_then(cached_file)
        .filter(|(b, _)| valid(b));
    if let Some((b, true)) = previous.as_ref() {
        return Ok(b.clone());
    }
    if let Some((b, _)) = previous.as_ref().filter(|_| expected.is_some()) {
        return Ok(b.clone());
    }
    match fetch(url).await {
        Ok(bytes) if valid(&bytes) => {
            if let Some(p) = path {
                let _ = store_file(&p, &bytes);
            }
            Ok(bytes)
        }
        _ => previous.map(|(b, _)| b).ok_or(ASSET_ERROR),
    }
}

// Keep the original palette, card renderers, styles and tools. Each
// version-specific UI binding has exactly one anchor in the pinned entry.
fn local_asset(name: &str, data: Vec<u8>) -> Reply<(&'static str, Vec<u8>)> {
    if name.ends_with(".png") {
        return Ok(("image/png", data));
    }
    let css = name.ends_with(".css");
    let mut text = String::from_utf8(data).map_err(|_| ASSET_ERROR)?;
    if name == UI {
        if text.matches(ENTRY).count() != 1 {
            return Err(ASSET_ERROR);
        }
        text = text.replacen(ENTRY, START.trim(), 1);
    }
    let bindings = match name {
        UI => Some(include_str!("local-files.json")),
        GATEWAY => Some(include_str!("gateway-bindings.json")),
        _ => None,
    };
    if let Some(bindings) = bindings {
        let files: Vec<(String, String)> =
            serde_json::from_str(bindings).map_err(|_| ASSET_ERROR)?;
        for (pattern, replacement) in files {
            if text.matches(pattern.as_str()).count() != 1 {
                return Err(ASSET_ERROR);
            }
            text = text.replacen(pattern.as_str(), &replacement, 1);
        }
    }
    Ok((
        if css {
            "text/css; charset=utf-8"
        } else {
            "text/javascript; charset=utf-8"
        },
        text.replace(CDN, if css { "../" } else { "./" })
            .into_bytes(),
    ))
}
// Image references from the hub and model index use the same local cache, never
// an arbitrary remote origin or a filesystem path from its graph.
#[derive(Default)]
struct ProductImage {
    url: String,
    last_failure: tokio::sync::Mutex<Option<Instant>>,
}

static PRODUCTS: LazyLock<std::sync::Mutex<BTreeMap<String, Arc<ProductImage>>>> =
    LazyLock::new(Default::default);

pub fn product_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut url = url::Url::parse(&if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.to_owned()
    })
    .ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !["mi-img.com", "mifile.cn", "xiaomi.com", "mi.com"]
            .iter()
            .any(|suffix| {
                url.domain().is_some_and(|host| {
                    host == *suffix
                        || host
                            .strip_suffix(*suffix)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                })
            })
    {
        return None;
    }
    url.set_scheme("https").ok()?;
    url.set_fragment(None);
    let key = digest(url.as_str().as_bytes());
    PRODUCTS.lock().ok()?.entry(key.clone()).or_insert_with(|| {
        Arc::new(ProductImage {
            url: url.to_string(),
            ..Default::default()
        })
    });
    Some(format!("./product/{key}"))
}
fn product_type(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP".as_slice()) {
        Some("image/webp")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else {
        None
    }
}
async fn product(key: &str, root: Option<&Path>) -> Reply<(&'static str, Vec<u8>)> {
    let photo = PRODUCTS
        .lock()
        .ok()
        .and_then(|m| m.get(key).cloned())
        .ok_or(ASSET_ERROR)?;
    // Multiple cards often reference the same image. Recheck the disk after
    // the first request finishes and avoid retrying a dead URL on every card.
    let mut failed = photo.last_failure.lock().await;
    let path = root.map(|p| p.join("products").join(key));
    let cached = path
        .as_deref()
        .and_then(cached_file)
        .and_then(|(bytes, fresh)| Some((product_type(&bytes)?, bytes, fresh)));
    if let Some((ty, bytes, true)) = cached.as_ref() {
        return Ok((*ty, bytes.clone()));
    }
    if failed
        .as_ref()
        .is_some_and(|at| at.elapsed() < Duration::from_secs(600))
    {
        return cached.map(|(ty, b, _)| (ty, b)).ok_or(ASSET_ERROR);
    }
    if let Ok(Ok(bytes)) = tokio::time::timeout(Duration::from_secs(5), fetch(&photo.url)).await
        && let Some(mime) = product_type(&bytes)
    {
        if let Some(p) = path {
            let _ = store_file(&p, &bytes);
        }
        *failed = None;
        return Ok((mime, bytes));
    }
    *failed = Some(Instant::now());
    cached.map(|(ty, b, _)| (ty, b)).ok_or(ASSET_ERROR)
}

async fn content(name: &str, root: Option<&Path>) -> Reply<(&'static str, Vec<u8>)> {
    if let Some(model) = name.strip_prefix("catalog/") {
        return products::image(model, root).await;
    }
    if let Some(key) = name.strip_prefix("product/") {
        return product(key, root).await;
    }
    match name {
        "index.html" => Ok((
            "text/html; charset=utf-8",
            include_bytes!("index.html").to_vec(),
        )),
        "surface.js" => Ok((
            "text/javascript; charset=utf-8",
            include_bytes!("surface.js").to_vec(),
        )),
        "layout.js" => Ok((
            "text/javascript; charset=utf-8",
            include_bytes!("layout.js").to_vec(),
        )),
        _ => {
            let pin = *FILES.get(name).ok_or(ASSET_ERROR)?;
            let bytes = resource(root, &format!("https:{CDN}{name}"), Some(pin)).await?;
            local_asset(name, bytes)
        }
    }
}

pub fn serve(
    context: UriSchemeContext<'_, Wry>,
    request: Request<Vec<u8>>,
    reply: UriSchemeResponder,
) {
    let root = cache_root(context.app_handle());
    let name = request.uri().path().trim_start_matches('/').to_owned();
    let allowed = context.webview_label() == "main" && request.method() == tauri::http::Method::GET;
    tauri::async_runtime::spawn(async move {
        let (status, ty, body) = match if allowed {
            content(&name, root.as_deref()).await
        } else {
            Err(ASSET_ERROR)
        } {
            Ok((ty, data)) => (200, ty, data),
            Err(_) => (404, "text/plain", Vec::new()),
        };
        let response = Response::builder()
            .status(status)
            .header("Content-Type", ty)
            .header("Content-Security-Policy", CSP)
            .header("Referrer-Policy", "no-referrer")
            .header("X-Content-Type-Options", "nosniff")
            .header("Cache-Control", "no-store")
            .body(body)
            .expect("static editor headers");
        reply.respond(response);
    });
}

fn model(urn: &str) -> bool {
    urn.starts_with("urn:miot-spec-v2:device:")
        && urn.len() <= 512
        && urn
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
}
pub(crate) async fn spec(app: &tauri::AppHandle, params: &Value) -> Reply<Value> {
    let root = cache_root(app);
    let urn = params["urn"].as_str().unwrap_or_default();
    let path = params["path"].as_str().ok_or(SPEC_ERROR)?;
    let url = match path {
        "/miot-spec-v2/instance" if model(urn) => {
            let mut miot = mijia_gateway::miot::Miot::new().map_err(|_| SPEC_ERROR)?;
            if let Some(dir) = root {
                let _ = std::fs::create_dir_all(&dir);
                miot = miot.with_cache(dir);
            }
            let response = miot
                .definition(urn.to_owned())
                .await
                .map_err(|_| SPEC_ERROR)?;
            return Ok((*response).clone());
        }
        "/instance/v2/multiLanguage" if model(urn) => {
            format!("https://miot-spec.org{path}?urn={urn}")
        }
        "/miot-spec-v2/template/list/device"
        | "/miot-spec-v2/template/list/property"
        | "/miot-spec-v2/template/list/event"
        | "/miot-spec-v2/template/list/service"
        | "/miot-spec-v2/template/list/action"
        | "/miot-spec-v2/normalization/list/property_value"
            if urn.is_empty() =>
        {
            format!("https://miot-spec.org{path}")
        }
        _ => return Err(SPEC_ERROR),
    };
    let bytes = resource(root.as_deref(), &url, None)
        .await
        .map_err(|_| SPEC_ERROR)?;
    serde_json::from_slice(&bytes).map_err(|_| SPEC_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_assets_require_the_pinned_entry_and_unique_bindings() {
        let page = include_str!("index.html");
        for attr in page
            .split('"')
            .filter(|s| s.ends_with(".js") || s.ends_with(".css"))
        {
            assert!(
                matches!(attr, "surface.js" | "layout.js") || FILES.contains_key(attr),
                "{attr}"
            );
        }
        assert!(FILES.contains_key(UI));
        let bindings: Vec<(String, String)> =
            serde_json::from_str(include_str!("local-files.json")).unwrap();
        let original = std::iter::once(ENTRY)
            .chain(bindings.iter().map(|(pattern, _)| pattern.as_str()))
            .collect::<Vec<_>>()
            .join("\n");
        let (_, script) = local_asset(UI, original.as_bytes().to_vec()).unwrap();
        let script = String::from_utf8(script).unwrap();
        assert!(script.contains("mountSageEditor"));
        assert!(script.contains("Jd.sizeTool.run"));
        assert!(local_asset(UI, format!("{original}\n{ENTRY}").into_bytes()).is_err());
        assert!(local_asset(UI, ENTRY.as_bytes().to_vec()).is_err());
    }

    #[test]
    fn failed_log_pages_cannot_be_interpreted_as_end_of_history() {
        assert!(FILES.contains_key(GATEWAY));
        let anchors: Vec<(String, String)> =
            serde_json::from_str(include_str!("gateway-bindings.json")).unwrap();
        let input = anchors.iter().map(|(k, _)| k.as_str()).collect::<String>();
        let (_, body) = local_asset(GATEWAY, input.as_bytes().to_vec()).unwrap();
        assert!(String::from_utf8(body).unwrap().contains("throw"));
        assert!(local_asset(GATEWAY, input.repeat(2).into_bytes()).is_err());
        assert!(local_asset(GATEWAY, vec![]).is_err());
    }

    #[test]
    fn device_art_uses_fixed_cache_keys_and_the_supported_image_formats() {
        let path = product_url("//cdn.cnbj1.fds.api.mi-img.com/product/one.png").unwrap();
        assert_eq!(path.len(), "./product/".len() + 64);
        for link in [
            "file:///private",
            "https://notmi.com/icon",
            "https://mi.com.invalid/x",
            "https://user@mi.com/x",
        ] {
            assert_eq!(product_url(link), None);
        }
        assert_eq!(product_type(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert!(product_type(b"<html>").is_none());
    }
}
