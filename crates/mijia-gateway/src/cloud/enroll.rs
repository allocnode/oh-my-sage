//! Xiaomi Home interactive consent shared by the desktop and NAS binaries.
//! Mirrors src/server/account/qr.ts. No password or SMS code enters this API.
//! Only the display URL is safe to show, and only for the lifetime of the ticket.
use super::{
    AUTH, Devices, Error, NETWORK, OsRng, RngCore, Url, Zeroizing, body, client, cookie_value,
    decimal_id, inventory, verify_address,
};
use mijia_service::gateway_url::{xiaomi_account_url, xiaomi_display_url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Outcome<T> = Result<T, &'static str>;
pub(super) const SERVICE: &str =
    "https://account.xiaomi.com/pass/serviceLogin?_json=true&sid=mijia&_locale=zh_CN";
const CONSENT: &str = "https://account.xiaomi.com/longPolling/loginUrl";
const SHORT: Duration = Duration::from_secs(10);
const MAX_TTL: u64 = 300;
const BROWSER: &str = concat!("Mozilla/5.0 OhMySage/", env!("CARGO_PKG_VERSION"));
pub const EXPIRED: &str = "expired";
pub const LOGIN: &str = "xiaomi_login";
pub const RETRY: &str = "xiaomi_network";

pub struct Ticket {
    pub display: String,
    pub poll: Zeroizing<String>,
    pub expires_in: u64,
}

fn envelope(bytes: &[u8]) -> Outcome<Value> {
    let raw = bytes.strip_prefix(b"&&&START&&&").unwrap_or(bytes);
    serde_json::from_slice::<Value>(raw)
        .ok()
        .filter(Value::is_object)
        .ok_or(LOGIN)
}

fn enrollment_error(reason: &'static str) -> &'static str {
    match reason {
        NETWORK => RETRY,
        _ => LOGIN,
    }
}

async fn get(url: Url, timeout: Duration) -> Outcome<Value> {
    let response = client(BROWSER, timeout)
        .map_err(enrollment_error)?
        .get(url)
        .header("Accept-Encoding", "identity")
        .send()
        .await
        .map_err(|_| RETRY)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(enrollment_error(super::http_failure(
            response.status(),
            AUTH,
        )));
    }
    let raw = body(response, 128 * 1024).await.map_err(enrollment_error)?;
    envelope(&raw)
}

fn challenge_url(location: &Value, now: u128) -> Outcome<Url> {
    if location["code"] == 0 || !location["qs"].is_string() || !location["_sign"].is_string() {
        return Err(LOGIN);
    }
    let mut url = Url::parse(CONSENT).map_err(|_| LOGIN)?;
    {
        let mut query = url.query_pairs_mut();
        for key in [
            "qs",
            "_sign",
            "callback",
            "sid",
            "serviceParam",
            "userId",
            "type",
        ] {
            if key == "sid" {
                query.append_pair("sid", "mijia");
                continue;
            }
            match &location[key] {
                Value::String(s) => {
                    query.append_pair(key, s);
                }
                Value::Number(n) => {
                    query.append_pair(key, &n.to_string());
                }
                _ => {}
            }
        }
        query
            .append_pair("theme", "")
            .append_pair("bizDeviceType", "")
            .append_pair("_hasLogo", "false")
            .append_pair("_qrsize", "240")
            .append_pair("_dc", &now.to_string());
    }
    Ok(url)
}

fn ticket(data: &Value) -> Outcome<Ticket> {
    let display = xiaomi_display_url(data["loginUrl"].as_str().ok_or(LOGIN)?).map_err(|_| LOGIN)?;
    let poll = xiaomi_account_url(data["lp"].as_str().ok_or(LOGIN)?).map_err(|_| LOGIN)?;
    if data["code"] != 0 || display == poll {
        return Err(LOGIN);
    }
    let expires_in = data["timeout"]
        .as_u64()
        .or_else(|| data["timeout"].as_str()?.parse().ok())
        .filter(|v| *v > 0)
        .unwrap_or(120)
        .min(MAX_TTL);
    Ok(Ticket {
        display: display.into(),
        poll: Zeroizing::new(poll.into()),
        expires_in,
    })
}

pub fn attempt_id() -> Outcome<String> {
    let mut seed = [0u8; 16];
    OsRng
        .try_fill_bytes(&mut seed)
        .map_err(|_| "setup_failed")?;
    Ok(hex::encode(seed))
}

pub async fn begin() -> Outcome<Ticket> {
    let location = get(Url::parse(SERVICE).map_err(|_| LOGIN)?, SHORT).await?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| LOGIN)?
        .as_millis();
    let data = get(challenge_url(&location, now)?, SHORT).await?;
    ticket(&data)
}

#[derive(Serialize)]
struct Staged<'a> {
    account: &'a str,
    pass_token: &'a str,
}

fn grant(mut result: Value) -> Outcome<Zeroizing<Vec<u8>>> {
    let id = match result["userId"].take() {
        Value::String(s) => s,
        Value::Number(v) => v.to_string(),
        _ => return Err(LOGIN),
    };
    let Value::String(pass) = result["passToken"].take() else {
        return Err(LOGIN);
    };
    let pass = Zeroizing::new(pass);
    if result["code"] != 0 || !decimal_id(&id) || pass.len() > 4096 || !cookie_value(&pass) {
        return Err(LOGIN);
    }
    serde_json::to_vec(&Staged {
        account: &id,
        pass_token: &pass,
    })
    .map(Zeroizing::new)
    .map_err(|_| LOGIN)
}

/// The caller stores this result privately. Never send it to a renderer or model.
pub async fn wait(poll: &str, timeout: Duration) -> Outcome<Zeroizing<Vec<u8>>> {
    if timeout.is_zero() || timeout > Duration::from_secs(MAX_TTL) {
        return Err(EXPIRED);
    }
    let url = xiaomi_account_url(poll).map_err(|_| LOGIN)?;
    let reply = tokio::time::timeout(timeout, get(url, timeout + Duration::from_secs(1)))
        .await
        .map_err(|_| EXPIRED)??;
    grant(reply)
}

#[derive(Serialize, Deserialize)]
pub struct Hub {
    pub did: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    pub model: String,
    pub ip: String,
    pub online: bool,
}

fn label(s: &Value) -> Option<String> {
    let v = s.as_str()?.trim();
    (!v.is_empty() && v.len() <= 384 && !v.chars().any(char::is_control)).then(|| v.to_owned())
}

// Only these projected hub fields may leave the installation. Device tokens,
// account IDs and unrelated inventory must never appear in the result.
fn candidates(devices: &Devices) -> Vec<Hub> {
    let mut hubs = Vec::new();
    for row in &devices.list {
        let Some(model) = crate::transport::hub_model(row.model.as_deref()) else {
            continue;
        };
        let Some(did) = row.did.as_deref() else {
            continue;
        };
        if !decimal_id(did) || !(5..=18).contains(&did.len()) {
            continue;
        }
        let address = row
            .localip
            .as_deref()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .filter(Ipv4Addr::is_private);
        let online = address.is_some_and(|ip| verify_address(row, ip).is_ok());
        hubs.push(Hub {
            did: did.to_owned(),
            name: label(&row.name).unwrap_or_else(|| model.to_owned()),
            home: label(&row.home_name)
                .or_else(|| label(&row.alternate_home))
                .or_else(|| label(&row.home_id).filter(|id| decimal_id(id)))
                .or_else(|| row.home_id.as_u64().map(|v| v.to_string())),
            model: model.to_owned(),
            ip: address.map(|v| v.to_string()).unwrap_or_default(),
            online,
        });
    }
    // For a household roster a few borrowed comparisons beat indexing every
    // lamp. Bound the number of passes on larger multi-home inventories.
    if hubs.len() <= 4 {
        hubs.retain(|h| {
            devices
                .list
                .iter()
                .filter(|d| d.did.as_deref() == Some(h.did.as_str()))
                .take(2)
                .count()
                == 1
        });
    } else {
        let mut counts = std::collections::HashMap::with_capacity(devices.list.len());
        for id in devices.list.iter().filter_map(|r| r.did.as_deref()) {
            *counts.entry(id).or_insert(0usize) += 1;
        }
        hubs.retain(|h| counts[h.did.as_str()] == 1);
    }
    hubs
}

pub async fn hubs(raw: &[u8]) -> Outcome<Vec<Hub>> {
    let (_, _, devices) = inventory(raw).await.map_err(|e| match e {
        Error::Disconnected | Error::Protocol(_) => RETRY,
        _ => LOGIN,
    })?;
    Ok(candidates(&devices))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn phone_and_scan_share_the_exact_display_url_and_private_poll_request() {
        let response = envelope(br#"&&&START&&&{"code":70016,"qs":"x=1&y=2","_sign":"a+/","sid":"wrong","userId":123,"type":"browser","extra":"ignored"}"#).unwrap();
        let u = challenge_url(&response, 9000).unwrap();
        assert_eq!(u.host_str(), Some("account.xiaomi.com"));
        assert_eq!(u.path(), "/longPolling/loginUrl");
        let pairs: std::collections::HashMap<_, _> = u.query_pairs().collect();
        assert_eq!(pairs["sid"], "mijia");
        assert_eq!(pairs["qs"], "x=1&y=2");
        assert_eq!(pairs["_sign"], "a+/");
        assert_eq!(pairs["userId"], "123");
        assert_eq!(pairs["_dc"], "9000");
        assert!(!pairs.contains_key("extra"));
        let display = "https://new.account.xiaomi.com/longPolling/login?ticket=test&x=a%2Bb";
        let poll = "https://lp.account.xiaomi.com/poll?token=private";
        for (seconds, expected) in [(json!(0), 120), (json!("60"), 60), (json!(600), 300)] {
            let item =
                ticket(&json!({"code":0,"timeout":seconds,"loginUrl":display,"lp":poll})).unwrap();
            assert_eq!(item.display, display);
            assert_eq!(item.poll.as_str(), poll);
            assert_eq!(item.expires_in, expected);
        }
    }

    #[test]
    fn reject_ambiguous_account_links_and_invalid_consent() {
        let display = "https://account.xiaomi.com/longPolling/login?ticket=sample";
        for bad in [
            "http://account.xiaomi.com/longPolling/login?ticket=t",
            "https://account.xiaomi.com.invalid/longPolling/login?ticket=t",
            "https://admin@account.xiaomi.com/longPolling/login?ticket=t",
            "https://a.account.xiaomi.com:8443/longPolling/login?ticket=t",
            "https://account.xiaomi.com/x/../longPolling/login?ticket=t",
            "https://account.xiaomi.com/longPolling/login?ticket=t#x",
            "https://account.xiaomi.com/a\n/longPolling/login?ticket=t",
            "https://-a.account.xiaomi.com/longPolling/login?ticket=t",
            display,
        ] {
            for (login, lp) in [(bad, display), (display, bad)] {
                assert!(ticket(&json!({"code":0,"loginUrl":login,"lp":lp})).is_err())
            }
        }
        for data in [
            json!({"code":1,"userId":"42","passToken":"fixture"}),
            json!({"code":0,"userId":"not-an-id","passToken":"fixture"}),
            json!({"code":0,"userId":42,"passToken":"a;b"}),
            json!({"code":0,"userId":42,"passToken":""}),
            json!({}),
        ] {
            assert_eq!(grant(data).err(), Some(LOGIN));
        }
        let data =
            grant(json!({"code":0,"userId":42,"passToken":"fixture","unused":"discard"})).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&data).unwrap(),
            json!({"account":"42","pass_token":"fixture"})
        );
    }

    #[test]
    fn router_is_selectable_alone_or_with_a_standby() {
        let rp = json!({"did":"12346","model":"xiaomi.router.rp02","localip":"10.0.0.3"});
        for list in [
            json!([rp]),
            json!([
                {"did":"12345","model":crate::transport::MODEL,"localip":"10.0.0.2"}, rp,
                {"did":"12347","model":"xiaomi.router.other","localip":"10.0.0.4"}
            ]),
        ] {
            let devices: Devices = serde_json::from_value(json!({"list":list})).unwrap();
            let hubs = candidates(&devices);
            assert_eq!(hubs.len(), if devices.list.len() == 1 { 1 } else { 2 });
            let router = hubs.last().unwrap();
            assert_eq!(router.model, "xiaomi.router.rp02");
            assert!(router.online);
            assert!(
                super::super::verify_hub(&devices, "12346", "10.0.0.3".parse().unwrap()).is_ok()
            );
            assert!(
                super::super::verify_hub(&devices, "12346", "10.0.0.2".parse().unwrap()).is_err()
            );
        }
    }

    #[test]
    fn large_roster_rejects_duplicate_ids_even_across_models() {
        let mut list:Vec<_>=(12340..12348).map(|did|json!({"model":"xiaomi.router.rp02","did":did.to_string(),"localip":"10.0.0.1"})).collect();
        list.push(json!({"model":"lamp","did":"12345"}));
        let rows = candidates(&serde_json::from_value(json!({"list":list})).unwrap());
        assert_eq!(rows.len(), 7);
        assert!(rows.iter().all(|h| h.did != "12345"));
    }

    #[test]
    fn only_unambiguous_mainland_hubs_are_projected_and_offline_is_not_bindable() {
        let model = crate::transport::MODEL;
        let d = json!({"list":[
            {"did":"12345","model":model,"name":"Studio","home_name":"North","localip":"10.0.0.2","token":"must-not-leak"},
            {"did":"12346","model":model,"name":"Office","homeName":"South","localip":"192.168.7.2","isOnline":false},
            {"did":"12347","model":model,"home_id":23,"localip":"8.8.8.8"},
            {"did":"12348","model":model,"localip":"10.0.0.4"},
            {"did":"12348","model":model,"localip":"10.0.0.5"},
            {"did":"12349","model":"other","localip":"10.0.0.7"},
            {"did":"bad","model":model,"localip":"10.0.0.9"}
        ]});
        let result = candidates(&serde_json::from_value(d).unwrap());
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].home.as_deref(), Some("North"));
        assert!(result[0].online);
        assert_eq!(result[1].home.as_deref(), Some("South"));
        assert!(!result[1].online);
        assert_eq!(result[2].home.as_deref(), Some("23"));
        assert!(!result[2].online);
        assert_eq!(result[2].ip, "");
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("must-not-leak")
        );
    }
}
