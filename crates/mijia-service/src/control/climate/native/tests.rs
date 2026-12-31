use super::*;
use crate::{control::Command, ports::Operation};
use std::sync::Mutex;

struct Mock {
    roster: VrfRoster,
    values: Mutex<Vec<Value>>,
    trap: &'static str,
    sent: Mutex<Vec<Value>>,
    reads: Mutex<Vec<Value>>,
}

impl Mock {
    fn new(trap: &'static str) -> Self {
        Self {
            roster: VrfRoster {
                parent: "444".into(),
                units: vec![
                    VrfUnit {
                        did: "proxy.444.1".into(),
                        name: "One空调".into(),
                        room: "A".into(),
                    },
                    VrfUnit {
                        did: "proxy.444.2".into(),
                        name: "Two空调".into(),
                        room: "B".into(),
                    },
                ],
            },
            values: Mutex::new(vec![
                json!({"2/1":true, "2/2":0, "2/3":0,"2/4":24.0,"3/2":0,"4/2":29}),
                json!({"2/1":false, "2/2":1, "2/3":0,"2/4":26,"3/2":3,"4/2":27}),
            ]),
            trap,
            sent: Mutex::new(vec![]),
            reads: Mutex::new(vec![]),
        }
    }

    async fn call(&self, args: Value) -> Result<Value> {
        native(self, &args).await
    }
}

impl Reader for Mock {
    fn identity(&self) -> HubIdentity {
        HubIdentity([1; 32])
    }
    fn native_vrf(&self) -> Option<VrfRoster> {
        (self.trap != "unpaired").then(|| self.roster.clone())
    }
    fn fetch(&self, req: Value) -> Operation<'_, Value> {
        assert_eq!(req["op"], "vrf_read");
        self.reads.lock().unwrap().push(req.clone());
        Box::pin(async move {
            let mut rows = vec![];
            for (u, v) in self
                .roster
                .units
                .iter()
                .zip(self.values.lock().unwrap().iter())
            {
                if req.get("did").is_some_and(|d| d != &u.did) {
                    continue;
                }
                let mut row = json!({"did":u.did,"name":u.name,"roomName":u.room,
                    "model":"090615.aircondition.ktf","online":true,"values":v});
                match self.trap {
                    "changed_room" => row["roomName"] = json!("C"),
                    "changed_id" => row["did"] = json!("proxy.444.3"),
                    "missing" if u.room == "B" => continue,
                    "offline" if u.room == "B" => row["online"] = json!(false),
                    _ => {}
                }
                rows.push(row);
            }
            Ok(json!({"parent":"444","devices":rows, "route":"vrf_lan",
                "transport":if self.trap=="legacy" {"ha_adapter"}else{"native_miio"}}))
        })
    }
    fn allows(&self, addr: &Address) -> bool {
        !matches!(addr,Address::Property{siid:3,..} if self.trap=="deny_fan")
    }
    fn control_vrf(&self, cmd: Command, before: Value) -> Operation<'_, Value> {
        Box::pin(async move {
            let command = cmd.wire();
            let idx = self
                .roster
                .units
                .iter()
                .position(|u| command["did"] == u.did)
                .unwrap();
            let key = format!("{}/{}", command["siid"], command["piid"]);
            let mut values = self.values.lock().unwrap();
            let actual = &values[idx][&key];
            assert!(actual == &before || actual.is_number() && actual.as_f64() == before.as_f64());
            self.sent.lock().unwrap().push(command.clone());
            values[idx][key] = command["value"].clone();
            if self.trap == "lost" {
                return Err(Error::Timeout("fixture"));
            }
            if self.trap == "changed_cycle" {
                values[1]["2/2"] = json!(1);
            }
            if self.trap == "manual" {
                values[idx]["3/2"] = json!(2);
            }
            if self.trap == "reset" && command["siid"] == 3 {
                values[idx]["2/4"] = json!(22);
            }
            Ok(json!({"status":"accepted","transport":"native_miio"}))
        })
    }
}

#[tokio::test]
async fn unknown_sibling_mode_cannot_be_reported_as_clear() {
    let report = Mock::new("offline").call(json!({})).await.unwrap();
    assert_eq!(report["complete"], false);
    assert_eq!(report.get("observedModeConflict"), Some(&Value::Null));
}

#[tokio::test]
async fn a_later_start_rechecks_the_shared_outdoor_unit_before_dispatch() {
    let peer = Mock::new("changed_cycle");
    peer.values.lock().unwrap()[1]["2/2"] = json!(0);
    let output = peer
        .call(json!({"steps":[
        {"device":"One","property":"temperature","value":25},
        {"device":"Two","property":"power","value":true}
    ],"execute":true}))
        .await
        .unwrap();
    assert_eq!(output["complete"], false);
    assert_eq!(output["changes"][1]["reason"], "heating_cooling_conflict");
    assert_eq!(output["observedModeConflict"], false);
    assert_eq!(peer.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn later_command_resetting_a_verified_property_stops_the_plan() {
    let peer = Mock::new("reset");
    let output = peer
        .call(json!({"steps":[
        {"device":"One","property":"temperature","value":25},
        {"device":"One","property":"fan","value":1},
        {"device":"One","property":"power","value":false}
    ],"execute":true}))
        .await
        .unwrap();
    assert_eq!(output["complete"], false);
    assert_eq!(output["changes"][0]["status"], "mismatch");
    assert_eq!(output["changes"][0]["finalActual"], 22);
    assert_eq!(output["changes"][2]["status"], "skipped");
    assert_eq!(peer.sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn exact_native_target_without_geek_or_sibling_queries() {
    let peer = Mock::new("offline");
    let read = peer.call(json!({"device":"One"})).await.unwrap();
    assert_eq!(read["complete"], true);
    assert_eq!(read["count"], 1);
    assert_eq!(read["devices"][0]["deviceKey"].as_str().unwrap().len(), 32);
    assert_eq!(
        peer.reads.lock().unwrap()[0],
        json!({"op":"vrf_read","did":"proxy.444.1"})
    );
    let result = peer
        .call(json!({"device":"One空调","property":"temperature","value":25,"execute":true}))
        .await
        .unwrap();
    assert_eq!(result["change"]["status"], "verified");
    assert_eq!(
        result["change"]["deviceKey"],
        read["devices"][0]["deviceKey"]
    );
    assert!(
        peer.reads
            .lock()
            .unwrap()
            .iter()
            .all(|v| v["did"] == "proxy.444.1")
    );
}

#[tokio::test]
async fn mismatched_bindings_never_dispatch() {
    for trap in [
        "legacy",
        "changed_room",
        "changed_id",
        "missing",
        "unpaired",
    ] {
        let peer = Mock::new(trap);
        assert!(
            peer.call(json!({"device":"Two","property":"mode","value":0,"execute":true}))
                .await
                .is_err()
        );
        assert!(peer.sent.lock().unwrap().is_empty());
    }
    let mut peer = Mock::new("");
    peer.roster.units[1].name = "One".into();
    assert!(peer.call(json!({"device":"One"})).await.is_err());
    assert!(peer.reads.lock().unwrap().is_empty());
}

fn plan() -> Value {
    json!({"steps":[
        {"device":"One","property":"temperature","value":25},
        {"device":"Two","property":"fan","value":3},
        {"device":"Two","property":"mode","value":0},
        {"device":"Two","property":"power","value":true}
    ]})
}

#[tokio::test]
async fn full_plan_validation_happens_before_network() {
    let peer = Mock::new("");
    for bad in [
        json!({"device":"Two","property":"fan","value":1}),
        json!({"device":"One空调","property":"temperature","value":26}),
        json!({"device":"One","property":"temperature","value":26,"deviceKey":"bad"}),
        json!({"device":"One","property":"temperature","value":26,"before":false}),
        json!({"device":"Two","property":"mode","value":4}),
        json!({"device":"Two","property":"fan","value":1,"did":"fake"}),
        json!({"device":"Two","property":"power","value":1}),
        json!({"device":"Two","property":"temperature","value":25.01}),
        json!({"device":"Two","property":"fault","value":0}),
        json!({"device":"unknown","property":"power","value":true}),
    ] {
        let mut p = plan();
        p["steps"].as_array_mut().unwrap().push(bad);
        assert!(peer.call(p).await.is_err());
    }
    for bad in [
        json!({"steps":[]}),
        json!({"steps":[{}]}),
        json!({"steps":true}),
        json!({"execute":true}),
        json!({"steps":plan()["steps"],"device":"Two"}),
        json!({"execute":1}),
        json!({"steps":plan()["steps"],"foo":false}),
    ] {
        assert!(peer.call(bad).await.is_err());
    }
    assert!(peer.reads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn preview_and_ordered_execution_with_unchanged_and_saved_targets() {
    let peer = Mock::new("");
    let mut request = plan();
    let preview = peer.call(request.clone()).await.unwrap();
    assert_eq!(preview["complete"], true);
    assert_eq!(preview["modeConflict"], false);
    assert_eq!(preview["changes"][1]["unchanged"], true);
    assert!(peer.sent.lock().unwrap().is_empty());
    for (step, record) in request["steps"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(preview["changes"].as_array().unwrap())
    {
        step["deviceKey"] = record["deviceKey"].clone();
        step["before"] = record["before"].clone();
    }
    request["execute"] = json!(true);
    let output = peer.call(request).await.unwrap();
    assert_eq!(output["complete"], true);
    for (i, status) in ["verified", "unchanged", "verified", "verified"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(output["changes"][i]["status"], status);
    }
    assert_eq!(output["devices"][1]["power"], true);
    assert_eq!(output["devices"][1]["mode"], 0);
    assert_eq!(peer.sent.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn no_partial_execution_after_preflight_failure() {
    for (trap, reason) in [("deny_fan", "not_authorized"), ("", "property_changed")] {
        let peer = Mock::new(trap);
        let mut request = plan();
        request["steps"][1]["before"] = json!(2);
        request["execute"] = json!(true);
        let output = peer.call(request).await.unwrap();
        assert_eq!(output["complete"], false);
        assert_eq!(output["changes"][0]["status"], "skipped");
        assert_eq!(output["changes"][1]["reason"], reason);
        assert!(peer.sent.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn shutting_down_allowed_but_heating_cooling_conflict_prevents_start() {
    let peer = Mock::new("");
    let output = peer
        .call(json!({"device":"Two","property":"power","value":true,"execute":true}))
        .await
        .unwrap();
    assert_eq!(output["modeConflict"], true);
    assert_eq!(output["change"]["reason"], "heating_cooling_conflict");
    assert!(peer.sent.lock().unwrap().is_empty());
    let preview = peer
        .call(json!({"steps":[
            {"device":"One","property":"power","value":false},
            {"device":"Two","property":"power","value":true}
        ]}))
        .await
        .unwrap();
    assert_eq!(preview["modeConflict"], false);
    assert_eq!(preview["complete"], true);
}

#[tokio::test]
async fn stop_without_replay_on_lost_receipt_or_manual_change() {
    for trap in ["lost", "manual"] {
        let peer = Mock::new(trap);
        let output = peer
            .call(json!({"steps":[
            {"device":"One","property":"temperature","value":27},
            {"device":"One","property":"fan","value":1},
            {"device":"One","property":"power","value":false}
        ],"execute":true}))
            .await
            .unwrap();
        assert_eq!(output["complete"], false);
        if trap == "lost" {
            assert_eq!(output["changes"][0]["status"], "uncertain");
            assert_eq!(output["changes"][0]["actual"], 27);
        } else {
            assert_eq!(output["changes"][1]["reason"], "property_changed");
        }
        assert_eq!(output["changes"][2]["status"], "skipped");
        assert_eq!(peer.sent.lock().unwrap().len(), 1);
    }
}
