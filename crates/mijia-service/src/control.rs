//! Fail-closed local controls. Resolve and validate the entire plan before
//! handing an opaque command to the independently paired control channel.

pub mod climate;
mod dispatch;
mod policy;

use crate::{Error, Result, directory, inventory::Inventory, telemetry::Reader};
use mijia_rules::{
    same_value,
    text::{Context, capability_matches},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

/// Entries in the private, hub-bound allowlist. There is no wildcard and a
/// property permission never authorizes an action with the same numeric ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Address {
    Property { did: String, siid: u32, piid: u32 },
    Action { did: String, siid: u32, aiid: u32 },
}

impl Address {
    pub fn valid(&self) -> bool {
        let (did, siid, iid) = match self {
            Self::Property { did, siid, piid } => (did, siid, piid),
            Self::Action { did, siid, aiid } => (did, siid, aiid),
        };
        *siid > 0 && *iid > 0 && valid_text(did, 256) && did.trim() == did
    }

    fn from_port(did: &str, port: &Value) -> Option<Self> {
        let siid = u32::try_from(port["siid"].as_u64()?).ok()?;
        let did = did.to_owned();
        let address = if let Some(id) = port.get("aiid") {
            Self::Action {
                did,
                siid,
                aiid: u32::try_from(id.as_u64()?).ok()?,
            }
        } else {
            Self::Property {
                did,
                siid,
                piid: u32::try_from(port["piid"].as_u64()?).ok()?,
            }
        };
        address.valid().then_some(address)
    }
}

/// No public constructor: only successful planning can produce a command.
pub struct Command {
    address: Address,
    input: Value,
}

impl Command {
    pub fn address(&self) -> &Address {
        &self.address
    }
    pub fn wire(self) -> Value {
        let mut msg = json!(self.address);
        msg["op"] = json!("control");
        let key = match self.address {
            Address::Property { .. } => "value",
            Address::Action { .. } => "in",
        };
        msg[key] = self.input;
        msg
    }
}

fn valid_text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

fn paired(inv: &Inventory, reader: &dyn Reader) -> bool {
    let lease = inv.lease();
    reader.native_hub()
        && lease.hub.is_connected()
        && Some(reader.identity()) == lease.hub.identity()
}

/// Saved scenes bind to the original device ID. If that ID later disappears,
/// a matching display name or alias must never inherit the authorization.
async fn resolve(inv: &Inventory, prefs: &Value, tokens: &[String]) -> Result<Vec<String>> {
    let devices = inv.devices(&[]).await?;
    let mut ctx = Context {
        scope: "global".parse()?,
        devices: devices.as_ref().clone(),
    };
    directory::attach_aliases(&mut ctx.devices, prefs);
    tokens
        .iter()
        .map(|token| {
            if let Some(did) = token.strip_prefix("did:") {
                return ctx
                    .devices
                    .contains_key(did)
                    .then(|| did.to_owned())
                    .ok_or(Error::Invalid("unknown pinned device"));
            }
            directory::resolve(&ctx, prefs, token)
        })
        .collect()
}

pub(crate) fn policy_limits(model: &str, port: &Value) -> Option<Value> {
    policy::rule(model, port).map(policy::Rule::limits)
}

struct Routes<'a> {
    reader: Option<&'a dyn Reader>,
    local: HashMap<String, String>,
    transport: Option<&'static str>,
}

impl<'a> Routes<'a> {
    async fn load(inv: &Inventory, source: Option<&'a dyn Reader>) -> Self {
        let reader = source.filter(|r| paired(inv, *r));
        let reply = match reader {
            Some(r) => {
                tokio::time::timeout(Duration::from_secs(8), r.fetch(json!({"op":"routes"})))
                    .await
                    .ok()
                    .and_then(Result::ok)
            }
            None => None,
        };
        Self::from_snapshot(reader, &reply.unwrap_or_default())
    }

    fn from_snapshot(reader: Option<&'a dyn Reader>, reply: &Value) -> Self {
        let mut local = HashMap::new();
        let mut transport = None;
        if reply["connected"] == true
            && reply["hubTransport"] == "native_mips"
            && reply["providerError"] != true
            && let Some(devices) = reply["devices"].as_array()
        {
            transport = Some("native_mips");
            let mut seen = HashSet::new();
            for row in devices {
                if let Some(id) = row["did"].as_str() {
                    if !seen.insert(id) {
                        local.remove(id);
                    } else if row["hubRead"] == true
                        && row["online"] == true
                        && let Some(model) = row["model"].as_str().filter(|s| !s.is_empty())
                    {
                        local.insert(id.to_owned(), model.to_owned());
                    }
                }
            }
        }
        Self {
            reader,
            local,
            transport,
        }
    }

    fn matches(&self, device: &Value) -> bool {
        device["did"]
            .as_str()
            .and_then(|did| self.local.get(did))
            .is_some_and(|model| device["model"] == *model)
    }

    fn check(&self, device: &Value, address: &Address) -> std::result::Result<(), &'static str> {
        self.check_route(device["online"] == true, self.matches(device), address)
    }
    fn check_route(
        &self,
        online: bool,
        routed: bool,
        address: &Address,
    ) -> std::result::Result<(), &'static str> {
        if !online {
            Err("device_offline_or_unknown")
        } else if !routed {
            Err("no_local_route")
        } else if !self.reader.is_some_and(|r| r.allows(address)) {
            Err("not_authorized")
        } else {
            Ok(())
        }
    }
}

/// Candidate ports are derived from the current specification. A local route
/// and private grant establish eligibility, never evidence of a successful write.
/// Reuse the exact same grant evaluation as preview, without a second hub request.
pub fn annotate_evidence(
    inv: &Inventory,
    source: Option<&dyn Reader>,
    snapshot: &Value,
    result: &mut Value,
) {
    let routes = Routes::from_snapshot(source.filter(|r| paired(inv, *r)), snapshot);
    for device in result["devices"].as_array_mut().into_iter().flatten() {
        let did = device["did"].as_str().unwrap_or_default().to_owned();
        let online = device["online"] == true;
        let routed = routes.matches(device);
        if let Some(report) = device.get_mut("evidence") {
            for item in report["items"].as_array_mut().into_iter().flatten() {
                if item.get("controlLimits").is_none() {
                    continue;
                }
                if let Some(address) = Address::from_port(&did, item) {
                    item["localControl"] = json!(
                        routes
                            .check_route(online, routed, &address)
                            .err()
                            .unwrap_or("authorized")
                    );
                }
            }
        }
    }
}

pub async fn capabilities(
    inv: &Inventory,
    prefs: &Value,
    reader: Option<&dyn Reader>,
    args: &Value,
) -> Result<Value> {
    if args["refresh"] == true {
        inv.refresh_devices().await?;
    }
    let ids = if let Some(device) = args.get("device") {
        let token = device
            .as_str()
            .filter(|s| valid_text(s, 256))
            .ok_or(Error::Invalid("device"))?;
        resolve(inv, prefs, &[token.to_owned()]).await?
    } else {
        inv.devices(&[]).await?.keys().cloned().collect()
    };
    let (details, models) = inv.catalog(&ids).await?;
    let routes = Routes::load(inv, reader).await;
    let mut devices = Vec::new();
    for device in details {
        let did = device["did"].as_str().unwrap_or_default();
        let model = device["model"].as_str().unwrap_or_default();
        let mut row = json!({
            "did":did,"name":device["name"],"model":model,"roomName":device["roomName"],
            "online":device["online"],"hubRead":routes.matches(&device),"allowed":false
        });
        if let Some(t) = routes.transport {
            row["transport"] = json!(t);
        }
        if let Some(error) = device.get("specError") {
            row["specError"] = error.clone();
        } else if device["found"] != true {
            row["error"] = json!("unknown_device");
        }
        let spec = definition(&device, &models);
        for field in ["properties", "actions"] {
            let mut eligible = vec![];
            for port in spec[field].as_array().into_iter().flatten() {
                if field == "actions" && port.get("aiid").is_none() {
                    continue;
                }
                let Some(rule) = policy::rule(model, port) else {
                    continue;
                };
                let Some(address) = Address::from_port(did, port) else {
                    continue;
                };
                let mut item = port.clone();
                item["limits"] = rule.limits();
                match routes.check(&device, &address) {
                    Ok(()) => {
                        item["allowed"] = json!(true);
                        row["allowed"] = json!(true);
                    }
                    Err(reason) => {
                        item["allowed"] = json!(false);
                        item["reason"] = json!(reason);
                    }
                }
                eligible.push(item);
            }
            row[field] = Value::Array(eligible);
        }
        if row.get("error").is_none()
            && row.get("specError").is_none()
            && ["properties", "actions"]
                .iter()
                .all(|k| row[*k].as_array().is_none_or(Vec::is_empty))
        {
            row["reason"] = json!("no_supported_controls");
        }
        devices.push(row);
    }
    let allowed = devices.iter().filter(|d| d["allowed"] == true).count();
    Ok(
        json!({"count":devices.len(),"transport":routes.transport,"allowedDevices":allowed,"devices":devices,"localOnly":true,
        "note":"Controls require a matching model, a live local route and an explicit grant. No commands were sent."}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default)]
    execute: bool,
    scene: Option<String>,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Item {
    Property {
        device: String,
        property: String,
        value: Value,
    },
    Action {
        device: String,
        action: String,
        #[serde(rename = "in", default)]
        args: Vec<Value>,
    },
}

impl Item {
    fn device(&self) -> &str {
        match self {
            Self::Property { device, .. } | Self::Action { device, .. } => device,
        }
    }
}

struct Step {
    index: usize,
    command: Command,
    confirm_zoom: bool,
}

#[derive(Default)]
struct Plan {
    rows: Vec<Value>,
    commands: Vec<Step>,
    seen: HashMap<Address, usize>,
    lights: HashSet<String>,
    group: bool,
}

fn definition<'a>(device: &Value, models: &'a mijia_rules::validation::Definitions) -> &'a Value {
    device["urn"]
        .as_str()
        .and_then(|u| models.get(u))
        .map_or(&Value::Null, |spec| spec.as_ref())
}

impl Plan {
    fn prepare(
        &mut self,
        routes: &Routes<'_>,
        device: &Value,
        spec: &Value,
        item: Item,
        batch: bool,
    ) -> std::result::Result<(), &'static str> {
        if device["found"] != true {
            return Err("unknown_device");
        }
        let did = device["did"].as_str().ok_or("unknown_device")?;
        let model = device["model"].as_str().ok_or("unknown_model")?;
        let (table, field, id, token, input) = match item {
            Item::Property {
                property, value, ..
            } => ("properties", "property", "piid", property, value),
            Item::Action { action, args, .. } => {
                ("actions", "action", "aiid", action, Value::Array(args))
            }
        };
        if !valid_text(&token, 128) {
            return Err("invalid_capability");
        }
        let mut matches = spec[table].as_array().ok_or("no_spec")?.iter().filter(|p| {
            p.get(id).is_some()
                && (capability_matches(p, &token)
                    || (id == "aiid" && token == format!("{}/{}", p["siid"], p["aiid"])))
        });
        let port = matches.next().ok_or("unknown_capability")?;
        if matches.next().is_some() {
            return Err("ambiguous_capability");
        }
        let address = Address::from_port(did, port).ok_or("invalid_address")?;
        let idx = self.rows.len() - 1;
        let row = &mut self.rows[idx];
        row["siid"] = port["siid"].clone();
        row[id] = port[id].clone();
        row[field] = json!(token);
        let rule = policy::rule(model, port).ok_or("unsupported_control")?;
        routes.check(device, &address)?;
        if !rule.accepts(port, &input, batch) {
            return Err("invalid_value_or_policy");
        }
        if field == "property" {
            row["value"] = input.clone();
        }
        if let Some(&prior) = self.seen.get(&address) {
            let earlier = &self.commands[prior];
            if !same_value(&earlier.command.input, &input) {
                return Err("conflicting_commands");
            }
            row["status"] = json!("duplicate");
            row["duplicateOf"] = json!(earlier.index);
            return Ok(());
        }
        if port["serviceName"] == "light" {
            self.lights.insert(did.to_owned());
            self.group |= policy::group(model);
            if self.group && self.lights.len() > 1 {
                return Err("potential_group_overlap");
            }
        }
        self.seen.insert(address.clone(), self.commands.len());
        // Only the exact zoom property that passed the model-specific
        // policy above. Never infer the readback strategy from a CLI alias.
        let confirm_zoom = model == "xiaomi.camera.083ac1"
            && port["serviceName"] == "camera-control"
            && port["name"] == "zoom-ratio"
            && matches!(
                address,
                Address::Property {
                    siid: 2,
                    piid: 21,
                    ..
                }
            );
        self.commands.push(Step {
            index: idx,
            command: Command { address, input },
            confirm_zoom,
        });
        row["status"] = json!("preview");
        Ok(())
    }
}

pub async fn control(
    inv: &Inventory,
    prefs: &Value,
    reader: Option<&dyn Reader>,
    args: &Value,
) -> Result<Value> {
    let request: Request =
        serde_json::from_value(args.clone()).map_err(|_| Error::Invalid("control request"))?;
    if !(1..=32).contains(&request.items.len())
        || request
            .scene
            .as_deref()
            .is_some_and(|s| !valid_text(s, 100))
        || request.items.iter().any(|x| !valid_text(x.device(), 256))
    {
        return Err(Error::Invalid("invalid scene, device or batch size"));
    }
    let tokens: Vec<_> = request
        .items
        .iter()
        .map(|x| x.device().to_owned())
        .collect();
    inv.refresh_devices().await?;
    let ids = resolve(inv, prefs, &tokens).await?;
    let (devices, models) = inv.catalog(&ids).await?;
    if devices.len() != request.items.len() {
        return Err(Error::Protocol("control target count"));
    }
    let routes = Routes::load(inv, reader).await;
    let batch = request.items.len() > 1 || request.scene.is_some();
    let mut plan = Plan::default();
    let mut valid = true;
    for (item, device) in request.items.into_iter().zip(devices) {
        let mut row = json!({"device":device["name"],"did":device["did"]});
        if let Some(t) = routes.transport {
            row["transport"] = json!(t);
        }
        plan.rows.push(row);
        if let Err(reason) =
            plan.prepare(&routes, &device, definition(&device, &models), item, batch)
        {
            valid = false;
            let row = plan.rows.last_mut().expect("added row");
            row["status"] = json!("denied");
            row["reason"] = json!(reason);
        }
    }
    if !valid {
        for row in &mut plan.rows {
            if row["status"] == "preview" {
                row["status"] = json!("skipped");
                row["reason"] = json!("preflight_failed");
            }
        }
    } else if request.execute {
        let source = routes.reader.ok_or(Error::NotSent("no local reader"))?;
        dispatch::run(inv, source, plan.commands, &mut plan.rows).await;
    }
    let mut summary = BTreeMap::<&str, usize>::new();
    for row in &plan.rows {
        *summary
            .entry(row["status"].as_str().expect("outcome"))
            .or_default() += 1;
    }
    let complete = summary
        .keys()
        .all(|k| matches!(*k, "verified" | "accepted" | "duplicate" | "preview"));
    Ok(
        json!({"scene":request.scene,"execute":request.execute,"localOnly":true,"transport":routes.transport,
        "complete":complete,"summary":summary,"items":plan.rows}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::{HubIdentity, Operation};

    struct Grant;
    impl Reader for Grant {
        fn identity(&self) -> HubIdentity {
            HubIdentity([1; 32])
        }
        fn native_hub(&self) -> bool {
            true
        }
        fn allows(&self, address: &Address) -> bool {
            matches!(address,Address::Property {did,siid:2,piid:21} if did=="fixture")
        }
        fn fetch(&self, _: Value) -> Operation<'_, Value> {
            panic!("planning never sends a message")
        }
    }

    #[test]
    fn one_explicit_zoom_value_only_for_the_pinned_model_and_grant() {
        let device = json!({"did":"fixture","model":"xiaomi.camera.083ac1","online":true,"found":true,
            "properties":[{"siid":2,"piid":21,"name":"zoom-ratio","serviceName":"camera-control",
            "access":["read","write"],"dtype":"uint8","range":{"min":10,"max":90,"step":1}}]});
        let mut routes = Routes {
            reader: Some(&Grant),
            local: HashMap::from([("fixture".into(), "xiaomi.camera.083ac1".into())]),
            transport: Some("native_mips"),
        };
        let mut plan = Plan::default();
        let item = || Item::Property {
            device: "fixture".into(),
            property: "2/21".into(),
            value: json!(14),
        };
        for _ in 0..2 {
            plan.rows.push(json!({}));
            plan.prepare(&routes, &device, &device, item(), true)
                .unwrap();
        }
        assert_eq!(plan.commands.len(), 1);
        assert_eq!(plan.commands[0].command.input, 14);
        assert_eq!(plan.rows[1]["status"], "duplicate");
        routes.reader = None;
        assert_eq!(
            plan.prepare(&routes, &device, &device, item(), false),
            Err("not_authorized")
        );
        routes.reader = Some(&Grant);
        routes.local.insert("fixture".into(), "changed".into());
        assert_eq!(
            plan.prepare(&routes, &device, &device, item(), false),
            Err("no_local_route")
        );
        assert_eq!(plan.commands.len(), 1);
    }
}
