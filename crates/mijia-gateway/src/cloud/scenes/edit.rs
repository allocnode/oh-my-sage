//! Build changes against a freshly read definition. References in the editor
//! point to the original row and index, never to a client-provided wire body.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn text(v: &Value, max: usize) -> CloudResult<&str> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= max)
        .ok_or(INVALID)
}

fn schedule(time: &Value) -> CloudResult<Value> {
    let s = time.as_str().ok_or(INVALID)?;
    let (h, m) = s.split_once(':').ok_or(INVALID)?;
    if h.len() != 2 || m.len() != 2 || !decimal_id(h) || !decimal_id(m) {
        return Err(INVALID);
    }
    let h = h.parse::<u8>().map_err(|_| INVALID)?;
    let m = m.parse::<u8>().map_err(|_| INVALID)?;
    if h > 23 || m > 59 {
        return Err(INVALID);
    }
    Ok(json!(format!("0 {m} {h} * * * *")))
}

fn trigger(input: &Value, rows: &Records) -> CloudResult<Value> {
    if let Some(other) = input.get("triggerFrom") {
        let from = original(rows, other)?;
        if view::manual(from)
            || !input["time"].is_null()
            || from["scene_trigger"]["triggers"]
                .as_array()
                .is_none_or(Vec::is_empty)
        {
            return Err(INVALID);
        }
        return Ok(from["scene_trigger"].clone());
    }
    let mut trigger = json!({"id":0,"order":1,"extra":"","name":"","value":"","value_type":5,
        "protocol_type":2,"from":0,"value_operation":0,"std_sc_id":"","duration":0,
        "option_ids":[],"data_ver":0,"need_fill":0});
    let details = if let Some(time) = input.get("time") {
        json!({"src":"timer","key":"timer.crontab","sc_id":12,"value_json":schedule(time)?,
            "extra_json":{"time_zone":"Asia/Shanghai"}})
    } else {
        json!({"src":"user","key":"user.click","sc_id":1,"value_json":null,
            "extra_json":{"voice_alias":{"use_title":1,"alias":[]}}})
    };
    trigger
        .as_object_mut()
        .unwrap()
        .extend(details.as_object().unwrap().clone());
    Ok(json!({"express":1,"triggers":[trigger]}))
}

fn action(
    rows: &Records,
    source: Option<&Value>,
    input: &Value,
    order: usize,
    own: &Value,
    catalog: &catalog::Catalog,
) -> CloudResult<Value> {
    if input.get("card").is_some() {
        let mut new = catalog.resolve(input, false, order)?;
        if let Some(index) = input.get("index") {
            let ix = index
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or(INVALID)?;
            let old = &source.ok_or(INVALID)?["scene_action"]["actions"][ix];
            if old["payload_json"]["did"] != input["did"] {
                return Err(CONFLICT);
            }
            if let Some(group) = old.get("group_id") {
                new["group_id"] = group.clone();
            }
            if let Some(delay) = old["payload_json"].get("delay_time") {
                new["payload_json"]["delay_time"] = delay.clone();
            }
        }
        return Ok(new);
    }
    let borrowed = input.get("from").is_some();
    let origin = if borrowed {
        Some(original(
            rows,
            &json!({"id":input["from"],"revision":input["revision"]}),
        )?)
    } else {
        source
    };
    let existing = input.get("index").is_some();
    let mut item = if existing {
        let ix = input["index"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(INVALID)?;
        let step = &origin.ok_or(INVALID)?["scene_action"]["actions"][ix];
        if !step.is_object()
            || (borrowed && (step["type"] != 0 || view::device(&step["payload_json"]).is_none()))
        {
            return Err(INVALID);
        }
        step.clone()
    } else {
        if borrowed || (input["title"].is_null() && input["target"].is_null()) {
            return Err(INVALID);
        }
        json!({"group_id":0,"protocol_type":2,"sa_id":0,"from":0,"payload":"",
            "payload_json":{"delay_time":0},"device_group_id":0,"nested_scene_info":null,
            "std_sa_id":"","option_ids":[],"data_ver":0,"need_fill":0})
    };
    if (input.get("target").is_some() || input.get("title").is_some())
        && !item["payload_json"].is_object()
    {
        return Err(INVALID);
    }
    if let Some(target) = input.get("target") {
        let key = id(target)?;
        if (existing && item["type"] != 2)
            || key == id(own).unwrap_or_default()
            || input.get("title").is_some()
        {
            return Err(INVALID);
        }
        let called = rows.get(&key).filter(|s| view::manual(s)).ok_or(MISSING)?;
        item["type"] = json!(2);
        item["name"] = called["name"].clone();
        item["payload_json"]["scene_id"] = json!(key);
    } else if let Some(title) = input.get("title") {
        if existing && item["type"] != 1 {
            return Err(INVALID);
        }
        item["type"] = json!(1);
        if !existing {
            item["name"] = json!("发送手机通知")
        }
        item["payload_json"]["title"] = json!(text(title, 64)?);
        item["payload_json"]["desc"] = json!(text(&input["text"], 256)?);
    }
    if let Some(val) = input.get("value") {
        if item["type"] != 0 || view::switch(&item["payload_json"]).is_none() || !val.is_boolean() {
            return Err(INVALID);
        }
        item["payload_json"]["value"][0]["value"] = val.clone();
    }
    item["order"] = json!(order);
    item["id"] = json!(order);
    Ok(item)
}

pub(super) fn prepare(
    rows: &Records,
    input: &Value,
    source: Option<&Value>,
    actor: &str,
    home: &Home,
    create: bool,
    catalog: &catalog::Catalog,
) -> CloudResult<Value> {
    let mut body = if let Some(row) = source {
        // Never replace an existing rule with the abbreviated list entry.
        if row["scene_trigger"]["triggers"]
            .as_array()
            .is_none_or(Vec::is_empty)
            || row["scene_action"]["actions"]
                .as_array()
                .is_none_or(Vec::is_empty)
            || !row["scene_condition"].is_null() && !row["scene_condition"].is_object()
            || input.get("triggerFrom").is_some()
        {
            return Err(INVALID);
        }
        let mut edited = row.clone();
        if let Some(t) = input.get("time") {
            let [step] = row["scene_trigger"]["triggers"]
                .as_array()
                .unwrap()
                .as_slice()
            else {
                return Err(INVALID);
            };
            view::time(step).ok_or(INVALID)?;
            edited["scene_trigger"]["triggers"][0]["value_json"] = schedule(t)?;
        }
        edited
    } else {
        json!({"type":0,"local_dev":"","template_id":"0","room_id":"0","common_used_roomIds":[],
            "no_record_log":false,"tags":{},"extra":null,"icon_url":"","enable_consist":false,
            "temporary":false,"data_type":0,"hm_extra_info":null,"timespan":null,
            "scene_trigger":trigger(input,rows)?,"scene_action":{"mode":1},
            "scene_condition":{"conditions":[],"express":0},"scene_else_action":null,
            "timewindow":{"time_zone":"Asia/Shanghai","from":"0 0 0 * * * *","to":"0 0 0 * * * *","filter":"","extra":""}})
    };
    if let Some(request) = input.get("triggers") {
        let entries = request
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 50)
            .ok_or(INVALID)?;
        if input.get("time").is_some() || input.get("triggerFrom").is_some() {
            return Err(INVALID);
        }
        let mut triggers = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            let mut step = if entry.get("card").is_some() {
                catalog.resolve(entry, true, i + 1)?
            } else {
                let index = entry["index"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or(INVALID)?;
                let old = &source.ok_or(INVALID)?["scene_trigger"]["triggers"][index];
                if !old.is_object() || old["src"] == "user" {
                    return Err(INVALID);
                }
                old.clone()
            };
            step["order"] = json!(i + 1);
            triggers.push(step);
        }
        body["scene_trigger"]["triggers"] = Value::Array(triggers);
    }
    if create {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| INVALID)?
            .as_secs()
            .to_string();
        let values = json!({"scene_id":"0","scene_id_v1":"0","scene_version":0,"parent_usId":"0","sub_usIds":[],
            "enable":input["enabled"].as_bool().unwrap_or(false),"common_use":false,
            "enable_push":false,"create_time":now,"update_time":now,"uid":actor});
        body.as_object_mut()
            .ok_or(INVALID)?
            .extend(values.as_object().unwrap().clone());
    }
    if !create {
        body["scene_id"] = json!(id(&input["id"])?);
    }
    if body["uid"].is_null() {
        body["uid"] = json!(actor)
    }
    body["name"] = json!(text(&input["name"], 64)?);
    body["app_version"] = json!(19);
    body["edit_from"] = json!(1);
    body["value_format"] = json!(1);
    body["owner_uid"] = json!(home.owner);
    body["home_id"] = json!(home.id);
    if let Some(actions) = input.get("actions") {
        let items = actions
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 50)
            .ok_or(INVALID)?;
        let actions = items
            .iter()
            .enumerate()
            .map(|(i, a)| action(rows, source, a, i + 1, &body["scene_id"], catalog))
            .collect::<CloudResult<Vec<_>>>()?;
        body["scene_action"]["actions"] = Value::Array(actions);
    } else if source.is_none() {
        return Err(INVALID);
    }
    Ok(body)
}
