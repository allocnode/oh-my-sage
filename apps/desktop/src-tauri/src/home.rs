//! Explicit desktop controls. A confirmation belongs to one open MCP session
//! and carries the exact operation that was previewed. Never expose this
//! command path to the model, even when the user permits home queries.
use super::{Services, check_request};
use crate::Reply;
use mijia_mcp::client::Tools;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tauri::State;

pub(super) const OBSERVATIONS: &[&str] = &[
    "mijia_get_rooms",
    "mijia_health_check",
    "mijia_get_properties",
    "mijia_get_data_sources",
    "mijia_get_history",
    "mijia_trace",
    "mijia_snapshot",
    "mijia_compare_snapshot",
    "mijia_control_capabilities",
];
const INTERACTIVE: &[&str] = &[
    "mijia_device_preferences",
    "mijia_control",
    "mijia_climate",
    "mijia_camera_presets",
    "mijia_camera_ptz",
    "mijia_calibrate_camera",
];
const INVALID: &str = "invalid_request";
const EXPIRED: &str = "preview_expired";
const REJECTED: &str = "preview_rejected";
const UNKNOWN: &str = "write_unknown";
const TTL: Duration = Duration::from_secs(60);

pub(super) struct Pending {
    token: String,
    created: Instant,
    name: String,
    args: Value,
}

fn only(args: &Value, keys: &[&str]) -> bool {
    args.as_object()
        .is_some_and(|v| v.keys().all(|k| keys.contains(&k.as_str())))
}
fn valid_id(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 512)
}

fn read_allowed(name: &str, args: &Value) -> bool {
    match name {
        "mijia_device_preferences" => only(args, &["action"]) && args["action"] == "list",
        "mijia_climate" => only(args, &["device"]),
        "mijia_camera_ptz" => only(args, &["did", "op"]) && args["op"] == "position",
        "mijia_camera_presets" => only(args, &["did", "op"]) && args["op"] == "list",
        _ => check_request(name, args).is_ok(),
    }
}

// The UI only offers one operation at a time. Reject batches and alternate
// command shapes here, before the service validates its full input schema.
fn intent(name: &str, v: &Value) -> bool {
    // Leave room for 32 aliases of 64 four-byte Unicode characters.
    let limit = if name == "mijia_device_preferences" {
        16384
    } else {
        8192
    };
    if v.to_string().len() > limit || v.get("execute").is_some() {
        return false;
    }
    match name {
        "mijia_control" => {
            let x = &v["items"][0];
            only(v, &["items"])
                && v["items"].as_array().is_some_and(|a| a.len() == 1)
                && valid_id(&x["device"])
                && ((only(x, &["device", "property", "value"])
                    && valid_id(&x["property"])
                    && !x["value"].is_null())
                    || (only(x, &["device", "action", "in"]) && valid_id(&x["action"])))
        }
        "mijia_climate" => {
            only(v, &["device", "property", "value"])
                && valid_id(&v["device"])
                && valid_id(&v["property"])
                && !v["value"].is_null()
        }
        "mijia_calibrate_camera" => only(v, &["did"]) && valid_id(&v["did"]),
        "mijia_camera_ptz" => {
            only(v, &["did", "op", "direction"])
                && valid_id(&v["did"])
                && v["op"] == "nudge"
                && valid_id(&v["direction"])
        }
        "mijia_camera_presets" => {
            valid_id(&v["did"])
                && match v["op"].as_str() {
                    Some("goto") => {
                        only(v, &["did", "op", "index", "baseHash"])
                            && v["index"].is_u64()
                            && valid_id(&v["baseHash"])
                    }
                    Some("add") => {
                        only(v, &["did", "op", "name", "angle", "elevation"])
                            && valid_id(&v["name"])
                    }
                    Some("update" | "delete") => {
                        only(v, &["did", "op", "index", "name", "baseHash"])
                            && v["index"].is_u64()
                            && valid_id(&v["baseHash"])
                    }
                    _ => false,
                }
        }
        "mijia_device_preferences" => {
            v["action"] == "set_device"
                && valid_id(&v["did"])
                && ((only(v, &["action", "did", "favorite"]) && v["favorite"].is_boolean())
                    || (only(v, &["action", "did", "offlineReason"])
                        && matches!(
                            v["offlineReason"].as_str(),
                            Some("normal" | "removable" | "local_unreachable" | "event_only")
                        ))
                    || (only(v, &["action", "did", "aliases"])
                        && Vec::<String>::deserialize(&v["aliases"]).is_ok_and(|names| {
                            mijia_service::preferences::validate_aliases(
                                &names,
                                &mut Default::default(),
                            )
                            .is_ok()
                        })))
        }
        _ => false,
    }
}

fn confirmed_args(name: &str, v: &Value, report: &Value) -> Reply<Value> {
    if report["authorized"] == false {
        return Err("preview_unauthorized");
    }
    let mut args = v.clone();
    match name {
        "mijia_control" => {
            let proposed = &v["items"][0];
            let row = &report["items"][0];
            if report["complete"] != true
                || report["execute"] != false
                || report["localOnly"] != true
                || !report["items"].as_array().is_some_and(|a| a.len() == 1)
                || row["status"] != "preview"
                || row["did"] != proposed["device"]
                || ["property", "action", "value"]
                    .iter()
                    .any(|&k| row[k] != proposed[k])
            {
                return Err(REJECTED);
            }
        }
        "mijia_climate" => {
            let change = &report["change"];
            if report["complete"] != true
                || report["execute"] != false
                || report["localOnly"] != true
                || change["status"] != "preview"
                || change["before"].is_null()
                || ["device", "property", "value"]
                    .iter()
                    .any(|&k| change[k] != v[k])
            {
                return Err(REJECTED);
            }
            if let Some(pin) = change.get("deviceKey") {
                // A direct VRF session can additionally pin the exact indoor
                // unit and prior state so a changed room cannot receive it.
                args["before"] = change["before"].clone();
                args["deviceKey"] = pin.clone();
                args = json!({"steps":[args]});
            }
        }
        "mijia_device_preferences" => return Ok(args),
        "mijia_calibrate_camera" if report["status"] == "ready" => {}
        "mijia_camera_presets" if v["op"] == "goto" => {
            // Pin the exact list shown when the user selected the position.
            if report["status"] != "preview"
                || !valid_id(&report["baseHash"])
                || report["baseHash"] != v["baseHash"]
                || report["preset"]["index"] != v["index"]
            {
                return Err(REJECTED);
            }
        }
        "mijia_camera_presets" | "mijia_camera_ptz" if report["status"] == "preview" => {}
        _ => return Err(REJECTED),
    }
    args["execute"] = json!(true);
    Ok(args)
}

fn take(slot: &mut Option<Pending>, token: &str) -> Reply<Pending> {
    // A late confirmation for a replaced preview must not consume the new one.
    let request = slot.take_if(|entry| entry.token == token).ok_or(EXPIRED)?;
    if request.created.elapsed() >= TTL {
        return Err(EXPIRED);
    }
    Ok(request)
}

// Older providers may accept device preferences while missing a newer field.
// Check what was actually stored. Reset values are intentionally omitted.
fn preference_applied(args: &Value, response: &Value) -> bool {
    let Some(did) = args["did"].as_str() else {
        return false;
    };
    if !response["devices"].is_object() {
        return false;
    }
    let saved = &response["devices"][did];
    if let Some(reason) = args["offlineReason"].as_str() {
        return saved["offlineReason"].as_str().unwrap_or("normal") == reason;
    }
    if let Some(favorite) = args["favorite"].as_bool() {
        return saved["favorite"].as_bool().unwrap_or(false) == favorite;
    }
    args["aliases"] == saved["aliases"]
        || (args["aliases"] == json!([]) && saved["aliases"].is_null())
}

#[tauri::command]
pub async fn home_tools(services: State<'_, Services>) -> Reply<Vec<String>> {
    let active = services.active.read().await;
    let session = active.as_ref().ok_or("offline")?;
    let mut names = session.capabilities().await?.0.clone();
    names.retain(|s| {
        OBSERVATIONS.contains(&s.as_str())
            || INTERACTIVE.contains(&s.as_str())
            || s == "mijia_query_rules"
    });
    Ok(names)
}

#[tauri::command]
pub async fn home_read(services: State<'_, Services>, name: String, args: Value) -> Reply<Value> {
    if !read_allowed(&name, &args) {
        return Err(INVALID);
    }
    let active = services.active.read().await;
    active
        .as_ref()
        .ok_or("offline")?
        .contracted_read(&name, args)
        .await
}

#[tauri::command]
pub async fn home_preview(
    services: State<'_, Services>,
    name: String,
    args: Value,
) -> Reply<Value> {
    if !intent(&name, &args) {
        return Err(INVALID);
    }
    let active = services.active.read().await;
    let session = active.as_ref().ok_or("offline")?;
    let mut slot = session.confirmation.try_lock().map_err(|_| "busy")?;
    *slot = None;
    let report = if name == "mijia_device_preferences" {
        // Preferences have no server dry-run. Read the current values instead.
        let current = session
            .contracted_read(&name, json!({"action":"list"}))
            .await?;
        let did = args["did"].as_str().ok_or(INVALID)?;
        json!({"before":current["devices"][did]})
    } else {
        let mut preview = args.clone();
        preview["execute"] = json!(false);
        session
            .client
            .call(&name, preview)
            .await
            .map_err(|_| REJECTED)?
    };
    let request = confirmed_args(&name, &args, &report)?;
    let token = uuid::Uuid::new_v4().to_string();
    let result = json!({"token":token,"report":report});
    *slot = Some(Pending {
        token,
        created: Instant::now(),
        name,
        args: request,
    });
    Ok(result)
}

#[tauri::command]
pub async fn home_confirm(services: State<'_, Services>, token: String) -> Reply<Value> {
    let active = services.active.read().await;
    let session = active.as_ref().ok_or(EXPIRED)?;
    let mut slot = session.confirmation.try_lock().map_err(|_| "busy")?;
    let request = take(&mut slot, &token)?;
    // Consume before dispatch. A lost reply is not a reason to send again.
    if request.name == "mijia_device_preferences" {
        let saved = session
            .client
            .call(&request.name, request.args.clone())
            .await;
        return match saved {
            Ok(report) if preference_applied(&request.args, &report) => {
                Ok(json!({"status":"verified"}))
            }
            _ => Err("preference_unconfirmed"),
        };
    }
    session
        .client
        .call(&request.name, request.args)
        .await
        .map_err(|_| UNKNOWN)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_receipts_must_reflect_the_requested_change() {
        let mut args = json!({"did":"plug","offlineReason":"removable"});
        let old = json!({"devices":{"plug":{"favorite":true}}});
        assert!(!preference_applied(&args, &old));
        assert!(preference_applied(
            &args,
            &json!({"devices":{"plug":{"offlineReason":"removable"}}})
        ));
        args["offlineReason"] = json!("normal");
        assert!(preference_applied(&args, &old));
    }
    #[test]
    fn restrict_health_exceptions_to_supported_reasons() {
        let args =
            |reason: &str| json!({"action":"set_device","did":"test","offlineReason":reason});
        for option in ["normal", "removable", "local_unreachable", "event_only"] {
            let v = args(option);
            assert!(intent("mijia_device_preferences", &v));
            assert!(!read_allowed("mijia_device_preferences", &v));
        }
        assert!(!intent("mijia_device_preferences", &args("ignore_all")));
    }
    #[test]
    fn desktop_read_paths_never_accept_controls() {
        for &name in INTERACTIVE {
            assert!(check_request(name, &json!({})).is_err());
            assert!(!read_allowed(name, &json!({"execute":true})));
        }
        for &name in OBSERVATIONS {
            assert!(check_request(name, &json!({"allowHa":true})).is_err());
            assert!(check_request(name, &json!({})).is_ok());
        }
        assert!(!read_allowed(
            "mijia_camera_presets",
            &json!({"op":"delete","did":"test"})
        ));
        assert!(!read_allowed("mijia_climate", &json!({"steps":[]})));
        assert!(!intent(
            "mijia_control",
            &json!({"bridge":{},"execute":false})
        ));
        assert!(!intent(
            "mijia_device_preferences",
            &json!({"action":"delete_group"})
        ));
    }
    #[test]
    fn require_a_positive_single_target_preview() {
        let mut args = json!({"items":[{"device":"lamp","property":"2/1","value":true}]});
        let mut result = json!({"execute":false,"localOnly":true,"complete":true,"items":[{"status":"preview","did":"lamp","property":"2/1","value":true}]});
        let name = "mijia_control";
        assert!(intent(name, &args));
        assert_eq!(
            confirmed_args(name, &args, &result).unwrap()["execute"],
            true
        );
        result["items"][0]["did"] = json!("other");
        assert!(confirmed_args(name, &args, &result).is_err());
        args["execute"] = json!(true);
        assert!(!intent(name, &args));
        assert!(
            confirmed_args(
                "mijia_calibrate_camera",
                &json!({}),
                &json!({"status":"unknown"})
            )
            .is_err()
        );
    }
    #[test]
    fn camera_requires_grant_and_recall_pins_the_selected_preset_table() {
        let name = "mijia_camera_presets";
        let mut args = json!({"did":"1","op":"goto","index":3});
        assert!(!intent(name, &args));
        args["baseHash"] = json!("a".repeat(64));
        assert!(intent(name, &args));
        let mut reply = json!({"status":"preview","preset":{"index":3}});
        assert_eq!(confirmed_args(name, &args, &reply), Err(REJECTED));
        reply["baseHash"] = json!("b".repeat(64));
        assert_eq!(confirmed_args(name, &args, &reply), Err(REJECTED));
        reply["baseHash"] = args["baseHash"].clone();
        let pinned = confirmed_args(name, &args, &reply).unwrap();
        assert_eq!(pinned["baseHash"], args["baseHash"]);
        assert_eq!(pinned["execute"], true);
        reply["preset"]["index"] = json!(4);
        assert_eq!(confirmed_args(name, &args, &reply), Err(REJECTED));
        reply["authorized"] = json!(false);
        assert_eq!(
            confirmed_args(name, &args, &reply),
            Err("preview_unauthorized")
        );
    }

    #[test]
    fn alias_limit_matches_the_service() {
        let aliases = |n| json!({"action":"set_device","did":"1","aliases":(0..n).map(|i|format!("别名{i}")).collect::<Vec<_>>()});
        assert!(intent("mijia_device_preferences", &aliases(32)));
        assert!(!intent("mijia_device_preferences", &aliases(33)));
        let mut duplicates = aliases(2);
        duplicates["aliases"] = json!(["lamp", "Lamp"]);
        assert!(!intent("mijia_device_preferences", &duplicates));
    }

    #[test]
    fn direct_vrf_pins_the_selected_unit_and_prior_state() {
        let args = json!({"device":"study","property":"temperature","value":24});
        let report = json!({"complete":true,"execute":false,"localOnly":true,"change":{
            "device":"study","property":"temperature","value":24,"before":25,"deviceKey":"test-key","status":"preview"}});
        let result = confirmed_args("mijia_climate", &args, &report).unwrap();
        assert_eq!(result["steps"][0]["before"], 25);
        assert_eq!(result["steps"][0]["deviceKey"], "test-key");
        assert_eq!(result["execute"], true);
    }
    #[test]
    fn confirmation_is_short_lived_and_single_use() {
        let pending = || {
            Some(Pending {
                token: "nonce".into(),
                created: Instant::now(),
                name: String::new(),
                args: json!({}),
            })
        };
        let mut slot = pending();
        assert!(take(&mut slot, "nonce").is_ok());
        assert!(take(&mut slot, "nonce").is_err());
        let mut old = pending();
        old.as_mut().unwrap().created -= TTL;
        assert!(take(&mut old, "nonce").is_err());
        let mut mismatch = pending();
        assert!(take(&mut mismatch, "other").is_err());
        assert!(take(&mut mismatch, "nonce").is_ok());
    }
}
