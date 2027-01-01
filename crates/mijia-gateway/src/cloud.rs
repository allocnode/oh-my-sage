//! Mainland Xiaomi Home authorization for a pinned hub.
//!
//! Protocol adaptation of go2rtc v1.9.14, pkg/xiaomi/cloud.go and
//! internal/xiaomi/xiaomi.go (https://github.com/AlexxIT/go2rtc).
//!
//! MIT License
//!
//! Copyright (c) 2022 Alexey Khit
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use rand_core::{OsRng, RngCore};
use rc4::{KeyInit, Rc4, StreamCipher, consts::U32};
use reqwest::header::{COOKIE, HeaderMap, HeaderValue, LOCATION, SET_COOKIE};
use reqwest::{Client, Response, Url, redirect::Policy};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use mijia_service::{Error, ports::LoginCode};

mod camera;
pub(crate) use camera::authorize_camera;
pub mod enroll;
pub mod scenes;

const LOGIN: &str = "https://account.xiaomi.com/pass/serviceLogin?_json=true&sid=xiaomiio";
const API: &str = "https://api.io.mi.com/app";
const LIST: &str = "/v2/home/device_list_page";
const AUTH: &str = "Xiaomi account authorization failed";
const NETWORK: &str = "Xiaomi cloud connection failed";
const CLOUD: &str = "Xiaomi cloud request failed";

type CloudResult<T> = Result<T, &'static str>;

fn client(agent: &'static str, timeout: Duration) -> CloudResult<Client> {
    // Check all redirects ourselves. In particular, never forward passToken.
    Client::builder()
        .user_agent(agent)
        .https_only(true)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .timeout(timeout)
        .build()
        .map_err(|_| NETWORK)
}

async fn authorized(account: &str, pass_token: &str) -> CloudResult<(Client, Auth)> {
    authorize(account, pass_token, false).await
}

async fn authorize(account: &str, pass_token: &str, mobile: bool) -> CloudResult<(Client, Auth)> {
    if !decimal_id(account) || !cookie_value(pass_token) {
        return Err(AUTH);
    }
    let client = client(
        concat!("mijia-geek-mcp/", env!("CARGO_PKG_VERSION")),
        Duration::from_secs(15),
    )?;
    let auth = login(&client, account, pass_token, mobile).await?;
    Ok((client, auth))
}

fn decimal_id(value: &str) -> bool {
    (1..=24).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Deserialize)]
struct Devices {
    list: Vec<Device>,
}

// Discard other fields (including device tokens) during deserialization.
#[derive(Deserialize)]
struct Device {
    did: Option<String>,
    model: Option<String>,
    localip: Option<String>,
    mac: Option<String>,
    #[serde(default)]
    name: serde_json::Value,
    #[serde(default)]
    home_name: serde_json::Value,
    #[serde(default, rename = "homeName")]
    alternate_home: serde_json::Value,
    #[serde(default)]
    home_id: serde_json::Value,
    #[serde(rename = "isOnline", default)]
    online: serde_json::Value,
}

async fn body(mut response: Response, limit: usize) -> CloudResult<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| NETWORK)? {
        if chunk.len() > limit - bytes.len() {
            return Err(CLOUD);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn cookie_value(value: &str) -> bool {
    (1..=8192).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b';' | b'\\'))
}

fn secret_header(value: Zeroizing<String>) -> CloudResult<HeaderValue> {
    let mut header = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| AUTH)?;
    header.set_sensitive(true);
    Ok(header)
}

#[derive(Deserialize)]
struct Login {
    code: Option<i64>,
    location: String,
    ssecurity: Option<String>,
    #[serde(rename = "userId", default)]
    identity: serde_json::Value,
    #[serde(rename = "cUserId")]
    cloud_id: Option<String>,
}

#[derive(Deserialize)]
struct Extension {
    ssecurity: String,
}

fn login_response(bytes: &[u8]) -> CloudResult<Login> {
    let raw = bytes.strip_prefix(b"&&&START&&&").ok_or(CLOUD)?;
    let denied = || {
        if api_failure(raw) == NETWORK {
            NETWORK
        } else {
            AUTH
        }
    };
    let login: Login = serde_json::from_slice(raw).map_err(|e| {
        if e.is_syntax() || e.is_eof() {
            CLOUD
        } else {
            denied()
        }
    })?;
    if login.code.unwrap_or(0) != 0 {
        return Err(denied());
    }
    Ok(login)
}

fn check_redirect(url: Url, mobile: bool) -> CloudResult<Url> {
    let accepted = if mobile {
        matches!(
            url.host_str(),
            Some("sts.api.mijia.tech" | "api.mijia.tech" | "account.xiaomi.com")
        )
    } else {
        matches!(
            url.host_str(),
            Some("sts.api.io.mi.com" | "api.io.mi.com" | "account.xiaomi.com")
        )
    };
    if url.scheme() != "https"
        || !accepted
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return Err(AUTH);
    }
    Ok(url)
}

#[derive(Default)]
struct LoginCookies {
    matched_user: bool,
    c_user: Zeroizing<String>,
    service: Zeroizing<String>,
    security: Zeroizing<Vec<u8>>,
}

fn security_bytes(encoded: String) -> CloudResult<Zeroizing<Vec<u8>>> {
    let encoded = Zeroizing::new(encoded);
    let decoded = Zeroizing::new(B64.decode(encoded.as_bytes()).map_err(|_| AUTH)?);
    if decoded.is_empty() {
        return Err(AUTH);
    }
    Ok(decoded)
}

impl LoginCookies {
    fn from_mobile(account: &str, info: &Login, headers: &HeaderMap) -> CloudResult<Self> {
        let mut jar = Self::default();
        if !info.identity.is_null() {
            if info
                .identity
                .as_str()
                .map(str::to_owned)
                .or_else(|| info.identity.as_u64().map(|id| id.to_string()))
                .as_deref()
                != Some(account)
            {
                return Err(AUTH);
            }
            jar.matched_user = true;
        }
        if let Some(cloud_id) = info.cloud_id.as_ref().filter(|v| cookie_value(v)) {
            jar.c_user = Zeroizing::new(cloud_id.clone());
        }
        jar.collect(account, headers)?;
        Ok(jar)
    }

    fn collect(&mut self, account: &str, headers: &HeaderMap) -> CloudResult<()> {
        for header in headers.get_all(SET_COOKIE) {
            let raw = header.to_str().map_err(|_| AUTH)?;
            let pair = raw.split(';').next().ok_or(AUTH)?;
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            match name.trim() {
                "userId" if value == account => self.matched_user = true,
                "userId" => return Err(AUTH),
                "cUserId" if cookie_value(value) => self.c_user = Zeroizing::new(value.to_owned()),
                "serviceToken" if cookie_value(value) => {
                    self.service = Zeroizing::new(value.to_owned());
                }
                "cUserId" | "serviceToken" => return Err(AUTH),
                _ => {}
            }
        }
        if let Some(ext) = headers.get("extension-pragma") {
            let extra: Extension = serde_json::from_slice(ext.as_bytes()).map_err(|_| AUTH)?;
            self.security = security_bytes(extra.ssecurity)?;
        }
        Ok(())
    }

    fn complete(&self) -> bool {
        self.matched_user
            && !self.service.is_empty()
            && !self.c_user.is_empty()
            && !self.security.is_empty()
    }
}

struct Auth {
    cookie: HeaderValue,
    security: Zeroizing<Vec<u8>>,
}

fn http_failure(status: reqwest::StatusCode, fallback: &'static str) -> &'static str {
    if status.is_server_error() || matches!(status.as_u16(), 408 | 429) {
        NETWORK
    } else if matches!(status.as_u16(), 401 | 403) {
        AUTH
    } else {
        fallback
    }
}

async fn login(client: &Client, account: &str, token: &str, mobile: bool) -> CloudResult<Auth> {
    let cookie = secret_header(Zeroizing::new(format!(
        "userId={account}; passToken={token}"
    )))?;
    let response = client
        .get(if mobile { enroll::SERVICE } else { LOGIN })
        .header(COOKIE, cookie)
        .send()
        .await
        .map_err(|_| NETWORK)?;
    if !response.status().is_success() {
        return Err(http_failure(response.status(), AUTH));
    }
    let headers = response.headers().clone();
    let info = login_response(&body(response, 256 * 1024).await?)?;
    let location = |url| check_redirect(url, mobile);
    let mut url = location(Url::parse(&info.location).map_err(|_| AUTH)?)?;
    let mut cookies = if mobile {
        LoginCookies::from_mobile(account, &info, &headers)?
    } else {
        LoginCookies::default()
    };
    if let Some(encoded) = info.ssecurity {
        cookies.security = security_bytes(encoded)?;
    }
    for _ in 0..5 {
        let response = client.get(url.clone()).send().await.map_err(|_| NETWORK)?;
        let status = response.status();
        if !status.is_success() && !status.is_redirection() {
            return Err(http_failure(status, AUTH));
        }
        cookies.collect(account, response.headers())?;
        if cookies.complete() {
            let cookie = if mobile {
                secret_header(Zeroizing::new(format!(
                    "userId={account}; cUserId={}; serviceToken={}; yetAnotherServiceToken={}; locale=zh_CN; countryCode=CN; timezone_id=Asia/Shanghai",
                    cookies.c_user.as_str(),
                    cookies.service.as_str(),
                    cookies.service.as_str()
                )))?
            } else {
                secret_header(Zeroizing::new(format!(
                    "userId={account}; cUserId={}; serviceToken={}",
                    cookies.c_user.as_str(),
                    cookies.service.as_str()
                )))?
            };
            return Ok(Auth {
                cookie,
                security: cookies.security,
            });
        }
        if !status.is_redirection() {
            return Err(AUTH);
        }
        let next = response
            .headers()
            .get(LOCATION)
            .and_then(|h| h.to_str().ok())
            .ok_or(AUTH)?;
        url = location(url.join(next).map_err(|_| AUTH)?)?;
    }
    Err(AUTH)
}

fn nonce() -> CloudResult<[u8; 12]> {
    let minutes = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CLOUD)?
        .as_secs()
        / 60;
    let mut bytes = [0; 12];
    OsRng.try_fill_bytes(&mut bytes[..8]).map_err(|_| CLOUD)?;
    bytes[8..].copy_from_slice(&u32::try_from(minutes).map_err(|_| CLOUD)?.to_be_bytes());
    Ok(bytes)
}

fn signed_nonce(security: &[u8], nonce: &[u8; 12]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(
        Sha256::new()
            .chain_update(security)
            .chain_update(nonce)
            .finalize()
            .into(),
    )
}

// The Xiaomi Home wire format signs the API path without the "/app" prefix.
fn signature(key: &[u8; 32], path: &str, data: &str, hash: Option<&str>) -> String {
    let encoded = Zeroizing::new(B64.encode(key));
    let mut digest = Sha1::new()
        .chain_update(b"POST&")
        .chain_update(path)
        .chain_update(b"&data=")
        .chain_update(data);
    if let Some(hash) = hash {
        digest.update(b"&rc4_hash__=");
        digest.update(hash);
    }
    digest.update(b"&");
    digest.update(encoded.as_bytes());
    B64.encode(digest.finalize())
}

// Xiaomi's existing protocol starts a fresh RC4-drop1024 stream per field.
fn transform(key: &[u8; 32], bytes: &mut [u8]) -> CloudResult<()> {
    let mut cipher = Rc4::<U32>::new_from_slice(key).map_err(|_| CLOUD)?;
    let mut discard = Zeroizing::new([0_u8; 1024]);
    cipher.apply_keystream(discard.as_mut_slice());
    cipher.apply_keystream(bytes);
    Ok(())
}

fn encrypted_field(key: &[u8; 32], value: &str) -> CloudResult<String> {
    let mut bytes = Zeroizing::new(value.as_bytes().to_vec());
    transform(key, &mut bytes)?;
    Ok(B64.encode(bytes.as_slice()))
}

#[derive(Serialize)]
struct XiaomiForm {
    #[serde(skip_serializing_if = "Option::is_none")]
    ssecurity: Option<String>,
    #[serde(rename = "_nonce")]
    nonce: String,
    data: String,
    #[serde(rename = "rc4_hash__")]
    hash: String,
    signature: String,
}

fn make_form(key: &[u8; 32], nonce: &[u8; 12], path: &str, json: &str) -> CloudResult<XiaomiForm> {
    let inner = Zeroizing::new(signature(key, path, json, None));
    let data = encrypted_field(key, json)?;
    let hash = encrypted_field(key, &inner)?;
    Ok(XiaomiForm {
        ssecurity: None,
        signature: signature(key, path, &data, Some(&hash)),
        nonce: B64.encode(nonce),
        data,
        hash,
    })
}

#[derive(Deserialize)]
struct Envelope<T> {
    code: i64,
    result: Option<T>,
}

// An HTTP 200 can still contain an offline device or a busy RPC. Error
// responses may have a different result shape. Only recognize explicit
// transient conditions, never expose a server-provided message to callers.
fn api_failure(bytes: &[u8]) -> &'static str {
    #[derive(Deserialize)]
    struct Status {
        code: i64,
        message: Option<String>,
    }
    let Ok(status) = serde_json::from_slice::<Status>(bytes) else {
        return CLOUD;
    };
    if matches!(status.code, 408 | 429 | 500..=599) {
        return NETWORK;
    }
    if matches!(status.code, 401 | 403) {
        return AUTH;
    }
    if status.code == 0 {
        return CLOUD;
    }
    match status
        .message
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "device offline"
        | "device is offline"
        | "device not online"
        | "device unavailable"
        | "device is unavailable"
        | "device busy"
        | "device is busy"
        | "device timeout"
        | "设备离线"
        | "设备不在线"
        | "设备忙"
        | "设备繁忙"
        | "设备暂不可用" => NETWORK,
        _ => CLOUD,
    }
}

fn decode<T: DeserializeOwned>(key: &[u8; 32], wire: &[u8]) -> CloudResult<T> {
    let clear = decrypt(key, wire)?;
    result(&clear)
}

fn decrypt(key: &[u8; 32], wire: &[u8]) -> CloudResult<Zeroizing<Vec<u8>>> {
    let mut clear = Zeroizing::new(B64.decode(wire.trim_ascii()).map_err(|_| CLOUD)?);
    transform(key, &mut clear)?;
    Ok(clear)
}

fn result<T: DeserializeOwned>(clear: &[u8]) -> CloudResult<T> {
    let envelope: Envelope<T> = serde_json::from_slice(clear).map_err(|_| api_failure(clear))?;
    if envelope.code != 0 {
        return Err(api_failure(clear));
    }
    envelope.result.ok_or(CLOUD)
}

impl Auth {
    async fn request<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        params: &str,
    ) -> CloudResult<T> {
        self.post(client, path, params, false).await
    }

    async fn post<T: DeserializeOwned>(
        &self,
        client: &Client,
        path: &str,
        params: &str,
        mobile: bool,
    ) -> CloudResult<T> {
        let nonce = nonce()?;
        let key = signed_nonce(&self.security, &nonce);
        let mut form = make_form(&key, &nonce, path, params)?;
        let base = if mobile {
            "https://api.mijia.tech/app"
        } else {
            API
        };
        let mut builder = client
            .post(format!("{base}{path}"))
            .header(COOKIE, self.cookie.clone());
        if mobile {
            form.ssecurity = Some(B64.encode(self.security.as_slice()));
            builder = builder
                .header("accept-encoding", "identity")
                .header("miot-accept-encoding", "GZIP")
                .header("miot-encrypt-algorithm", "ENCRYPT-RC4")
                .header("x-xiaomi-protocal-flag-cli", "PROTOCAL-HTTP2");
        }
        let response = builder.form(&form).send().await.map_err(|_| NETWORK)?;
        if response.status() != reqwest::StatusCode::OK {
            if mobile && response.status().as_u16() == 401 {
                return Err(AUTH);
            }
            return Err(http_failure(response.status(), CLOUD));
        }
        let bytes = body(response, 8 * 1024 * 1024).await?;
        if mobile {
            return scenes::decode_response(&key, &bytes);
        }
        decode(&key, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_requires_xiaomi_envelope_and_success() {
        let raw = br#"&&&START&&&{"code":0,"ssecurity":"YWJj","location":"https://sts.api.io.mi.com/sts"}"#;
        let info = login_response(raw).unwrap();
        assert_eq!(info.ssecurity.as_deref(), Some("YWJj"));
        assert!(check_redirect(Url::parse(&info.location).unwrap(), false).is_ok());
        for bad in [
            r#"{"location":"https://sts.api.io.mi.com/sts"}"#,
            "&&&START&&&{malformed",
        ] {
            assert_eq!(login_response(bad.as_bytes()).err(), Some(CLOUD));
        }
        for bad in [
            r#"&&&START&&&{"code":9,"location":"https://sts.api.io.mi.com/sts"}"#,
            r#"&&&START&&&{"notificationUrl":"https://account.xiaomi.com"}"#,
        ] {
            assert_eq!(login_response(bad.as_bytes()).err(), Some(AUTH));
        }
    }

    #[test]
    fn rejects_other_origins_even_if_the_hostname_is_a_prefix() {
        for invalid in [
            "http://sts.api.io.mi.com/sts",
            "https://sts.api.io.mi.com.example.org/sts",
            "https://example.org@api.io.mi.com/app",
            "https://api.io.mi.com:444/app",
            "https://us.api.io.mi.com/app",
            "https://127.0.0.1/",
            "https://account.xiaomi.com/#fragment",
        ] {
            assert_eq!(
                check_redirect(Url::parse(invalid).unwrap(), false),
                Err(AUTH)
            );
        }
    }

    #[test]
    fn cookies_from_two_hops_require_the_requested_identity() {
        let mut cookies = LoginCookies::default();
        let mut first = HeaderMap::new();
        first.append(SET_COOKIE, HeaderValue::from_static("userId=42; Path=/"));
        first.append(SET_COOKIE, HeaderValue::from_static("cUserId=u=; Secure"));
        cookies.collect("42", &first).unwrap();
        assert!(!cookies.complete());
        let mut second = HeaderMap::new();
        second.append(
            SET_COOKIE,
            HeaderValue::from_static("serviceToken=fake==; Path=/"),
        );
        second.append(
            "extension-pragma",
            HeaderValue::from_static(r#"{"ssecurity":"YWJj"}"#),
        );
        cookies.collect("42", &second).unwrap();
        assert!(cookies.complete());
        assert_eq!(cookies.service.as_str(), "fake==");
        assert_eq!(cookies.security.as_slice(), b"abc");
        assert_eq!(cookies.collect("43", &first), Err(AUTH));
        assert!(
            secret_header(Zeroizing::new("userId=42".to_string()))
                .unwrap()
                .is_sensitive()
        );
    }

    #[test]
    fn inputs_cannot_add_cookies_or_headers() {
        for bad in [
            "",
            "abc; userId=1",
            "token\r\nCookie: fake",
            "abc,def",
            "x y",
            "☃",
        ] {
            assert!(!cookie_value(bad));
        }
        assert!(cookie_value("aZ09+/==.%-_"));
        assert!(decimal_id("42"));
        assert!(!decimal_id("42;"));
        assert!(!decimal_id(""));
    }

    #[test]
    fn xiaomi_form_matches_independent_synthetic_fixture() {
        // Offline reference bytes from OpenSSL via Node's crypto module.
        let nonce = [0, 1, 2, 3, 4, 5, 6, 7, 28, 29, 30, 31];
        let key = signed_nonce(b"synthetic-key-00", &nonce);
        assert_eq!(
            B64.encode(key.as_slice()),
            "s0ajjkp4zCH3NFpUnOxffgnRmt+twnoCuVGiUF2clHo="
        );
        let form = make_form(&key, &nonce, LIST, "{}").unwrap();
        assert_eq!(form.nonce, "AAECAwQFBgccHR4f");
        assert_eq!(form.data, "s2E=");
        assert_eq!(form.hash, "hmgWzKcsjDuqc9jJwakemIkUgxprDNEn8VLVEA==");
        assert_eq!(form.signature, "83lzkEbzD9Oszp6OvkF1I+PbjOw=");
        let as_json = serde_json::to_value(form).unwrap();
        assert!(as_json.get("_nonce").is_some());
        assert!(as_json.get("rc4_hash__").is_some());

        let list: Devices =
            decode(&key, b"sz4S7Zsiyln8cJfVz6k9u6V72AsiWewt8hiidk+UcA==\n").unwrap();
        assert!(list.list.is_empty());
    }

    #[test]
    fn cloud_error_is_static_even_when_server_echoes_sensitive_fields() {
        let key = [7; 32];
        for json in [
            r#"{"code":-1,"message":"do not expose","result":{"list":[]}}"#,
            r#"{"code":0,"result":null}"#,
            r#"{"result":{"list":[]}}"#,
            "bad json",
        ] {
            let encrypted = encrypted_field(&key, json).unwrap();
            assert_eq!(
                decode::<Devices>(&key, encrypted.as_bytes()).err(),
                Some(CLOUD)
            );
        }
        assert_eq!(decode::<Devices>(&key, b"not base64!").err(), Some(CLOUD));
    }
}

#[derive(Deserialize)]
struct Account<'a> {
    account: &'a str,
    pass_token: &'a str,
}

#[derive(Deserialize)]
struct LinkReply {
    passcode: String,
}

impl LinkReply {
    fn into_code(self) -> mijia_service::Result<LoginCode> {
        LoginCode::parse(self.passcode)
            .map_err(|_| Error::Protocol("invalid hub login code response"))
    }
}

fn verify_hub(devices: &Devices, did: &str, ip: Ipv4Addr) -> mijia_service::Result<()> {
    let mut matching = devices
        .list
        .iter()
        .filter(|d| d.did.as_deref() == Some(did));
    let mismatch = || Error::Conflict("Xiaomi Home gateway identity mismatch");
    let row = matching.next().ok_or_else(mismatch)?;
    if matching.next().is_some() || crate::transport::hub_model(row.model.as_deref()).is_none() {
        return Err(mismatch());
    }
    verify_address(row, ip)
}

fn verify_address(row: &Device, ip: Ipv4Addr) -> mijia_service::Result<()> {
    let mismatch = || Error::Conflict("Xiaomi Home gateway identity mismatch");
    // Losing the local IP on an offline hub does not revoke the account.
    // A real address mismatch must still stop before requesting a code.
    match row.localip.as_deref() {
        None | Some("" | "0.0.0.0") => return Err(Error::Disconnected),
        Some(addr) if addr.parse::<Ipv4Addr>().ok() != Some(ip) => return Err(mismatch()),
        _ => {}
    }
    if row.online == false || row.online == 0 {
        return Err(Error::Disconnected);
    }
    if !row.online.is_null() && row.online != true && row.online != 1 {
        return Err(Error::Protocol("invalid hub availability"));
    }
    Ok(())
}

fn cloud_failure(reason: &'static str) -> Error {
    match reason {
        NETWORK => Error::Disconnected,
        CLOUD => Error::Protocol("unrecognized Xiaomi Home response"),
        _ => Error::Unavailable("Xiaomi Home account or gateway authorization"),
    }
}

async fn inventory(raw: &[u8]) -> mijia_service::Result<(Client, Auth, Devices)> {
    let account: Account<'_> = serde_json::from_slice(raw)
        .map_err(|_| Error::Invalid("private Xiaomi Home account file"))?;
    let (client, auth) = authorized(account.account, account.pass_token)
        .await
        .map_err(cloud_failure)?;
    let devices: Devices = auth
        .request(&client, LIST, "{}")
        .await
        .map_err(cloud_failure)?;
    Ok((client, auth, devices))
}

/// Request one fresh code through the signed-in owner's account. A returned
/// code can only be consumed by the existing hub connector. Never cache it.
pub async fn gateway_code(raw: &[u8], did: &str, ip: Ipv4Addr) -> mijia_service::Result<LoginCode> {
    if !ip.is_private() || !(5..=18).contains(&did.len()) || !decimal_id(did) {
        return Err(Error::Invalid("pinned gateway"));
    }
    let (client, auth, devices) = inventory(raw).await?;
    verify_hub(&devices, did, ip)?;
    // Keep the RPC and its request shape fixed. No user-selected method or URL.
    let params = r#"{"method":"miIO.get_central_link_passcode","params":"{}"}"#;
    let reply: LinkReply = auth
        .request(&client, &format!("/home/rpc/{did}"), params)
        .await
        .map_err(cloud_failure)?;
    reply.into_code()
}

#[cfg(test)]
mod hub_tests {
    use super::*;
    #[test]
    fn match_exactly_one_hub_before_requesting_a_code() {
        let ip = Ipv4Addr::new(192, 168, 9, 4);
        let d = serde_json::json!({"did":"12345","localip":ip,"model":crate::transport::MODEL});
        for (rows, ok) in [
            (serde_json::json!([d]), true),
            (serde_json::json!([]), false),
            (serde_json::json!([d, d]), false),
            (
                serde_json::json!([{"did":"12345","model":"other.model","localip":ip}]),
                false,
            ),
            (
                serde_json::json!([{"did":"12345","model":crate::transport::MODEL,"localip":"192.168.9.5"}]),
                false,
            ),
        ] {
            let devices: Devices =
                serde_json::from_value(serde_json::json!({"list":rows})).unwrap();
            assert_eq!(verify_hub(&devices, "12345", ip).is_ok(), ok);
            assert!(matches!(
                verify_hub(&devices, "12346", ip),
                Err(Error::Conflict(_))
            ));
        }
    }
    #[test]
    fn offline_hub_retries_without_tolerating_a_different_address() {
        let ip = Ipv4Addr::new(192, 168, 9, 4);
        for addr in [
            None,
            Some(""),
            Some("0.0.0.0"),
            Some("192.168.9.4"),
            Some("192.168.9.8"),
        ] {
            let devices: Devices = serde_json::from_value(serde_json::json!({"list":[{
                "did":"12345","model":crate::transport::MODEL,"localip":addr,"isOnline":false
            }]}))
            .unwrap();
            let result = verify_hub(&devices, "12345", ip);
            if addr == Some("192.168.9.8") {
                assert!(matches!(result, Err(Error::Conflict(_))));
            } else {
                assert!(matches!(result, Err(Error::Disconnected)));
            }
        }
        let mut devices: Devices = serde_json::from_value(serde_json::json!({"list":[
            {"did":"12345","model":crate::transport::MODEL,"localip":ip,"isOnline":0},
            {"did":"other","isOnline":"n/a"}
        ]}))
        .unwrap();
        assert!(matches!(
            verify_hub(&devices, "12345", ip),
            Err(Error::Disconnected)
        ));
        devices.list[0].online = serde_json::json!(1);
        assert!(verify_hub(&devices, "12345", ip).is_ok());
    }

    #[test]
    fn malformed_cloud_passcode_is_a_response_error_not_invalid_local_configuration() {
        for passcode in ["", "123", "xxxxxx"] {
            assert!(matches!(
                LinkReply {
                    passcode: passcode.into()
                }
                .into_code(),
                Err(Error::Protocol(_))
            ));
        }
    }
    #[test]
    fn classify_temporary_api_errors_and_explicit_rejections() {
        let key = [7; 32];
        for (message, expected) in [
            (
                r#"{"code":-1,"message":"Device offline","result":{}}"#,
                NETWORK,
            ),
            (r#"{"code":-1,"message":"设备繁忙"}"#, NETWORK),
            (r#"{"code":503,"result":null}"#, NETWORK),
            (r#"{"code":401,"message":"device offline"}"#, AUTH),
            (r#"{"code":0,"message":"device busy"}"#, CLOUD),
            (r#"{"code":-1,"message":"unknown"}"#, CLOUD),
        ] {
            let wire = encrypted_field(&key, message).unwrap();
            assert_eq!(
                decode::<LinkReply>(&key, wire.as_bytes()).err(),
                Some(expected)
            );
        }
    }
    #[test]
    fn classify_http_and_nested_signin_failures_before_retrying() {
        for code in [408, 429, 500, 501, 502, 503, 504] {
            let status = reqwest::StatusCode::from_u16(code).unwrap();
            for fallback in [AUTH, CLOUD] {
                assert!(matches!(
                    cloud_failure(http_failure(status, fallback)),
                    Error::Disconnected
                ));
            }
        }
        for code in [401, 403] {
            let status = reqwest::StatusCode::from_u16(code).unwrap();
            assert!(matches!(
                cloud_failure(http_failure(status, CLOUD)),
                Error::Unavailable(_)
            ));
        }
        for data in [
            &br#"&&&START&&&{"code":503}"#[..],
            &br#"&&&START&&&{"code":507,"location":""}"#[..],
        ] {
            assert_eq!(login_response(data).err(), Some(NETWORK));
        }
        assert_eq!(
            login_response(br#"&&&START&&&{"code":401,"message":"device busy"}"#).err(),
            Some(AUTH)
        );
        assert!(matches!(cloud_failure(CLOUD), Error::Protocol(_)));
    }
    #[tokio::test]
    async fn invalid_account_or_hub_never_initiates_login() {
        let ip = Ipv4Addr::new(192, 168, 9, 4);
        assert!(matches!(
            gateway_code(b"{}", "12345", ip).await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            gateway_code(b"{}", "12345/other", ip).await,
            Err(Error::Invalid("pinned gateway"))
        ));
        assert!(matches!(
            gateway_code(b"{}", "12345", Ipv4Addr::LOCALHOST).await,
            Err(Error::Invalid("pinned gateway"))
        ));
        assert!(matches!(cloud_failure(AUTH), Error::Unavailable(_)));
        assert!(matches!(cloud_failure(NETWORK), Error::Disconnected));
    }
}
