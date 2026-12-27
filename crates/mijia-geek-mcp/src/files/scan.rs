//! Compact inventory scans share the server's eligibility, graph and read
//! evidence. Only the explicit local mode requests live property samples.
use super::{List, targets};
use mijia_mcp::client::Tools;
use mijia_service::{
    Error, Result,
    language::msg,
    ports::{Clock, WallClock},
    query::pick,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const COUNTS: [&str; 5] = ["declared", "eligible", "unknown", "unavailable", "stored"];

fn upgrade() -> &'static str {
    msg(
        "扫描需要支持 evidence 的 Oh My Sage 0.6.0 或更新服务，--local 还需已配对的 Rust 服务。",
        "Scan requires an Oh My Sage 0.6.0 or newer server with evidence support. --local also requires a paired Rust service.",
    )
}

pub(super) fn invalid() -> Error {
    Error::Protocol(msg(
        "设备扫描回执不完整或与请求不符",
        "incomplete or mismatched device scan",
    ))
}

/// Keep addresses and outcomes but never include raw property values.
fn reads(items: &[Value], counts: &mut BTreeMap<String, usize>) -> Result<Value> {
    let mut addresses = serde_json::Map::new();
    for item in items {
        if !matches!(
            item["local"]["transport"].as_str(),
            Some("native_mips" | "shared_mcp")
        ) {
            return Err(Error::Protocol(upgrade()));
        }
        if !item["spec"]["access"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == "read"))
        {
            continue;
        }
        let siid = item["siid"].as_u64().ok_or_else(invalid)?;
        let piid = item["piid"].as_u64().ok_or_else(invalid)?;
        let status = item["local"]["read"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("missing");
        if addresses
            .insert(format!("{siid}/{piid}"), json!(status))
            .is_some()
        {
            return Err(invalid());
        }
        *counts.entry(status.to_owned()).or_default() += 1;
    }
    Ok(Value::Object(addresses))
}

/// Keep a small, explicit allowlist for durable scan results. A sample's
/// actual value, the raw model and card configuration stay out of the CLI.
fn detail(item: &Value) -> Value {
    let mut fields = pick(
        item,
        &[
            "siid",
            "piid",
            "eiid",
            "aiid",
            "desc",
            "editor",
            "visibility",
            "reasons",
            "cards",
            "unconfirmedCards",
        ],
    );
    fields.extend(pick(&item["spec"], &["access", "format", "unit"]));
    let stored = item["stored"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| Value::Object(pick(v, &["graphId", "nodeId", "type"])))
        .collect();
    fields.insert("stored".to_owned(), Value::Array(stored));
    if let Some(local) = item.get("local") {
        fields.insert(
            "local".to_owned(),
            Value::Object(pick(
                local,
                &[
                    "transport",
                    "read",
                    "hubRead",
                    "hubPush",
                    "subscriptionsVerified",
                    "routeSource",
                    "readRetried",
                    "lastEventAt",
                    "lastReportAt",
                ],
            )),
        );
    }
    Value::Object(fields)
}

#[test]
fn pending_cards_survive_detail_projection_without_readings() {
    let item = detail(&json!({
        "siid":10,"piid":2,"editor":"unknown","cards":[],
        "unconfirmedCards":["deviceOutput"],"local":{"read":"received","value":2}
    }));
    assert_eq!(item["unconfirmedCards"], json!(["deviceOutput"]));
    assert_eq!(item["cards"], json!([]));
    assert_eq!(item["editor"], "unknown");
    assert_eq!(item["local"], json!({"read":"received"}));
}

pub(super) async fn run(
    client: &dyn Tools,
    ids: &[String],
    local: bool,
    shared: bool,
    details: bool,
    verify: bool,
) -> Result<Value> {
    let ids = targets(client, ids, List::Devices).await?;
    let mut devices = Vec::with_capacity(ids.len());
    let mut counts = BTreeMap::new();
    let mut totals = BTreeMap::from(COUNTS.map(|k| (k, 0_usize)));
    let mut skipped = BTreeSet::new();
    let mut complete = true;
    let mut checks = verify::Checks::default();
    // Bound the structured reply size. A local request also has its own
    // limit of 256 property reads, so scan one device at a time in that mode.
    // The shared adapter batches its own requests and scans stored rules once.
    let batch_limit = if shared {
        ids.len().max(1)
    } else if local || verify {
        1
    } else {
        4
    };
    for batch in ids.chunks(batch_limit) {
        let mut args = json!({"dids":batch, "evidence":true, "response_format":"json"});
        if verify {
            args["detail"] = json!("full");
        }
        if local {
            args["local"] = json!(true);
        }
        let page = client
            .call("mijia_get_device", args)
            .await
            .map_err(|error| {
                if shared {
                    error
                } else {
                    Error::Validation(format!(
                        "{} {} [{}]",
                        error.user_message(),
                        upgrade(),
                        batch.join(", ")
                    ))
                }
            })?;
        if page["truncated"] == true || page["count"].as_u64() != Some(batch.len() as u64) {
            return Err(invalid());
        }
        let scan = page
            .get("evidenceScan")
            .ok_or_else(|| Error::Protocol(upgrade()))?;
        complete &= scan["complete"].as_bool().ok_or_else(invalid)?;
        for graph in scan["skipped"].as_array().ok_or_else(invalid)? {
            skipped.insert(graph.as_str().ok_or_else(invalid)?.to_owned());
        }
        let records = page["devices"]
            .as_array()
            .filter(|r| r.len() == batch.len())
            .ok_or_else(invalid)?;
        for (did, record) in batch.iter().zip(records) {
            if record["did"] != *did {
                return Err(invalid());
            }
            let mut row = json!({"did":did,"name":record["name"],"found":record["found"]});
            let missing_urn = verify && record["urn"].as_str().is_none_or(|s| s.trim().is_empty());
            if record["found"] == false || record.get("specError").is_some() || missing_urn {
                complete = false;
                row["error"] = record.get("specError").cloned().unwrap_or_else(|| {
                    if record["found"] == false {
                        json!("not_found")
                    } else {
                        json!("spec_unavailable")
                    }
                });
            } else {
                let evidence = record
                    .get("evidence")
                    .ok_or_else(|| Error::Protocol(upgrade()))?;
                let items = evidence["items"].as_array().ok_or_else(invalid)?;
                let summary = &evidence["summary"];
                if summary["declared"].as_u64() != Some(items.len() as u64) {
                    return Err(invalid());
                }
                for key in COUNTS {
                    let n = summary[key]
                        .as_u64()
                        .filter(|n| *n <= items.len() as u64)
                        .ok_or_else(invalid)?;
                    *totals.entry(key).or_default() += n as usize;
                }
                row["summary"] = summary.clone();
                if details || verify {
                    row["evidence"] = json!({"items":items.iter().map(detail).collect::<Vec<_>>()});
                    if verify {
                        checks.inspect(record, &mut row)?;
                    }
                }
                if local {
                    row["reads"] = reads(items, &mut counts)?;
                }
            }
            devices.push(row);
        }
    }
    let mut report = json!({
        "complete": complete && skipped.is_empty() && counts.keys().all(|status|status=="received"),
        "checkedAt":WallClock.millis(), "local":local, "shared":shared, "count":ids.len(), "summary":totals,
        "skippedGraphs":skipped, "reads":counts, "devices":devices
    });
    if verify {
        checks.finish(client, &mut report, shared).await?;
    }
    Ok(report)
}

mod verify;
