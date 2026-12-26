//! Synthetic stdio peer for the offline comparison. Not linked into the server.
use mijia_mcp::{Handler, stdio, tools::Operations};
use mijia_service::{Error, ports::*};
use mijia_state::FileState;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

struct World {
    graphs: Vec<Value>,
    variables: Vec<Value>,
}

struct SimulatedHub(Mutex<World>);

impl HubReader for SimulatedHub {
    fn read(&self, method: ReadMethod, args: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            let world = self.0.lock().unwrap();
            match method {
                ReadMethod::GetDevList => Ok(json!({"devList":{}})),
                ReadMethod::GetGraphList => Ok(json!(
                    world.graphs.iter().map(|g| &g["cfg"]).collect::<Vec<_>>()
                )),
                ReadMethod::GetGraph => world
                    .graphs
                    .iter()
                    .find(|g| g["id"] == args["id"])
                    .map(|g| json!({"id":g["id"], "nodes":g["nodes"]}))
                    .ok_or(Error::Unavailable("fixture graph")),
                ReadMethod::GetVarScopeList => Ok(json!(
                    std::iter::once(json!("global"))
                        .chain(world.variables.iter().map(|v| v["scope"].clone()))
                        .collect::<Vec<_>>()
                )),
                ReadMethod::GetVarList => Ok(json!(
                    world
                        .variables
                        .iter()
                        .filter(|v| v["scope"] == args["scope"])
                        .collect::<Vec<_>>()
                )),
                _ => Err(Error::Invalid("unexpected fixture read")),
            }
        })
    }
}

impl Hub for SimulatedHub {
    fn identity(&self) -> Option<HubIdentity> {
        Some(HubIdentity([7; 32]))
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(&self, method: WriteMethod, args: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            let mut world = self.0.lock().unwrap();
            match method {
                WriteMethod::SaveGraph => {
                    world.graphs.retain(|g| g["id"] != args["id"]);
                    world.graphs.push(args);
                }
                WriteMethod::DeleteGraph => world.graphs.retain(|g| g["id"] != args["id"]),
                WriteMethod::CreateVariable => world.variables.push(args),
                WriteMethod::DeleteVariable => world.variables.retain(|v| {
                    v["scope"] != args["scope"] || (args["all"] != true && v["id"] != args["id"])
                }),
                _ => return Err(Error::Invalid("unexpected fixture write")),
            }
            Ok(Value::Null)
        })
    }
}

struct Local {
    peer: Arc<SimulatedHub>,
    writer: tokio::sync::Mutex<()>,
}
impl Connections for Local {
    fn writer(&self) -> &tokio::sync::Mutex<()> {
        &self.writer
    }
    fn active(&self) -> Option<Lease> {
        Some(Lease {
            generation: 1,
            hub: self.peer.clone(),
        })
    }
    fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
        Box::pin(async { Err(Error::Invalid("offline")) })
    }
    fn disconnect(&self) -> Operation<'_, ()> {
        Box::pin(async { Err(Error::Invalid("offline")) })
    }
}
impl Models for Local {
    fn definition(&self, _: String) -> Operation<'_, Arc<Value>> {
        Box::pin(async { Err(Error::Invalid("offline")) })
    }
}

// Measure the real state adapter without substituting memory for durable writes.
struct Measured {
    files: FileState,
    updates: Mutex<Vec<Duration>>,
}

impl State for Measured {
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        self.files.claim_writer()
    }
    fn read(&self, document: Document) -> Operation<'_, Value> {
        self.files.read(document)
    }
    fn update(&self, document: Document, edit: Update) -> Operation<'_, Value> {
        Box::pin(async move {
            let start = std::time::Instant::now();
            let result = self.files.update(document, edit).await;
            self.updates.lock().unwrap().push(start.elapsed());
            result
        })
    }
    fn claim(&self, draft: uuid::Uuid) -> Operation<'_, Box<dyn Owner>> {
        self.files.claim(draft)
    }
}

#[tokio::main]
async fn main() {
    let file = std::env::args_os().nth(1).expect("synthetic graphs");
    let graphs: Vec<Value> = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    let peer = Arc::new(SimulatedHub(Mutex::new(World {
        graphs,
        variables: vec![],
    })));
    let local = Arc::new(Local {
        peer: peer.clone(),
        writer: Default::default(),
    });
    let tmp = tempfile::tempdir().unwrap();
    let state = Arc::new(Measured {
        files: FileState::new(tmp.path().join("private")),
        updates: Mutex::new(vec![]),
    });
    let ops = Operations::new(
        local.clone(),
        local,
        state.clone(),
        Arc::new(WallClock),
        Arc::new(RandomIds),
        None,
    );
    let handler = Handler::with_operations(Arc::new(ops)).unwrap();
    stdio::serve(handler, tokio::io::stdin(), tokio::io::stdout())
        .await
        .unwrap();
    let world = peer.0.lock().unwrap();
    assert_eq!(world.graphs.len(), 39);
    assert!(world.variables.is_empty());
    let updates = state.updates.lock().unwrap();
    let elapsed: Duration = updates.iter().sum();
    eprintln!(
        "state_updates={} state_update_ms={:.3}",
        updates.len(),
        elapsed.as_secs_f64() * 1000.
    );
}
