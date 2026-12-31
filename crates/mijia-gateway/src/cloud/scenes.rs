//! Xiaomi Home app automations. The AppSceneService record is a different
//! document from a hub graph. Only the service holding the grant edits it.
use super::{
    AUTH, Account, Auth, CLOUD, Client, CloudResult, DeserializeOwned, Duration, NETWORK,
    Zeroizing, authorize, decimal_id, decrypt,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, sync::Arc, time::Instant};
use tokio::sync::Mutex;

mod catalog;
mod edit;
#[cfg(test)]
mod tests;
mod view;

const REJECTED: &str = "rejected";
const INVALID: &str = "invalid";
const MISSING: &str = "missing";
const CONFLICT: &str = "conflict";
const UNCERTAIN: &str = "unconfirmed";
const HOMES: &str = "/v2/homeroom/gethome_merged";
const PREFIX: &str = "/appgateway/miot/appsceneservice/AppSceneService/";
type Records = BTreeMap<String, Value>;

pub(super) fn decode_response<T: DeserializeOwned>(key: &[u8; 32], wire: &[u8]) -> CloudResult<T> {
    let wire = wire.trim_ascii();
    let clear;
    let mut expanded = Zeroizing::new(Vec::new());
    let mut data = if wire.starts_with(b"{") {
        wire
    } else {
        clear = decrypt(key, wire)?;
        clear.as_slice()
    };
    if data.starts_with(&[31, 139]) {
        const LIMIT: u64 = 16 * 1024 * 1024;
        flate2::read::GzDecoder::new(data)
            .take(LIMIT + 1)
            .read_to_end(&mut expanded)
            .map_err(|_| CLOUD)?;
        if expanded.len() as u64 > LIMIT {
            return Err(CLOUD);
        }
        data = &expanded;
    }
    let response: Value = serde_json::from_slice(data).map_err(|_| CLOUD)?;
    match response["code"].as_i64() {
        Some(0) => super::result(data),
        Some(401 | -6 | -8) => Err(AUTH),
        Some(408 | 429 | 500 | 502 | 503 | 504) => Err(NETWORK),
        Some(_) => Err(REJECTED),
        None => Err(CLOUD),
    }
}

trait Api: Sync {
    fn send(&self, name: &str, request: Value) -> impl Future<Output = CloudResult<Value>> + Send;
}

struct Session {
    client: Client,
    auth: Auth,
    grant: [u8; 32],
    created: Instant,
    photos: Mutex<BTreeMap<String, Value>>,
}

impl Api for Session {
    async fn send(&self, name: &str, request: Value) -> CloudResult<Value> {
        let path = if matches!(name, HOMES | catalog::DEVICES | catalog::PRODUCTS) {
            name.to_owned()
        } else {
            format!("{PREFIX}{name}")
        };
        // Reopening a picker with the same sorted model set should reuse
        // photos for this session. Never cache the device/member list itself.
        let body = request.to_string();
        let mut photos = if name == catalog::PRODUCTS {
            Some(self.photos.lock().await)
        } else {
            None
        };
        if let Some(value) = photos.as_ref().and_then(|cache| cache.get(&body)) {
            return Ok(value.clone());
        }
        let data: Value = self.auth.post(&self.client, &path, &body, true).await?;
        if let Some(cache) = photos.as_mut()
            && data.is_array()
        {
            cache.insert(body, data.clone());
        }
        Ok(data)
    }
}

static SESSION: Mutex<Option<Arc<Session>>> = Mutex::const_new(None);
static WRITER: Mutex<()> = Mutex::const_new(());

async fn session(raw: &[u8], account: &Account<'_>) -> CloudResult<Arc<Session>> {
    let grant = Sha256::digest(raw).into();
    let mut slot = SESSION.lock().await;
    if let Some(s) = slot
        .as_ref()
        .filter(|s| s.grant == grant && s.created.elapsed() < Duration::from_secs(600))
    {
        return Ok(s.clone());
    }
    let (client, auth) = authorize(account.account, account.pass_token, true).await?;
    let next = Arc::new(Session {
        client,
        auth,
        grant,
        created: Instant::now(),
        photos: Mutex::default(),
    });
    *slot = Some(next.clone());
    Ok(next)
}

/// The desktop and the managed service both use the same private grant path.
pub async fn execute(raw: &[u8], input: Value) -> Value {
    let execute = async {
        let op = input["op"].as_str().ok_or(INVALID)?;
        let write = match op {
            "list" | "detail" | "catalog" => false,
            "create" | "update" | "delete" | "toggle" => true,
            _ => return Err(INVALID),
        };
        let account: Account<'_> = serde_json::from_slice(raw).map_err(|_| AUTH)?;
        let _writer = if write {
            Some(WRITER.try_lock().map_err(|_| "busy")?)
        } else {
            None
        };
        let api = session(raw, &account).await?;
        let reply = process(&*api, account.account, op, &input).await;
        if reply == Err(AUTH) {
            let mut slot = SESSION.lock().await;
            if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, &api)) {
                *slot = None;
            }
            drop(slot);
            // Only reads can renew and repeat. An ambiguous write never replays.
            if !write {
                let renewed = session(raw, &account).await?;
                return process(&*renewed, account.account, op, &input).await;
            }
        }
        reply
    };
    execute.await.unwrap_or_else(|reason| {
        json!({"status":"error","error":match reason{
            AUTH=>"login_required",NETWORK|CLOUD=>"network",other=>other
        }})
    })
}

fn id(value: &Value) -> CloudResult<String> {
    let s = match value {
        Value::String(v) => v.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(INVALID),
    };
    if decimal_id(&s) && s != "0" {
        Ok(s)
    } else {
        Err(INVALID)
    }
}

fn revision(value: &Value) -> String {
    let mut sorted = value.clone();
    sorted.sort_all_objects();
    hex::encode(Sha256::digest(sorted.to_string().as_bytes()))
}

fn payload(data: &Value) -> &Value {
    if data["data"].is_object() {
        &data["data"]
    } else {
        data
    }
}

struct Home {
    rooms: BTreeMap<String, String>,
    id: String,
    owner: u64,
    scope: String,
}

impl Home {
    fn params(&self, version: u64) -> Value {
        json!({"home_id":self.id,"owner_uid":self.owner,"app_version":version})
    }

    async fn list(&self, api: &impl Api) -> CloudResult<Records> {
        let mut query = self.params(20);
        query["get_type"] = json!(2);
        let (summary, full) = tokio::join!(
            api.send("GetSimpleSceneList", query.clone()),
            api.send("GetSceneList", query)
        );
        merge(&self.id, &summary?, &full?)
    }
}

async fn resolve(
    api: &impl Api,
    actor: &str,
    requested: &Value,
) -> CloudResult<(Home, Vec<Value>)> {
    let data = api
        .send(
            HOMES,
            json!({
                "fg":true,"fetch_share":true,"fetch_share_dev":true,"fetch_cariot":true,
                "limit":300,"app_ver":7,"plat_form":0
            }),
        )
        .await?;
    let homes = payload(&data)["homelist"].as_array().ok_or(CLOUD)?;
    if homes.is_empty() {
        return Err("no_home");
    }
    let mut choices = vec![];
    let mut selected = None;
    for row in homes {
        let key = id(&row["id"])?;
        let owner = id(&row["uid"])?.parse::<u64>().map_err(|_| INVALID)?;
        if choices.iter().any(|h: &Value| h["id"] == key) {
            return Err(CLOUD);
        }
        choices.push(json!({"id":key,"name":row["name"].as_str().unwrap_or_default()}));
        if requested == &key || (requested.is_null() && selected.is_none()) {
            selected = Some(Home {
                rooms: catalog::rooms(row),
                scope: revision(&json!([actor, key, owner])),
                id: key,
                owner,
            });
        }
    }
    Ok((selected.ok_or(MISSING)?, choices))
}

fn merge(home: &str, simple: &Value, full: &Value) -> CloudResult<Records> {
    let simple = payload(simple);
    let full = payload(full);
    let mut out = Records::new();
    let check = |row: &Value| {
        if !row["home_id"].is_null()
            && !matches!(row["home_id"].as_str(), Some("0" | ""))
            && row["home_id"] != 0
            && id(&row["home_id"])?.as_str() != home
        {
            return Err(CLOUD);
        }
        id(&row["scene_id"])
    };
    for row in full["scene_info_list"].as_array().ok_or(CLOUD)? {
        let mut item = row.clone();
        let key = check(row)?;
        view::normalize(&mut item)?;
        if out.insert(key, item).is_some() {
            return Err(CLOUD);
        }
    }
    let mut recognized = false;
    for name in [
        "auto_scene_info_list",
        "manual_scene_info_list",
        "voice_scene_info_list",
    ] {
        if let Some(group) = simple.get(name) {
            if group.is_null() {
                continue;
            }
            recognized = true;
            for row in group.as_array().ok_or(CLOUD)? {
                let key = check(row)?;
                let item = out.entry(key).or_insert_with(|| {
                    json!({
                        "scene_id":row["scene_id"],"name":row["name"],
                        "first_trigger":row["first_trigger"],"scene_action":row["scene_action"]
                    })
                });
                if name == "manual_scene_info_list"
                    && item["scene_trigger"]["triggers"].is_null()
                    && item["first_trigger"].is_null()
                {
                    item["first_trigger"] = json!({"src":"user","key":"user.click"});
                }
                if let Some(enable) = row.get("enable") {
                    item["enable"] = enable.clone();
                }
                if item["name"].is_null() {
                    item["name"] = row["name"].clone()
                }
            }
        }
    }
    if !recognized && out.is_empty() {
        return Err(CLOUD);
    }
    Ok(out)
}

fn original<'a>(records: &'a Records, input: &Value) -> CloudResult<&'a Value> {
    let record = records.get(&id(&input["id"])?).ok_or(MISSING)?;
    if input["revision"] != revision(record) {
        return Err(CONFLICT);
    }
    Ok(record)
}

async fn process(api: &impl Api, actor: &str, op: &str, input: &Value) -> CloudResult<Value> {
    let (home, homes) = resolve(api, actor, &input["home"]).await?;
    if op != "list" && (input["home"] != home.id || input["scope"] != home.scope) {
        return Err(CONFLICT);
    }
    if op == "catalog" {
        let catalog = catalog::Catalog::load(&home, api, input.get("did")).await?;
        let mut response = catalog.response();
        if input["includeProducts"] == true {
            response["products"] = catalog.products(api).await;
        }
        return Ok(response);
    }
    let catalog = if catalog::requested(input) {
        catalog::Catalog::load(&home, api, None).await?
    } else {
        catalog::Catalog::default()
    };
    let rows = home.list(api).await?;
    match op {
        "list" => {
            return Ok(
                json!({"status":"ok","home":home.id,"scope":home.scope,"homes":homes,
            "scenes":rows.iter().map(|(k,v)|view::scene(k,v)).collect::<Vec<_>>() }),
            );
        }
        "detail" => {
            let key = id(&input["id"])?;
            return Ok(
                json!({"status":"ok","scene":view::scene(&key,rows.get(&key).ok_or(MISSING)?)}),
            );
        }
        _ => {}
    }
    let create = op == "create";
    let source = if create && input["id"].is_null() {
        None
    } else {
        Some(original(&rows, input)?)
    };
    let mut body = home.params(14);
    if !create {
        body["scene_id"] = json!(id(&input["id"])?);
    }
    let method = match op {
        "toggle" => {
            let enable = input["enabled"].as_bool().ok_or(INVALID)?;
            body["enable"] = json!(enable);
            body["status"] = json!(u8::from(enable));
            "SetSceneStatus"
        }
        "delete" => "Delete",
        "create" | "update" => {
            body = edit::prepare(&rows, input, source, actor, &home, create, &catalog)?;
            "Edit"
        }
        _ => return Err(INVALID),
    };
    let ack = api
        .send(method, body.clone())
        .await
        .map_err(|e| if e == REJECTED { e } else { UNCERTAIN })?;
    if ack == false || ack["success"] == false {
        return Err(REJECTED);
    }
    let returned = payload(&ack)
        .get("scene_id")
        .map(id)
        .transpose()
        .map_err(|_| UNCERTAIN)?;
    let key = if create {
        returned
            .filter(|s| !rows.contains_key(s))
            .ok_or(UNCERTAIN)?
    } else {
        let key = id(&input["id"])?;
        if returned.is_some_and(|s| s != key) {
            return Err(UNCERTAIN);
        }
        key
    };
    for delay in [0, 450, 1200] {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let after = home.list(api).await.map_err(|_| UNCERTAIN)?;
        let confirmed = match (op, after.get(&key)) {
            ("delete", None) => true,
            ("toggle", Some(row)) => view::enabled(row) == body["enable"].as_bool(),
            ("create" | "update", Some(row)) => view::matches(row, &body),
            _ => false,
        };
        if confirmed {
            return Ok(json!({"status":"ok","id":key}));
        }
    }
    Err(UNCERTAIN)
}
