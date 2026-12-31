//! Device inventory and the AppSceneService trigger/action catalogue.
//! Only expose display data and opaque references. Re-resolve references
//! against the selected home before constructing Xiaomi's scene document.
use super::*;
use std::collections::BTreeSet;

pub(super) const DEVICES: &str = "/home/home_device_list";
pub(super) const PRODUCTS: &str = "/v2/productconfig/single_pull";
const CARDS: &str = "GetSceneTCAConfigV3";

fn many(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn key(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}
fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}
fn positive(v: &Value) -> Option<u64> {
    num(v).filter(|n| *n > 0)
}
fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty())
}
fn present(v: &Value) -> bool {
    !v.is_null()
        && v != false
        && v != 0
        && v != ""
        && v != "0"
        && !v.as_object().is_some_and(|m| m.is_empty())
}

pub(super) fn rooms(home: &Value) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for room in many(&home["roomlist"]) {
        let Some(name) = text(&room["name"]) else {
            continue;
        };
        if let Some(id) = key(&room["id"]) {
            map.insert(format!("room:{id}"), name.into());
        }
        for v in many(&room["dids"]) {
            if let Some(did) = key(v) {
                map.insert(did, name.into());
            }
        }
    }
    map
}

struct Device {
    did: String,
    name: String,
    model: String,
    room: String,
    uid: String,
    actions: Vec<Card>,
    triggers: Vec<Card>,
}
#[derive(Default)]
pub(super) struct Catalog {
    devices: BTreeMap<String, Device>,
    partial: bool,
}

pub(super) fn requested(input: &Value) -> bool {
    many(&input["actions"])
        .chain(many(&input["triggers"]))
        .any(|a| a.get("card").is_some())
}

impl Catalog {
    async fn devices(home: &Home, api: &impl Api) -> CloudResult<Self> {
        let mut out = Self::default();
        let home_id = home.id.parse::<u64>().map_err(|_| INVALID)?;
        let mut cursor = String::new();
        let mut seen = BTreeSet::new();
        loop {
            let data = api
                .send(
                    DEVICES,
                    json!({
                        "home_id":home_id,"home_owner":home.owner,"limit":200,"start_did":cursor,
                        "get_split_device":true,"support_smart_home":true,
                        "get_cariot_device":true,"get_third_device":true
                    }),
                )
                .await?;
            let page = payload(&data);
            for raw in page["device_info"].as_array().ok_or(CLOUD)? {
                let (Some(did), Some(model), Some(name)) =
                    (key(&raw["did"]), text(&raw["model"]), text(&raw["name"]))
                else {
                    continue;
                };
                if key(&raw["home_id"]).is_some_and(|id| id != "0" && id != home.id) {
                    continue;
                }
                let room = home
                    .rooms
                    .get(&did)
                    .cloned()
                    .or_else(|| text(&raw["room_name"]).map(str::to_owned))
                    .or_else(|| {
                        home.rooms
                            .get(&format!("room:{}", key(&raw["room_id"])?))
                            .cloned()
                    })
                    .unwrap_or_default();
                let uid = positive(&raw["uid"]).unwrap_or(home.owner).to_string();
                out.devices.entry(did.clone()).or_insert_with(|| Device {
                    did,
                    name: name.to_owned(),
                    model: model.to_owned(),
                    room,
                    uid,
                    actions: vec![],
                    triggers: vec![],
                });
            }
            if !present(&page["has_more"]) {
                break;
            }
            cursor = key(&page["max_did"]).ok_or(CLOUD)?;
            if !seen.insert(cursor.clone()) || seen.len() > 100 {
                return Err(CLOUD);
            }
        }
        Ok(out)
    }

    pub(super) async fn load(
        home: &Home,
        api: &impl Api,
        requested: Option<&Value>,
    ) -> CloudResult<Self> {
        let mut out = Self::devices(home, api).await?;
        let selected = requested
            .map(|v| {
                text(v)
                    .filter(|d| out.devices.contains_key(*d))
                    .ok_or(MISSING)
            })
            .transpose()?;
        if out.devices.is_empty() {
            return Ok(out);
        }
        let mut query = json!({"app_version":13,"query_type":if selected.is_some(){1}else{2},
            "with_spec":1,"limit":20,"status_filter":1,
            "home_data_list":[{"home_id":home.id,"owner_uid":home.owner,"did":selected.into_iter().collect::<Vec<_>>()}]});
        let mut cursors = BTreeSet::new();
        loop {
            let result = match api.send(CARDS, query.clone()).await {
                Err(AUTH) => return Err(AUTH),
                Err(e) if selected.is_some() => return Err(e),
                Err(_) => {
                    out.partial = true;
                    break;
                }
                Ok(v) => v,
            };
            let data = payload(&result);
            let Some(groups) = data["TCA_list"]["model_TCA_list"].as_array() else {
                out.partial = true;
                break;
            };
            for group in groups {
                for device in out.devices.values_mut() {
                    if selected.is_some_and(|s| s != device.did) || group["model"] != device.model {
                        continue;
                    }
                    if group["dids"].is_array()
                        && !many(&group["dids"])
                            .any(|d| key(d.get("did").unwrap_or(d)).as_deref() == Some(&device.did))
                    {
                        continue;
                    }
                    device.add(&group["value"]);
                }
            }
            if !present(&data["has_more"]) {
                break;
            }
            let next = (key(&data["max_home_id"]), key(&data["max_did"]));
            if next == (None, None) || !cursors.insert(next) || cursors.len() > 100 {
                out.partial = true;
                break;
            }
            query["max_home_id"] = data["max_home_id"].clone();
            query["max_did"] = data["max_did"].clone();
        }
        if let Some(did) = selected {
            out.devices.retain(|k, _| k == did)
        }
        Ok(out)
    }

    // The phone widget requests these three public fields by exact model.
    // This is independent of both action authorization and scene writes.
    pub(super) async fn products(&self, api: &impl Api) -> Value {
        let models = self
            .devices
            .values()
            .map(|d| d.model.as_str())
            .collect::<BTreeSet<_>>();
        let mut photos = BTreeMap::new();
        let pull = async {
            for group in models.into_iter().collect::<Vec<_>>().chunks(64) {
                let query = json!({"models":group,"keys":["model","name","icon_real"]});
                let Ok(data) = api.send(PRODUCTS, query).await else {
                    break;
                };
                for row in many(&data) {
                    let Some(model) = text(&row["model"]).filter(|m| group.contains(m)) else {
                        continue;
                    };
                    let Some(picture) = text(&row["icon_real"]) else {
                        continue;
                    };
                    photos.insert(
                        model.to_owned(),
                        json!({"name":text(&row["name"]),"icon":picture}),
                    );
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(3), pull).await;
        json!(photos)
    }

    pub(super) fn response(&self) -> Value {
        let devices = self
            .devices
            .values()
            .map(|d| {
                json!({
                    "name":d.name,"did":d.did,"room":d.room,"model":d.model,
                    "actions":d.actions.iter().map(|c| &c.display).collect::<Vec<_>>(),
                    "triggers":d.triggers.iter().map(|c| &c.display).collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        json!({"status":"ok","devices":devices,"partial":self.partial})
    }

    pub(super) fn resolve(
        &self,
        request: &Value,
        trigger: bool,
        order: usize,
    ) -> CloudResult<Value> {
        let device = self
            .devices
            .get(text(&request["did"]).ok_or(INVALID)?)
            .ok_or(MISSING)?;
        let cards = if trigger {
            &device.triggers
        } else {
            &device.actions
        };
        let token = text(&request["card"]).ok_or(INVALID)?;
        let c = cards
            .iter()
            .find(|c| c.display["id"] == token)
            .ok_or(CONFLICT)?;
        let mut step = c.wire.clone();
        step["order"] = json!(order);
        if !trigger && step["protocol_type"] == 2 {
            step["id"] = json!(order)
        }
        match (&c.display["range"], request.get("setting")) {
            (Value::Null, None) => {}
            (r, Some(n)) if r.is_object() => {
                let x = n.as_f64().ok_or(INVALID)?;
                let (lo, hi, inc) = (
                    r["min"].as_f64().ok_or(INVALID)?,
                    r["max"].as_f64().ok_or(INVALID)?,
                    r["step"].as_f64().ok_or(INVALID)?,
                );
                let offset = (x - lo) / inc;
                if x < lo || x > hi || (offset - offset.round()).abs() > 1e-6 {
                    return Err(INVALID);
                }
                if trigger {
                    let op = c.display["operator"].as_str().unwrap_or("=");
                    step["value_type"] = json!(if op != "=" {
                        3
                    } else if x.fract() == 0. {
                        1
                    } else {
                        2
                    });
                    step["value_json"] = match op {
                        "<" => json!({"min":r["min"],"max":n}),
                        ">" => json!({"min":n,"max":r["max"]}),
                        _ => n.clone(),
                    }
                } else {
                    step["payload_json"]["value"][0]["value"] = n.clone();
                }
            }
            _ => return Err(INVALID),
        }
        Ok(step)
    }
}

struct Card {
    display: Value,
    wire: Value,
}
impl Card {
    fn new(mut display: Value, wire: Value) -> Self {
        display["id"] = json!(revision(&json!([display, wire]))[..24]);
        Self { display, wire }
    }
}

fn range(attr: &Value) -> Option<Value> {
    let params = &attr["params"];
    let lo = params["min_val"].as_f64()?;
    let hi = params["max_val"].as_f64()?;
    let step = params["interval"].as_f64().unwrap_or(1.);
    if lo > hi || !step.is_finite() || step < 0. {
        return None;
    }
    Some(
        json!({"min":params["min_val"],"max":params["max_val"],"step":if step>0.{step}else{1.},
        "unit":text(&params["degree"]).or_else(||text(&params["unit"])).unwrap_or_default()}),
    )
}

pub(super) fn fingerprint(payload: &Value) -> Value {
    let operation = payload["command"].as_str().unwrap_or("");
    let values = &payload["value"];
    if operation == "set_properties"
        && let Some([v]) = values.as_array().map(Vec::as_slice)
    {
        return json!({"field":format!("p.{}.{}",v["siid"],v["piid"]),"setting":if v["value"].is_boolean()||v["value"].is_number(){v["value"].clone()}else{Value::Null}});
    }
    if operation == "action" {
        return json!({"field":format!("a.{}.{}",values["siid"],values["aiid"])});
    }
    json!({})
}

impl Device {
    fn applicable(&self, c: &Value) -> bool {
        if let Some(model) = text(&c["model"])
            && model != self.model
        {
            return false;
        }
        let applies = |v: &Value| {
            many(v).any(|did| key(did.get("did").unwrap_or(did)).as_deref() == Some(&self.did))
        };
        !applies(&c["black_dids"])
            && (many(&c["white_dids"]).next().is_none() || applies(&c["white_dids"]))
    }
    fn add(&mut self, group: &Value) {
        for c in many(&group["action_list"]) {
            if self.applicable(c)
                && let Some(a) = self.action(c)
                && !self
                    .actions
                    .iter()
                    .any(|v| v.display["id"] == a.display["id"])
            {
                self.actions.push(a)
            }
        }
        for c in many(&group["launch"]) {
            if self.applicable(c)
                && let Some(choices) = self.triggers(c)
            {
                for t in choices {
                    if !self
                        .triggers
                        .iter()
                        .any(|v| v.display["id"] == t.display["id"])
                    {
                        self.triggers.push(t)
                    }
                }
            }
        }
    }
    fn action(&self, c: &Value) -> Option<Card> {
        if num(&c["type"])? != 0 || present(&c["need_fill"]) {
            return None;
        }
        let code = positive(&c["sa_id"])?;
        let proto = num(&c["protocol_type"])?;
        let name = text(&c["name"])?;
        let p = &c["payload"];
        let cmd = text(&p["command"])?;
        let command = cmd.strip_prefix(&format!("{}.", self.model)).unwrap_or(cmd);
        if present(&p["plug_id"]) {
            return None;
        }
        let mut value = p["value"].clone();
        let mut display = json!({"name":name,"code":code});
        let attr = if present(&p["attr_new"]) {
            &p["attr_new"]
        } else {
            &p["attr"]
        };
        match (proto, command) {
            (2, "set_properties") => {
                let [slot] = value.as_array_mut()?.as_mut_slice() else {
                    return None;
                };
                positive(&slot["siid"])?;
                positive(&slot["piid"])?;
                slot["did"] = json!(self.did);
                if present(attr) {
                    display["range"] = range(attr)?;
                } else if !slot["value"].is_number()
                    && !slot["value"].is_boolean()
                    && !slot["value"].is_string()
                {
                    return None;
                }
            }
            (2, "action") if !present(attr) => {
                positive(&value["siid"])?;
                positive(&value["aiid"])?;
                value["did"] = json!(self.did);
                for slot in value["in"].as_array_mut()? {
                    if slot["value"].is_null() {
                        return None;
                    }
                    slot["did"] = json!(self.did);
                }
            }
            (1, _)
                if cmd != command
                    && !present(attr)
                    && (value.is_null()
                        || value.is_string()
                        || value.is_boolean()
                        || value.is_number()) => {}
            _ => return None,
        }
        let mut p = json!({"did":self.did,"model":self.model,"device_name":self.name,"command":command,"delay_time":0,"value":value});
        if proto == 2 {
            p["uid"] = json!(self.uid)
        }
        display
            .as_object_mut()?
            .extend(fingerprint(&p).as_object()?.clone());
        let wire = json!({"type":0,"id":if proto==1{code}else{1},"order":1,"group_id":0,"name":name,
            "payload":"","payload_json":p,"sa_id":code,"protocol_type":proto,"from":1,"device_group_id":0,
            "nested_scene_info":null,"std_sa_id":"","option_ids":[],"data_ver":0,"need_fill":0});
        Some(Card::new(display, wire))
    }

    fn triggers(&self, c: &Value) -> Option<Vec<Card>> {
        if c["src"] != "device"
            || c["is_trigger"] == false
            || [
                "is_condition_only",
                "only_condition",
                "need_fill",
                "plug_id",
            ]
            .iter()
            .any(|k| present(&c[*k]))
        {
            return None;
        }
        let code = positive(&c["sc_id"])?;
        let name = ["name_when_v2", "name_when", "name"]
            .iter()
            .find_map(|f| text(&c[*f]))?;
        let key = text(&c["key"])?.replace(&format!(".{}.", self.model), ".");
        let mut step = json!({"src":"device","name":name,"key":key,"sc_id":code,"from":1,"id":0,"order":1,"extra":"","value":"",
            "extra_json":{"did":self.did,"model":self.model,"device_name":self.name},
            "protocol_type":positive(&c["protocol_type"])?,"value_type":num(&c["value_type"])?,"value_operation":num(&c["value_operation"]).unwrap_or(0),
            "value_json":c["value"],"duration":0,"option_ids":[],"std_sc_id":"","need_fill":0,"data_ver":num(&c["data_ver"]).unwrap_or(0)});
        let mut display = json!({"code":code,"name":name});
        let attr = if present(&c["attr_new"]) {
            &c["attr_new"]
        } else {
            &c["attr"]
        };
        if !present(attr) {
            if step["value_json"].is_null() && step["value_type"] != 5 {
                return None;
            }
            return Some(vec![Card::new(display, step)]);
        }
        display["range"] = range(attr)?;
        let params = &attr["params"];
        let options = params.get("opt_list").unwrap_or(&attr["opt_list"]);
        if options.is_array() {
            let mut out = vec![];
            for item in many(options) {
                if matches!(text(&item["opt"]), Some("<" | ">" | "=")) {
                    step["option_ids"] =
                        json!([{"kid":num(&attr["attr_id"])?,"vid":num(&item["id"])?}]);
                    display["operator"] = item["opt"].clone();
                    out.push(Card::new(display.clone(), step.clone()))
                }
            }
            return Some(out);
        }
        display["operator"] = json!(match text(&params["json_val_tag"])? {
            "min" => "<",
            "max" => ">",
            "equal" => "=",
            _ => return None,
        });
        Some(vec![Card::new(display, step)])
    }
}
