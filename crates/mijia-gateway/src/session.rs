use std::sync::{
    Arc, RwLock,
    atomic::{AtomicU64, Ordering},
};

use mijia_service::{
    Error,
    ports::{Connections, Connector, Lease, LoginCode, Operation},
};
use tokio::sync::Mutex;

/// A replacement is authenticated off to the side. Cloned leases keep their
/// original peer and can never silently start talking to its replacement.
pub struct Sessions {
    connector: Arc<dyn Connector>,
    active: RwLock<Option<Lease>>,
    transitions: Mutex<()>,
    next: AtomicU64,
}

impl Sessions {
    pub fn new(connector: Arc<dyn Connector>) -> Self {
        Self {
            connector,
            active: RwLock::new(None),
            transitions: Mutex::new(()),
            next: AtomicU64::new(1),
        }
    }
}

impl Connections for Sessions {
    fn writer(&self) -> &Mutex<()> {
        &self.transitions
    }

    fn active(&self) -> Option<Lease> {
        self.active
            .read()
            .ok()?
            .clone()
            .filter(|lease| lease.hub.is_connected())
    }

    fn login(&self, address: String, code: LoginCode, replace: bool) -> Operation<'_, ()> {
        Box::pin(async move {
            let _turn = self.transitions.lock().await;
            if !replace && self.active().is_some() {
                // 排队期间另一位客户端已登录，不能把本次请求的地址当作实际网关。
                return Err(Error::Conflict("网关已连接且可直接使用"));
            }
            let hub = self.connector.connect(address, code).await?;
            if !hub.is_connected() {
                let _ = hub.close().await;
                return Err(Error::Disconnected);
            }
            let generation = self.next.fetch_add(1, Ordering::Relaxed);
            let previous = self
                .active
                .write()
                .map_err(|_| Error::Disconnected)?
                .replace(Lease { generation, hub });
            if let Some(old) = previous {
                let _ = old.hub.close().await;
            }
            Ok(())
        })
    }

    fn disconnect(&self) -> Operation<'_, ()> {
        Box::pin(async {
            let _turn = self.transitions.lock().await;
            let previous = self.active.write().map_err(|_| Error::Disconnected)?.take();
            if let Some(old) = previous {
                old.hub.close().await?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::{
        Result,
        ports::{Hub, HubReader, ReadMethod, WriteMethod},
    };
    use serde_json::Value;
    use std::{sync::atomic::AtomicBool, time::Duration};

    struct Fake(AtomicBool);
    impl HubReader for Fake {
        fn read(&self, _: ReadMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            Box::pin(async {
                if self.is_connected() {
                    Ok(Value::Null)
                } else {
                    Err(Error::Disconnected)
                }
            })
        }
    }
    impl Hub for Fake {
        fn is_connected(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
        fn close(&self) -> Operation<'_, ()> {
            self.0.store(false, Ordering::Release);
            Box::pin(async { Ok(()) })
        }
        fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            panic!("unexpected mutation")
        }
    }
    struct Factory(AtomicU64);
    impl Connector for Factory {
        fn connect(&self, address: String, _: LoginCode) -> Operation<'_, Arc<dyn Hub>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move {
                if address == "reject" {
                    return Err(Error::LoginRejected);
                }
                Ok(Arc::new(Fake(AtomicBool::new(true))) as Arc<dyn Hub>)
            })
        }
    }

    fn dummy() -> LoginCode {
        LoginCode::parse("0".repeat(6)).unwrap()
    }

    #[tokio::test]
    async fn replacement_is_serial_and_failure_keeps_the_original_lease() -> Result<()> {
        let factory = Arc::new(Factory(AtomicU64::new(0)));
        let sessions = Sessions::new(factory.clone());
        let (first, second) = tokio::join!(
            sessions.login("one".into(), dummy(), false),
            sessions.login("two".into(), dummy(), false)
        );
        assert!(matches!(
            (first, second),
            (Ok(()), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(()))
        ));
        let original = sessions.active().unwrap();
        assert_eq!(factory.0.load(Ordering::Relaxed), 1);
        assert!(matches!(
            sessions.login("reject".into(), dummy(), true).await,
            Err(Error::LoginRejected)
        ));
        assert_eq!(factory.0.load(Ordering::Relaxed), 2);
        assert_eq!(sessions.active().unwrap().generation, original.generation);
        sessions.login("new".into(), dummy(), true).await?;
        assert_ne!(sessions.active().unwrap().generation, original.generation);
        assert!(!original.hub.is_connected());
        sessions.disconnect().await?;
        assert!(sessions.active().is_none());
        Ok(())
    }
}
