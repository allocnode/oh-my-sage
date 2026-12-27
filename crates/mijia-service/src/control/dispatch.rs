//! Exactly one send attempt per planned value. Never retry a mutation,
//! including when a readback matches the desired value after a lost reply.

use super::{Address, Inventory, Reader, Step, paired, same_value};
use crate::Error;
use serde_json::{Value, json};
use tokio::time::{Duration, Instant, sleep, timeout_at};

async fn readback(
    inv: &Inventory,
    source: &dyn Reader,
    address: &Address,
    deadline: Instant,
) -> Option<Value> {
    if !paired(inv, source) || Instant::now() >= deadline {
        return None;
    }
    let read = json!({"op":"read","items":[address]});
    let reply = timeout_at(deadline, source.fetch(read)).await.ok()?.ok()?;
    let [item] = reply["items"].as_array()?.as_slice() else {
        return None;
    };
    if !paired(inv, source)
        || item["source"] != "hub"
        || item["transport"] != "native_mips"
        || item["cached"] == true
        || item.get("error").is_some()
        || item["stale"] == true
        || Address::from_port(item["did"].as_str()?, item).as_ref() != Some(address)
    {
        return None;
    }
    let value = item.get("value")?;
    (value.is_boolean() || value.is_number()).then(|| value.clone())
}

async fn attempt(
    inv: &Inventory,
    source: &dyn Reader,
    step: Step,
    row: &mut Value,
    end: Instant,
) -> &'static str {
    let Step {
        command,
        confirm_zoom,
        ..
    } = step;
    let address = command.address.clone();
    if !paired(inv, source) || !source.allows(&address) {
        row["reason"] = json!("no_local_route");
        return "skipped";
    }
    let deadline = end.min(Instant::now() + Duration::from_secs(8));
    let accepted = match timeout_at(deadline, source.control(command)).await {
        Ok(Err(Error::NotSent(_))) => return "rejected",
        Ok(Ok(reply)) => {
            if reply["transport"] != "native_mips" {
                row["reason"] = json!("receipt_transport_mismatch");
                return "uncertain";
            }
            if reply["rpcIdRewritten"] == true {
                row["rpcIdRewritten"] = json!(true);
            }
            if let Some(code) = reply["code"].as_i64() {
                row["code"] = json!(code);
            }
            if reply["status"] == "rejected" {
                return "rejected";
            }
            reply["status"] == "accepted"
                && paired(inv, source)
                && reply
                    .get("code")
                    .is_none_or(|code| matches!(code.as_i64(), Some(0 | 1)))
        }
        _ => false,
    };
    if !accepted {
        row["reason"] = json!("missing_ack_do_not_retry");
    }
    if matches!(address, Address::Action { .. }) {
        return if accepted { "accepted" } else { "uncertain" };
    }
    let deadline = end.min(Instant::now() + Duration::from_secs(4));
    // A hub acknowledgement and a change of lens state are independent.
    // The 4 Zoom can report the old ratio first. Require two fresh matching
    // reads on that property only. Never send the command a second time.
    let zoom = confirm_zoom && accepted;
    let delays: &[u64] = if zoom {
        &[100, 450, 600, 850, 900]
    } else {
        &[100, 350]
    };
    let mut matched = false;
    let mut saw_target = false;
    for (index, &delay) in delays.iter().enumerate() {
        let wait = Duration::from_millis(delay);
        if Instant::now() + wait >= deadline {
            break;
        }
        sleep(wait).await;
        let Some(value) = readback(inv, source, &address, deadline).await else {
            if zoom {
                row["reason"] = json!("readback_unavailable");
                return "uncertain";
            }
            break;
        };
        row["readbackTransport"] = json!("native_mips");
        if zoom {
            if !value.as_u64().is_some_and(|v| (10..=90).contains(&v)) {
                row["reason"] = json!("invalid_zoom_readback");
                return "uncertain";
            }
            row["readbackCount"] = json!(index + 1);
            if index == 0 {
                row["firstReadback"] = value.clone();
            }
        }
        let matches = same_value(&value, &row["value"]);
        row["actual"] = value;
        if !accepted {
            break;
        }
        if matches && (!zoom || matched) {
            return "verified";
        }
        matched = matches;
        saw_target |= matches;
    }
    if zoom && matched {
        row["reason"] = json!("zoom_not_confirmed");
        return "uncertain";
    }
    if zoom && row.get("actual").is_some() {
        row["reason"] = if saw_target {
            json!("zoom_changed_back")
        } else {
            json!("zoom_not_applied")
        };
    }
    if !accepted {
        "uncertain"
    } else if row.get("actual").is_some() {
        "mismatch"
    } else {
        row["reason"] = json!("readback_unavailable");
        "uncertain"
    }
}

pub(super) async fn run(
    inv: &Inventory,
    source: &dyn Reader,
    commands: Vec<Step>,
    rows: &mut [Value],
) {
    // Preserve scene order. Do not dispatch later steps if any dependency
    // fails or the response budget can no longer accommodate a full attempt.
    let end = Instant::now() + Duration::from_secs(55);
    let mut stop = None;
    for step in commands {
        let row = &mut rows[step.index];
        if Instant::now() + Duration::from_secs(12) > end {
            stop.get_or_insert("batch_deadline");
        }
        if let Some(reason) = stop {
            row["status"] = json!("skipped");
            row["reason"] = json!(reason);
            continue;
        }
        let status = attempt(inv, source, step, row, end).await;
        row["status"] = json!(status);
        if !matches!(status, "verified" | "accepted") {
            stop = Some("previous_step_failed");
        }
    }
}
