//! Select only properties declared readable by the current device definition.
//! This stage does not fetch values. Failed rows never authorize a read.
use std::collections::{HashMap, HashSet};

use mijia_rules::{
    model::Graph,
    text::{Context, capability_matches},
};
use serde_json::{Value, json};

use crate::{Error, Result, directory, inventory::Inventory, query};

type Port = (u64, u64);

const MAX_DEVICES: usize = 512;
const MAX_PROPERTIES: usize = 2048;

fn fields(v: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|k| v.get(*k).map(|x| ((*k).to_owned(), x.clone())))
            .collect(),
    )
}

fn address(prop: &Value) -> Option<Port> {
    let (s, p) = (prop["siid"].as_u64()?, prop["piid"].as_u64()?);
    (s > 0 && p > 0).then_some((s, p))
}

fn readable(prop: &Value) -> bool {
    prop["access"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v == "read"))
}

fn property(did: &str, prop: &Value) -> Value {
    let mut row = fields(
        prop,
        &[
            "siid",
            "piid",
            "name",
            "serviceName",
            "desc",
            "dtype",
            "unit",
            "range",
        ],
    );
    row["did"] = json!(did);
    if row.get("name").is_none() {
        row["name"] = prop["desc"].clone();
    }
    if address(prop).is_none() {
        row["error"] = json!("invalid_property_address");
    } else if prop.get("typeError").is_some() {
        row["error"] = json!("unsupported_format");
    } else if !readable(prop) {
        row["error"] = json!("not_readable");
    } else if let Some(list) = prop["list"].as_array() {
        // Never pass a partial enumeration as a complete set of valid values.
        if list.len() <= 64 && prop["list"].to_string().len() <= 4096 {
            row["list"] = prop["list"].clone();
        } else {
            row["listOmitted"] = json!(true);
        }
    }
    row
}

fn by_name(did: &str, props: &[Value], token: &str, ports: Option<&[Port]>) -> Value {
    let mut matches = props.iter().filter(|p| capability_matches(p, token));
    let failure = |code: &str| json!({"did":did,"name":token,"error":code});
    let Some(prop) = matches.next() else {
        return failure("unknown_property");
    };
    if let Some(next) = matches.next() {
        let mut result = failure("ambiguous_property");
        result["candidates"] = Value::Array(
            [prop, next]
                .into_iter()
                .chain(matches)
                .take(12)
                .filter_map(|item| address(item).map(|(s, p)| json!(format!("{s}/{p}"))))
                .collect(),
        );
        return result;
    }
    if let Some(ports) = ports
        && !address(prop).is_some_and(|port| ports.contains(&port))
    {
        return failure("not_referenced_by_rule");
    }
    property(did, prop)
}

fn properties<'a>(request: &'a Value, defaults: &'a [Value]) -> Result<&'a [Value]> {
    let Some(list) = request.get("properties") else {
        return Ok(defaults);
    };
    list.as_array()
        .filter(|a| {
            (1..=128).contains(&a.len())
                && a.iter().all(|x| {
                    x.as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 128)
                })
        })
        .map(Vec::as_slice)
        .ok_or(Error::Invalid(
            "properties must have 1 to 128 names or siid/piid addresses",
        ))
}

#[derive(Default)]
struct References {
    ports: Vec<Port>,
    urns: HashSet<String>,
}

fn referenced(graph: &Graph) -> HashMap<String, References> {
    let mut result = HashMap::<String, References>::new();
    for n in graph.nodes() {
        if !matches!(
            n["type"].as_str(),
            Some(
                "deviceGet"
                    | "deviceGetSetVar"
                    | "deviceInput"
                    | "deviceInputSetVar"
                    | "deviceOutput"
            )
        ) {
            continue;
        }
        let props = &n["props"];
        let Some(id) = props["did"].as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let entry = result.entry(id.to_owned()).or_default();
        // Events and action parameters do not imply a readable property, even
        // when a vendor extension happens to contain a field named piid.
        if props.get("eiid").is_none()
            && props.get("aiid").is_none()
            && let Some(port) = address(props)
            && !entry.ports.contains(&port)
        {
            entry.ports.push(port);
        }
        if let Some(urn) = n["cfg"]["urn"].as_str().filter(|u| !u.is_empty()) {
            entry.urns.insert(urn.to_owned());
        }
    }
    result
}

struct Filters<'a> {
    conditions: Vec<&'a Value>,
    members: Option<HashSet<&'a str>>,
}

impl<'a> Filters<'a> {
    fn new(prefs: &'a Value, args: &'a Value) -> Result<Self> {
        let mut conditions = vec![args];
        let mut members = None;
        if let Some(group) = args.get("group") {
            let name = group.as_str().ok_or(Error::Invalid("group"))?;
            let config = &prefs["groups"][name];
            if name == "收藏" || name.eq_ignore_ascii_case("favorites") {
                members = Some(
                    prefs["devices"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, v)| v["favorite"] == true)
                        .map(|(k, _)| k.as_str())
                        .collect(),
                );
            } else if let Some(ids) = config["dids"].as_array() {
                members = Some(ids.iter().filter_map(Value::as_str).collect());
            } else if let Some(filter) = config.get("filter") {
                conditions.push(filter);
            } else {
                return Err(Error::Invalid("设备组不存在"));
            }
        }
        for f in &conditions {
            for k in ["room", "query", "category", "capability"] {
                if f.get(k)
                    .is_some_and(|x| !x.as_str().is_some_and(|s| !s.trim().is_empty()))
                {
                    return Err(Error::Invalid("empty device filter"));
                }
            }
            if f.get("online").is_some_and(|x| !x.is_boolean())
                || f["capability"]
                    .as_str()
                    .is_some_and(|s| !directory::valid_capability(s))
            {
                return Err(Error::Invalid("invalid device filter"));
            }
        }
        Ok(Self {
            conditions,
            members,
        })
    }

    fn basic(&self, device: &Value, id: &str, prefs: &Value) -> bool {
        self.members
            .as_ref()
            .is_none_or(|members| members.contains(id))
            && self
                .conditions
                .iter()
                .all(|f| directory::basic_filter(device, id, &prefs["devices"][id], f))
    }

    fn category(&self, device: &Value) -> bool {
        self.conditions.iter().all(|f| {
            f["category"]
                .as_str()
                .is_none_or(|c| directory::category_matches(device, c))
        })
    }

    fn matches(&self, device: &Value) -> bool {
        self.category(device)
            && self.conditions.iter().all(|f| {
                f["capability"]
                    .as_str()
                    .is_none_or(|c| directory::capability(device, c))
            })
    }
}

struct Request<'a> {
    device: String,
    names: &'a [Value],
    error: Option<String>,
}

fn requests<'a>(
    args: &'a Value,
    roster: &serde_json::Map<String, Value>,
    prefs: &Value,
    graph: Option<&HashMap<String, References>>,
) -> Result<Vec<Request<'a>>> {
    let defaults = properties(args, &[])?;
    if args.get("device").is_some() && args.get("devices").is_some() {
        return Err(Error::Invalid("choose device or devices"));
    }
    if args.get("device").is_none() && args.get("devices").is_none() {
        let mut ids: Vec<_> = match graph {
            Some(refs) => refs.keys().cloned().collect(),
            None => roster.keys().cloned().collect(),
        };
        ids.sort();
        return Ok(ids
            .into_iter()
            .map(|device| Request {
                device,
                names: defaults,
                error: None,
            })
            .collect());
    }
    let mut ctx = Context {
        scope: "global".parse()?,
        devices: roster.clone(),
    };
    directory::attach_aliases(&mut ctx.devices, prefs);
    let rows = if let Some(items) = args.get("devices") {
        items
            .as_array()
            .filter(|v| (1..=256).contains(&v.len()))
            .map(Vec::as_slice)
            .ok_or(Error::Invalid("devices must have 1 to 256 entries"))?
    } else {
        std::slice::from_ref(args)
    };
    rows.iter()
        .map(|row| {
            let token = row["device"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(Error::Invalid("device"))?;
            let names = properties(row, defaults)?;
            let resolved = directory::resolve(&ctx, prefs, token);
            let resolved = if matches!(resolved, Err(Error::Validation(_)))
                && let Some(room) = args["room"].as_str()
                && !token.contains('/')
                && !token.starts_with('"')
            {
                directory::resolve(&ctx, prefs, &format!("{room}/{token}"))
            } else {
                resolved
            };
            let (device, error) = match resolved {
                Ok(did) => (did, None),
                Err(e) => (token.to_owned(), Some(e.to_string())),
            };
            Ok(Request {
                device,
                names,
                error,
            })
        })
        .collect()
}

fn failed_rows(did: &str, names: &[Value], error: &str) -> Vec<Value> {
    names
        .iter()
        .map(|name| json!({"did":did,"name":name,"error":error}))
        .collect()
}

fn add_rows(
    devices: &mut Vec<Value>,
    count: &mut usize,
    mut device: Value,
    rows: Vec<Value>,
) -> Result<()> {
    *count += rows.len();
    if *count > MAX_PROPERTIES {
        return Err(Error::Invalid("too many properties; narrow the selection"));
    }
    device["properties"] = Value::Array(rows);
    devices.push(device);
    Ok(())
}

/// The internal graph is passed to the trace/variable readers and removed by the
/// caller before producing MCP output. Never load any graph implicitly.
pub async fn select(inventory: &Inventory, prefs: &Value, args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(Error::Invalid("selection"));
    }
    let filters = Filters::new(prefs, args)?;
    let graph = if let Some(id) = args.get("id") {
        let id = id.as_str().ok_or(Error::Invalid("rule ID"))?.parse()?;
        Some(query::graph(inventory.lease().hub.as_ref(), &id).await?)
    } else {
        None
    };
    let refs = graph.as_ref().map(referenced);
    let roster = if args["refresh"] == true {
        inventory.refresh_devices().await?
    } else {
        inventory.devices(&[]).await?
    };
    let mut planned = requests(args, &roster, prefs, refs.as_ref())?;
    let explicit = args.get("devices").is_some() || args.get("device").is_some();
    let mut warnings = vec![];
    if let Some(members) = &filters.members {
        let missing = members
            .iter()
            .filter(|id| !roster.contains_key(**id))
            .count();
        if missing > 0 {
            warnings.push(format!("设备组中有 {missing} 个成员已不在中枢清单中"));
        }
    }
    // Resolve aliases against the complete roster, not a filtered subset. A
    // missing DID from a saved card must never resolve to another device's name.
    planned.retain_mut(|r| {
        if r.error.is_none() {
            let id = &r.device;
            if let Some(raw) = roster.get(id) {
                let out_of_class = || {
                    if !filters
                        .conditions
                        .iter()
                        .any(|f| f.get("category").is_some())
                    {
                        return false;
                    }
                    let mut row = json!({"did":id});
                    directory::annotate(raw, &mut row, prefs);
                    // Only discard a definitive mismatch. Models with incomplete
                    // metadata can still be classified by their capabilities.
                    (matches!(row["categorySource"].as_str(), Some("user" | "model"))
                        || row["categoryGroup"] != "其他")
                        && !filters.category(&row)
                };
                if refs.as_ref().is_some_and(|all| !all.contains_key(id))
                    || !filters.basic(raw, id, prefs)
                    || out_of_class()
                {
                    if !explicit {
                        return false;
                    }
                    r.error = Some("outside_selection".into());
                }
            } else {
                r.error = Some("unknown_device".into())
            }
        }
        true
    });
    if planned.len() > MAX_DEVICES {
        return Err(Error::Invalid("too many devices; narrow the selection"));
    }
    let mut unique = HashSet::new();
    let ids: Vec<_> = planned
        .iter()
        .filter(|r| r.error.is_none() && unique.insert(&r.device))
        .map(|r| r.device.clone())
        .collect();
    let mut details = HashMap::new();
    if !ids.is_empty() {
        for (id, mut d) in ids.iter().zip(inventory.detail(&ids).await?) {
            directory::annotate(&roster[id], &mut d, prefs);
            details.insert(id.as_str(), d);
        }
    }
    let mut devices = vec![];
    let mut complete = warnings.is_empty();
    let mut count = 0;
    for r in planned {
        let did = &r.device;
        if let Some(error) = r.error {
            complete = false;
            let id = if !explicit || roster.contains_key(did) {
                did.as_str()
            } else {
                ""
            };
            let item = json!({"did":id,"name":did,"error":error});
            let rows = failed_rows(id, r.names, &error);
            add_rows(&mut devices, &mut count, item, rows)?;
            continue;
        }
        let detail = &details[did.as_str()];
        let mut device = fields(
            detail,
            &[
                "did",
                "name",
                "online",
                "roomName",
                "model",
                "category",
                "categoryName",
            ],
        );
        if device.get("name").is_none() {
            device["name"] = json!(did)
        }
        let reference = refs.as_ref().and_then(|r| r.get(did));
        let ports = reference.map(|r| r.ports.as_slice());
        let reason = if detail["found"] != true {
            Some("unknown_device")
        } else if detail["urn"] != roster[did]["urn"] {
            Some("roster_changed")
        } else if let Some(error) = detail["specError"].as_str() {
            Some(error)
        } else if reference.is_some_and(|r| r.urns.iter().any(|u| detail["urn"] != *u)) {
            Some("rule_urn_mismatch")
        } else if !filters.matches(detail) {
            if !explicit {
                continue;
            }
            Some("outside_selection")
        } else {
            None
        };
        let mut rows = vec![];
        if let Some(error) = reason {
            complete = false;
            device["error"] = json!(error);
            rows = failed_rows(did, r.names, error);
        } else {
            let props = detail["properties"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            if !r.names.is_empty() {
                rows = r
                    .names
                    .iter()
                    .map(|token| by_name(did, props, token.as_str().unwrap(), ports))
                    .collect();
            } else if let Some(ports) = ports {
                for (s, p) in ports {
                    rows.push(by_name(did, props, &format!("{s}/{p}"), None));
                }
            } else {
                rows.extend(
                    props
                        .iter()
                        .filter(|p| readable(p))
                        .map(|p| property(did, p)),
                );
            }
            complete &= rows.iter().all(|row| row.get("error").is_none());
        }
        add_rows(&mut devices, &mut count, device, rows)?;
    }
    let mut result = json!({"complete":complete,"warnings":warnings});
    result["devices"] = Value::Array(devices);
    if let Some(graph) = graph {
        let rev = graph.revisions()?;
        result["graphHash"] = json!(rev.hash);
        result["layoutHash"] = json!(rev.layout_hash);
        result["graph"] = graph.into_raw();
    }
    Ok(result)
}
