//! Direct renewal with an independently approved application. Neither the
//! Geek account nor any other application's OAuth grant is an eligible source.
use super::{publish_private, read_private};
use base64::{Engine, engine::general_purpose::STANDARD};
use mijia_service::{Error, Result};
use reqwest::{Client, Response, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

const CONFIG: Error = Error::Invalid("independent MIPS authorization");
const AUTH: Error = Error::Unavailable("MIPS authorization requires renewal");
const ISSUE: Error = Error::Unavailable("MIPS certificate request failed");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Provider {
    backend: String,
    hub_did: String,
    client_id: String,
    business_id: String,
    redirect_uri: String,
    /// The exact HTTPS URL granted by the provider, without query or fragment.
    certificate_url: String,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    access_token: String,
    expires_at: u64,
    #[serde(default)]
    refresh_pending: bool,
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.client_secret.zeroize();
        self.refresh_token.zeroize();
        self.access_token.zeroize();
    }
}
fn valid(s: &str) -> bool {
    (1..=4096).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic())
}
fn parse(raw: &[u8], trusted: &str) -> Result<Provider> {
    let p: Provider = serde_json::from_slice(raw).map_err(|_| CONFIG)?;
    let url = reqwest::Url::parse(&p.certificate_url).map_err(|_| CONFIG)?;
    let callback = reqwest::Url::parse(&p.redirect_uri).map_err(|_| CONFIG)?;
    if !valid(&p.business_id)
        || !valid(&p.redirect_uri)
        || callback.scheme() != "https"
        || callback.host_str().is_none()
        || !callback.username().is_empty()
        || callback.password().is_some()
        || callback.fragment().is_some()
        || p.backend != "direct"
        || p.hub_did != trusted
        || !super::is_decimal(&p.client_id)
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || !matches!(
            url.host_str(),
            Some("mico.api.mijia.tech" | "api.io.mi.com" | "api.mijia.tech")
        )
        || !url.path().ends_with("/get_central_crt")
        || url.as_str() != p.certificate_url
    {
        return Err(CONFIG);
    }
    Ok(p)
}
async fn bounded(mut r: Response, err: Error) -> Result<Value> {
    if !r.status().is_success() {
        return Err(err);
    }
    let mut data = Zeroizing::new(Vec::new());
    while let Some(chunk) = r.chunk().await.map_err(|_| ISSUE)? {
        if data.len() + chunk.len() > 32768 {
            return Err(err);
        }
        data.extend_from_slice(&chunk)
    }
    decode(&data, err)
}
fn decode(data: &[u8], err: Error) -> Result<Value> {
    // Xiaomi Account may prefix the JSON document with its anti-XSSI marker.
    let data = data.trim_ascii_start();
    serde_json::from_slice(data.strip_prefix(b"&&&START&&&").unwrap_or(data)).map_err(|_| err)
}
fn checked_grant(p: &Provider, raw: &[u8]) -> Result<Grant> {
    let g: Grant = serde_json::from_slice(raw).map_err(|_| CONFIG)?;
    if g.refresh_pending {
        return Err(AUTH);
    }
    if g.client_id != p.client_id
        || !valid(&g.refresh_token)
        || !valid(&g.client_secret)
        || !valid(&g.access_token)
        || g.expires_at == 0
    {
        return Err(CONFIG);
    }
    Ok(g)
}
// https://dev.mi.com/xiaomihyperos/documentation/detail?pId=1516
// This is the account refresh endpoint, not the separate HealthKit service.
// Never log a request URL or propagate a reqwest error carrying its query.
fn refresh_request(client: &Client, p: &Provider, g: &Grant) -> Result<reqwest::Request> {
    let mut url =
        reqwest::Url::parse("https://account.xiaomi.com/oauth2/token").map_err(|_| CONFIG)?;
    url.query_pairs_mut()
        .append_pair("grant_type", "refresh_token")
        .append_pair("client_id", &g.client_id)
        .append_pair("redirect_uri", &p.redirect_uri)
        .append_pair("client_secret", &g.client_secret)
        .append_pair("refresh_token", &g.refresh_token);
    client.get(url).build().map_err(|_| CONFIG)
}
// The caller holds the enrollment lock for this whole exchange. Remove the
// one-use refresh token from disk BEFORE dispatch. Interruption, rejection,
// malformed replies or publication failures require a new authorization.
fn reserve(path: &Path, g: &mut Grant, previous: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if g.refresh_pending || read_private(path)?.as_slice() != previous {
        return Err(AUTH);
    }
    g.refresh_pending = true;
    let token = std::mem::take(&mut g.refresh_token);
    let result = publish_private(path, g, false);
    let pending = Zeroizing::new(serde_json::to_vec(g).map_err(|_| CONFIG)?);
    g.refresh_token = token;
    result?;
    Ok(pending)
}
fn rotate(g: &mut Grant, mut response: Value, now: u64) -> Result<()> {
    let ttl = response["expires_in"]
        .as_u64()
        .filter(|s| *s > 300)
        .ok_or(AUTH)?;
    let expiry = now.checked_add(ttl).ok_or(AUTH)?;
    let Value::String(access) = response["access_token"].take() else {
        return Err(AUTH);
    };
    if !valid(&access) {
        return Err(AUTH);
    }
    let Value::String(token) = response.get_mut("refresh_token").ok_or(AUTH)?.take() else {
        return Err(AUTH);
    };
    if !valid(&token) || token == g.refresh_token {
        return Err(AUTH);
    }
    g.refresh_token.zeroize();
    g.refresh_token = token;
    g.refresh_pending = false;
    g.access_token.zeroize();
    g.access_token = access;
    g.expires_at = expiry;
    Ok(())
}
fn certificate(response: Value) -> Result<Value> {
    if response["code"] != 0 {
        return Err(ISSUE);
    }
    let raw = response["result"]["cert"]
        .as_str()
        .or_else(|| response["result"]["crt"].as_str())
        .ok_or(ISSUE)?;
    let pem = if raw.starts_with("-----BEGIN CERTIFICATE-----") {
        raw.to_owned()
    } else {
        String::from_utf8(STANDARD.decode(raw).map_err(|_| ISSUE)?).map_err(|_| ISSUE)?
    };
    if !pem.starts_with("-----BEGIN CERTIFICATE-----") {
        return Err(ISSUE);
    }
    Ok(json!({"cert_pem":pem}))
}
pub(super) fn validate(dir: &Path, trusted: &str, config: &[u8]) -> Result<()> {
    let p = parse(config, trusted)?;
    checked_grant(&p, &read_private(&dir.join("oauth.json"))?)?;
    Ok(())
}
pub(super) async fn issue(dir: &Path, trusted: &str, config: &[u8], csr: &str) -> Result<Value> {
    let p = parse(config, trusted)?;
    let path = dir.join("oauth.json");
    let raw = read_private(&path)?;
    let mut g = checked_grant(&p, &raw)?;
    let client = Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| CONFIG)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CONFIG)?
        .as_secs();
    if g.expires_at <= now.saturating_add(300) {
        let request = refresh_request(&client, &p, &g)?;
        if read_private(&dir.join("issuer.json"))?.as_slice() != config {
            return Err(CONFIG);
        }
        let pending = reserve(&path, &mut g, &raw)?;
        let r = client.execute(request).await.map_err(|_| AUTH)?;
        rotate(&mut g, bounded(r, AUTH).await?, now)?;
        if *read_private(&path)? != *pending
            || read_private(&dir.join("issuer.json"))?.as_slice() != config
        {
            return Err(CONFIG);
        }
        publish_private(&path, &g, false)?;
    }
    if !valid(&g.access_token) {
        return Err(AUTH);
    }
    let reply = client
        .post(&p.certificate_url)
        .header("X-Client-AppId", p.client_id)
        .header("X-Client-BizId", p.business_id)
        .header("Authorization", format!("Bearer{}", g.access_token))
        .json(&json!({"csr":STANDARD.encode(csr)}))
        .send()
        .await
        .map_err(|_| ISSUE)?;
    certificate(bounded(reply, ISSUE).await?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_rejects_foreign_hosts_and_wrong_bindings() {
        let mut p = json!({"backend":"direct","hub_did":"42","client_id":"18","business_id":"test","redirect_uri":"https://test.invalid/return","certificate_url":"https://mico.api.mijia.tech/app/get_central_crt"});
        assert!(parse(p.to_string().as_bytes(), "42").is_ok());
        assert!(parse(p.to_string().as_bytes(), "99").is_err());
        for bad in [
            "http://mico.api.mijia.tech/app/get_central_crt",
            "https://mico.api.mijia.tech.example.org/get_central_crt",
            "https://x@api.io.mi.com/get_central_crt",
            "https://api.io.mi.com/get_central_crt?x",
        ] {
            p["certificate_url"] = json!(bad);
            assert!(parse(p.to_string().as_bytes(), "42").is_err());
        }
    }
    #[test]
    fn pending_token_is_durably_consumed_and_refused_after_interruption() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = dir.path().join("oauth.json");
        let p = Provider {
            backend: "direct".into(),
            hub_did: "42".into(),
            client_id: "18".into(),
            business_id: "test".into(),
            redirect_uri: "https://test.invalid/ok?test=1&lang=cn".into(),
            certificate_url: "https://mico.api.mijia.tech/app/get_central_crt".into(),
        };
        let mut g = Grant {
            client_id: p.client_id.clone(),
            client_secret: "test+&".into(),
            refresh_token: "old+&".into(),
            access_token: "fixture".into(),
            expires_at: 1,
            refresh_pending: false,
        };
        publish_private(&path, &g, true).unwrap();
        let original = read_private(&path).unwrap();
        // Build but never dispatch the request. Check proper encoding and avoid
        // emitting URLs or credentials even in an assertion failure.
        let req = refresh_request(&Client::new(), &p, &g).unwrap();
        assert_eq!(req.method(), reqwest::Method::GET);
        let args = req
            .url()
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert!(args["redirect_uri"] == p.redirect_uri);
        assert!(args["refresh_token"] == g.refresh_token);
        assert!(args["client_secret"] == g.client_secret);
        let pending = reserve(&path, &mut g, &original).unwrap();
        assert!(*read_private(&path).unwrap() == *pending);
        assert!(checked_grant(&p, &pending).is_err());
        assert!(reserve(&path, &mut g, &original).is_err());
        for bad in [
            json!({"access_token":"b","expires_in":500}),
            json!({"access_token":"b","refresh_token":"old+&","expires_in":500}),
        ] {
            assert!(rotate(&mut g, bad, 2).is_err());
            assert!(g.refresh_pending);
        }
        let ok = decode(
            br#"&&&START&&& {"access_token":"b","refresh_token":"new","expires_in":500}"#,
            AUTH,
        )
        .unwrap();
        rotate(&mut g, ok, 2).unwrap();
        publish_private(&path, &g, false).unwrap();
        let active = checked_grant(&p, &read_private(&path).unwrap()).unwrap();
        assert!(active.refresh_token == "new" && !active.refresh_pending);
    }
    #[test]
    fn rotating_grant_requires_valid_response() {
        let mut g = Grant {
            client_id: "18".into(),
            client_secret: "test".into(),
            access_token: "old".into(),
            refresh_token: "old".into(),
            expires_at: 1,
            refresh_pending: true,
        };
        assert!(
            rotate(
                &mut g,
                json!({"access_token":"a","expires_in":500,"refresh_token":""}),
                2
            )
            .is_err()
        );
        assert!(g.access_token == "old");
        rotate(
            &mut g,
            json!({"access_token":"b","expires_in":500,"refresh_token":"r"}),
            2,
        )
        .unwrap();
        assert!(g.access_token == "b" && g.refresh_token == "r" && g.expires_at == 502);
        assert!(certificate(json!({"code":0,"result":{"cert":"junk"}})).is_err());
        assert!(
            certificate(
                json!({"code":0,"result":{"cert":STANDARD.encode("-----BEGIN CERTIFICATE-----")}})
            )
            .is_ok()
        );
    }
}
