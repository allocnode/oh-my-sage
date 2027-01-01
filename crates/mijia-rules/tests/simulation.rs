use mijia_rules::{
    nodes::lookup,
    simulation::{compare, simulate},
};
use serde_json::{Value, json};

fn card(id: &str, kind: &str, p: Value, links: &[&str]) -> Value {
    let mut node = lookup(kind).unwrap().template(id);
    node["props"] = p;
    if !links.is_empty() {
        node["outputs"]["output"] = json!(links)
    }
    node
}

fn click(id: &str, links: &[&str]) -> Value {
    card(
        id,
        "deviceInput",
        json!({"did":id,"siid":2,"eiid":1}),
        links,
    )
}
fn set(id: &str, value: bool) -> Value {
    card(
        id,
        "deviceOutput",
        json!({"did":"lamp","siid":2,"piid":1,"value":value}),
        &[],
    )
}
fn graph(nodes: Vec<Value>) -> Value {
    json!({"id":"test","cfg":{"id":"test","enable":true,"userData":{"name":"test"}},"nodes":nodes})
}
fn actions(report: &Value) -> Vec<(u64, Value)> {
    report["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| (v["at"].as_u64().unwrap(), v["value"].clone()))
        .collect()
}

fn night(delay: u64) -> Value {
    let range = card(
        "night",
        "timeRange",
        json!({"start":{"hour":22,"minute":0,"second":0},"end":{"hour":6,"minute":0,"second":0},"filter":{"day":[1]}}),
        &["gate.condition"],
    );
    let mut gate = card("gate", "condition", json!({}), &[]);
    gate["outputs"] = json!({"met":["wait.input"],"unmet":["on.trigger"]});
    graph(vec![
        click("motion", &["gate.trigger"]),
        range,
        gate,
        card("wait", "delay", json!({"timeout":delay}), &["off.trigger"]),
        set("off", false),
        set("on", true),
    ])
}

#[test]
fn zero_delay_fires_on_the_current_tick() {
    let scenario = json!({"start":"23:59:00","weekday":1,"untilMs":100,"events":[
        {"at":10,"node":"motion"}
    ]});
    let report = simulate(&night(0), &scenario).unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(actions(&report), vec![(10, json!(false))]);
}

#[test]
fn monday_overnight_rearms_timer_and_diffs_duplicate_intents() {
    let scenario = json!({"start":"23:59:00","weekday":1,"untilMs":600000,"events":[
        {"at":0,"did":"motion","siid":2,"eiid":1},
        {"at":180000,"did":"motion","siid":2,"eiid":1}
    ]});
    let report = compare(&night(120000), &night(300000), &scenario).unwrap();
    assert_eq!(report["changed"], true);
    assert_eq!(report["equivalent"], false);
    assert_eq!(report["execute"], false);
    assert_eq!(
        actions(&report["before"]),
        vec![(120000, json!(false)), (300000, json!(false))]
    );
    assert_eq!(actions(&report["after"]), vec![(480000, json!(false))]);
    assert_eq!(report["after"]["actions"][0]["time"], "D+1 00:07:00.000");
    assert_eq!(report["added"].as_array().unwrap().len(), 1);
    assert_eq!(report["removed"].as_array().unwrap().len(), 2);
    assert_eq!(
        simulate(&night(300000), &scenario).unwrap(),
        report["after"]
    );
}
#[test]
fn interval_end_is_exclusive_and_external_events_have_defined_order() {
    let report = simulate(
        &night(1000),
        &json!({"start":"05:59:59","weekday":2,"events":[
        {"at":0,"node":"motion"},{"at":1000,"node":"motion"}]}),
    )
    .unwrap();
    assert_eq!(
        actions(&report),
        vec![(1000, json!(true)), (1000, json!(false))]
    );
    let mut g = night(1000);
    g["cfg"]["enable"] = json!(false);
    let v = simulate(
        &json!({"graph":g}),
        &json!({"events":[{"at":0,"node":"motion"}]}),
    )
    .unwrap();
    assert_eq!(v["disabled"], true);
    assert_eq!(v["actionCount"], 0);
}

#[test]
fn daylight_calendar_and_missing_calendar_do_not_silently_pick_a_branch() {
    let mut g = night(10);
    g["nodes"][1]["props"]["filter"] = json!({"inHoliday":true});
    let mut scenario =
        json!({"date":"2024-02-29","start":"01:00","events":[{"at":1,"node":"motion"}]});
    let result = compare(&g, &g, &scenario).unwrap();
    assert_eq!(result["complete"], false);
    assert_eq!(result["equivalent"], Value::Null);
    assert_eq!(result["before"]["actionCount"], 0);
    scenario["calendar"] = json!({"2024-02-28":{"holiday":true},"2024-02-29":{"holiday":false}});
    let result = simulate(&g, &scenario).unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(actions(&result), vec![(11, json!(false))]);
}

#[test]
fn alarms_include_solar_carry_at_midnight_and_skip_other_days() {
    let g = graph(vec![
        card(
            "clock",
            "alarmClock",
            json!({"type":"periodicAlarm","hour":0,"minute":1,"filter":{"day":[2]}}),
            &["on.trigger"],
        ),
        card(
            "solar",
            "alarmClock",
            json!({"type":"sunset","isSunset":false,"offset":-20,"filter":{"day":[2]}}),
            &["off.trigger"],
        ),
        card(
            "skipped",
            "alarmClock",
            json!({"type":"periodicAlarm","hour":0,"minute":1,"filter":{"day":[1]}}),
            &["off.trigger"],
        ),
        set("on", true),
        set("off", false),
    ]);
    let scenario = json!({"date":"2024-01-01","start":"23:48","untilMs":850000,"calendar":{"2024-01-02":{"sunrise":"00:10"}}});
    let r = simulate(&g, &scenario).unwrap();
    assert_eq!(r["complete"], true);
    assert_eq!(
        actions(&r),
        vec![(120000, json!(false)), (780000, json!(true))]
    );
}

#[test]
fn status_hold_resets_and_logic_never_confuses_pulses_for_levels() {
    let g = graph(vec![
        card(
            "sense",
            "deviceInput",
            json!({"did":"sensor","siid":1,"piid":2,"operator":"=","v1":true}),
            &["both.input0"],
        ),
        card(
            "level",
            "varChange",
            json!({"id":"home","scope":"global","v1":1,"operator":"="}),
            &["both.input1"],
        ),
        card("both", "logicAnd", json!({}), &["timer.input"]),
        card(
            "timer",
            "statusLast",
            json!({"timeout":30}),
            &["on.trigger"],
        ),
        set("on", true),
    ]);
    let sense = |at, value| json!({"at":at,"did":"sensor","siid":1,"piid":2,"value":value});
    let t = json!({"initial":{"variables":{"global/home":1}},"events":[sense(0,true),sense(20,false),sense(40,true),sense(60,true),sense(80,true),sense(90,false),sense(100,true)]});
    let r = simulate(&g, &t).unwrap();
    assert_eq!(actions(&r), vec![(70, json!(true)), (130, json!(true))]);
    let bad = graph(vec![
        click("pulse", &["held.input"]),
        card("held", "statusLast", json!({"timeout":1}), &["on.trigger"]),
        set("on", true),
    ]);
    let r = simulate(&bad, &json!({"events":[{"at":0,"node":"pulse"}]})).unwrap();
    assert_eq!(r["complete"], false);
    assert_eq!(r["actionCount"], 0);
}

#[test]
fn value_notifications_are_coalesced_until_a_delayed_step() {
    fn write(id: &str, val: &str, target: &[&str]) -> Value {
        card(
            id,
            "varSetNumber",
            json!({"scope":"global","id":"x","elements":[{"type":"const","value":val}]}),
            target,
        )
    }
    let mut g = graph(vec![
        card("go", "onLoad", json!({}), &["off.input"]),
        write("off", "0", &["on.input"]),
        write("on", "1", &[]),
        card("gap", "delay", json!({"timeout":10}), &["on.input"]),
        card(
            "change",
            "varChange",
            json!({"scope":"global","id":"x","operator":"=","v1":1}),
            &["lamp.trigger"],
        ),
        set("lamp", true),
    ]);
    let s = json!({"initial":{"variables":{"global/x":1}}});
    assert_eq!(simulate(&g, &s).unwrap()["actionCount"], 0);
    g["nodes"][1]["outputs"]["output"][0] = json!("gap.input");
    assert_eq!(actions(&simulate(&g, &s).unwrap()), vec![(10, json!(true))]);
}

#[test]
fn count_stops_a_loop_and_cooldown_reopens_at_zero() {
    let g = graph(vec![
        card("start", "onLoad", json!({}), &["repeat.start"]),
        card(
            "repeat",
            "loop",
            json!({"interval":10}),
            &["limit.input", "count.input"],
        ),
        card("count", "counter", json!({"n":3}), &["repeat.stop"]),
        card(
            "limit",
            "onlyNTimes",
            json!({"n":1}),
            &["reset.input", "out.trigger"],
        ),
        card("reset", "delay", json!({"timeout":15}), &["limit.zero"]),
        set("out", true),
    ]);
    let r = simulate(&g, &json!({"untilMs":200})).unwrap();
    assert_eq!(actions(&r), vec![(0, json!(true)), (20, json!(true))]);
    assert_eq!(r["pendingAfterWindow"], 0);
}

#[test]
fn loop_starts_immediately_and_stops_on_the_same_tick_as_a_confirmation() {
    // A delayed vacancy check starts the loop. A matching read emits
    // its command and cancels the next tick, including at the window end.
    let g = graph(vec![
        click("vacant", &["wait.input"]),
        card("wait", "delay", json!({"timeout":5000}), &["repeat.start"]),
        card("repeat", "loop", json!({"interval":5000}), &["read.input"]),
        card(
            "read",
            "deviceGet",
            json!({"did":"sensor","siid":2,"piid":1,"operator":"include","v1":[0],"dtype":"int"}),
            &["stop.input0", "off.trigger"],
        ),
        card("stop", "signalOr", json!({}), &["repeat.stop"]),
        set("off", false),
    ]);
    let scene = json!({
        "events":[{"node":"vacant","at":0}],
        "initial":{"properties":[{"did":"sensor","siid":2,"piid":1,"value":0}]},
        "untilMs":5000
    });
    let run = simulate(&g, &scene).unwrap();
    assert_eq!(actions(&run), vec![(5000, json!(false))]);
    assert_eq!(run["windowSufficient"], true);
    assert_eq!(run["complete"], true);
    assert_eq!(run["pendingAfterWindow"], 0);
}

#[test]
fn active_loop_ignores_duplicate_start_and_invalid_interval_never_fires() {
    let mut g = graph(vec![
        click("x", &["repeat.start"]),
        click("end", &["repeat.stop"]),
        card("repeat", "loop", json!({"interval":5000}), &["out.trigger"]),
        set("out", true),
    ]);
    let scene = json!({"events":[
        {"node":"x","at":10},{"node":"x","at":20},{"node":"end","at":10010},
        {"node":"x","at":11000},{"node":"end","at":12000}
    ],"untilMs":20000});
    let run = simulate(&g, &scene).unwrap();
    assert_eq!(
        actions(&run),
        vec![(10, json!(true)), (5010, json!(true)), (11000, json!(true))]
    );
    assert_eq!(run["windowSufficient"], true);
    g["nodes"][2]["props"]["interval"] = json!(0);
    let invalid = simulate(&g, &scene).unwrap();
    assert!(actions(&invalid).is_empty());
    assert_eq!(invalid["complete"], false);
}

#[test]
fn event_argument_filter_and_variable_action_parameters_are_preserved() {
    let mut c = click("button", &["speak.trigger"]);
    c["props"]["arguments"] = json!([{"piid":1,"operator":"include","v1":[2,4]}]);
    let g = graph(vec![
        c,
        card(
            "speak",
            "deviceOutput",
            json!({"did":"speaker","siid":5,"aiid":3,"ins":[{"piid":3,"id":"message","scope":"global","dtype":"string"}]}),
            &[],
        ),
        card(
            "buttonVar",
            "deviceInputSetVar",
            json!({"did":"other","siid":1,"eiid":2,"arguments":[{"piid":1,"scope":"global","id":"message"}]}),
            &[],
        ),
    ]);
    let send = |at, n| json!({"at":at,"did":"button","siid":2,"eiid":1,"arguments":[{"piid":1,"value":n}]});
    let s = json!({"events":[{"at":0,"did":"other","siid":1,"eiid":2,"arguments":[{"piid":1,"value":"hello"}]},send(5,1),send(6,4)]});
    let r = simulate(&g, &s).unwrap();
    assert_eq!(r["actionCount"], 1);
    assert_eq!(r["actions"][0]["at"], 6);
    assert_eq!(r["actions"][0]["ins"], json!([{"piid":3,"value":"hello"}]));
}

#[test]
fn flow_through_property_and_variable_branches_including_text_and_time() {
    let mut get = card(
        "get",
        "deviceGet",
        json!({"did":"temperature","siid":2,"piid":1,"operator":"between","v1":20,"v2":24}),
        &["read.input"],
    );
    get["outputs"]["output2"] = json!(["fallback.trigger"]);
    let mut check = card(
        "test",
        "varGet",
        json!({"scope":"Rtest","id":"result","operator":"=","v1":55}),
        &["make.input"],
    );
    check["outputs"]["output2"] = json!(["fallback.trigger"]);
    let g = graph(vec![
        click("probe", &["get.input"]),
        get,
        card(
            "read",
            "deviceGetSetVar",
            json!({"did":"temperature","siid":2,"piid":1,"scope":"global","id":"temp"}),
            &["calc.input"],
        ),
        card(
            "calc",
            "varSetNumber",
            json!({"id":"result","scope":"Rtest","elements":[
                {"type":"const","value":"min(100,2*"},{"type":"var","scope":"global","id":"temp"},{"type":"const","value":"+hours()+day()+date()+month())"}
            ]}),
            &["test.input"],
        ),
        check,
        card(
            "make",
            "varSetString",
            json!({"id":"s","scope":"global","elements":[{"type":"const","value":"Level "},{"type":"var","id":"result","scope":"Rtest"}]}),
            &["speak.trigger"],
        ),
        card(
            "speak",
            "deviceOutput",
            json!({"did":"speaker","siid":5,"aiid":3,"ins":[{"piid":3,"id":"s","scope":"global","dtype":"string"}]}),
            &[],
        ),
        set("fallback", false),
    ]);
    let mut s = json!({"date":"2024-01-01","start":"08:00:00","initial":{"properties":[{"did":"temperature","siid":2,"piid":1,"value":22}]},"events":[
        {"at":0,"node":"probe"},{"at":1,"did":"temperature","siid":2,"piid":1,"value":29},{"at":2,"node":"probe"}]});
    let r = simulate(&g, &s).unwrap();
    assert_eq!(r["complete"], true);
    assert_eq!(r["actions"][0]["ins"][0]["value"], "Level 55");
    assert_eq!(r["actions"][1]["value"], false);
    s["initial"] = json!({});
    let r = simulate(&g, &s).unwrap();
    assert_eq!(r["complete"], false);
    assert_eq!(r["actionCount"], 1);
}
#[test]
fn register_edges_logic_or_not_and_consecutive_events() {
    let g = graph(vec![
        click("first", &["gate.input1"]),
        click("second", &["gate.input2"]),
        card(
            "gate",
            "eventSequence",
            json!({"timeout":30}),
            &["reg.setTrue"],
        ),
        click("reset", &["reg.setFalse"]),
        card(
            "reg",
            "register",
            json!({}),
            &["signals.input0", "either.input0"],
        ),
        card("other", "register", json!({}), &["either.input1"]),
        card("either", "logicOr", json!({}), &["not.input"]),
        card("not", "logicNot", json!({}), &["off.trigger"]),
        card("signals", "signalOr", json!({}), &["on.trigger"]),
        set("on", true),
        set("off", false),
    ]);
    let s = json!({"events":[{"at":1,"node":"first"},{"at":32,"node":"second"},{"at":33,"node":"first"},
        {"at":34,"node":"second"},{"at":35,"node":"first"},{"at":36,"node":"second"},{"at":37,"node":"reset"}]});
    assert_eq!(
        actions(&simulate(&g, &s).unwrap()),
        vec![(34, json!(true)), (37, json!(false))]
    );
}

#[test]
fn mode_cursor_includes_empty_output_and_supports_dotted_ids() {
    let mut mode = card("mode", "modeSwitch", json!({}), &[]);
    mode["outputs"] =
        json!({"output0":["out.one.trigger"],"output1":[],"output2":["out.two.trigger"]});
    let g = graph(vec![
        click("x", &["mode.input"]),
        mode,
        set("out.one", true),
        set("out.two", false),
    ]);
    let s = json!({"events":[{"at":1,"node":"x"},{"at":2,"node":"x"},{"at":3,"node":"x"},{"at":4,"node":"x"}]});
    assert_eq!(
        actions(&simulate(&g, &s).unwrap()),
        vec![(1, json!(true)), (3, json!(false)), (4, json!(true))]
    );
    let mut bad = g;
    bad["nodes"]
        .as_array_mut()
        .unwrap()
        .push(set("out.one.trigger", false));
    assert!(simulate(&bad, &s).is_err());
}

#[test]
fn comparator_preserves_order_multiplicity_and_ignores_cosmetic_changes() {
    let g = graph(vec![
        click("x", &["a.trigger", "b.trigger"]),
        set("a", true),
        set("b", false),
    ]);
    let mut revised = graph(vec![
        click("x", &["b.trigger", "c.trigger"]),
        set("c", true),
        set("b", false),
    ]);
    let s = json!({"events":[{"at":0,"node":"x"}]});
    let r = compare(&g, &revised, &s).unwrap();
    assert_eq!(r["orderOnly"], true);
    revised["nodes"][0]["outputs"]["output"] = json!(["c.trigger", "b.trigger"]);
    assert_eq!(compare(&g, &revised, &s).unwrap()["equivalent"], true);
    revised["nodes"][0]["outputs"]["output"] = json!(["c.trigger", "b.trigger", "c.trigger"]);
    assert_eq!(
        compare(&g, &revised, &s).unwrap()["added"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn future_cards_unsupported_expressions_invalid_inputs_and_cycles_are_bounded() {
    let mut g = graph(vec![
        card("start", "onLoad", json!({}), &["exp.input"]),
        card(
            "exp",
            "varSetNumber",
            json!({"scope":"global","id":"bad","elements":[{"type":"const","value":"1/0"}]}),
            &["act.trigger"],
        ),
        set("act", true),
    ]);
    for expr in ["1/0", "rand()", "fake()", "exp(1)", "1 + ", "$", "()"] {
        g["nodes"][1]["props"]["elements"][0]["value"] = json!(expr);
        let r = simulate(&g, &json!({})).unwrap();
        assert_eq!(r["complete"], false);
        assert_eq!(r["actionCount"], 0);
    }
    g["nodes"][1]["type"] = json!("futureCard");
    let r = simulate(&g, &json!({})).unwrap();
    assert_eq!(r["warnings"][0]["code"], "unsupported_card");
    let cycle = graph(vec![
        card("x", "onLoad", json!({}), &["s.input0"]),
        card("s", "signalOr", json!({}), &["s.input1"]),
    ]);
    assert!(simulate(&cycle, &json!({})).is_err());
    let cycle = graph(vec![
        card("a", "logicNot", json!({}), &["b.input"]),
        card("b", "logicNot", json!({}), &["a.input"]),
    ]);
    assert!(simulate(&cycle, &json!({})).is_err());
    for s in [
        json!({"date":"2025-02-29"}),
        json!({"weekday":8}),
        json!({"start":"24:00:00"}),
        json!({"untilMs":-1}),
        json!({"events":[{"at":2,"node":"motion"},{"at":1,"node":"motion"}]}),
        json!({"events":[{"at":0,"node":"ghost"}]}),
        json!({"execute":true}),
    ] {
        assert!(simulate(&night(1), &s).is_err(), "{s}");
    }
}

#[test]
fn preload_and_stale_samples_are_explicit() {
    let g = graph(vec![
        card(
            "sense",
            "deviceInput",
            json!({"did":"sensor","siid":1,"piid":2,"operator":"=","v1":true,"preload":true}),
            &["on.trigger"],
        ),
        set("on", true),
    ]);
    let mut s = json!({"initial":{"properties":[{"did":"sensor","siid":1,"piid":2,"value":true}]}});
    assert_eq!(actions(&simulate(&g, &s).unwrap()), vec![(0, json!(true))]);
    s["onLoad"] = json!(false);
    assert_eq!(simulate(&g, &s).unwrap()["actionCount"], 0);
    s["events"] = json!([{"at":15,"did":"sensor","siid":1,"piid":2,"value":null}]);
    assert_eq!(simulate(&g, &s).unwrap()["complete"], false);
}

#[test]
fn native_fixture_graph_and_unknown_calendar() {
    let g: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/rules/cards.json")).unwrap();
    let scenario = json!({"initial":{"properties":[{"did":"lamp1","siid":2,"piid":1,"value":true}]},"calendar":{"2024-01-01":{"holiday":false}}});
    let r = simulate(&g, &scenario).unwrap();
    assert_eq!(r["complete"], true, "{}", r["warnings"]);
    assert_eq!(r["cards"], 26);
}

#[test]
fn budget_limits_and_window_end_do_not_invent_actions() {
    let mut s = json!({"events":[{"at":0,"node":"motion"}],"start":"23:58","untilMs":59999});
    let r = simulate(&night(60000), &s).unwrap();
    assert_eq!(r["pendingAfterWindow"], 1);
    assert_eq!(r["actionCount"], 0);
    let events = vec![json!({"at":0,"node":"motion"}); 4096];
    s["events"] = json!(events);
    let r = simulate(&night(60000), &s).unwrap();
    assert_eq!(r["timelineTruncated"], true);
    assert_eq!(r["pendingAfterWindow"], 1);
    s["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"at":0,"node":"motion"}));
    assert!(simulate(&night(60000), &s).is_err());
}
#[test]
fn reconnect_requires_fresh_samples_and_preserves_individual_outages() {
    let g = graph(vec![
        click("button", &["read.input"]),
        card(
            "read",
            "deviceGet",
            json!({"did":"sensor","siid":1,"piid":2,"operator":"=","v1":true}),
            &["on.trigger"],
        ),
        set("on", true),
    ]);
    let scenario = json!({"initial":{"properties":[{"did":"sensor","siid":1,"piid":2,"value":true}]},
    "events":[
        {"at":1,"node":"button"},
        {"at":2,"did":"lamp","online":false},
        {"at":3,"did":"*","online":false},
        {"at":4,"did":"sensor","siid":1,"piid":2,"value":true},
        {"at":5,"did":"*","online":true},
        {"at":6,"node":"button"},
        {"at":7,"did":"sensor","siid":1,"piid":2,"value":true},
        {"at":8,"node":"button"},
        {"at":9,"did":"lamp","online":true},
        {"at":10,"node":"button"}
    ]});
    let report = simulate(&g, &scenario).unwrap();
    assert_eq!(actions(&report), vec![(1, json!(true)), (10, json!(true))]);
    assert_eq!(report["warnings"][0]["code"], "missing_or_invalid_sample");
    assert_eq!(report["warnings"][1]["code"], "device_offline");
    assert!(
        simulate(
            &g,
            &json!({"events":[{"at":0,"online":false,"did":"lamp","piid":1}]})
        )
        .is_err()
    );
}

#[test]
fn malformed_events_fail_even_when_device_is_offline_or_rule_is_disabled() {
    for disabled in [false, true] {
        let mut graph = night(120000);
        graph["cfg"]["enable"] = json!(!disabled);
        for bad in [
            json!({"at":1,"did":"lamp","piid":1}),
            json!({"at":1,"did":"lamp","eiid":1,"siid":2,"arguments":"invalid"}),
            json!({"at":1,"did":"lamp","node":"missing"}),
        ] {
            let scenario = json!({"events":[{"at":0,"did":"lamp","online":false},bad]});
            assert!(simulate(&graph, &scenario).is_err());
        }
    }
}

#[test]
fn pending_timers_prevent_misleading_equivalence_or_assertion_success() {
    let s = json!({"start":"23:00","weekday":1,"untilMs":60000,"events":[{"node":"motion","at":0}],"expect":[{"action":{},"count":0}]});
    let report = compare(&night(120000), &night(300000), &s).unwrap();
    assert_eq!(report["windowSufficient"], false);
    assert_eq!(report["equivalent"], Value::Null);
    assert_eq!(report["after"]["assertions"]["passed"], Value::Null);
    assert_eq!(report["after"]["timers"][0]["remainingMs"], 240000);
    assert_eq!(report["before"]["timers"][0]["remainingMs"], 60000);
    assert_eq!(
        report["after"]["coverage"]["covered"][1],
        json!(["gate", "met"])
    );
}

#[test]
fn final_variable_change_is_not_action_equivalence() {
    let g = |amount: &str| {
        graph(vec![
            click("x", &["set.input"]),
            card(
                "set",
                "varSetNumber",
                json!({"scope":"global","id":"mode","elements":[{"type":"const","value":amount}]}),
                &[],
            ),
        ])
    };
    let r = compare(
        &g("12"),
        &g("15"),
        &json!({"events":[{"at":0,"node":"x"}],"expect":[{"variable":"global/mode","value":15}]}),
    )
    .unwrap();
    assert_eq!(r["intentsChanged"], false);
    assert_eq!(r["equivalent"], false);
    assert_eq!(r["variableChanges"][0]["variable"], "global/mode");
    assert_eq!(r["before"]["assertions"]["passed"], false);
    assert_eq!(r["after"]["assertions"]["passed"], true);
}
fn selected(id: &str, nodes: Vec<Value>) -> Value {
    let mut g = graph(nodes);
    g["id"] = json!(id);
    g["cfg"]["id"] = json!(id);
    g["cfg"]["userData"]["name"] = json!(format!("Rule {id}"));
    g
}

fn watch_lamp(id: &str, value: bool, links: &[&str]) -> Value {
    card(
        id,
        "deviceInput",
        json!({"did":"lamp","siid":2,"piid":1,"operator":"=","v1":value}),
        links,
    )
}

#[test]
fn joint_reports_only_property_changes_and_keeps_dotted_ids_local() {
    let a = selected(
        "a",
        vec![click("in.1", &["out.x.trigger"]), set("out.x", true)],
    );
    let b = selected(
        "b",
        vec![
            watch_lamp("in.1", true, &["wait.input"]),
            card("wait", "delay", json!({"timeout":100}), &["out.x.trigger"]),
            set("out.x", false),
        ],
    );
    let s = json!({"untilMs":200,"events":[{"at":1,"node":"in.1"},{"at":20,"node":"in.1"}]});
    let result = mijia_rules::simulation::joint(vec![a.clone(), b.clone()], s.clone()).unwrap();
    assert_eq!(result["complete"], true, "{result}");
    assert_eq!(result["execute"], false);
    assert_eq!(result["feedbackCount"], 2);
    assert_eq!(
        actions(&result),
        vec![(1, json!(true)), (20, json!(true)), (101, json!(false))]
    );
    assert_eq!(result["actions"][0]["ruleId"], "a");
    assert_eq!(result["actions"][2]["ruleName"], "Rule b");
    assert_eq!(result["actions"][2]["node"], "out.x");
    assert_eq!(result["rules"][1]["actionCount"], 1);
    assert_eq!(
        result,
        mijia_rules::simulation::joint(vec![a.clone(), b.clone()], s.clone()).unwrap()
    );
    let short = mijia_rules::simulation::joint(
        vec![a, b],
        json!({"untilMs":10,"events":[{"at":2,"node":"in.1"}]}),
    )
    .unwrap();
    assert_eq!(short["windowSufficient"], false);
    assert_eq!(short["timers"][0]["ruleId"], "b");
    assert_eq!(short["timers"][0]["dueMs"], 102);
}

#[test]
fn joint_shares_global_variables_and_isolates_scoped_values() {
    let first = selected(
        "Ra",
        vec![
            click("in", &["write.input"]),
            card(
                "write",
                "varSetNumber",
                json!({"scope":"global","id":"level","elements":[{"type":"const","value":"1"}]}),
                &[],
            ),
        ],
    );
    let reacts = |rule: &str, scope: &str| {
        selected(
            rule,
            vec![
                card(
                    "in",
                    "varChange",
                    json!({"scope":scope,"id":"level","operator":"=","v1":1}),
                    &["out.trigger"],
                ),
                set("out", true),
            ],
        )
    };
    let second = reacts("Rb", "global");
    let third = reacts("Rc", "Rc");
    let result = mijia_rules::simulation::joint(
        vec![first, second, third],
        json!({"events":[{"at":10,"node":"in"},{"at":20,"node":"in","ruleId":"Rc"}]}),
    )
    .unwrap();
    assert_eq!(result["complete"], true, "{result}");
    assert_eq!(actions(&result), vec![(10, json!(true)), (20, json!(true))]);
    assert_eq!(result["actions"][0]["ruleId"], "Rb");
    assert_eq!(result["actions"][1]["ruleId"], "Rc");
    assert_eq!(result["variables"]["global/level"], 1);
}

#[test]
fn joint_does_not_predict_action_effects_or_send_offline_commands() {
    let speaker = card(
        "s",
        "deviceOutput",
        json!({"did":"lamp","siid":2,"aiid":1,"ins":[]}),
        &[],
    );
    let a = selected(
        "a",
        vec![
            click("start", &["s.trigger", "on.trigger"]),
            speaker,
            set("on", true),
        ],
    );
    let b = selected(
        "b",
        vec![
            watch_lamp("changed", true, &["off.trigger"]),
            set("off", false),
        ],
    );
    let result = mijia_rules::simulation::joint(
        vec![a.clone(), b.clone()],
        json!({"events":[{"at":1,"did":"lamp","online":false},{"at":2,"node":"start"}]}),
    )
    .unwrap();
    assert_eq!(result["actionCount"], 0);
    assert_eq!(result["warnings"][0]["ruleId"], "a");
    assert_eq!(result["complete"], false);
    let mut a = a;
    a["nodes"][0]["outputs"]["output"] = json!(["s.trigger"]);
    let result =
        mijia_rules::simulation::joint(vec![a, b], json!({"events":[{"at":2,"node":"start"}]}))
            .unwrap();
    assert_eq!(result["actionCount"], 1);
    assert_eq!(result["feedbackCount"], 0);
}

#[test]
fn joint_stops_repeating_chains_and_skips_disabled_graphs() {
    let mut a = selected(
        "a",
        vec![
            watch_lamp("off", false, &["toggle.trigger"]),
            set("toggle", true),
        ],
    );
    let mut b = selected(
        "b",
        vec![
            watch_lamp("on", true, &["toggle.trigger"]),
            set("toggle", false),
        ],
    );
    let s = json!({"events":[{"at":1,"did":"lamp","siid":2,"piid":1,"value":false}]});
    let report = mijia_rules::simulation::joint(vec![a.clone(), b.clone()], s.clone()).unwrap();
    assert_eq!(report["complete"], false);
    assert_eq!(report["warnings"][0]["code"], "feedback_cycle");
    assert!(report["actionCount"].as_u64().unwrap() < 200);
    b["cfg"]["enable"] = json!(false);
    let report = mijia_rules::simulation::joint(vec![a.clone(), b.clone()], s.clone()).unwrap();
    assert_eq!(report["complete"], true);
    assert_eq!(report["actionCount"], 1);
    assert_eq!(report["rules"][1]["disabled"], true);
    a["cfg"]["enable"] = json!(false);
    let report = mijia_rules::simulation::joint(vec![a, b], s).unwrap();
    assert_eq!(report["disabled"], true);
    assert_eq!(report["actionCount"], 0);
}

#[test]
fn joint_rejects_cross_graph_wires_and_ambiguous_rule_references() {
    let bad = selected("a", vec![click("a", &["outside.trigger"])]);
    let other = selected("b", vec![set("outside", true)]);
    assert!(mijia_rules::simulation::joint(vec![bad, other.clone()], json!({})).is_err());
    assert!(mijia_rules::simulation::joint(vec![other.clone(), other.clone()], json!({})).is_err());
    let good = selected("a", vec![click("a", &[])]);
    assert!(
        mijia_rules::simulation::joint(
            vec![good, other],
            json!({"events":[{"at":0,"ruleId":"c","node":"a"}]})
        )
        .is_err()
    );
}

#[test]
fn joint_limits_a_variable_only_cycle_without_claiming_success() {
    let flip = |id: &str, from: u64, to: u64| {
        selected(
            id,
            vec![
                card(
                    "watch",
                    "varChange",
                    json!({"scope":"global","id":"occupied","operator":"=","v1":from}),
                    &["set.input"],
                ),
                card(
                    "set",
                    "varSetNumber",
                    json!({"scope":"global","id":"occupied","elements":[{"type":"const","value":to.to_string()}]}),
                    &[],
                ),
            ],
        )
    };
    let result = mijia_rules::simulation::joint(
        vec![flip("ra", 1, 0), flip("rb", 0, 1)],
        json!({"events":[{"at":5,"id":"occupied","scope":"global","value":1}]}),
    )
    .unwrap();
    assert_eq!(result["complete"], false);
    assert_eq!(result["warnings"][0]["code"], "feedback_cycle");
    assert_eq!(result["warnings"][0]["node"], "set");
    assert_eq!(result["warnings"][0]["ruleId"], "ra");
}

#[test]
fn joint_same_named_registers_do_not_share_state() {
    let rule = |id: &str| {
        let mut gate = card("gate", "condition", json!({}), &[]);
        gate["outputs"] = json!({"met":["yes.trigger"],"unmet":["no.trigger"]});
        selected(
            id,
            vec![
                click("button", &["gate.trigger"]),
                card("reg", "register", json!({}), &["gate.condition"]),
                gate,
                set("yes", true),
                set("no", false),
            ],
        )
    };
    let result = mijia_rules::simulation::joint(
        vec![rule("ra"), rule("rb")],
        json!({
            "initial":{"registers":{"reg":true}},
            "ruleRegisters":{"rb":{"reg":false}},
            "events":[{"at":0,"did":"button","siid":2,"eiid":1}]
        }),
    )
    .unwrap();
    assert_eq!(actions(&result), vec![(0, json!(true)), (0, json!(false))]);
    assert_eq!(result["actions"][0]["ruleId"], "ra");
    assert_eq!(result["actions"][1]["ruleId"], "rb");
}
