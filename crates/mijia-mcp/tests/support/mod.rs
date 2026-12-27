use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mijia_mcp::{Handler, tools::Operations};
use mijia_service::{Error, ports::*};
use serde_json::{Value, json};
use uuid::Uuid;

pub struct Fake {
    connected: AtomicBool,
    writer: tokio::sync::Mutex<()>,
    storage: Mutex<[Option<Value>; 4]>,
    peer: Arc<Peer>,
}

struct Data {
    devices: Value,
    graphs: Vec<Value>,
    variables: Vec<Value>,
    writes: Vec<WriteMethod>,
}

struct Peer {
    writable: bool,
    data: Mutex<Data>,
}

impl Fake {
    #[allow(dead_code)]
    pub fn replace_devices(&self, devices: Value) {
        self.peer.data.lock().unwrap().devices = devices;
    }

    #[allow(dead_code)]
    pub fn bridge_slot(&self, id: &str, value: u64) {
        let mut data = self.peer.data.lock().unwrap();
        data.variables.retain(|v| v["id"] != id);
        data.variables
            .push(json!({"scope":"Rdemo","id":id,"type":"number","value":value}));
    }
    pub fn writes(&self) -> Vec<WriteMethod> {
        self.peer.data.lock().unwrap().writes.clone()
    }
}

impl HubReader for Peer {
    fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            let data = self.data.lock().unwrap();
            match method {
                ReadMethod::GetGraphList => Ok(json!(
                    data.graphs
                        .iter()
                        .map(|graph| &graph["cfg"])
                        .collect::<Vec<_>>()
                )),
                ReadMethod::GetGraph => data
                    .graphs
                    .iter()
                    .find(|g| g["id"] == params["id"])
                    .map(|g| json!({"id":g["id"],"nodes":g["nodes"]}))
                    .ok_or(Error::Unavailable("rule")),
                ReadMethod::GetDevList => Ok(data.devices.clone()),
                ReadMethod::GetVarScopeList
                    if data.variables.iter().any(|v| v["scope"] == "Rdemo") =>
                {
                    Ok(json!(["global", "Rdemo"]))
                }
                ReadMethod::GetVarScopeList => Ok(json!(["global"])),
                ReadMethod::GetVarList => Ok(json!(
                    data.variables
                        .iter()
                        .filter(|v| v["scope"] == params["scope"])
                        .collect::<Vec<_>>()
                )),
                ReadMethod::GetVarValue | ReadMethod::GetVarConfig => data
                    .variables
                    .iter()
                    .find(|v| v["scope"] == params["scope"] && v["id"] == params["id"])
                    .cloned()
                    .ok_or(Error::Unavailable("variable")),
                ReadMethod::GetLog => Ok(json!("3|1|i|demo|a|1")),
                ReadMethod::GetApiList => Ok(json!([])),
                _ => Err(Error::Invalid("unexpected fake read")),
            }
        })
    }
}
impl Hub for Peer {
    fn identity(&self) -> Option<HubIdentity> {
        self.writable.then_some(HubIdentity([7; 32]))
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(&self, method: WriteMethod, body: Value, _: Duration) -> Operation<'_, Value> {
        assert!(self.writable, "read-only peer");
        Box::pin(async move {
            let mut data = self.data.lock().unwrap();
            data.writes.push(method);
            match method {
                WriteMethod::SaveGraph => {
                    data.graphs.retain(|graph| graph["id"] != body["id"]);
                    data.graphs.push(body);
                }
                WriteMethod::ChangeGraphConfig => {
                    let saved = data
                        .graphs
                        .iter_mut()
                        .find(|g| g["id"] == body["id"])
                        .unwrap();
                    for key in ["enable", "userData"] {
                        saved["cfg"][key] = body[key].clone();
                    }
                }
                WriteMethod::DeleteGraph => data.graphs.retain(|g| g["id"] != body["id"]),
                WriteMethod::CreateVariable => data.variables.push(body),
                WriteMethod::SetVariable => {
                    let saved = data
                        .variables
                        .iter_mut()
                        .find(|v| v["id"] == body["id"] && v["scope"] == body["scope"])
                        .unwrap();
                    saved["value"] = body["value"].clone();
                }
                WriteMethod::DeleteVariable => data
                    .variables
                    .retain(|v| v["id"] != body["id"] || v["scope"] != body["scope"]),
            }
            Ok(Value::Null)
        })
    }
}

impl Connections for Fake {
    fn writer(&self) -> &tokio::sync::Mutex<()> {
        &self.writer
    }
    fn active(&self) -> Option<Lease> {
        self.connected.load(Ordering::SeqCst).then(|| Lease {
            generation: 1,
            hub: self.peer.clone(),
        })
    }
    fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
        Box::pin(async {
            self.connected.store(true, Ordering::SeqCst);
            Ok(())
        })
    }
    fn disconnect(&self) -> Operation<'_, ()> {
        Box::pin(async {
            self.connected.store(false, Ordering::SeqCst);
            Ok(())
        })
    }
}

struct Claim;
impl Owner for Claim {}
impl State for Fake {
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        Box::pin(async { Ok(Box::new(Claim) as Box<dyn Owner>) })
    }
    fn read(&self, doc: Document) -> Operation<'_, Value> {
        Box::pin(async move {
            Ok(self.storage.lock().unwrap()[doc as usize]
                .clone()
                .unwrap_or_else(|| json!({})))
        })
    }
    fn update(&self, doc: Document, edit: Update) -> Operation<'_, Value> {
        Box::pin(async move {
            let mut data = self.storage.lock().unwrap();
            let mut value = data[doc as usize].clone().unwrap_or_else(|| json!({}));
            let reply = edit(&mut value)?;
            data[doc as usize] = Some(value);
            Ok(reply)
        })
    }
    fn claim(&self, _: Uuid) -> Operation<'_, Box<dyn Owner>> {
        Box::pin(async { Ok(Box::new(Claim) as Box<dyn Owner>) })
    }
}

impl Models for Fake {
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        assert_eq!(urn, "urn:test:light");
        Box::pin(async {
            Ok(Arc::new(
                json!({"services":[{"iid":2,"description":"Light","properties":[{"iid":1,"format":"bool","description":"Power","access":["read","write","notify"]}]}]}),
            ))
        })
    }
}

pub fn isolated(writable: bool) -> (Arc<Operations>, Arc<Fake>) {
    fixture(writable, false)
}

fn fixture(writable: bool, empty_graph: bool) -> (Arc<Operations>, Arc<Fake>) {
    let corpus: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/hub/scenarios.json"
    ))
    .unwrap();
    let mut graph = corpus["graphs"]["demo"].clone();
    if empty_graph {
        graph["nodes"] = json!([]);
    }
    let data = Data {
        devices: json!({"devList":{"lamp":{"name":"Light","online":false,"urn":"urn:test:light"}}}),
        graphs: vec![graph],
        variables: vec![json!({"scope":"global","id":"test","type":"number","value":5})],
        writes: vec![],
    };
    let peer = Arc::new(Peer {
        writable,
        data: Mutex::new(data),
    });
    let fake = Arc::new(Fake {
        connected: AtomicBool::new(false),
        writer: tokio::sync::Mutex::new(()),
        storage: Mutex::default(),
        peer,
    });
    let ops = Operations::new(
        fake.clone(),
        fake.clone(),
        fake.clone(),
        Arc::new(WallClock),
        Arc::new(RandomIds),
        Some("http://hub.invalid".into()),
    );
    (Arc::new(ops), fake)
}

pub fn operations() -> Arc<Operations> {
    let (ops, peer) = isolated(false);
    assert!(peer.writes().is_empty());
    ops
}

pub fn handler() -> Handler {
    Handler::with_operations(operations()).unwrap()
}

#[allow(dead_code)] // Only the compatibility test uses the empty graph.
pub fn empty_graph_handler() -> Handler {
    Handler::with_operations(fixture(false, true).0).unwrap()
}
