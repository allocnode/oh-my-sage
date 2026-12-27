//! Per-session authorization only. Motor commands are delivered on the local LAN.
use super::{CloudResult, Devices, LIST, authorized, cookie_value, decimal_id};
use crate::camera::Credentials;
use serde::Deserialize;
use std::net::Ipv4Addr;

const MISS: &str = "/v2/device/miss_get_vendor";
const INVALID: &str = "invalid camera authorization input";
const DEVICE: &str = "camera identity not confirmed by Xiaomi Home";
const VENDOR: &str = "invalid or unsupported Xiaomi MISS authorization";

pub(crate) async fn authorize_camera(
    c: &Credentials,
    client_public: &str,
) -> CloudResult<(String, String)> {
    let (account, pass_token, did, mac, ip) = (&c.account, &c.pass_token, &c.did, &c.mac, c.ip);
    if !decimal_id(account)
        || !cookie_value(pass_token)
        || !decimal_id(did)
        || parse_mac(mac).is_none()
        || !ip.is_private()
        || !public_key(client_public)
    {
        return Err(INVALID);
    }

    let (client, auth) = authorized(account, pass_token).await?;
    let devices: Devices = auth.request(&client, LIST, "{}").await?;
    verify_bound(&devices, did, &c.model, mac, ip)?;
    let params = serde_json::json!({
        "app_pubkey": client_public,
        "did": did,
        "support_vendors": "TUTK_CS2_MTP",
    });
    let result: MissGrant = auth.request(&client, MISS, &params.to_string()).await?;
    result.into_credentials()
}

fn public_key(value: &str) -> bool {
    value.len() == 64
        && value.bytes().all(|b| b.is_ascii_hexdigit())
        && value.bytes().any(|b| b != b'0')
}

fn parse_mac(value: &str) -> Option<[u8; 6]> {
    let mut mac = [0; 6];
    match value.len() {
        12 => hex::decode_to_slice(value, &mut mac).ok()?,
        17 => {
            let sep = value.as_bytes()[2] as char;
            if !matches!(sep, ':' | '-') {
                return None;
            }
            let mut octets = value.split(sep);
            for byte in &mut mac {
                let octet = octets.next()?;
                if octet.len() != 2 || !octet.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                *byte = u8::from_str_radix(octet, 16).ok()?;
            }
        }
        _ => return None,
    }
    Some(mac)
}

fn verify_bound(
    devices: &Devices,
    did: &str,
    model: &str,
    mac: &str,
    ip: Ipv4Addr,
) -> CloudResult<()> {
    let expected = parse_mac(mac).ok_or(DEVICE)?;
    let mut found = devices
        .list
        .iter()
        .filter(|d| d.did.as_deref() == Some(did));
    let device = found.next().ok_or(DEVICE)?;
    if found.next().is_some()
        || device.model.as_deref() != Some(model)
        || device.mac.as_deref().and_then(parse_mac) != Some(expected)
        || device.localip.as_deref().and_then(|s| s.parse().ok()) != Some(ip)
    {
        return Err(DEVICE);
    }
    Ok(())
}

#[derive(Deserialize)]
struct MissGrant {
    vendor: Vendor,
    public_key: String,
    sign: String,
}

#[derive(Deserialize)]
struct Vendor {
    vendor: u8,
}

impl MissGrant {
    fn into_credentials(self) -> CloudResult<(String, String)> {
        if self.vendor.vendor != 4
            || !public_key(&self.public_key)
            || !(2..=1024).contains(&self.sign.len())
            || !self.sign.len().is_multiple_of(2)
            || !self.sign.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(VENDOR);
        }
        Ok((self.public_key, self.sign))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::commit::camera::MODEL;
    use serde_json::json;
    #[test]
    fn devices_require_one_exact_match_and_ignore_unrelated_records() {
        let mac = "02:AB:CD:EF:00:01";
        let ip = Ipv4Addr::new(10, 100, 0, 2);
        let target = json!({
            "did":"42", "model":MODEL, "mac":"02:ab:cd:ef:00:01", "localip":"10.100.0.2"
        });
        let check = |rows| {
            let result = serde_json::from_value::<Devices>(json!({"list":rows})).unwrap();
            verify_bound(&result, "42", MODEL, mac, ip)
        };
        assert_eq!(check(json!([{"did":"7"}, target])), Ok(()));
        assert_eq!(check(json!([])), Err(DEVICE));
        assert_eq!(check(json!([target, target])), Err(DEVICE));
        for field in ["did", "model", "mac", "localip"] {
            let mut mismatched = target.clone();
            mismatched[field] = json!("unrelated");
            assert_eq!(check(json!([mismatched])), Err(DEVICE));
            mismatched[field] = serde_json::Value::Null;
            assert_eq!(check(json!([mismatched])), Err(DEVICE));
        }
        assert_eq!(parse_mac("02abcdef0001"), parse_mac(mac));
        assert_eq!(parse_mac("02-AB-CD-EF-00-01"), parse_mac(mac));
        assert_eq!(parse_mac("02:AB:CD:EF:00:0G"), None);
        assert_eq!(parse_mac("02:AB:CD:EF:00-01"), None);
    }

    #[test]
    fn only_cs2_with_hex_credentials_is_usable() {
        let key = "ab".repeat(32);
        let sign = "9e".repeat(64);
        let grant = |vendor: u8, public_key: &str, sign: &str| {
            serde_json::from_value::<MissGrant>(json!({
                "vendor": {"vendor":vendor}, "public_key":public_key, "sign":sign
            }))
            .unwrap()
            .into_credentials()
        };
        assert_eq!(grant(4, &key, &sign), Ok((key.clone(), sign.clone())));
        for vendor in [0, 1, 3, 6] {
            assert_eq!(grant(vendor, &key, &sign), Err(VENDOR));
        }
        assert_eq!(grant(4, "ab", &sign), Err(VENDOR));
        for bad in ["", "aaa", "zz", "aa\nb"] {
            assert_eq!(grant(4, &key, bad), Err(VENDOR));
        }
    }
}
