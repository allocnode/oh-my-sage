use super::*;

#[test]
fn mobile_sign_in_can_receive_identity_before_the_callback() {
    use super::super::{HeaderMap, HeaderValue, LoginCookies, SET_COOKIE, login_response};
    let info=login_response(br#"&&&START&&&{"code":0,"location":"https://sts.api.mijia.tech/mijia/sts","userId":42,"cUserId":"publicid"}"#).unwrap();
    let mut jar = LoginCookies::from_mobile("42", &info, &HeaderMap::new()).unwrap();
    jar.security = Zeroizing::new(vec![1]);
    assert!(!jar.complete());
    let mut headers = HeaderMap::new();
    headers.append(
        SET_COOKIE,
        HeaderValue::from_static("serviceToken=example; Secure"),
    );
    jar.collect("42", &headers).unwrap();
    assert!(jar.complete());
    assert!(LoginCookies::from_mobile("43", &info, &headers).is_err());
}

#[test]
fn summary_only_rows_are_classified_but_cannot_be_used_as_full_edits() {
    let summary = json!({"manual_scene_info_list":[{"scene_id":"90071992547409999","name":"Tap","enable":1}]});
    let records = merge("3", &summary, &json!({"scene_info_list":[]})).unwrap();
    let row = &records["90071992547409999"];
    assert!(view::manual(row));
    let home = Home {
        rooms: BTreeMap::new(),
        id: "3".into(),
        scope: "scope".into(),
        owner: 1,
    };
    assert_eq!(
        edit::prepare(
            &records,
            &json!({"name":"New"}),
            Some(row),
            "1",
            &home,
            false,
            &catalog::Catalog::default()
        ),
        Err(INVALID)
    );
    assert_eq!(
        revision(&json!({"a":1,"b":2})),
        revision(&json!({"b":2,"a":1}))
    );
}

#[test]
fn misdirected_readback_is_not_a_confirmation() {
    let mut wrong = original_row();
    wrong["scene_action"]["actions"][0]["payload_json"]["did"] = json!("other");
    assert!(!view::matches(&wrong, &original_row()));
}
use std::sync::Mutex as Lock;

fn original_row() -> Value {
    json!({"home_id":"3","scene_id":"11","name":"bedtime","enable":false,"x-future":{"k":3},
        "scene_trigger":{"triggers":[{"key":"timer.crontab","src":"timer","value_json":"0 30 21 * * * *"}]},
        "scene_condition":{"conditions":[{"name":"sensor","src":"device","extra_json":{"secret":"private"}}]},
        "scene_action":{"mode":1,"actions":[{
            "type":0,"name":"Light","payload_json":{"device_name":"Desk","command":"set_properties","did":"77",
            "value":[{"did":"77","piid":1,"siid":2,"value":true}]},"untouched":"old"}]},
        "scene_else_action":{"actions":[{"name":"other action"}]}})
}

struct Mock {
    rows: Lock<Records>,
    calls: Lock<Vec<Value>>,
    ambiguous: bool,
}
impl Default for Mock {
    fn default() -> Self {
        Self {
            rows: Lock::new(Records::from([("11".into(), original_row())])),
            calls: Lock::default(),
            ambiguous: false,
        }
    }
}
impl Api for Mock {
    async fn send(&self, name: &str, mut input: Value) -> CloudResult<Value> {
        let mut rows = self.rows.lock().unwrap();
        if name != HOMES {
            assert_eq!(input["owner_uid"], 232);
            assert_eq!(input["home_id"], "3");
        }
        Ok(match name {
            HOMES => {
                json!({"homelist":[{"id":3,"uid":"232","name":"Family","tokens":["private"]}]})
            }
            "GetSceneList" => json!({"data":{"scene_info_list":rows.values().collect::<Vec<_>>()}}),
            "GetSimpleSceneList" => {
                json!({"auto_scene_info_list":rows.values().map(|v|json!({"scene_id":v["scene_id"],"enable":v["enable"]})).collect::<Vec<_>>() })
            }
            _ => {
                self.calls.lock().unwrap().push(input.clone());
                if self.ambiguous {
                    return Err(NETWORK);
                }
                let key = input["scene_id"].as_str().unwrap().to_string();
                match name {
                    "Edit" => {
                        let id = if key == "0" { "80".into() } else { key };
                        input["scene_id"] = json!(id);
                        rows.insert(id.clone(), input);
                        json!({"data":{"scene_id":id}})
                    }
                    "SetSceneStatus" => {
                        assert_eq!(
                            input["status"],
                            u8::from(input["enable"].as_bool().unwrap())
                        );
                        rows.get_mut(&key).unwrap()["enable"] = input["enable"].clone();
                        json!(true)
                    }
                    "Delete" => {
                        rows.remove(&key);
                        json!(true)
                    }
                    _ => panic!("unknown method"),
                }
            }
        })
    }
}

async fn list(api: &Mock) -> Value {
    process(api, "4", "list", &json!({})).await.unwrap()
}
async fn target(api: &Mock) -> Value {
    let view = list(api).await;
    json!({"home":view["home"],"scope":view["scope"],"revision":view["scenes"][0]["revision"],"id":"11"})
}

#[tokio::test]
async fn scenes_roundtrip_without_losing_existing_device_and_else_data() {
    let api = Mock::default();
    let view = list(&api).await;
    assert!(!view.to_string().contains("private"));
    assert_eq!(view["scenes"][0]["triggers"][0]["time"], "21:30");
    assert_eq!(view["scenes"][0]["actions"][0]["value"], true);
    let mut edit = target(&api).await;
    edit["actions"] = json!([{"title":"At home","text":"check lights"},{"index":0,"value":false}]);
    edit["time"] = json!("22:05");
    edit["name"] = json!("Night");
    process(&api, "4", "update", &edit).await.unwrap();
    let model = api.rows.lock().unwrap()["11"].clone();
    assert_eq!(model["x-future"]["k"], 3);
    assert_eq!(model["scene_action"]["actions"][1]["untouched"], "old");
    assert_eq!(
        model["scene_else_action"],
        original_row()["scene_else_action"]
    );
    assert_eq!(model["scene_condition"], original_row()["scene_condition"]);
    let mut latest = target(&api).await;
    let detail = process(&api, "4", "detail", &latest).await.unwrap();
    assert_eq!(detail["scene"]["actions"][1]["value"], false);
    assert_eq!(detail["scene"]["triggers"][0]["time"], "22:05");
    latest["enabled"] = json!(true);
    process(&api, "4", "toggle", &latest).await.unwrap();
    assert_eq!(list(&api).await["scenes"][0]["enabled"], true);
    process(&api, "4", "delete", &target(&api).await)
        .await
        .unwrap();
    assert_eq!(list(&api).await["scenes"], json!([]));
    assert_eq!(api.calls.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn create_from_scratch_from_earlier_cards_and_copy() {
    for mode in ["daily", "manual", "reuse", "copy"] {
        let api = Mock::default();
        let target = target(&api).await;
        let mut request = json!({"name":"Wake up","home":"3","scope":target["scope"],
            "actions":[{"title":"Morning","text":"Open blinds"}]});
        match mode {
            "daily" => request["time"] = json!("08:00"),
            "reuse" => {
                request["triggerFrom"] = target.clone();
                request["actions"] = json!([{"from":"11","revision":target["revision"],"index":0}]);
            }
            "copy" => {
                request = target;
                request["name"] = json!("Copied");
            }
            _ => {}
        }
        let result = process(&api, "4", "create", &request).await.unwrap();
        assert_eq!(result["id"], "80");
        let after = list(&api).await;
        assert_eq!(after["scenes"][1]["manual"], mode == "manual");
        assert_eq!(after["scenes"][1]["enabled"], false);
        assert_eq!(api.calls.lock().unwrap()[0]["scene_id"], "0");
        assert_eq!(api.rows.lock().unwrap()["11"], original_row());
    }
}

#[tokio::test]
async fn stale_or_cross_account_edits_and_unknown_devices_never_post() {
    let api = Mock::default();
    let mut who = target(&api).await;
    assert_eq!(process(&api, "7", "delete", &who).await, Err(CONFLICT));
    who["name"] = json!("Morning");
    who["actions"] = json!([{"index":1000}]);
    assert_eq!(process(&api, "4", "update", &who).await, Err(INVALID));
    who["actions"] = json!([{"target":"11"}]);
    assert_eq!(process(&api, "4", "update", &who).await, Err(INVALID));
    api.rows.lock().unwrap().get_mut("11").unwrap()["x-future"] = json!(2);
    for op in ["update", "toggle", "delete", "create"] {
        assert_eq!(process(&api, "4", op, &who).await, Err(CONFLICT));
    }
    assert!(api.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn no_replay_of_ambiguous_mutations() {
    let api = Mock {
        ambiguous: true,
        ..Mock::default()
    };
    let input = target(&api).await;
    assert_eq!(process(&api, "4", "delete", &input).await, Err(UNCERTAIN));
    assert_eq!(api.calls.lock().unwrap().len(), 1);
}

#[test]
fn envelope_compression_mobile_hosts_and_wrapped_records() {
    use std::io::Write;
    let key = [7; 32];
    let data = br#"{"code":0,"result":{"scene_id":"42"}}"#;
    let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    zip.write_all(data).unwrap();
    let mut bytes = zip.finish().unwrap();
    super::super::transform(&key, &mut bytes).unwrap();
    use base64::Engine;
    let wire = base64::engine::general_purpose::STANDARD.encode(bytes);
    assert_eq!(
        decode_response::<Value>(&key, wire.as_bytes()).unwrap()["scene_id"],
        "42"
    );
    assert_eq!(
        decode_response::<Value>(&key, br#"{"code":-1000}"#),
        Err(REJECTED)
    );
    let url = "https://sts.api.mijia.tech/mijia/sts".parse().unwrap();
    assert!(super::super::check_redirect(url, true).is_ok());
    let mut row = original_row();
    row["scene_action"] = json!(row["scene_action"].to_string());
    let records = merge(
        "3",
        &json!({"auto_scene_info_list":[]}),
        &json!({"scene_info_list":[row]}),
    )
    .unwrap();
    assert_eq!(records["11"], original_row());
    assert!(
        merge(
            "4",
            &json!({}),
            &json!({"scene_info_list":[original_row()]})
        )
        .is_err()
    );
    assert!(merge("3", &json!({}), &json!({})).is_err());
}

#[derive(Default)]
struct WithCards {
    scenes: Mock,
    partial: bool,
    broken: bool,
}
impl Api for WithCards {
    async fn send(&self, name: &str, input: Value) -> CloudResult<Value> {
        match name {
            HOMES => Ok(json!({"homelist":[{"id":3,"uid":"232","name":"Family",
                "roomlist":[{"id":"10","dids":["77"],"name":"Study"},{"id":"20","dids":[],"name":"Hall"}]}]})),
            catalog::PRODUCTS => {
                assert_eq!(input["models"], json!(["demo.door.b", "demo.light.a"]));
                assert_eq!(input["keys"], json!(["model", "name", "icon_real"]));
                if self.broken {
                    return Err(NETWORK);
                }
                Ok(json!([
                    {"model":"demo.light.a","name":"Desk lamp","icon_real":"/product/lamp.png","extra":"private"},
                    {"model":"demo.other.f","icon_real":"not-in-home"}
                ]))
            }
            catalog::DEVICES => {
                assert_eq!(input["home_id"], 3);
                assert_eq!(input["home_owner"], 232);
                if input["start_did"] == "" {
                    Ok(json!({"has_more":true,"max_did":"77","device_info":[
                        {"name":"Desk","uid":421,"did":"77","model":"demo.light.a","token":"private","room_id":10},
                        {"name":"Other","did":"82","model":"demo.light.a","home_id":99}
                    ]}))
                } else {
                    assert_eq!(input["start_did"], "77");
                    Ok(json!({"device_info":[
                        {"name":"Desk","uid":421,"did":"79","model":"demo.light.a","room_id":20},
                        {"name":"Door","did":"80","model":"demo.door.b","room_name":"Hall"}
                    ]}))
                }
            }
            "GetSceneTCAConfigV3" => {
                assert_eq!(input["home_data_list"][0]["home_id"], "3");
                if self.broken {
                    return Err(NETWORK);
                }
                if !input["max_did"].is_null() {
                    if self.partial {
                        return Err(NETWORK);
                    }
                    return Ok(
                        json!({"TCA_list":{"model_TCA_list":[{"model":"demo.door.b","dids":[80],
                        "value":{"launch":[{"name":"Opens","src":"device","protocol_type":2,"sc_id":12,
                        "key":"event.demo.door.b.open","value_type":5}]}}]}}),
                    );
                }
                let on = json!({"type":0,"protocol_type":2,"name":"On","sa_id":1,
                    "payload":{"command":"set_properties","value":[{"siid":2,"piid":1,"value":true}]}});
                let range = json!({"type":0,"protocol_type":2,"name":"Brightness","sa_id":2,"white_dids":["77"],
                    "payload":{"command":"demo.light.a.set_properties","value":[{"siid":2,"piid":2,"value":50}],
                    "attr":{"params":{"min_val":1,"max_val":99,"interval":2,"degree":"percentage"}}}});
                Ok(
                    json!({"has_more":true,"max_did":"79","max_home_id":"3","TCA_list":{"model_TCA_list":[
                        {"model":"demo.light.a","dids":[{"did":"77"},"79"],
                        "value":{"action_list":[on,on,range,
                            {"type":0,"name":"Missing value","sa_id":99,"need_fill":1,"protocol_type":2,"payload":{"command":"set_properties"}}],
                        "launch":[
                            {"src":"device","sc_id":3,"name_when_v2":"Brighter","key":"prop.demo.light.a.bright",
                             "protocol_type":2,"value_type":3,"attr":{"attr_id":1,"params":{"min_val":1,"max_val":100,"interval":1,"opt_list":[{"id":2,"opt":">"},{"id":3,"opt":"<"}]}}},
                            {"src":"device","name":"On","protocol_type":2,"value_type":1,"value":true,"sc_id":5,"key":"prop.demo.light.a.on","only_condition":true}
                        ]}}
                    ]}}),
                )
            }
            _ => self.scenes.send(name, input).await,
        }
    }
}
async fn sample_catalog(api: &WithCards) -> (Value, Value) {
    let input = target(&api.scenes).await;
    let catalog = process(api, "4", "catalog", &input).await.unwrap();
    (input, catalog)
}

#[tokio::test]
async fn catalogue_pages_use_device_membership_rooms_and_the_selected_home() {
    let api = WithCards::default();
    let (mut request, reply) = sample_catalog(&api).await;
    assert_eq!(reply["partial"], false);
    let devices = reply["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 3);
    assert_eq!(devices[0]["room"], "Study");
    assert_eq!(devices[1]["room"], "Hall");
    assert_eq!(devices[0]["actions"].as_array().unwrap().len(), 2);
    assert_eq!(devices[0]["actions"][0]["field"], "p.2.1");
    assert_eq!(devices[0]["actions"][0]["setting"], true);
    assert_eq!(devices[0]["actions"][1]["range"]["max"], 99);
    assert_eq!(devices[0]["triggers"].as_array().unwrap().len(), 2);
    assert_eq!(devices[1]["actions"].as_array().unwrap().len(), 1);
    assert_eq!(devices[2]["triggers"][0]["name"], "Opens");
    assert!(!reply.to_string().contains("private"));
    assert!(!reply.to_string().contains("payload"));
    request["did"] = json!("79");
    let one = process(&api, "4", "catalog", &request).await.unwrap();
    assert_eq!(one["devices"], json!([devices[1]]));
    request["did"] = json!("82");
    assert_eq!(process(&api, "4", "catalog", &request).await, Err(MISSING));
    request["scope"] = json!("other");
    assert_eq!(process(&api, "4", "catalog", &request).await, Err(CONFLICT));
    assert!(api.scenes.calls.lock().unwrap().is_empty());
}
#[tokio::test]
async fn mobile_products_are_optional_and_deduplicated_by_home_model() {
    let mut api = WithCards::default();
    let (mut input, base) = sample_catalog(&api).await;
    assert!(base.get("products").is_none());
    input["includeProducts"] = json!(true);
    let mut list = process(&api, "4", "catalog", &input).await.unwrap();
    assert_eq!(
        list.as_object_mut().unwrap().remove("products"),
        Some(json!({"demo.light.a":{"name":"Desk lamp","icon":"/product/lamp.png"}}))
    );
    assert_eq!(list, base);
    api.broken = true;
    let offline = process(&api, "4", "catalog", &input).await.unwrap();
    assert_eq!(offline["products"], json!({}));
    assert_eq!(offline["devices"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn resolve_trigger_and_ordered_device_choices_without_client_wire_data() {
    let api = WithCards::default();
    let (input, reply) = sample_catalog(&api).await;
    let light = &reply["devices"][0];
    let request = json!({"home":"3","scope":input["scope"],"name":"Evening",
        "triggers":[{"card":reply["devices"][2]["triggers"][0]["id"],"did":"80"}],
        "actions":[{"did":"77","card":light["actions"][0]["id"],"payload":{"did":"fake"}},
         {"did":"77","card":light["actions"][1]["id"],"setting":51}]});
    let res = process(&api, "4", "create", &request).await.unwrap();
    assert_eq!(res["id"], "80");
    let rows = api.scenes.rows.lock().unwrap();
    let row = &rows["80"];
    let actions = &row["scene_action"]["actions"];
    assert_eq!(actions[0]["payload_json"]["did"], "77");
    assert_eq!(actions[0]["payload_json"]["value"][0]["did"], "77");
    assert_eq!(actions[1]["payload_json"]["value"][0]["value"], 51);
    assert_eq!(actions[1]["order"], 2);
    assert_eq!(
        row["scene_trigger"]["triggers"][0]["extra_json"]["did"],
        "80"
    );
    let mut wrong = row.clone();
    wrong["scene_trigger"]["triggers"][0]["extra_json"]["did"] = json!("79");
    assert!(!view::matches(&wrong, row));
    assert_eq!(view::scene("80", row)["actions"][1]["setting"], 51);
}

#[tokio::test]
async fn partial_catalogue_does_not_invent_device_commands_or_allow_invalid_values() {
    let api = WithCards {
        partial: true,
        ..Default::default()
    };
    let (mut input, reply) = sample_catalog(&api).await;
    assert_eq!(reply["partial"], true);
    assert!(
        reply["devices"][2]["triggers"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    input["name"] = json!("Changes");
    let id = &reply["devices"][0]["actions"][1]["id"];
    for value in [
        json!(0),
        json!(100),
        json!(2),
        json!(1.1),
        json!(true),
        json!("1"),
        Value::Null,
    ] {
        input["actions"] = json!([{"did":"77","card":id,"setting":value}]);
        assert_eq!(process(&api, "4", "update", &input).await, Err(INVALID));
    }
    input["actions"] = json!([{"did":"79","card":id,"setting":51}]);
    assert_eq!(process(&api, "4", "update", &input).await, Err(CONFLICT));
    input["actions"] = json!([{"did":"82","card":id,"setting":51}]);
    assert_eq!(process(&api, "4", "update", &input).await, Err(MISSING));
    assert!(api.scenes.calls.lock().unwrap().is_empty());
    let broken = WithCards {
        broken: true,
        ..Default::default()
    };
    let (_, reply) = sample_catalog(&broken).await;
    assert_eq!(reply["partial"], true);
    assert_eq!(reply["devices"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn changing_a_device_property_preserves_delay_and_original_group() {
    let api = WithCards::default();
    {
        let mut rows = api.scenes.rows.lock().unwrap();
        let a = &mut rows.get_mut("11").unwrap()["scene_action"]["actions"][0];
        a["group_id"] = json!(8);
        a["payload_json"]["delay_time"] = json!(12);
    }
    let (mut input, catalog) = sample_catalog(&api).await;
    let device = &catalog["devices"][0];
    input["name"] = json!("New brightness");
    input["actions"] =
        json!([{"index":0,"did":"77","card":device["actions"][1]["id"],"setting":45}]);
    input["triggers"] = json!([{"did":"77","card":device["triggers"][0]["id"],"setting":40}]);
    process(&api, "4", "update", &input).await.unwrap();
    let rows = api.scenes.rows.lock().unwrap();
    let row = &rows["11"];
    let step = &row["scene_action"]["actions"][0];
    assert_eq!(step["group_id"], 8);
    assert_eq!(step["payload_json"]["delay_time"], 12);
    let trigger = &row["scene_trigger"]["triggers"][0];
    assert_eq!(trigger["value_json"], json!({"min":40,"max":100}));
    assert_eq!(trigger["option_ids"], json!([{"kid":1,"vid":2}]));
    assert_eq!(
        view::scene("11", row)["triggers"][0]["bounds"],
        json!([40, 100])
    );
}
