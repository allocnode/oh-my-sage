use super::*;

fn rule(nodes: Value) -> Value {
    json!({"name":"same","graph":{"cfg":{"enable":true},"nodes":nodes}})
}
fn lamp(value: bool) -> Value {
    json!({"id":"out","type":"deviceOutput","props":{"did":"lamp","siid":2,"piid":1,"value":value}})
}
fn gated(test: Value, branch: &str, value: bool) -> Value {
    rule(json!([
        {"id":"load","type":"onLoad","outputs":{"output":["gate.trigger"]}},
        test,{"id":"gate","type":"condition","outputs":{branch:["out.trigger"]}},lamp(value)
    ]))
}
fn time(start: u8, end: u8, day: u8) -> Value {
    json!({"id":"time","type":"timeRange","props":{"start":{"hour":start,"minute":0},"end":{"hour":end,"minute":0},"filter":{"day":[day]}},"outputs":{"output":["gate.condition"]}})
}
fn sensor(op: &str, x: u8) -> Value {
    json!({"id":"sensor.1","type":"deviceInput","props":{"did":"motion","siid":2,"piid":1,"operator":op,"v1":x},"outputs":{"output":["gate.condition"]}})
}
#[test]
fn overnight_window_is_owned_by_the_opening_day_and_wraps_the_week() {
    let a = gated(time(22, 6, 6), "met", true);
    let b = gated(time(6, 22, 0), "met", false);
    let c = gated(time(5, 8, 0), "met", false);
    let r = inspect(&json!({"a":a,"b":b}));
    assert_eq!(r["count"], 0);
    assert_eq!(r["mutuallyExclusive"][0]["pairs"], 1);
    let r = inspect(&json!({"a":a,"c":c}));
    assert_eq!(r["count"], 1);
    assert_eq!(r["alerts"][0]["type"], "different_values");
    assert_eq!(r["alerts"][0]["writers"][0]["ruleId"], "a");
    assert_eq!(r["alerts"][0]["writers"][1]["ruleId"], "c");
    let opposite = gated(time(22, 6, 6), "unmet", false);
    assert_eq!(inspect(&json!({"a":a,"b":opposite}))["count"], 0);
}

#[test]
fn sensor_bounds_are_typed_and_inclusive_and_delays_cancel_inference() {
    let mut a = gated(sensor("<", 30), "met", true);
    let b = gated(sensor(">=", 30), "met", false);
    assert_eq!(inspect(&json!({"a":a,"b":b}))["count"], 0);
    let c = gated(sensor("<=", 30), "met", true);
    assert_eq!(inspect(&json!({"c":c,"b":b}))["count"], 1);
    let d = gated(sensor("<", 30), "unmet", false);
    assert_eq!(inspect(&json!({"a":a,"d":d}))["count"], 0);
    a["graph"]["nodes"][2]["outputs"]["met"] = json!(["timer.input"]);
    a["graph"]["nodes"].as_array_mut().unwrap().push(json!({"id":"timer","type":"delay","props":{"timeout":200},"outputs":{"output":["out.trigger"]}}));
    assert_eq!(inspect(&json!({"a":a,"b":b}))["count"], 1);
}

#[test]
fn guard_sampling_does_not_create_feedback_and_orphan_writes_are_separate() {
    let mut a = gated(sensor("=", 1), "met", false);
    a["graph"]["nodes"][1]["props"]["did"] = json!("lamp");
    a["graph"]["nodes"].as_array_mut().unwrap().push(json!({"id":"orphan","type":"deviceOutput","props":{"did":"lamp","siid":2,"piid":1,"value":true}}));
    let r = inspect(&json!({"a":a}));
    assert_eq!(r["count"], 1);
    assert_eq!(r["alerts"][0]["type"], "unreachable");
    assert_eq!(r["alerts"][0]["node"], "orphan");
    assert_eq!(r["staticOnly"], true);
    assert_eq!(r["incomplete"], false);
}

#[test]
fn three_step_loop_uses_wire_ids_and_device_and_variable_addresses() {
    let a = rule(json!([
        {"id":"input","type":"deviceInput","props":{"did":"lamp","siid":2,"piid":1},"outputs":{"output":["set.n.input"]}},
        {"id":"set.n","type":"varSetNumber","props":{"scope":"global","id":"n","elements":[{"type":"const","value":"42"}]}}
    ]));
    let b = rule(json!([
        {"id":"v","type":"varChange","props":{"scope":"global","id":"n"},"outputs":{"output":["set.m"]}},
        {"id":"set.m","type":"varSetString","props":{"scope":"global","id":"m","elements":[{"type":"const","value":"private"}]}}
    ]));
    let mut c = rule(json!([
        {"id":"v","type":"varChange","props":{"scope":"global","id":"m"},"outputs":{"output":["out.trigger"]}},lamp(false)
    ]));
    let r = inspect(&json!({"a":a,"b":b,"c":c}));
    assert_eq!(r["count"], 1);
    assert_eq!(r["alerts"][0]["edgeCount"], 3);
    assert_eq!(r["alerts"][0]["ruleIds"], json!(["a", "b", "c"]));
    assert_eq!(r["alerts"][0]["type"], "potential_feedback");
    assert!(!r.to_string().contains("private"));
    c["graph"]["nodes"][0]["props"]["scope"] = json!("Rc");
    assert_eq!(inspect(&json!({"a":a,"b":b,"c":c}))["count"], 0);
}

#[test]
fn duplicates_and_ranges_are_ranked_with_evidence() {
    let mut a = rule(json!([
        {"id":"clock","type":"alarmClock","props":{"type":"periodicAlarm","hour":8,"minute":0}},
        {"id":"v","type":"varChange","props":{"scope":"global","id":"n","operator":"between","v1":9,"v2":2}}
    ]));
    a["hash"] = json!("revision");
    let r = inspect(&json!({"a":a,"b":a}));
    let rows = r["alerts"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert!(!row["reason"].as_str().unwrap().is_empty());
    }
    assert_eq!(rows[0]["type"], "inverted_range");
    assert_eq!(rows[2]["type"], "same_revision");
    assert_eq!(rows[3]["type"], "same_clock");
    assert_eq!(rows[3]["ruleIds"], json!(["a", "b"]));
}

#[test]
fn unrelated_readers_in_the_same_rule_do_not_create_fake_loops() {
    let a = rule(json!([
        {"id":"read","type":"deviceInput","props":{"did":"lamp","siid":2,"piid":1}},
        {"id":"start","type":"onLoad","outputs":{"output":["out.trigger"]}},lamp(false)
    ]));
    assert_eq!(inspect(&json!({"a":a}))["count"], 0)
}

fn full(id: &str, nodes: Value) -> Value {
    json!({"id":id,"cfg":{"id":id,"enable":true,"userData":{"name":format!("Rule {id}")}},"nodes":nodes})
}

#[test]
fn raw_graphs_report_named_conflicts_and_real_trigger_dependencies() {
    let on = full(
        "a",
        json!([{"id":"start","type":"onLoad","outputs":{"output":["out.trigger"]}},lamp(true)]),
    );
    let off = full(
        "b",
        json!([{"id":"start","type":"onLoad","outputs":{"output":["out.trigger"]}},lamp(false)]),
    );
    let mut listener = full(
        "c",
        json!([{"id":"watch","type":"deviceInput","props":{"did":"lamp","siid":2,"piid":1}}]),
    );
    let r = analyze(&[on.clone(), off.clone(), listener.clone()]);
    assert_eq!(r["enabled"], 3);
    assert_eq!(r["incomplete"], false);
    assert_eq!(r["count"], 1);
    assert_eq!(r["alerts"][0]["rules"], json!(["Rule a", "Rule b"]));
    assert_eq!(r["alerts"][0]["ruleIds"], json!(["a", "b"]));
    assert_eq!(r["dependencies"].as_array().unwrap().len(), 2);
    assert_eq!(r["dependencies"][0]["fromRuleId"], "a");
    assert_eq!(r["dependencies"][0]["toRuleId"], "c");
    listener["cfg"]["enable"] = json!(false);
    let r = analyze(&[on, off, listener]);
    assert_eq!(r["enabled"], 2);
    assert_eq!(r["dependencies"], json!([]));
}

#[test]
fn raw_graphs_use_real_revision_and_skip_duplicates() {
    let a = full("a", json!([lamp(false)]));
    let mut b = full("b", json!([lamp(false)]));
    b["nodes"][0]["cfg"] = json!({"pos":{"x":30,"y":20}});
    let r = analyze(&[a.clone(), b]);
    assert_eq!(r["alerts"][0]["type"], "unreachable");
    assert_eq!(r["alerts"][0]["rules"], json!(["Rule a"]));
    assert_eq!(r["alerts"][2]["type"], "same_revision");
    let r = analyze(&[a.clone(), a, json!({"id":"broken"})]);
    assert_eq!(r["enabled"], 0);
    assert_eq!(r["incomplete"], true);
    assert_eq!(r["count"], 0);
}
