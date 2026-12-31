//! Xiaomi Home favorite positions for the bound cameras. Only MIoT 10.1
//! (the full favorite table) and 10.2 (the active index) are accessible here.
//! The phone creates its own thumbnails. This module never changes cruise settings.

use crate::mips::{Address, Central};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

type PresetResult<T> = Result<T, &'static str>;
const UNAVAILABLE: &str = "camera requires the same active local MIPS connection";
const DENIED: &str = "camera preset control requires an exact local grant";
const INVALID: &str = "invalid camera preset arguments";
const BAD_TABLE: &str = "camera preset table is missing or invalid";
const CHANGED: &str = "camera presets changed during the operation";
const REJECTED: &str = "camera rejected preset operation";
const CONFLICT: &str = "camera preset name or coordinates already exist";
const NOT_FOUND: &str = "camera preset does not exist";
const CAPACITY: u8 = 6;

// A phone can also write this property. There is no server-side compare-and-swap.
// Serialize local writes and check a fresh copy just before each mutation.
static WRITER: Mutex<()> = Mutex::const_new(());

/// The service verifies the configured camera and its live model before calling.
/// Do not open a second session, use the cloud or follow a reconnect.
pub async fn access_bound(
    hub: &Central,
    did: &str,
    model: &str,
    op: &str,
    args: &Value,
    enabled: bool,
) -> PresetResult<Value> {
    if args.get("did").is_some_and(|id| id != did)
        || !did
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n.to_string() == did)
        || !matches!(
            model,
            mijia_service::commit::camera::MODEL | "xiaomi.camera.pc02" | "xiaomi.camera.083ac1"
        )
    {
        return Err(INVALID);
    }
    let request = Request::parse(op, args)?;
    let piid = if matches!(request.operation, Operation::Goto(_)) {
        2
    } else {
        1
    };
    let authorized = enabled && hub.allows(&address(did, piid));
    let _guard = if request.execute {
        if !authorized {
            return Err(DENIED);
        }
        Some(
            WRITER
                .try_lock()
                .map_err(|_| "camera preset operation in progress")?,
        )
    } else {
        None
    };
    let io = Local {
        hub,
        did,
        model,
        epoch: hub.generation(did, model).ok_or(UNAVAILABLE)?,
    };
    let mut response = run(&io, did, request).await?;
    if response["status"] == "preview" && !authorized {
        response["authorized"] = json!(false);
        response["reason"] = json!("not_authorized");
    }
    response["transport"] = json!("native_mips");
    Ok(response)
}

fn address(did: &str, piid: u32) -> Address {
    Address::Property {
        did: did.to_owned(),
        siid: 10,
        piid,
    }
}

enum Operation<'a> {
    List,
    Goto(u8),
    Add {
        name: &'a str,
        angle: i64,
        elevation: i64,
    },
    Edit {
        index: u8,
        change: Change<'a>,
    },
}

enum Change<'a> {
    Update {
        name: Option<&'a str>,
        position: Option<(i64, i64)>,
    },
    Delete,
}

struct Request<'a> {
    operation: Operation<'a>,
    base_hash: Option<&'a str>,
    execute: bool,
}

impl<'a> Request<'a> {
    fn parse(op: &str, args: &'a Value) -> PresetResult<Self> {
        let fields = args.as_object().ok_or(INVALID)?;
        if fields.get("op").is_some_and(|value| value != op)
            || fields.keys().any(|key| match key.as_str() {
                "op" | "execute" | "did" => false,
                "index" => !matches!(op, "goto" | "update" | "delete"),
                "baseHash" => !matches!(op, "goto" | "update" | "delete"),
                "name" | "angle" | "elevation" => !matches!(op, "add" | "update"),
                _ => true,
            })
        {
            return Err(INVALID);
        }
        let execute = match fields.get("execute") {
            None => false,
            Some(v) => v.as_bool().ok_or(INVALID)?,
        };
        let coordinate = |key: &str| {
            args[key]
                .as_i64()
                .filter(|v| (1..=101).contains(v))
                .ok_or(INVALID)
        };
        let index = || {
            args["index"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| (1..=CAPACITY).contains(n))
                .ok_or(INVALID)
        };
        let name = || {
            let name = args["name"].as_str().ok_or(INVALID)?.trim();
            // The app counts UTF-16 units and rejects emoji and punctuation.
            if name.is_empty()
                || name.encode_utf16().count() > 8
                || !name
                    .chars()
                    .all(|c| c == ' ' || (c.len_utf16() == 1 && c.is_alphanumeric()))
            {
                return Err("use 1 to 8 letters, digits, or spaces for the preset name");
            }
            Ok(name)
        };
        let base_hash = if matches!(op, "update" | "delete") || fields.contains_key("baseHash") {
            Some(
                args["baseHash"]
                    .as_str()
                    .filter(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    })
                    .ok_or("supply baseHash from the latest preset list")?,
            )
        } else {
            None
        };
        let operation = match op {
            "list" if !execute => Operation::List,
            "goto" => Operation::Goto(index()?),
            "add" => Operation::Add {
                name: name()?,
                angle: coordinate("angle")?,
                elevation: coordinate("elevation")?,
            },
            "update" | "delete" => {
                let index = index()?;
                let change = if op == "delete" {
                    Change::Delete
                } else {
                    let name = fields.contains_key("name").then(name).transpose()?;
                    let position =
                        if fields.contains_key("angle") || fields.contains_key("elevation") {
                            Some((coordinate("angle")?, coordinate("elevation")?))
                        } else {
                            None
                        };
                    if name.is_none() && position.is_none() {
                        return Err(INVALID);
                    }
                    Change::Update { name, position }
                };
                Operation::Edit { index, change }
            }
            _ => return Err(INVALID),
        };
        Ok(Self {
            operation,
            execute,
            base_hash,
        })
    }
}

#[derive(Deserialize)]
struct Stored {
    idx: u8,
    location: u32,
    name: String,
    pos: Value,
}

#[derive(Serialize)]
struct Preset {
    index: u8,
    location: u32,
    name: String,
    angle: i64,
    elevation: i64,
}

impl Stored {
    fn display(self) -> PresetResult<Preset> {
        let [angle, elevation]: [i64; 2] = match self.pos {
            Value::String(s) => serde_json::from_str(&s),
            v => serde_json::from_value(v),
        }
        .map_err(|_| BAD_TABLE)?;
        let name = String::from_utf8(B64.decode(self.name).map_err(|_| BAD_TABLE)?)
            .map_err(|_| BAD_TABLE)?;
        if !(1..=CAPACITY).contains(&self.idx)
            || self.location == 0
            || name.chars().any(char::is_control)
        {
            return Err(BAD_TABLE);
        }
        Ok(Preset {
            index: self.idx,
            location: self.location,
            name,
            angle,
            elevation,
        })
    }
}

struct Table {
    raw: String,
    rows: Vec<Preset>,
    active: Option<u8>,
    hash: String,
}

impl Table {
    fn parse(raw: String, active: Option<u8>) -> PresetResult<Self> {
        let stored: Vec<Stored> = serde_json::from_str(&raw).map_err(|_| BAD_TABLE)?;
        if stored.len() > usize::from(CAPACITY) {
            return Err(BAD_TABLE);
        }
        let mut rows = Vec::with_capacity(stored.len());
        for item in stored {
            let row = item.display()?;
            if rows.iter().any(|other: &Preset| other.index == row.index) {
                return Err(BAD_TABLE);
            }
            rows.push(row);
        }
        rows.sort_by_key(|r| r.location);
        let active = active.filter(|index| rows.iter().any(|p| p.index == *index));
        // Include opaque fields and array order, but not the independently
        // changing active index. Object key order and whitespace are immaterial.
        let mut canonical: Value = serde_json::from_str(&raw).map_err(|_| BAD_TABLE)?;
        canonical.sort_all_objects();
        let hash = hex::encode(Sha256::digest(canonical.to_string().as_bytes()));
        Ok(Self {
            raw,
            rows,
            active,
            hash,
        })
    }

    fn list(&self) -> Value {
        let mut response = json!({"status":"ok", "presets":self.rows, "baseHash": self.hash});
        if let Some(n) = self.active {
            response["activeIndex"] = json!(n);
        }
        response
    }

    fn append(&self, name: &str, angle: i64, elevation: i64) -> PresetResult<(Preset, String)> {
        let index = (1..=CAPACITY)
            .find(|i| !self.rows.iter().any(|p| p.index == *i))
            .ok_or("camera preset table is full")?;
        if self
            .rows
            .iter()
            .any(|p| p.name == name || (p.angle, p.elevation) == (angle, elevation))
        {
            return Err(CONFLICT);
        }
        let location = self
            .rows
            .last()
            .map_or(0, |p| p.location)
            .checked_add(1)
            .ok_or(BAD_TABLE)?;
        let new = json!({
            "idx":index, "location":location, "name":B64.encode(name.as_bytes()),
            "pos":format!("[{angle},{elevation}]"), "zar":1
        });
        // Append to the validated raw array. Existing entries, including unknown
        // firmware fields and numeric representations, remain byte-for-byte intact.
        let mut wire = self
            .raw
            .trim_end()
            .strip_suffix(']')
            .ok_or(BAD_TABLE)?
            .to_owned();
        if !self.rows.is_empty() {
            wire.push(',');
        }
        wire.push_str(&new.to_string());
        wire.push(']');
        Ok((
            Preset {
                index,
                location,
                name: name.to_owned(),
                angle,
                elevation,
            },
            wire,
        ))
    }

    fn row(&self, index: u8) -> PresetResult<&Preset> {
        self.rows.iter().find(|p| p.index == index).ok_or(NOT_FOUND)
    }

    fn edit(&self, index: u8, change: Change<'_>) -> PresetResult<(Value, String)> {
        let old = self.row(index)?;
        // Display order is sorted by location. Locate the original array item
        // by idx so sparse indices, order, zoom and firmware metadata survive.
        let mut array: Vec<Value> = serde_json::from_str(&self.raw).map_err(|_| BAD_TABLE)?;
        let slot = array
            .iter()
            .position(|v| v["idx"] == index)
            .ok_or(BAD_TABLE)?;
        let target = match change {
            Change::Delete => {
                array.remove(slot);
                json!(old)
            }
            Change::Update { name, position } => {
                let name = name.unwrap_or(&old.name);
                let (angle, elevation) = position.unwrap_or((old.angle, old.elevation));
                let rename = old.name != name;
                let move_point = (angle, elevation) != (old.angle, old.elevation);
                if !rename && !move_point {
                    return Err("camera preset is unchanged");
                }
                if self.rows.iter().any(|p| {
                    p.index != index
                        && (p.name == name || (p.angle, p.elevation) == (angle, elevation))
                }) {
                    return Err(CONFLICT);
                }
                if rename {
                    array[slot]["name"] = json!(B64.encode(name.as_bytes()));
                }
                if move_point {
                    let pos = &mut array[slot]["pos"];
                    *pos = if pos.is_string() {
                        json!(format!("[{angle},{elevation}]"))
                    } else {
                        json!([angle, elevation])
                    };
                }
                json!(Preset {
                    index,
                    location: old.location,
                    name: name.to_owned(),
                    angle,
                    elevation
                })
            }
        };
        let wire = serde_json::to_string(&array).map_err(|_| BAD_TABLE)?;
        Ok((target, wire))
    }
}

// Compare all fields, tolerating JSON whitespace and object-key ordering.
fn same_table(left: &str, right: &str) -> bool {
    left == right
        || matches!(
            (serde_json::from_str::<Value>(left), serde_json::from_str::<Value>(right)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[derive(Deserialize)]
struct Property {
    did: String,
    siid: u8,
    piid: u8,
    code: i64,
    value: Option<Value>,
}

enum Endpoint {
    Read,
    Write,
}

trait Transport {
    async fn request(&self, endpoint: Endpoint, params: Value) -> PresetResult<Vec<Property>>;
}

struct Local<'a> {
    hub: &'a Central,
    did: &'a str,
    model: &'a str,
    epoch: String,
}

impl Transport for Local<'_> {
    async fn request(&self, endpoint: Endpoint, params: Value) -> PresetResult<Vec<Property>> {
        if self.hub.generation(self.did, self.model).as_ref() != Some(&self.epoch) {
            return Err(UNAVAILABLE);
        }
        match endpoint {
            Endpoint::Read => {
                let rows = self
                    .hub
                    .fetch(json!({"op":"read","items":params["params"]}))
                    .await
                    .map_err(|_| UNAVAILABLE)?;
                if self.hub.generation(self.did, self.model).as_ref() != Some(&self.epoch) {
                    return Err(UNAVAILABLE);
                }
                local_rows(rows)
            }
            Endpoint::Write => {
                let [row] = params["params"].as_array().ok_or(INVALID)?.as_slice() else {
                    return Err(INVALID);
                };
                let did = row["did"].as_str().ok_or(INVALID)?;
                let piid = match row["piid"].as_u64() {
                    Some(i @ (1 | 2)) if row["siid"] == 10 && did == self.did => i as u8,
                    _ => return Err(INVALID),
                };
                let response = self
                    .hub
                    .set(address(did, piid.into()), row["value"].clone(), &self.epoch)
                    .await;
                match response {
                    Err(mijia_service::Error::NotSent(_)) => Err(DENIED),
                    Ok(reply) if reply["status"] == "accepted" || reply["status"] == "rejected" => {
                        Ok(vec![Property {
                            did: did.to_owned(),
                            siid: 10,
                            piid,
                            code: reply["code"].as_i64().ok_or(UNAVAILABLE)?,
                            value: None,
                        }])
                    }
                    _ => Err(UNAVAILABLE),
                }
            }
        }
    }
}

fn local_rows(mut reply: Value) -> PresetResult<Vec<Property>> {
    if reply["transport"] != "native_mips" {
        return Err(UNAVAILABLE);
    }
    let rows = reply["items"]
        .as_array_mut()
        .filter(|v| v.len() == 2)
        .ok_or(BAD_TABLE)?;
    for row in rows.iter_mut() {
        if !row.is_object()
            || row["transport"] != "native_mips"
            || row["cached"] == true
            || row["stale"] == true
        {
            return Err(BAD_TABLE);
        }
        row["code"] =
            if row["source"] == "hub" && row.get("error").is_none() && !row["value"].is_null() {
                json!(0)
            } else {
                json!(-1)
            };
    }
    serde_json::from_value(reply["items"].take()).map_err(|_| BAD_TABLE)
}

async fn read(io: &impl Transport, did: &str) -> PresetResult<Table> {
    let params = json!({"params":[
        {"did":did,"siid":10,"piid":1},
        {"did":did,"siid":10,"piid":2}
    ]});
    let mut table = None;
    let mut active = None;
    let mut seen_active = false;
    for prop in io.request(Endpoint::Read, params).await? {
        if prop.did != did || prop.siid != 10 {
            return Err(BAD_TABLE);
        }
        match prop.piid {
            1 if prop.code == 0 && table.is_none() => {
                let Some(Value::String(raw)) = prop.value else {
                    return Err(BAD_TABLE);
                };
                table = Some(raw);
            }
            2 if !seen_active => {
                seen_active = true;
                if prop.code == 0 {
                    active = prop
                        .value
                        .and_then(|v| v.as_u64())
                        .and_then(|n| u8::try_from(n).ok());
                }
            }
            _ => return Err(BAD_TABLE),
        }
    }
    Table::parse(table.ok_or(BAD_TABLE)?, active)
}

async fn run(io: &impl Transport, did: &str, request: Request<'_>) -> PresetResult<Value> {
    let before = read(io, did).await?;
    if request.base_hash.is_some_and(|hash| hash != before.hash) {
        return Err(CHANGED);
    }
    let mut edit = None;
    let (piid, target, wire) = match request.operation {
        Operation::List => return Ok(before.list()),
        Operation::Goto(index) => {
            let item = before.row(index)?;
            (2_u8, json!(item), json!(index))
        }
        Operation::Add {
            name,
            angle,
            elevation,
        } => {
            let (item, raw) = before.append(name, angle, elevation)?;
            (1_u8, json!(item), Value::String(raw))
        }
        Operation::Edit { index, change } => {
            let op = match &change {
                Change::Update { .. } => "update",
                Change::Delete => "delete",
            };
            edit = Some((op, before.row(index)?));
            let (item, raw) = before.edit(index, change)?;
            (1_u8, item, Value::String(raw))
        }
    };
    let mut response = target.clone();
    response["preset"] = target;
    if piid == 2 || edit.is_some() {
        response["baseHash"] = json!(before.hash);
    }
    if let Some((op, old)) = edit {
        response["op"] = json!(op);
        response["before"] = json!(old);
    }
    if !request.execute {
        response["status"] = json!("preview");
        return Ok(response);
    }
    let latest = read(io, did).await?;
    if before.hash != latest.hash || !same_table(&before.raw, &latest.raw) {
        return Err(CHANGED);
    }

    let params = json!({"params":[{"did":did,"siid":10,"piid":piid,"value":wire}]});
    // A missing reply can still mean the mutation happened. Never replay it.
    let acknowledged = match io.request(Endpoint::Write, params).await.as_deref() {
        Err(&DENIED) => return Err(DENIED),
        Ok([p]) if p.did == did && p.siid == 10 && p.piid == piid => match p.code {
            0 | 1 => true,
            _ => return Err(REJECTED),
        },
        _ => false,
    };
    let status = match read(io, did).await {
        Ok(after) if piid == 1 && wire.as_str().is_some_and(|s| same_table(s, &after.raw)) => {
            response["hash"] = json!(after.hash);
            "verified"
        }
        Ok(after) if piid == 2 && same_table(&latest.raw, &after.raw) => {
            // This only verifies the active property, never the physical angle.
            if after.active.is_some()
                && json!(after.active) == wire
                && (acknowledged || latest.active != after.active)
            {
                response["activeIndex"] = wire;
                "verified"
            } else if acknowledged {
                "sent"
            } else {
                "unknown"
            }
        }
        Err(_) if piid == 2 && acknowledged => "sent",
        _ => "unknown",
    };
    response["status"] = json!(status);
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};

    const DID: &str = "42";
    const EXISTING: &str =
        r#"[{"idx":2,"location":4,"name":"QQ==","pos":"[10,20]","opaque":{"version":1.00}}]"#;
    const SPARSE: &str = r#"[
        {"idx":5,"location":9,"name":"Qg==","pos":"[30,40]","zar":17,"opaque":{"version":1.00}},
        {"idx":1,"location":1,"name":"QQ==","pos":[10,20],"zar":1,"extra":true}
    ]"#;

    struct Mock {
        replies: RefCell<VecDeque<PresetResult<Value>>>,
        writes: RefCell<Vec<Value>>,
    }

    impl Mock {
        fn new(replies: impl IntoIterator<Item = PresetResult<Value>>) -> Self {
            Self {
                replies: RefCell::new(replies.into_iter().collect()),
                writes: RefCell::new(Vec::new()),
            }
        }

        async fn call(&self, op: &str, args: Value) -> PresetResult<Value> {
            let output = run(self, DID, Request::parse(op, &args)?).await;
            assert!(self.replies.borrow().is_empty());
            output
        }
    }

    impl Transport for Mock {
        async fn request(&self, endpoint: Endpoint, params: Value) -> PresetResult<Vec<Property>> {
            match endpoint {
                Endpoint::Read => assert_eq!(
                    params,
                    json!({"params":[
                        {"did":DID,"siid":10,"piid":1}, {"did":DID,"siid":10,"piid":2}
                    ]})
                ),
                Endpoint::Write => self.writes.borrow_mut().push(params),
            }
            let reply = self
                .replies
                .borrow_mut()
                .pop_front()
                .expect("unexpected request")?;
            Ok(serde_json::from_value(reply).unwrap())
        }
    }

    #[test]
    fn only_fresh_local_hub_rows_are_eligible() {
        let mut fresh = json!({"transport":"native_mips","items":snapshot(EXISTING,2)});
        for row in fresh["items"].as_array_mut().unwrap() {
            row["source"] = json!("hub");
            row["transport"] = json!("native_mips");
        }
        let result = local_rows(fresh.clone()).unwrap();
        assert_eq!(result.len(), 2);
        assert!(result.iter().all(|r| r.code == 0));
        for (key, value) in [
            ("stale", json!(true)),
            ("cached", json!(true)),
            ("transport", json!("other")),
        ] {
            let mut bad = fresh.clone();
            bad["items"][0][key] = value;
            assert!(local_rows(bad).is_err());
        }
        fresh["items"][1]["source"] = json!("cache");
        assert_ne!(local_rows(fresh).unwrap()[1].code, 0);
    }

    fn snapshot(raw: &str, active: u8) -> Value {
        // Out of order on purpose. Match the identity of each response.
        json!([
            {"did":DID, "siid":10, "piid":2, "code":0, "value":active},
            {"did":DID, "siid":10, "piid":1, "code":0, "value":raw}
        ])
    }

    fn ack(piid: u8) -> Value {
        json!([{"did":DID, "siid":10, "piid":piid, "code":0}])
    }

    fn add() -> Value {
        json!({"name":" B ", "angle":1, "elevation":101, "execute":true})
    }

    fn edit_args() -> Value {
        let table = Table::parse(SPARSE.to_owned(), None).unwrap();
        json!({"index":5,"baseHash":table.hash})
    }

    #[test]
    fn edit_requires_a_revision_and_a_valid_complete_patch() {
        let valid = edit_args();
        let hash = &valid["baseHash"];
        for (op, args) in [
            ("update", json!({"index":5,"name":"C"})),
            ("delete", json!({"index":5})),
            ("delete", json!({"index":5,"baseHash":"f".repeat(63)})),
            ("delete", json!({"index":5,"baseHash":"Z".repeat(64)})),
            ("delete", json!({"index":5,"baseHash":hash,"angle":51})),
            ("update", edit_args()),
            ("update", json!({"index":5,"baseHash":hash,"name":""})),
            (
                "update",
                json!({"index":5,"baseHash":hash,"name":"C","angle":10}),
            ),
            ("update", json!({"index":5,"baseHash":hash,"elevation":55})),
            (
                "update",
                json!({"index":5,"baseHash":hash,"angle":102,"elevation":1}),
            ),
            (
                "update",
                json!({"index":5,"baseHash":hash,"name":"C","zar":10}),
            ),
            (
                "update",
                json!({"index":5,"baseHash":hash,"name":"C","location":3}),
            ),
            (
                "add",
                json!({"baseHash":hash,"name":"C","angle":50,"elevation":60}),
            ),
        ] {
            assert!(Request::parse(op, &args).is_err());
        }
        for index in 1..=6 {
            let args = json!({"index":index,"baseHash":hash,"execute":true});
            assert!(Request::parse("delete", &args).is_ok());
        }
    }

    #[test]
    fn revision_covers_opaque_data_without_depending_on_key_order_or_active_index() {
        let before = Table::parse(SPARSE.into(), Some(1)).unwrap();
        let mut rows: Value = serde_json::from_str(SPARSE).unwrap();
        rows.sort_all_objects();
        let reordered = Table::parse(rows.to_string(), Some(5)).unwrap();
        assert_eq!(before.hash, reordered.hash);
        rows[0]["zar"] = json!(18);
        assert_ne!(
            before.hash,
            Table::parse(rows.to_string(), Some(1)).unwrap().hash
        );
    }

    #[test]
    fn editing_name_or_coordinates_preserves_the_other_field_and_wire_type() {
        let before = Table::parse(SPARSE.into(), None).unwrap();
        let (_, renamed) = before
            .edit(
                5,
                Change::Update {
                    name: Some("C"),
                    position: None,
                },
            )
            .unwrap();
        let (_, moved) = before
            .edit(
                1,
                Change::Update {
                    name: None,
                    position: Some((50, 60)),
                },
            )
            .unwrap();
        let mut expected: Value = serde_json::from_str(SPARSE).unwrap();
        expected[0]["name"] = json!("Qw==");
        assert_eq!(serde_json::from_str::<Value>(&renamed).unwrap(), expected);
        expected[0]["name"] = json!("Qg==");
        expected[1]["pos"] = json!([50, 60]);
        assert_eq!(serde_json::from_str::<Value>(&moved).unwrap(), expected);
    }

    #[tokio::test]
    async fn edit_previews_show_both_versions_and_do_not_write() {
        let snap = snapshot(SPARSE, 1);
        let inventory = Mock::new([Ok(snap.clone())])
            .call("list", json!({}))
            .await
            .unwrap();
        assert_eq!(inventory["baseHash"], edit_args()["baseHash"]);
        for (op, patch, name, x, y) in [
            ("update", json!({"name":" C "}), "C", 30, 40),
            ("update", json!({"angle":101,"elevation":1}), "B", 101, 1),
            (
                "update",
                json!({"name":"D","angle":1,"elevation":101}),
                "D",
                1,
                101,
            ),
            ("delete", json!({}), "B", 30, 40),
        ] {
            let mut args = edit_args();
            args.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            let mock = Mock::new([Ok(snap.clone())]);
            let out = mock.call(op, args).await.unwrap();
            assert_eq!(out["status"], "preview");
            assert_eq!(out["baseHash"], inventory["baseHash"]);
            assert_eq!(out["before"], inventory["presets"][1]);
            assert_eq!(out["op"], op);
            assert_eq!(
                out["preset"],
                json!({"index":5,"location":9,"angle":x,"elevation":y,"name":name})
            );
            assert!(mock.writes.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn edit_rejects_duplicates_missing_targets_noops_and_stale_revisions() {
        let current = snapshot(SPARSE, 0);
        for patch in [
            json!({"name":"A"}),
            json!({"angle":10,"elevation":20}),
            json!({"name":" B "}),
            json!({"index":4,"name":"C"}),
        ] {
            let mock = Mock::new([Ok(current.clone())]);
            let mut args = edit_args();
            args.as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            args["execute"] = json!(true);
            assert!(mock.call("update", args).await.is_err());
            assert!(mock.writes.borrow().is_empty());
        }
        let changed = snapshot(&SPARSE.replace("1.00", "7.25"), 0);
        for op in ["update", "delete"] {
            let mut args = edit_args();
            if op == "update" {
                args["name"] = json!("C");
            }
            let mock = Mock::new([Ok(changed.clone())]);
            assert_eq!(mock.call(op, args.clone()).await, Err(CHANGED));
            args["execute"] = json!(true);
            for reads in [
                vec![Ok(changed.clone())],
                vec![Ok(current.clone()), Ok(changed.clone())],
            ] {
                let mock = Mock::new(reads);
                assert_eq!(mock.call(op, args.clone()).await, Err(CHANGED));
                assert!(mock.writes.borrow().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn edit_preserves_order_zoom_and_unknown_fields_and_never_replays_on_timeout() {
        let original: Vec<Value> = serde_json::from_str(SPARSE).unwrap();
        for op in ["update", "delete"] {
            let mut expected = original.clone();
            let mut args = edit_args();
            args["execute"] = json!(true);
            if op == "update" {
                args["name"] = json!("C");
                args["angle"] = json!(66);
                args["elevation"] = json!(55);
                expected[0]["name"] = json!("Qw==");
                expected[0]["pos"] = json!("[66,55]");
            } else {
                expected.remove(0);
            }
            let wire = serde_json::to_string(&expected).unwrap();
            for (reply, after, status) in [
                (Err("timeout"), Ok(snapshot(&wire, 1)), "verified"),
                (Ok(ack(1)), Ok(snapshot(SPARSE, 1)), "unknown"),
                (Ok(ack(1)), Err("timeout"), "unknown"),
            ] {
                let mock = Mock::new([
                    Ok(snapshot(SPARSE, 1)),
                    Ok(snapshot(SPARSE, 5)),
                    reply,
                    after,
                ]);
                let out = mock.call(op, args.clone()).await.unwrap();
                assert_eq!(out["status"], status);
                if status == "verified" {
                    assert_eq!(out["hash"], Table::parse(wire.clone(), None).unwrap().hash);
                } else {
                    assert!(out.get("hash").is_none());
                }
                assert_eq!(
                    *mock.writes.borrow(),
                    vec![json!({"params":[
                        {"did":DID,"siid":10,"piid":1,"value":wire}
                    ]})]
                );
            }
        }
    }

    #[test]
    fn arguments_never_coerce_execution_or_allow_other_operations() {
        for (op, args) in [
            ("delete", json!({"index":2,"execute":true})),
            ("list", json!({"execute":true})),
            ("goto", json!({"index":7})),
            ("goto", json!({"index":0})),
            ("goto", json!({"index":2,"execute":"true"})),
            ("add", json!({"name":"A","angle":-1,"elevation":80})),
            ("add", json!({"name":"A","angle":3,"elevation":102})),
            ("add", json!({"name":"A","angle":3.5,"elevation":80})),
            ("add", json!({"name":"📷","angle":3,"elevation":80})),
            ("add", json!({"name":" ","angle":3,"elevation":80})),
            ("add", json!({"name":"abcdefgh9","angle":3,"elevation":80})),
        ] {
            assert!(Request::parse(op, &args).is_err());
        }
    }

    #[test]
    fn append_keeps_unknown_fields_and_wire_representation() {
        let table = Table::parse(EXISTING.to_owned(), None).unwrap();
        let (item, wire) = table.append("书桌", 1, 101).unwrap();
        assert_eq!((item.index, item.location), (1, 5));
        assert!(wire.starts_with(EXISTING.strip_suffix(']').unwrap()));
        let rows: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(
            rows[1],
            json!({"idx":1,"location":5,"name":"5Lmm5qGM","pos":"[1,101]","zar":1})
        );
        assert_eq!(Table::parse(wire, None).unwrap().rows[1].name, "书桌");
        assert!(table.append("A", 4, 5).is_err());
        assert!(table.append("B", 10, 20).is_err());
    }

    #[test]
    fn malformed_arrays_ambiguous_indices_and_full_tables_block_add() {
        for raw in [
            "",
            "null",
            "{}",
            "[{}]",
            r#"[{"idx":1,"location":1,"name":"!","pos":"[10,20]"}]"#,
            r#"[{"idx":1,"location":1,"name":"","pos":[10]}]"#,
            r#"[{"idx":0,"location":1,"name":"","pos":[10,20]}]"#,
            r#"[{"idx":1,"location":1,"name":"","pos":[10,20]},{"idx":1,"location":2,"name":"","pos":[12,22]}]"#,
        ] {
            assert!(Table::parse(raw.to_owned(), None).is_err());
        }
        let rows: Vec<_> = (1..=6)
            .map(|i| json!({"idx":i,"location":i,"name":B64.encode([b'A'+i]),"pos":[i,10]}))
            .collect();
        let full = Table::parse(json!(rows).to_string(), None).unwrap();
        assert!(full.append("G", 8, 90).is_err());
        let empty = Table::parse(" [ ] ".to_string(), None).unwrap();
        let (_, one) = empty.append("A", 8, 90).unwrap();
        assert_eq!(Table::parse(one, None).unwrap().rows.len(), 1);
    }

    #[tokio::test]
    async fn repeated_list_reads_never_reuse_a_preset_table() {
        let first = snapshot(EXISTING, 2);
        let changed = snapshot(SPARSE, 5);
        let io = Mock::new([Ok(first.clone()), Ok(changed.clone()), Err(BAD_TABLE)]);
        for expected in [first, changed] {
            let fresh = read(&io, DID).await.unwrap().list();
            let normal = Mock::new([Ok(expected)])
                .call("list", json!({}))
                .await
                .unwrap();
            assert_eq!(fresh, normal);
        }
        assert!(read(&io, DID).await.is_err());
        assert!(io.writes.borrow().is_empty());
        assert!(io.replies.borrow().is_empty());
    }

    #[tokio::test]
    async fn list_and_previews_never_write() {
        let current = snapshot(EXISTING, 2);
        let mock = Mock::new([Ok(current.clone())]);
        let list = mock.call("list", json!({})).await.unwrap();
        assert_eq!(
            list,
            json!({"status":"ok","activeIndex":2,"baseHash":Table::parse(EXISTING.to_owned(),None).unwrap().hash,"presets":[
                {"name":"A","index":2,"location":4,"angle":10,"elevation":20}
            ]})
        );
        assert!(mock.writes.borrow().is_empty());
        for (op, args, index) in [
            ("add", json!({"name":"书桌","angle":1,"elevation":101}), 1),
            ("goto", json!({"index":2}), 2),
        ] {
            let mock = Mock::new([Ok(current.clone())]);
            let result = mock.call(op, args).await.unwrap();
            assert_eq!(result["status"], "preview");
            assert_eq!(result["index"], index);
            assert!(mock.writes.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn goto_rejects_a_reassigned_slot_between_list_preview_and_confirmation() {
        let mock = Mock::new([Ok(snapshot(EXISTING, 2))]);
        let preview = mock.call("goto", json!({"index":2})).await.unwrap();
        assert!(preview["baseHash"].is_string());
        for execute in [false, true] {
            let changed = snapshot(&EXISTING.replace("10,20", "50,20"), 2);
            let mock = Mock::new([Ok(changed)]);
            assert_eq!(
                mock.call(
                    "goto",
                    json!({"index":2,"baseHash":preview["baseHash"],"execute":execute})
                )
                .await,
                Err(CHANGED)
            );
            assert!(mock.writes.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn fresh_conflicts_failed_reads_and_missing_targets_prevent_writes() {
        let current = snapshot(EXISTING, 2);
        let changed = snapshot(&EXISTING.replace("1.00", "9.00"), 2);
        let mock = Mock::new([Ok(current.clone()), Ok(changed)]);
        assert_eq!(mock.call("add", add()).await, Err(CHANGED));
        assert!(mock.writes.borrow().is_empty());
        for (key, value) in [
            ("did", json!("wrong")),
            ("siid", json!(9)),
            ("code", json!(-1)),
        ] {
            let mut invalid = current.clone();
            invalid[1][key] = value;
            let mock = Mock::new([Ok(invalid)]);
            assert_eq!(mock.call("add", add()).await, Err(BAD_TABLE));
            assert!(mock.writes.borrow().is_empty());
        }
        let mock = Mock::new([Ok(current)]);
        assert!(
            mock.call("goto", json!({"index":1,"execute":true}))
                .await
                .is_err()
        );
        assert!(mock.writes.borrow().is_empty());
    }

    #[tokio::test]
    async fn append_recovers_a_lost_reply_by_reading_once_and_never_replays() {
        let current = snapshot(EXISTING, 2);
        let expected = format!(
            r#"{},{{"idx":1,"location":5,"name":"Qg==","pos":"[1,101]","zar":1}}]"#,
            EXISTING.strip_suffix(']').unwrap()
        );
        let mock = Mock::new([
            Ok(current.clone()),
            Ok(current),
            Err("timeout"),
            Ok(snapshot(&expected, 2)),
        ]);
        let output = mock.call("add", add()).await.unwrap();
        assert_eq!(output["status"], "verified");
        assert_eq!(
            *mock.writes.borrow(),
            vec![json!({"params":[
                {"did":DID,"siid":10,"piid":1,"value":expected}
            ]})]
        );
    }

    #[tokio::test]
    async fn append_needs_positive_full_table_readback() {
        let current = snapshot(EXISTING, 2);
        for reply in [Err("timeout"), Ok(current.clone())] {
            let mock = Mock::new([Ok(current.clone()), Ok(current.clone()), Ok(ack(1)), reply]);
            let output = mock.call("add", add()).await.unwrap();
            assert_eq!(output["status"], "unknown");
            assert_eq!(mock.writes.borrow().len(), 1);
        }
    }

    #[tokio::test]
    async fn goto_only_sets_a_numeric_existing_index_and_reports_property_status() {
        let current = snapshot(EXISTING, 0);
        for (reply, readback, status) in [
            (Ok(ack(2)), Ok(snapshot(EXISTING, 2)), "verified"),
            (Ok(ack(2)), Ok(current.clone()), "sent"),
            (Err("timeout"), Ok(current.clone()), "unknown"),
            (Ok(ack(1)), Err("timeout"), "unknown"),
        ] {
            let mock = Mock::new([Ok(current.clone()), Ok(current.clone()), reply, readback]);
            let output = mock
                .call("goto", json!({"index":2,"execute":true}))
                .await
                .unwrap();
            assert_eq!(output["status"], status);
            assert_eq!(
                *mock.writes.borrow(),
                vec![json!({"params":[
                    {"did":DID,"siid":10,"piid":2,"value":2}
                ]})]
            );
        }
    }
}
