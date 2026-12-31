use super::*;

pub(super) fn normalize(row: &mut Value) -> CloudResult<()> {
    for (group, items) in [
        ("scene_trigger", "triggers"),
        ("scene_condition", "conditions"),
        ("scene_action", "actions"),
        ("scene_else_action", "actions"),
        ("timewindow", ""),
    ] {
        if let Some(encoded) = row[group].as_str().filter(|s| !s.is_empty()) {
            row[group] = serde_json::from_str(encoded).map_err(|_| CLOUD)?;
        }
        if let Some(steps) = row
            .get_mut(group)
            .and_then(|v| v.get_mut(items))
            .and_then(Value::as_array_mut)
        {
            for step in steps {
                for field in ["payload_json", "extra_json"] {
                    if let Some(encoded) = step[field].as_str().filter(|s| s.starts_with('{')) {
                        step[field] = serde_json::from_str(encoded).map_err(|_| CLOUD)?;
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn enabled(row: &Value) -> Option<bool> {
    match &row["enable"] {
        Value::Bool(v) => Some(*v),
        v if v == 1 => Some(true),
        v if v == 0 => Some(false),
        _ => None,
    }
}

pub(super) fn time(s: &Value) -> Option<String> {
    if s["key"] != "timer.crontab" {
        return None;
    }
    let pieces = s["value_json"]
        .as_str()?
        .split_whitespace()
        .collect::<Vec<_>>();
    let ["0", m, h, "*", "*", "*", "*"] = pieces.as_slice() else {
        return None;
    };
    let hour = h.parse::<u8>().ok()?;
    let minute = m.parse::<u8>().ok()?;
    (hour < 24 && minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

pub(super) fn manual(scene: &Value) -> bool {
    let list = &scene["scene_trigger"]["triggers"];
    let first = list.get(0).unwrap_or(&scene["first_trigger"]);
    first["src"] == "user"
        && first["key"] == "user.click"
        && list.as_array().is_none_or(|s| s.len() == 1)
}

pub(super) fn switch(payload: &Value) -> Option<bool> {
    if payload["command"] != "set_properties" {
        return None;
    }
    let [one] = payload["value"].as_array()?.as_slice() else {
        return None;
    };
    one["value"].as_bool()
}

fn step(s: &Value) -> Value {
    let p = &s["payload_json"];
    let label = [&s["name"], &s["desc"], &s["key"], &p["command"], &s["src"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|v| !v.is_empty())
        .unwrap_or("—");
    let mut out = json!({"label":label});
    if let Some(at) = time(s) {
        out["time"] = json!(at);
    }
    if s["type"] == 1 && p["title"].is_string() && p["desc"].is_string() {
        out["title"] = p["title"].clone();
        out["text"] = p["desc"].clone();
    } else if s["type"] == 2
        && let Ok(target) = id(&p["scene_id"])
    {
        out["target"] = json!(target);
    } else if s["type"] == 0
        && let Some(device) = device(p)
    {
        out["device"] = json!(device);
        out["did"] = p["did"].clone();
        out["model"] = p["model"].clone();
        out["code"] = s["sa_id"].clone();
        out["delay"] = p["delay_time"].clone();
        out.as_object_mut()
            .unwrap()
            .extend(catalog::fingerprint(p).as_object().unwrap().clone());
        if let Some(value) = switch(p) {
            out["value"] = json!(value);
        }
    } else if let Some(name) = s["extra_json"]["device_name"].as_str() {
        out["device"] = json!(name);
        out["did"] = s["extra_json"]["did"].clone();
        out["code"] = s["sc_id"].clone();
        out["model"] = s["extra_json"]["model"].clone();
        let value = &s["value_json"];
        if value.is_number() || value.is_boolean() {
            out["setting"] = value.clone();
        } else if value["min"].is_number() && value["max"].is_number() {
            out["bounds"] = json!([value["min"], value["max"]]);
        }
    }
    out
}

pub(super) fn device(payload: &Value) -> Option<&str> {
    let did = payload["did"].as_str().filter(|s| !s.is_empty())?;
    Some(
        payload["device_name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(did),
    )
}

fn project(value: &Value) -> Vec<Value> {
    value.as_array().into_iter().flatten().map(step).collect()
}

pub(super) fn scene(id: &str, row: &Value) -> Value {
    json!({"id":id,"name":row["name"].as_str().unwrap_or_default(),"manual":manual(row),
        "enabled":enabled(row).unwrap_or(false),"revision":revision(row),
        "triggers":project(&row["scene_trigger"]["triggers"]),
        "conditions":project(&row["scene_condition"]["conditions"]),
        "actions":project(&row["scene_action"]["actions"]),
        "otherwise":project(&row["scene_else_action"]["actions"])})
}

// Ignore regenerated IDs and server defaults, but check the intent of each
// action, including its target and values, before calling a write confirmed.
pub(super) fn matches(row: &Value, expected: &Value) -> bool {
    if row["name"] != expected["name"] || enabled(row) != enabled(expected) {
        return false;
    }
    for (section, group, fields) in [
        (
            "scene_trigger",
            "triggers",
            &["key", "src", "value_json"][..],
        ),
        (
            "scene_condition",
            "conditions",
            &["key", "src", "value_json", "value_operation"][..],
        ),
        ("scene_action", "actions", &["type", "payload_json"][..]),
        (
            "scene_else_action",
            "actions",
            &["type", "payload_json"][..],
        ),
    ] {
        let a = row[section][group]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let b = expected[section][group]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if a.len() != b.len()
            || a.iter().zip(b).any(|(actual, wanted)| {
                if let Some(device) = wanted["extra_json"].get("did")
                    && actual["extra_json"]["did"] != *device
                {
                    return true;
                }
                fields.iter().any(|k| {
                    let v = &wanted[*k];
                    if *k == "payload_json" && v.is_object() {
                        [
                            "title",
                            "desc",
                            "command",
                            "did",
                            "scene_id",
                            "value",
                            "delay_time",
                        ]
                        .iter()
                        .any(|key| {
                            v.get(*key)
                                .is_some_and(|before| actual[*k][*key] != *before)
                        })
                    } else {
                        !v.is_null() && actual[*k] != *v
                    }
                })
            })
        {
            return false;
        }
    }
    true
}
