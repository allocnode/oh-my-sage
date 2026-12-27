//! Local MIPS (MQTT v5) messages. Names refer to the client and device, never a cloud route.
//! Reference: XiaoMi/ha_xiaomi_home v0.5.0, miot/miot_mips.py.
use super::{Address, INVALID};
use mijia_service::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) const ROSTER: &str = "master/proxy/getDevList";
pub(super) const READ: &str = "master/proxy/get";
pub(super) const RPC: &str = "master/proxy/rpcReq";
pub(super) const CHANGES: &str = "master/appMsg/devListChange";
pub(super) const MAX: usize = 2 * 1024 * 1024;

pub(super) fn did_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn field(out: &mut Vec<u8>, tag: u8, s: &[u8]) {
    out.extend_from_slice(&((s.len() + 1) as u32).to_le_bytes());
    out.push(tag);
    out.extend_from_slice(s);
    out.push(0);
}

pub(super) fn encode(id: u32, reply: &str, payload: &Value) -> Result<Vec<u8>> {
    let payload = serde_json::to_vec(payload).map_err(|_| INVALID)?;
    if payload.len() > 32 * 1024 || reply.len() > 280 {
        return Err(INVALID);
    }
    let mut out = Vec::with_capacity(32 + reply.len() + payload.len());
    out.extend_from_slice(&[4, 0, 0, 0, 0]);
    out.extend_from_slice(&id.to_le_bytes());
    field(&mut out, 3, b"local");
    field(&mut out, 1, reply.as_bytes());
    field(&mut out, 2, &payload);
    Ok(out)
}

pub(super) fn decode(mut frame: &[u8]) -> Option<(Option<u32>, Value)> {
    if frame.len() > MAX {
        return None;
    }
    let (mut id, mut payload, mut tags) = (None, None, 0u8);
    while !frame.is_empty() {
        let len = u32::from_le_bytes(frame.get(..4)?.try_into().ok()?) as usize;
        let tag = *frame.get(4)?;
        let (field, remaining) = frame[5..].split_at_checked(len)?;
        frame = remaining;
        if tag > 3 || tags & (1 << tag) != 0 {
            return None;
        }
        tags |= 1 << tag;
        match tag {
            0 => id = Some(u32::from_le_bytes(field.try_into().ok()?)),
            2 => {
                payload =
                    Some(serde_json::from_slice(field.strip_suffix(&[0]).unwrap_or(field)).ok()?)
            }
            1 | 3 if len <= 512 => {}
            _ => return None,
        }
    }
    Some((id, payload?))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Route {
    pub model: Option<String>,
    pub online: Option<bool>,
    pub read: bool,
    pub push: bool,
}
pub(super) type Routes = BTreeMap<String, Route>;

fn flag(value: &Value) -> bool {
    *value == true || *value == 1
}
pub(super) fn roster(v: &Value) -> Option<Routes> {
    let list = v.get("devList")?.as_object()?;
    if list.len() > 2048 || v.get("error").is_some() {
        return None;
    }
    Some(
        list.iter()
            .filter_map(|(did, d)| {
                if !did_ok(did)
                    || did.starts_with("proxy.")
                    || !d.is_object()
                    || d.get("did").is_some_and(|observed| observed != did)
                {
                    return None;
                }
                let model = d["model"].as_str().filter(|m| did_ok(m)).map(str::to_owned);
                let online = if flag(&d["online"]) {
                    Some(true)
                } else if d["online"] == 0 || d["online"] == false {
                    Some(false)
                } else {
                    None
                };
                let eligible = online == Some(true) && model.is_some() && d["urn"].is_string();
                Some((
                    did.clone(),
                    Route {
                        model,
                        online,
                        read: eligible && flag(&d["specV2Access"]),
                        push: eligible && flag(&d["pushAvailable"]),
                    },
                ))
            })
            .collect(),
    )
}

pub(super) fn scalar(value: &Value) -> bool {
    match value {
        Value::Bool(_) => true,
        Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
        Value::String(s) => s.len() <= 4096,
        _ => false,
    }
}

fn matches(row: &Value, expected: &Value) -> bool {
    ["did", "siid", "piid", "aiid", "eiid"].iter().all(|&key| {
        row.get(key)
            .is_none_or(|actual| Some(actual) == expected.get(key))
    })
}

fn successful(payload: &Value) -> bool {
    payload.get("error").is_none() && payload.get("code").is_none_or(|code| *code == 0)
}

pub(super) fn read_value(reply: &Value, expected: &Value) -> Option<Value> {
    (successful(reply) && matches(reply, expected) && scalar(&reply["value"]))
        .then(|| reply["value"].clone())
}

pub(super) fn event(topic: &str, payload: &Value) -> Option<Value> {
    let did = payload["did"].as_str().filter(|s| did_ok(s))?;
    let siid = u32::try_from(payload["siid"].as_u64()?).ok()?;
    let piid = u32::try_from(payload["piid"].as_u64()?).ok()?;
    let val = &payload["value"];
    if siid == 0
        || piid == 0
        || !successful(payload)
        || payload.get("eiid").is_some()
        || payload.get("aiid").is_some()
        || !scalar(val)
        || val
            .as_str()
            .is_some_and(|s| s.len() > 128 || s.contains("://"))
        || topic != format!("appMsg/notify/iot/{did}/property/{siid}.{piid}")
    {
        return None;
    }
    Some(json!({"did":did,"siid":siid,"piid":piid,"value":val,"source":"hub_event"}))
}

/// A button press carries no durable value. Record only its verified address.
/// In particular, do not store or forward arbitrary arguments (including
/// images, user identifiers and access codes) in the public event stream.
pub(super) fn signal(topic: &str, payload: &Value) -> Option<Value> {
    let did = payload["did"].as_str().filter(|s| did_ok(s))?;
    let siid = u32::try_from(payload["siid"].as_u64()?).ok()?;
    let eiid = u32::try_from(payload["eiid"].as_u64()?).ok()?;
    if siid == 0
        || eiid == 0
        || !successful(payload)
        || payload.get("piid").is_some()
        || payload.get("aiid").is_some()
        || topic != format!("appMsg/notify/iot/{did}/event/{siid}.{eiid}")
    {
        return None;
    }
    Some(json!({"did":did,"siid":siid,"eiid":eiid,"source":"hub_signal"}))
}

pub(super) fn command(mut request: Value, id: u32) -> Value {
    request
        .as_object_mut()
        .expect("typed command")
        .shift_remove("op");
    let did = request["did"].clone();
    let (method, params) = if request.get("aiid").is_some() {
        ("action", request)
    } else {
        ("set_properties", Value::Array(vec![request]))
    };
    json!({"did":did,"rpc":{"id":id,"method":method,"params":params}})
}

pub(super) fn receipt(reply: &Value, address: &Address, id: u32) -> Value {
    fn parse(reply: &Value, address: &Address, id: u32) -> Option<(i64, bool)> {
        let expected = serde_json::to_value(address).ok()?;
        if reply.get("error").is_some() || !matches(reply, &expected) {
            return None;
        }
        let row = match address {
            Address::Property { did, .. } => {
                let [row] = reply["result"].as_array()?.as_slice() else {
                    return None;
                };
                if row["did"] != *did {
                    return None;
                }
                row
            }
            Address::Action { .. } => reply.get("result")?,
        };
        if !matches(row, &expected) || row.get("error").is_some() {
            return None;
        }
        // Session::notify already matched the exact envelope MID on this
        // connection. A proxy may replace the inner RPC id with a device id.
        // See XiaoMi/ha_xiaomi_home#916. A changed numeric id requires a
        // unique, fully addressed result. A readback cannot replace an ack.
        let rewritten = reply.get("id").is_some_and(|got| *got != id);
        if rewritten {
            let n = reply["id"].as_i64()?;
            if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n)
                || !expected
                    .as_object()?
                    .iter()
                    .all(|(key, v)| row.get(key) == Some(v))
            {
                return None;
            }
        }
        Some((row["code"].as_i64()?, rewritten))
    }
    match parse(reply, address, id) {
        Some((code, rewritten)) => {
            json!({"status":if matches!(code,0|1){"accepted"}else{"rejected"},"code":code,
                "rpcIdRewritten":rewritten})
        }
        None => json!({"status":"uncertain"}),
    }
}
