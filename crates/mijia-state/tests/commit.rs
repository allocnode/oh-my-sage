//! Coordinates fake hub writes with the real local state adapter. The peer
//! knows no endpoint or credentials and cannot perform any network access.
use mijia_rules::{
    GraphId,
    model::Graph,
    revision::{Base, RevisionError},
    text::Context,
};
use mijia_service::{
    Error,
    commit::{Coordinator, Resource},
    drafts::Drafts,
    inventory::{Inventory, READ_TIMEOUT},
    plan::{Declaration, Edit, Intent, Patch, VariableEdit},
    ports::*,
};
use mijia_state::FileState;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::tempdir;
use tokio::sync::Barrier;
use uuid::Uuid;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Reply {
    Normal,
    LostAfter,
    LostBefore,
    Reject,
    DisconnectAfter,
}

#[derive(Default)]
struct Data {
    refuse_before_send: bool,
    reject_read_after_write: bool,
    graph: Option<Value>,
    saved_graphs: Vec<Value>,
    vars: Vec<Value>,
    writes: Vec<WriteMethod>,
    fault: Option<(usize, Reply)>,
    reject: Option<usize>,
    replace_variable_on_rejection: bool,
    no_identity: bool,
    unavailable: bool,
}

#[derive(Default)]
struct Fake {
    data: Mutex<Data>,
    pause_first_write: Mutex<Option<Arc<Barrier>>>,
    number: AtomicU64,
    elapsed: AtomicU64,
}

impl Clock for Fake {
    fn millis(&self) -> u64 {
        10 + self.elapsed.load(Ordering::SeqCst)
    }
}
impl IdSource for Fake {
    fn draft_id(&self) -> Uuid {
        Uuid::new_v4()
    }
    fn graph_id(&self) -> GraphId {
        "1000000000001".parse().unwrap()
    }
}
impl Models for Fake {
    fn definition(&self, urn: String) -> Operation<'_, Arc<Value>> {
        assert_eq!(urn, "urn:test:lamp");
        Box::pin(async {
            tokio::time::sleep(READ_TIMEOUT * 2).await;
            Err(Error::Unavailable("synthetic model provider"))
        })
    }
}
impl HubReader for Fake {
    fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            let mut data = self.data.lock().unwrap();
            if data.reject_read_after_write && !data.writes.is_empty() {
                data.reject_read_after_write = false;
                return Err(Error::Rejected("synthetic read refusal"));
            }
            if data.unavailable {
                return Err(Error::Disconnected);
            }
            match method {
                ReadMethod::GetDevList => Ok(json!({
                    "devList":{"lamp1":{"name":"Lamp","urn":"urn:test:lamp"}}
                })),
                ReadMethod::GetGraphList => Ok(json!(
                    data.graph.iter().map(|g| &g["cfg"]).collect::<Vec<_>>()
                )),
                ReadMethod::GetGraph => data
                    .graph
                    .as_ref()
                    .filter(|g| g["id"] == params["id"])
                    .map(|g| json!({"id":g["id"],"nodes":g["nodes"]}))
                    .ok_or(Error::Unavailable("missing graph")),
                ReadMethod::GetVarScopeList => Ok(json!(
                    std::iter::once(json!("global"))
                        .chain(data.vars.iter().map(|v| v["scope"].clone()))
                        .collect::<Vec<_>>()
                )),
                ReadMethod::GetVarList => Ok(json!(
                    data.vars
                        .iter()
                        .filter(|v| v["scope"] == params["scope"])
                        .collect::<Vec<_>>()
                )),
                ReadMethod::GetVarValue => data
                    .vars
                    .iter()
                    .find(|v| v["scope"] == params["scope"] && v["id"] == params["id"])
                    .cloned()
                    .ok_or(Error::Unavailable("variable")),
                _ => Err(Error::Invalid("unexpected read")),
            }
        })
    }
}
impl Hub for Fake {
    fn identity(&self) -> Option<HubIdentity> {
        (!self.data.lock().unwrap().no_identity)
            .then(|| HubIdentity([self.number.load(Ordering::Relaxed) as u8; 32]))
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn close(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn write(&self, method: WriteMethod, body: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            let pause = self.pause_first_write.lock().unwrap().take();
            if let Some(gate) = pause {
                gate.wait().await;
                gate.wait().await;
            }
            let mut data = self.data.lock().unwrap();
            if data.refuse_before_send {
                return Err(Error::NotSent("synthetic queue closed"));
            }
            data.writes.push(method);
            let fault = data
                .fault
                .filter(|(step, _)| *step == data.writes.len())
                .map_or(Reply::Normal, |(_, f)| f);
            if fault == Reply::Reject || data.reject == Some(data.writes.len()) {
                if data.replace_variable_on_rejection {
                    data.vars.last_mut().unwrap()["userData"]["name"] = json!("changed elsewhere");
                }
                return Err(Error::Rejected("synthetic rejection"));
            }
            if fault == Reply::LostBefore {
                return Err(Error::Timeout("synthetic timeout"));
            }
            match method {
                WriteMethod::SaveGraph => {
                    data.saved_graphs.push(body.clone());
                    data.graph = Some(body);
                }
                WriteMethod::ChangeGraphConfig => {
                    let cfg = &mut data.graph.as_mut().unwrap()["cfg"];
                    cfg["enable"] = body["enable"].clone();
                    cfg["userData"] = body["userData"].clone();
                }
                WriteMethod::DeleteGraph => data.graph = None,
                WriteMethod::CreateVariable => data.vars.push(body),
                WriteMethod::SetVariable => {
                    let variable = data
                        .vars
                        .iter_mut()
                        .find(|v| v["scope"] == body["scope"] && v["id"] == body["id"])
                        .unwrap();
                    variable["value"] = body["value"].clone();
                }
                WriteMethod::DeleteVariable => data.vars.retain(|v| {
                    v["scope"] != body["scope"] || (body["all"] != true && v["id"] != body["id"])
                }),
            }
            if fault == Reply::DisconnectAfter {
                data.unavailable = true;
                return Err(Error::Disconnected);
            }
            if fault == Reply::LostAfter {
                return Err(Error::Timeout("lost reply"));
            }
            Ok(Value::Null)
        })
    }
}

struct Manager {
    active: Mutex<Lease>,
    turn: tokio::sync::Mutex<()>,
}
impl Connections for Manager {
    fn writer(&self) -> &tokio::sync::Mutex<()> {
        &self.turn
    }
    fn active(&self) -> Option<Lease> {
        Some(self.active.lock().unwrap().clone())
    }
    fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
        panic!("no login")
    }
    fn disconnect(&self) -> Operation<'_, ()> {
        panic!("no disconnect")
    }
}

fn manager(fake: &Arc<Fake>) -> Arc<Manager> {
    Arc::new(Manager {
        active: Mutex::new(Lease {
            generation: 1,
            hub: fake.clone(),
        }),
        turn: tokio::sync::Mutex::new(()),
    })
}
fn service(root: &Path, hub: &Arc<Fake>, manager: &Arc<Manager>) -> Coordinator {
    let inventory = Inventory::new(manager.active().unwrap(), hub.clone(), hub.clone());
    Coordinator::new(
        manager.clone(),
        Arc::new(inventory),
        Arc::new(FileState::new(root.to_owned())),
        hub.clone(),
    )
}
fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../tests/fixtures/hub/scenarios.json")).unwrap()
}
fn sample() -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    fake.data.lock().unwrap().graph = Some(fixture()["graphs"]["demo"].clone());
    fake
}
fn edit(fake: &Arc<Fake>, edit: Edit) -> Intent {
    let graph = Graph::try_from(fake.data.lock().unwrap().graph.clone().unwrap()).unwrap();
    let rev = graph.revisions().unwrap();
    Intent::Existing {
        id: graph.id().parse().unwrap(),
        base: Base {
            base_hash: rev.hash,
            base_layout_hash: Some(rev.layout_hash),
        },
        edit,
    }
}
fn ctx() -> Context {
    Context::empty("Rdemo".parse().unwrap())
}
fn add(fake: &Arc<Fake>, line: &str) -> Intent {
    edit(
        fake,
        Edit::Patch(Box::new(Patch {
            add: line.into(),
            ..Default::default()
        })),
    )
}

fn new_rule(fake: &Fake) -> (Intent, Context) {
    let id = fake.graph_id();
    let ctx = Context::empty(id.scope());
    let intent = Intent::Create {
        id,
        name: "Example".into(),
        enable: true,
        nodes: fixture()["graphs"]["final"]["nodes"]
            .as_array()
            .unwrap()
            .clone(),
        variables: vec![Declaration {
            id: "count".parse().unwrap(),
            scope: None,
            kind: "number".into(),
            value: json!(0),
            name: Some("Example count".into()),
        }],
    };
    (intent, ctx)
}

#[tokio::test]
async fn a_rejected_writer_releases_the_queue_and_does_not_block_independent_reads() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let writer = service(&temp.path().join("state"), &fake, &manager);
    let gate = Arc::new(Barrier::new(2));
    *fake.pause_first_write.lock().unwrap() = Some(gate.clone());
    fake.data.lock().unwrap().reject = Some(1);
    let change = add(&fake, "b delay 1s");
    let next = add(&fake, "c delay 2s");
    let ctx = ctx();
    let read = async {
        gate.wait().await;
        assert!(manager.writer().try_lock().is_err());
        let graph = mijia_service::query::graph(fake.as_ref(), &"demo".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(graph.nodes().len(), 1);
        let preview = writer.execute(&next, &ctx, true).await.unwrap();
        assert!(fake.data.lock().unwrap().writes.is_empty());
        gate.wait().await;
        preview
    };
    let (rejected, saved, preview) = tokio::time::timeout(READ_TIMEOUT, async {
        tokio::join!(
            biased;
            writer.execute(&change, &ctx, false),
            writer.execute(&next, &ctx, false),
            read
        )
    })
    .await
    .unwrap();
    assert!(matches!(rejected, Err(Error::Rejected(_))));
    assert_eq!(saved.unwrap()["hash"], preview["hash"]);
    assert!(writer.pending().await.unwrap().is_empty());
    assert_eq!(fake.data.lock().unwrap().saved_graphs.len(), 1);
}

#[tokio::test]
async fn stale_bases_including_previews_and_noop_updates_never_send_a_mutation() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let writer = service(&temp.path().join("state"), &fake, &manager);
    for kind in [
        Edit::Patch(Box::default()),
        Edit::Text {
            text: "a onLoad".into(),
            layout: Default::default(),
        },
        Edit::Replace {
            nodes: None,
            name: Some("Rename".into()),
            enable: None,
        },
        Edit::Toggle(false),
        Edit::Delete,
    ] {
        let mut intent = edit(&fake, kind);
        if let Intent::Existing { base, .. } = &mut intent {
            base.base_hash = "0000000000000000".parse().unwrap();
        }
        for preview in [true, false] {
            assert!(matches!(
                writer.execute(&intent, &ctx(), preview).await,
                Err(Error::Revision(RevisionError::Stale))
            ));
        }
    }
    for kind in [Edit::Patch(Box::default()), Edit::Toggle(true)] {
        writer
            .execute(&edit(&fake, kind), &ctx(), false)
            .await
            .unwrap();
    }
    assert!(fake.data.lock().unwrap().writes.is_empty());
    assert!(writer.pending().await.unwrap().is_empty());
}

#[tokio::test]
async fn fixed_id_creation_rejects_graph_and_scope_collisions_and_disables_the_placeholder() {
    use WriteMethod::*;
    let temp = tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let manager = manager(&fake);
    let writer = service(&temp.path().join("state"), &fake, &manager);
    let (intent, context) = new_rule(&fake);
    for graph_collision in [true, false] {
        {
            let mut data = fake.data.lock().unwrap();
            data.graph = graph_collision.then(|| fixture()["graphs"]["final"].clone());
            if !graph_collision {
                data.vars.push(fixture()["variables"]["count"].clone());
            }
        }
        assert!(matches!(
            writer.execute(&intent, &context, false).await,
            Err(Error::Conflict(_))
        ));
        assert!(fake.data.lock().unwrap().writes.is_empty());
    }
    fake.data.lock().unwrap().vars.clear();
    let receipt = writer.execute(&intent, &context, false).await.unwrap();
    let data = fake.data.lock().unwrap();
    assert_eq!(data.writes, [SaveGraph, CreateVariable, SaveGraph]);
    let [shell, saved] = data.saved_graphs.as_slice() else {
        panic!("expected two saves")
    };
    assert_eq!(shell["id"], receipt["graphId"]);
    assert_eq!(shell["cfg"]["enable"], false);
    assert_eq!(shell["nodes"][0]["id"], "setup");
    assert_eq!(saved["id"], shell["id"]);
    assert_eq!(saved["cfg"]["enable"], true);
    assert_eq!(saved["nodes"][0]["type"], "varSetNumber");
}

#[tokio::test]
async fn partial_variable_batch_keeps_existing_and_completed_entries_without_replay() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = sample();
    let manager = manager(&fake);
    let old = json!({"id":"old","type":"number","scope":"global","value":7});
    {
        let mut data = fake.data.lock().unwrap();
        data.vars.push(old.clone());
        data.fault = Some((2, Reply::LostBefore));
    }
    let change = add(
        &fake,
        "var $old number 0\nvar $one number 1\nvar $two number 2\nb delay 1s",
    );
    for _ in 0..2 {
        let writer = service(&root, &fake, &manager);
        assert!(matches!(
            writer.execute(&change, &ctx(), false).await,
            Err(Error::Unknown(_))
        ));
        let pending = writer.pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].acknowledged,
            [Resource::Variable(
                "global".parse().unwrap(),
                "one".parse().unwrap()
            )]
        );
    }
    let data = fake.data.lock().unwrap();
    assert_eq!(data.writes, [WriteMethod::CreateVariable; 2]);
    assert_eq!(data.vars.len(), 2);
    assert_eq!(data.vars[0], old);
    assert_eq!(data.vars[1]["id"], "one");
}

#[tokio::test]
async fn preview_and_invalid_inputs_never_write_and_competing_edits_check_fresh_bases() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = sample();
    let manager = manager(&fake);
    let service = service(&root, &fake, &manager);
    let ctx = ctx();
    let change = add(&fake, "b delay 1s");
    let preview = service.execute(&change, &ctx, true).await.unwrap();
    assert_eq!(preview["added"], json!(["b"]));
    for input in [
        add(&fake, "b condition"),
        add(&fake, "var $R.x number 0\nb vget $unknown = 1"),
        add(&fake, "b delay bad"),
    ] {
        for preview in [false, true] {
            assert!(service.execute(&input, &ctx, preview).await.is_err());
        }
    }
    assert!(fake.data.lock().unwrap().writes.is_empty());
    let other = edit(
        &fake,
        Edit::Text {
            text: "a onLoad\nc delay 3s".into(),
            layout: Default::default(),
        },
    );
    let (a, b) =
        tokio::join!(biased;service.execute(&change,&ctx,false),service.execute(&other,&ctx,false));
    assert_eq!(a.unwrap()["hash"], preview["hash"]);
    assert!(matches!(b, Err(Error::Revision(_))));
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn lost_reply_requires_authoritative_matching_content_and_no_duplicate_write() {
    for reply in [
        Reply::LostAfter,
        Reply::LostBefore,
        Reply::DisconnectAfter,
        Reply::Reject,
    ] {
        let temp = tempdir().unwrap();
        let root = temp.path().join("state");
        let fake = sample();
        let manager = manager(&fake);
        fake.data.lock().unwrap().fault = Some((1, reply));
        let first = service(&root, &fake, &manager);
        let change = edit(
            &fake,
            Edit::Replace {
                nodes: None,
                name: Some("Unstored title".into()),
                enable: None,
            },
        );
        let result = first.execute(&change, &ctx(), false).await;
        fake.data.lock().unwrap().unavailable = false;
        let restarted = service(&root, &fake, &manager);
        let pending = restarted.pending().await.unwrap();
        match reply {
            Reply::LostAfter => {
                assert!(result.is_ok());
                assert!(pending.is_empty());
            }
            Reply::Reject => {
                assert!(matches!(result, Err(Error::Rejected(_))));
                assert!(pending.is_empty());
            }
            Reply::LostBefore | Reply::DisconnectAfter => {
                assert!(matches!(result, Err(Error::Unknown(_))));
                assert_eq!(pending.len(), 1);
                let journal = fs::read_to_string(root.join("pending/pending-writes.json")).unwrap();
                assert!(!journal.contains("Unstored title") && !journal.contains("onLoad"));
                fake.number.store(2, Ordering::SeqCst);
                assert!(restarted.reconcile(pending[0].operation).await.is_err());
                fake.number.store(0, Ordering::SeqCst);
                let blocked = restarted
                    .execute(&add(&fake, "b delay 1s"), &ctx(), false)
                    .await;
                if reply == Reply::DisconnectAfter {
                    assert!(matches!(blocked, Err(Error::Reconciled(_))));
                    assert!(restarted.pending().await.unwrap().is_empty());
                } else {
                    assert!(matches!(blocked, Err(Error::Unknown(_))));
                    assert!(restarted.reconcile(pending[0].operation).await.is_err());
                }
            }
            Reply::Normal => unreachable!(),
        }
        assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
    }
}

#[tokio::test]
async fn variable_reference_and_deletion_are_ordered_together() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let service = service(&temp.path().join("state"), &fake, &manager);
    let ctx = ctx();
    fake.data
        .lock()
        .unwrap()
        .vars
        .push(json!({"id":"x","scope":"global","type":"number","value":0}));
    let change = add(&fake, "b vget $x = 1");
    let delete = Intent::Variable(VariableEdit::Delete {
        scope: "global".parse().unwrap(),
        id: "x".parse().unwrap(),
    });
    let (saved, blocked) = tokio::join!(biased;service.execute(&change,&ctx,false),service.execute(&delete,&ctx,false));
    assert!(saved.is_ok());
    assert!(matches!(blocked, Err(Error::Conflict(_))));
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn queued_edits_cannot_cross_a_connection_replacement() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let service = service(&temp.path().join("state"), &fake, &manager);
    let guard = manager.writer().lock().await;
    let intent = add(&fake, "b delay 1s");
    let ctx = ctx();
    let transition = async {
        manager.active.lock().unwrap().generation += 1;
        drop(guard);
    };
    let (result, _) = tokio::join!(biased;service.execute(&intent,&ctx,false),transition);
    assert!(matches!(result, Err(Error::Replaced)));
    assert!(fake.data.lock().unwrap().writes.is_empty());
}

#[tokio::test(start_paused = true)]
async fn slow_models_release_both_writers_before_any_effect_and_leave_drafts_editable() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = Arc::new(Fake::default());
    let manager = manager(&fake);
    let writer = service(&root, &fake, &manager);
    let state = Arc::new(FileState::new(root));
    let drafts = Drafts::new(state.clone(), fake.clone(), fake.clone());
    let cards: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/rules/cards.json")).unwrap();
    let lamp = cards["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|node| node["id"] == "set")
        .unwrap()
        .clone();
    let graph_id = fake.graph_id();
    let ctx = Context::empty(graph_id.scope());
    let intent = Intent::Create {
        id: graph_id,
        name: "Example".into(),
        enable: false,
        nodes: vec![lamp.clone()],
        variables: vec![],
    };
    // 预览不持有写锁，仍返回原来的规格校验结果。
    assert!(matches!(
        writer.execute(&intent, &ctx, true).await,
        Err(Error::Validation(detail)) if detail.contains("spec_unavailable")
    ));
    assert!(matches!(
        writer.execute(&intent, &ctx, false).await,
        Err(Error::Timeout("device capabilities"))
    ));
    assert!(manager.writer().try_lock().is_ok());
    assert!(state.claim_writer().await.is_ok());
    let id = drafts.begin("Example".into(), false, vec![]).await.unwrap();
    drafts.append(id, vec![lamp]).await.unwrap();
    assert!(matches!(
        writer.draft(&drafts, id, Default::default()).await,
        Err(Error::Timeout("device capabilities"))
    ));
    assert!(manager.writer().try_lock().is_ok());
    assert!(state.claim_writer().await.is_ok());
    assert!(state.claim(id).await.is_ok());
    assert!(fake.data.lock().unwrap().writes.is_empty());
    assert!(writer.pending().await.unwrap().is_empty());
    let edited = drafts.edit(id, vec![], vec!["set".into()]).await.unwrap();
    assert_eq!(edited["status"], "building");
    assert_eq!(edited["nodeCount"], 0);
    assert!(edited.get("graphId").is_none());
}

#[tokio::test]
async fn each_draft_stage_keeps_one_reserved_id_and_never_compensates_an_unknown_effect() {
    for step in 1..=3 {
        for reply in [Reply::LostBefore, Reply::LostAfter, Reply::DisconnectAfter] {
            let temp = tempdir().unwrap();
            let root = temp.path().join("state");
            let fake = Arc::new(Fake::default());
            let manager = manager(&fake);
            let data = fixture();
            let sample = data["restored"]
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap();
            let drafts = Drafts::new(
                Arc::new(FileState::new(root.clone())),
                fake.clone(),
                fake.clone(),
            );
            let id = drafts
                .begin(
                    "Example".into(),
                    true,
                    sample["variables"].as_array().unwrap().clone(),
                )
                .await
                .unwrap();
            drafts
                .append(id, sample["nodes"].as_array().unwrap().clone())
                .await
                .unwrap();
            fake.data.lock().unwrap().fault = Some((step, reply));
            let coordinator = service(&root, &fake, &manager);
            let outcome = coordinator.draft(&drafts, id, Default::default()).await;
            fake.data.lock().unwrap().unavailable = false;
            assert_eq!(outcome.is_ok(), reply == Reply::LostAfter);
            let before = fake.data.lock().unwrap().writes.clone();
            assert_eq!(
                before.len(),
                if reply == Reply::LostAfter { 3 } else { step }
            );
            assert!(
                !before.contains(&WriteMethod::DeleteGraph)
                    && !before.contains(&WriteMethod::DeleteVariable)
            );
            let restarted = service(&root, &fake, &manager);
            let next = restarted.draft(&drafts, id, Default::default()).await;
            assert_eq!(
                next.is_ok(),
                reply == Reply::LostAfter || (step == 3 && reply == Reply::DisconnectAfter)
            );
            assert_eq!(fake.data.lock().unwrap().writes, before);
            assert_eq!(drafts.status(id).await.unwrap()["graphId"], "1000000000001");
        }
    }
}

#[tokio::test]
async fn unsent_draft_is_editable_and_an_expired_receipt_does_not_block_readback() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = Arc::new(Fake::default());
    let manager = manager(&fake);
    let writer = service(&root, &fake, &manager);
    let drafts = Drafts::new(Arc::new(FileState::new(root)), fake.clone(), fake.clone());
    let id = drafts.begin("Example".into(), false, vec![]).await.unwrap();
    drafts
        .append(id, vec![fixture()["graphs"]["demo"]["nodes"][0].clone()])
        .await
        .unwrap();
    fake.data.lock().unwrap().refuse_before_send = true;
    assert!(matches!(
        writer.draft(&drafts, id, Default::default()).await,
        Err(Error::NotSent(_))
    ));
    assert!(writer.pending().await.unwrap().is_empty());
    assert_eq!(drafts.status(id).await.unwrap()["status"], "building");
    {
        let mut data = fake.data.lock().unwrap();
        assert!(data.writes.is_empty());
        data.refuse_before_send = false;
        data.fault = Some((1, Reply::DisconnectAfter));
    }
    assert!(matches!(
        writer.draft(&drafts, id, Default::default()).await,
        Err(Error::Unknown(_))
    ));
    fake.data.lock().unwrap().unavailable = false;
    let operation = writer.pending().await.unwrap()[0].operation;
    assert!(matches!(
        writer.reconcile(operation).await,
        Err(Error::Partial(_))
    ));
    fake.elapsed
        .store(mijia_service::drafts::TTL_MS + 1, Ordering::SeqCst);
    writer.reconcile(operation).await.unwrap();
    assert!(writer.pending().await.unwrap().is_empty());
    assert!(drafts.status(id).await.is_err());
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn a_conflict_with_an_older_write_does_not_reserve_a_new_draft() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = Arc::new(Fake::default());
    let manager = manager(&fake);
    let writer = service(&root, &fake, &manager);
    let drafts = Drafts::new(Arc::new(FileState::new(root)), fake.clone(), fake.clone());
    let mut ids = vec![];
    for _ in 0..2 {
        let id = drafts.begin("Example".into(), false, vec![]).await.unwrap();
        drafts
            .append(id, vec![fixture()["graphs"]["demo"]["nodes"][0].clone()])
            .await
            .unwrap();
        ids.push(id);
    }
    fake.data.lock().unwrap().fault = Some((1, Reply::LostBefore));
    assert!(matches!(
        writer.draft(&drafts, ids[0], Default::default()).await,
        Err(Error::Unknown(_))
    ));
    assert!(matches!(
        writer.draft(&drafts, ids[1], Default::default()).await,
        Err(Error::Blocked(_))
    ));
    assert_eq!(drafts.status(ids[0]).await.unwrap()["status"], "committing");
    assert_eq!(drafts.status(ids[1]).await.unwrap()["status"], "building");
    assert_eq!(writer.pending().await.unwrap().len(), 1);
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn toggle_and_delete_interruptions_are_reconciled_on_restart_without_repeating_effects() {
    use WriteMethod::*;
    for (kind, method) in [
        (Edit::Toggle(false), ChangeGraphConfig),
        (Edit::Delete, DeleteGraph),
    ] {
        for reply in [
            Reply::LostBefore,
            Reply::LostAfter,
            Reply::DisconnectAfter,
            Reply::Reject,
        ] {
            let temp = tempdir().unwrap();
            let root = temp.path().join("state");
            let fake = sample();
            let manager = manager(&fake);
            let change = edit(&fake, kind.clone());
            fake.data.lock().unwrap().fault = Some((1, reply));
            let result = service(&root, &fake, &manager)
                .execute(&change, &ctx(), false)
                .await;
            fake.data.lock().unwrap().unavailable = false;
            let restarted = service(&root, &fake, &manager);
            let pending = restarted.pending().await.unwrap();
            match reply {
                Reply::LostBefore | Reply::DisconnectAfter => {
                    assert!(matches!(result, Err(Error::Unknown(_))));
                    assert_eq!(pending.len(), 1);
                    assert_eq!(pending[0].method, method);
                    let blocked = restarted.execute(&change, &ctx(), false).await;
                    if reply == Reply::DisconnectAfter {
                        assert!(matches!(blocked, Err(Error::Reconciled(_))));
                        assert!(restarted.pending().await.unwrap().is_empty());
                    } else {
                        assert!(matches!(blocked, Err(Error::Unknown(_))));
                        assert_eq!(restarted.pending().await.unwrap(), pending);
                    }
                }
                Reply::LostAfter => {
                    assert!(result.is_ok());
                    assert!(pending.is_empty());
                }
                Reply::Reject => {
                    assert!(matches!(result, Err(Error::Rejected(_))));
                    assert!(pending.is_empty());
                }
                Reply::Normal => unreachable!(),
            }
            let data = fake.data.lock().unwrap();
            assert_eq!(data.writes, [method]);
            let applied = matches!(reply, Reply::DisconnectAfter | Reply::LostAfter);
            if method == DeleteGraph {
                assert_eq!(data.graph.is_none(), applied);
            } else {
                assert_eq!(data.graph.as_ref().unwrap()["cfg"]["enable"], !applied);
            }
        }
    }
}

#[tokio::test]
async fn unconfirmed_deletion_never_issues_scope_cleanup_even_after_reconnect() {
    for reply in [Reply::LostBefore, Reply::DisconnectAfter] {
        let temp = tempdir().unwrap();
        let root = temp.path().join("state");
        let fake = sample();
        let manager = manager(&fake);
        {
            let mut data = fake.data.lock().unwrap();
            data.vars
                .push(json!({"id":"x","scope":"Rdemo","type":"number","value":0}));
            data.fault = Some((1, reply));
        }
        let change = edit(&fake, Edit::Delete);
        let result = service(&root, &fake, &manager)
            .execute(&change, &ctx(), false)
            .await;
        assert!(matches!(result, Err(Error::Unknown(_))));
        fake.data.lock().unwrap().unavailable = false;
        let restarted = service(&root, &fake, &manager);
        let record = restarted.pending().await.unwrap().pop().unwrap();
        assert!(!record.terminal);
        let checked = restarted.reconcile(record.operation).await;
        if reply == Reply::DisconnectAfter {
            assert!(matches!(checked, Err(Error::Partial(_))));
        } else {
            assert!(matches!(checked, Err(Error::Unknown(_))));
        }
        assert_eq!(restarted.pending().await.unwrap(), [record]);
        let data = fake.data.lock().unwrap();
        assert_eq!(data.writes, [WriteMethod::DeleteGraph]);
        assert_eq!(data.vars.len(), 1);
    }
}

#[tokio::test]
async fn interrupted_compensation_never_repeats_cleanup_or_restarts_creation() {
    use WriteMethod::*;
    // 占位、创建变量、最终保存被拒，之后只有本次明确创建的资源才可清理。
    let sequence = [
        SaveGraph,
        CreateVariable,
        SaveGraph,
        DeleteVariable,
        DeleteGraph,
    ];
    for step in [4, 5] {
        for reply in [Reply::LostBefore, Reply::LostAfter, Reply::DisconnectAfter] {
            let temp = tempdir().unwrap();
            let root = temp.path().join("state");
            let fake = Arc::new(Fake::default());
            let manager = manager(&fake);
            {
                let mut data = fake.data.lock().unwrap();
                data.reject = Some(3);
                data.fault = Some((step, reply));
            }
            let (change, context) = new_rule(&fake);
            let result = service(&root, &fake, &manager)
                .execute(&change, &context, false)
                .await;
            fake.data.lock().unwrap().unavailable = false;
            let restarted = service(&root, &fake, &manager);
            let pending = restarted.pending().await.unwrap();
            if reply == Reply::LostAfter {
                assert!(matches!(result, Err(Error::Rejected(_))));
                assert!(pending.is_empty());
                let data = fake.data.lock().unwrap();
                assert_eq!(data.writes, sequence);
                assert!(data.vars.is_empty() && data.graph.is_none());
                continue;
            }
            assert!(matches!(result, Err(Error::Unknown(_))));
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].method, sequence[step - 1]);
            assert!(!pending[0].terminal);
            let blocked = restarted.execute(&change, &context, false).await;
            if reply == Reply::DisconnectAfter {
                assert!(matches!(blocked, Err(Error::Partial(_))));
            } else {
                assert!(matches!(blocked, Err(Error::Unknown(_))));
            }
            assert_eq!(restarted.pending().await.unwrap(), pending);
            let data = fake.data.lock().unwrap();
            assert_eq!(data.writes, sequence[..step]);
            assert_eq!(
                data.vars.is_empty(),
                step == 5 || reply == Reply::DisconnectAfter
            );
            assert_eq!(
                data.graph.is_none(),
                step == 5 && reply == Reply::DisconnectAfter
            );
        }
    }
}

#[tokio::test]
async fn uncertain_delete_cleanup_is_not_a_definite_partial() {
    for reply in [Reply::LostBefore, Reply::LostAfter, Reply::DisconnectAfter] {
        let temp = tempdir().unwrap();
        let root = temp.path().join("state");
        let fake = sample();
        let manager = manager(&fake);
        let writer = service(&root, &fake, &manager);
        {
            let mut data = fake.data.lock().unwrap();
            data.vars
                .push(json!({"id":"x","scope":"Rdemo","type":"number","value":0}));
            data.fault = Some((2, reply));
        }
        let result = writer
            .execute(&edit(&fake, Edit::Delete), &ctx(), false)
            .await;
        fake.data.lock().unwrap().unavailable = false;
        let writer = service(&root, &fake, &manager);
        if reply == Reply::LostAfter {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(Error::Unknown(_))));
            let record = writer.pending().await.unwrap().pop().unwrap();
            assert!(record.terminal);
            assert!(writer.acknowledge_partial(&record).await.is_err());
            let confirmed = writer.reconcile(record.operation).await;
            if reply == Reply::DisconnectAfter {
                confirmed.unwrap();
            } else {
                assert!(matches!(confirmed, Err(Error::Unknown(_))));
            }
        }
        assert_eq!(
            writer.pending().await.unwrap().is_empty(),
            reply != Reply::LostBefore
        );
        assert_eq!(
            fake.data.lock().unwrap().vars.is_empty(),
            reply != Reply::LostBefore
        );
        assert_eq!(
            fake.data.lock().unwrap().writes,
            [WriteMethod::DeleteGraph, WriteMethod::DeleteVariable]
        );
    }
}

#[tokio::test]
async fn a_completed_delete_settles_after_readback_without_replaying_cleanup() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let root = temp.path().join("state");
    let writer = service(&root, &fake, &manager);
    {
        let mut data = fake.data.lock().unwrap();
        data.vars
            .push(json!({"id":"x","scope":"Rdemo","type":"number","value":0}));
        data.fault = Some((2, Reply::Reject));
    }
    let delete = edit(&fake, Edit::Delete);
    assert!(matches!(
        writer.execute(&delete, &ctx(), false).await,
        Err(Error::Partial(_))
    ));
    let record = writer.pending().await.unwrap().pop().unwrap();
    let restarted = service(&root, &fake, &manager);
    let unresolved = restarted.reconcile(record.operation).await.unwrap_err();
    assert!(
        matches!(unresolved, Error::Partial(ref s) if s.contains("Rdemo") && s.contains("1 个变量"))
    );
    fake.data.lock().unwrap().vars.clear();
    // The first overlapping request only reconciles the previous transaction.
    assert!(matches!(
        restarted.execute(&delete, &ctx(), false).await,
        Err(Error::Reconciled(_))
    ));
    assert!(restarted.pending().await.unwrap().is_empty());
    assert_eq!(
        fake.data.lock().unwrap().writes,
        [WriteMethod::DeleteGraph, WriteMethod::DeleteVariable]
    );
}

#[tokio::test]
async fn delete_cleanup_follows_confirmation_and_reports_partial_success() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let service = service(&temp.path().join("state"), &fake, &manager);
    fake.data
        .lock()
        .unwrap()
        .vars
        .push(json!({"id":"x","scope":"Rdemo","type":"number","value":0}));
    fake.data.lock().unwrap().fault = Some((2, Reply::Reject));
    let result = service
        .execute(&edit(&fake, Edit::Delete), &ctx(), false)
        .await;
    assert!(matches!(result, Err(Error::Partial(_))));
    let record = service.pending().await.unwrap().pop().unwrap();
    assert!(matches!(
        service.reconcile(record.operation).await,
        Err(Error::Partial(_))
    ));
    let mut stale = record.clone();
    stale.confirmed = !stale.confirmed;
    assert!(service.acknowledge_partial(&stale).await.is_err());
    let review = service
        .review_deletion(record.operation, None)
        .await
        .unwrap();
    assert_eq!(review["remaining"], json!(["x"]));
    let key = review["checkpoint"].as_str().unwrap();
    assert!(
        service
            .review_deletion(record.operation, Some("stale"))
            .await
            .is_err()
    );
    fake.data.lock().unwrap().vars[0]["id"] = json!("y");
    assert!(
        service
            .review_deletion(record.operation, Some(key))
            .await
            .is_err()
    );
    fake.data.lock().unwrap().vars[0]["id"] = json!("x");
    service
        .review_deletion(record.operation, Some(key))
        .await
        .unwrap();
    assert!(service.pending().await.unwrap().is_empty());
    let data = fake.data.lock().unwrap();
    assert!(data.graph.is_none());
    assert_eq!(data.vars.len(), 1);
    assert_eq!(
        data.writes,
        [WriteMethod::DeleteGraph, WriteMethod::DeleteVariable]
    );
}

#[tokio::test]
async fn never_guess_a_hub_identity_or_a_reference_hidden_in_an_extension() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let root = temp.path().join("state");
    fake.data.lock().unwrap().no_identity = true;
    let writer = service(&root, &fake, &manager);
    let change = add(&fake, "b delay 1s");
    assert!(writer.execute(&change, &ctx(), true).await.is_ok());
    assert!(matches!(
        writer.execute(&change, &ctx(), false).await,
        Err(Error::Unavailable("verified hub identity"))
    ));
    {
        let mut data = fake.data.lock().unwrap();
        data.no_identity = false;
        data.vars
            .push(json!({"id":"x","scope":"global","type":"number","value":0}));
        data.graph.as_mut().unwrap()["nodes"][0]["props"]["extension"] =
            json!([{"scope":"global","id":"x"}]);
    }
    let delete = Intent::Variable(VariableEdit::Delete {
        scope: "global".parse().unwrap(),
        id: "x".parse().unwrap(),
    });
    let fresh = service(&root, &fake, &manager);
    assert!(matches!(
        fresh.execute(&delete, &ctx(), false).await,
        Err(Error::Conflict(_))
    ));
    assert!(fake.data.lock().unwrap().writes.is_empty());
}

#[tokio::test]
async fn a_pending_rule_holds_variables_in_extension_fields() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let writer = service(&temp.path().join("state"), &fake, &manager);
    let mut nodes = fake.data.lock().unwrap().graph.as_ref().unwrap()["nodes"]
        .as_array()
        .unwrap()
        .clone();
    nodes[0]["props"]["extension"] = json!([{"scope":"global","id":"x"}]);
    {
        let mut data = fake.data.lock().unwrap();
        data.vars
            .push(json!({"id":"x","scope":"global","type":"number","value":0}));
        data.fault = Some((1, Reply::LostBefore));
    }
    let change = edit(
        &fake,
        Edit::Replace {
            nodes: Some(nodes),
            name: None,
            enable: None,
        },
    );
    assert!(matches!(
        writer.execute(&change, &ctx(), false).await,
        Err(Error::Unknown(_))
    ));
    let delete = Intent::Variable(VariableEdit::Delete {
        scope: "global".parse().unwrap(),
        id: "x".parse().unwrap(),
    });
    assert!(matches!(
        writer.execute(&delete, &ctx(), false).await,
        Err(Error::Unknown(_))
    ));
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn a_rejected_read_after_creation_must_not_trigger_cleanup() {
    let temp = tempdir().unwrap();
    let fake = sample();
    let manager = manager(&fake);
    let writer = service(&temp.path().join("state"), &fake, &manager);
    fake.data.lock().unwrap().reject_read_after_write = true;
    let change = add(&fake, "var $fresh number 0\nb delay 1s");
    let result = writer.execute(&change, &ctx(), false).await;
    assert!(matches!(result, Err(Error::Partial(_))));
    assert_eq!(writer.pending().await.unwrap().len(), 1);
    let data = fake.data.lock().unwrap();
    assert_eq!(data.vars.len(), 1);
    assert_eq!(data.writes, [WriteMethod::CreateVariable]);
}

#[tokio::test]
async fn rejection_only_reverses_acknowledged_unchanged_creations() {
    for (lost, replaced) in [(false, false), (true, false), (false, true)] {
        let temp = tempdir().unwrap();
        let fake = sample();
        let manager = manager(&fake);
        let writer = service(&temp.path().join("state"), &fake, &manager);
        {
            let mut data = fake.data.lock().unwrap();
            data.vars
                .push(json!({"scope":"global","id":"old","type":"number","value":9}));
            data.reject = Some(2);
            data.fault = lost.then_some((1, Reply::LostAfter));
            data.replace_variable_on_rejection = replaced;
        }
        let change = add(&fake, "var $old number 0\nvar $fresh number 0\nb delay 1s");
        let failure = writer.execute(&change, &ctx(), false).await.unwrap_err();
        let pending = writer.pending().await.unwrap();
        let data = fake.data.lock().unwrap();
        assert_eq!(data.vars[0]["value"], 9);
        if lost || replaced {
            assert!(matches!(failure, Error::Partial(_)));
            assert_eq!(data.vars.len(), 2);
            assert_eq!(
                data.writes,
                [WriteMethod::CreateVariable, WriteMethod::SaveGraph]
            );
            assert_eq!(pending.len(), 1);
            let key = Resource::Variable("global".parse().unwrap(), "fresh".parse().unwrap());
            assert_eq!(pending[0].acknowledged.contains(&key), !lost);
        } else {
            assert!(matches!(failure, Error::Rejected(_)));
            assert_eq!(data.vars.len(), 1);
            assert!(pending.is_empty());
            assert_eq!(
                data.writes,
                [
                    WriteMethod::CreateVariable,
                    WriteMethod::SaveGraph,
                    WriteMethod::DeleteVariable
                ]
            );
        }
    }
}

#[tokio::test]
async fn variable_rpc_receipts_are_reconciled_without_repetition() {
    for reply in [
        Reply::LostAfter,
        Reply::LostBefore,
        Reply::DisconnectAfter,
        Reply::Reject,
    ] {
        for step in 1..=3 {
            let temp = tempdir().unwrap();
            let fake = sample();
            let manager = manager(&fake);
            let writer = service(&temp.path().join("state"), &fake, &manager);
            let scope = "global".parse::<mijia_rules::Scope>().unwrap();
            let id = "x".parse::<mijia_rules::VariableId>().unwrap();
            let edits = [
                VariableEdit::Create(Declaration {
                    id: id.clone(),
                    scope: Some(scope.clone()),
                    kind: "number".into(),
                    value: json!(0),
                    name: None,
                }),
                VariableEdit::Set {
                    scope: scope.clone(),
                    id: id.clone(),
                    value: json!(7),
                },
                VariableEdit::Delete { scope, id },
            ];
            fake.data.lock().unwrap().fault = Some((step, reply));
            for (index, edit) in edits.into_iter().take(step).enumerate() {
                let result = writer.execute(&Intent::Variable(edit), &ctx(), false).await;
                assert_eq!(
                    result.is_ok(),
                    index + 1 < step || reply == Reply::LostAfter
                );
            }
            fake.data.lock().unwrap().unavailable = false;
            let pending = writer.pending().await.unwrap();
            assert_eq!(
                pending.len(),
                usize::from(matches!(reply, Reply::LostBefore | Reply::DisconnectAfter))
            );
            if let Some(record) = pending.first() {
                assert_eq!(
                    writer.reconcile(record.operation).await.is_ok(),
                    reply == Reply::DisconnectAfter
                );
            }
            assert_eq!(fake.data.lock().unwrap().writes.len(), step);
        }
    }
}

struct FailingState {
    inner: FileState,
    fail: Document,
}
impl State for FailingState {
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        self.inner.claim_writer()
    }

    fn claim(&self, id: Uuid) -> Operation<'_, Box<dyn Owner>> {
        self.inner.claim(id)
    }
    fn read(&self, document: Document) -> Operation<'_, Value> {
        self.inner.read(document)
    }
    fn update(&self, document: Document, edit: Update) -> Operation<'_, Value> {
        let fail = self.fail;
        self.inner.update(
            document,
            Box::new(move |doc| {
                let result = edit(doc)?;
                if document == fail
                    && match document {
                        Document::Drafts => doc
                            .as_object()
                            .unwrap()
                            .values()
                            .any(|draft| draft["status"] == "committed"),
                        Document::Pending => doc.as_object().unwrap().is_empty(),
                        Document::Preferences | Document::LocalRoster | Document::Automation => {
                            false
                        }
                    }
                {
                    return Err(Error::Storage("receipt persistence"));
                }
                Ok(result)
            }),
        )
    }
}

#[tokio::test]
async fn interrupted_final_clear_keeps_the_intent_for_read_only_reconciliation() {
    let temp = tempdir().unwrap();
    let root = temp.path().join("state");
    let fake = sample();
    let manager = manager(&fake);
    let fail_clear = Arc::new(FailingState {
        inner: FileState::new(root.clone()),
        fail: Document::Pending,
    });
    let inventory = Inventory::new(manager.active().unwrap(), fake.clone(), fake.clone());
    let writer = Coordinator::new(
        manager.clone(),
        Arc::new(inventory),
        fail_clear,
        fake.clone(),
    );
    let change = add(&fake, "b delay 1s");
    let receipt = writer.execute(&change, &ctx(), false).await.unwrap();
    assert!(receipt["warnings"].is_array());
    let restarted = service(&root, &fake, &manager);
    let record = restarted.pending().await.unwrap().pop().unwrap();
    assert!(record.terminal && !record.confirmed);
    assert!(matches!(
        restarted.execute(&change, &ctx(), false).await,
        Err(Error::Reconciled(_))
    ));
    assert!(restarted.pending().await.unwrap().is_empty());
    assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
}

#[tokio::test]
async fn a_saved_draft_remains_successful_if_either_local_receipt_step_fails() {
    for fail in [Document::Drafts, Document::Pending] {
        let temp = tempdir().unwrap();
        let root = temp.path().join("state");
        let fake = Arc::new(Fake::default());
        let manager = manager(&fake);
        let state = Arc::new(FailingState {
            inner: FileState::new(root.clone()),
            fail,
        });
        let inventory = Arc::new(Inventory::new(
            manager.active().unwrap(),
            fake.clone(),
            fake.clone(),
        ));
        let writer = Coordinator::new(manager.clone(), inventory, state.clone(), fake.clone());
        let drafts = Drafts::new(state, fake.clone(), fake.clone());
        let id = drafts.begin("Example".into(), false, vec![]).await.unwrap();
        drafts
            .append(id, vec![fixture()["graphs"]["demo"]["nodes"][0].clone()])
            .await
            .unwrap();
        let receipt = writer.draft(&drafts, id, Default::default()).await.unwrap();
        assert_eq!(receipt["graphId"], "1000000000001");
        assert!(receipt["note"].is_string() || receipt["warnings"].is_array());
        let restarted = service(&root, &fake, &manager);
        let pending = restarted.pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].draft, Some(id));
        assert!(pending[0].terminal && pending[0].confirmed);
        let drafts = Drafts::new(Arc::new(FileState::new(root)), fake.clone(), fake.clone());
        let saved = restarted
            .draft(&drafts, id, Default::default())
            .await
            .unwrap();
        assert_eq!(saved["graphId"], receipt["graphId"]);
        if fail == Document::Pending {
            restarted.reconcile(pending[0].operation).await.unwrap();
        }
        assert!(restarted.pending().await.unwrap().is_empty());
        assert_eq!(fake.data.lock().unwrap().writes, [WriteMethod::SaveGraph]);
    }
}
