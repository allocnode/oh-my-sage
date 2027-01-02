//! Compile-time check: the application can be driven without concrete adapters.
use std::{sync::Arc, time::Duration};

use mijia_rules::GraphId;
use mijia_service::{Error, ports::*};
use serde_json::{Value, json};
use uuid::Uuid;

struct Fake;
impl Owner for Fake {}

impl Clock for Fake {
    fn millis(&self) -> u64 {
        1
    }
}

impl IdSource for Fake {
    fn draft_id(&self) -> Uuid {
        Uuid::nil()
    }
    fn graph_id(&self) -> GraphId {
        "1000000000001".parse().unwrap()
    }
}

impl HubReader for Fake {
    fn read(&self, method: ReadMethod, _: Value, _: Duration) -> Operation<'_, Value> {
        Box::pin(async move {
            if method != ReadMethod::GetGraphList {
                return Err(Error::Invalid("unexpected read"));
            }
            Ok(json!([]))
        })
    }
}

impl Connections for Fake {
    fn writer(&self) -> &tokio::sync::Mutex<()> {
        static WRITER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        &WRITER
    }
    fn active(&self) -> Option<Lease> {
        None
    }
    fn login(&self, _: String, _: LoginCode, _: bool) -> Operation<'_, ()> {
        Box::pin(async { Err(Error::LoginRejected) })
    }
    fn disconnect(&self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

impl State for Fake {
    fn claim_writer(&self) -> Operation<'_, Box<dyn Owner>> {
        Box::pin(async { Ok(Box::new(Self) as Box<dyn Owner>) })
    }
    fn read(&self, _: Document) -> Operation<'_, Value> {
        Box::pin(async { Ok(json!({})) })
    }
    fn update(&self, _: Document, edit: Update) -> Operation<'_, Value> {
        Box::pin(async move { edit(&mut json!({})) })
    }
    fn claim(&self, _: Uuid) -> Operation<'_, Box<dyn Owner>> {
        Box::pin(async { Ok(Box::new(Self) as Box<dyn Owner>) })
    }
}

#[tokio::test]
async fn independent_ports() {
    let client: Arc<dyn HubReader> = Arc::new(Fake);
    let connections: &dyn Connections = &Fake;
    let clock: &dyn Clock = &Fake;
    let store: &dyn State = &Fake;
    assert!(connections.active().is_none());
    assert_eq!(clock.millis(), 1);
    assert!(Fake.graph_id().is_reservation());
    assert!(store.claim(Fake.draft_id()).await.is_ok());
    assert_eq!(
        client
            .read(ReadMethod::GetGraphList, json!({}), Duration::from_secs(1))
            .await
            .unwrap(),
        json!([])
    );
}

#[test]
fn login_failure_only_round_trips_approved_fields() {
    let diagnostic = LoginDiagnostic::failure(
        LoginStage::Grant,
        &Error::Unavailable("redacted detail"),
        Duration::from_millis(750),
    );
    let wire = serde_json::to_value(diagnostic).unwrap();
    assert_eq!(
        wire,
        json!({"stage":"grant","code":"authorization-unavailable","elapsedMs":750})
    );
    assert_eq!(
        serde_json::from_value::<LoginDiagnostic>(wire.clone()).unwrap(),
        diagnostic
    );
    for field in ["stage", "code", "elapsedMs", "detail"] {
        let mut tainted = wire.clone();
        tainted[field] = json!("redacted detail");
        assert!(serde_json::from_value::<LoginDiagnostic>(tainted).is_err());
    }
}
