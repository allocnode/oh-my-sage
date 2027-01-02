use super::{Operations, Reader, Value};
use mijia_service::samples::{ArchivedPoint, FaultMapping};
const FIELDS: [(&str, u32, u32); 6] = [
    ("power", 2, 1),
    ("mode", 2, 2),
    ("temperature", 2, 4),
    ("fan", 3, 2),
    ("fault", 2, 3),
    ("roomTemperature", 4, 2),
];
fn confirmed(reply: &Value, unit: &Value) -> bool {
    if reply["execute"] != true {
        return true;
    }
    if reply["complete"] != true {
        return false;
    }
    let mut seen = false;
    for item in reply
        .get("change")
        .into_iter()
        .chain(reply["changes"].as_array().into_iter().flatten())
        .filter(|c| c["deviceKey"] == unit["deviceKey"])
    {
        let Some(p) = item["property"].as_str() else {
            return false;
        };
        if !matches!(item["status"].as_str(), Some("verified" | "unchanged"))
            || item["readbackTransport"] != "native_miio"
            || item["actual"].is_null()
            || item["actual"] != unit[p]
            || item["actual"] != item["value"]
        {
            return false;
        }
        seen = true;
    }
    seen
}
fn points(reply: &Value, now: u64) -> Vec<ArchivedPoint> {
    let mut rows = vec![];
    if reply["transport"] != "native_miio" || reply["localOnly"] != true {
        return rows;
    }
    for d in reply["devices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["online"] == true && d["transport"] == "native_miio" && confirmed(reply, d))
    {
        let Some(id) = d["deviceKey"]
            .as_str()
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        else {
            continue;
        };
        for (name, siid, piid) in FIELDS {
            if !d[name].is_number() && !d[name].is_boolean() {
                continue;
            }
            rows.push(ArchivedPoint {
                did: format!("vrf:{id}"),
                siid,
                piid,
                read_at: now,
                observed_at: None,
                event: false,
                name: Some(name.to_owned()),
                unit: matches!(name, "temperature" | "roomTemperature").then(|| "°C".into()),
                value: d[name].clone(),
                fault_mapping: FaultMapping::None,
            });
        }
    }
    rows
}
impl Operations {
    pub(super) async fn record_climate(&self, r: &dyn Reader, reply: &Value) {
        let Some(db) = self.state.archive() else {
            return;
        };
        let rows = points(reply, self.clock.millis());
        if rows.is_empty() {
            return;
        }
        let id = r.identity();
        let now = self.clock.millis();
        if !matches!(
            tokio::task::spawn_blocking(move || db.append(id, rows, now)).await,
            Ok(Ok(()))
        ) {
            eprintln!("VRF history unavailable");
        }
    }
}
