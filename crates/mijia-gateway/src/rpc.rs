use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use mijia_service::{
    Error, Result,
    ports::{Hub, HubReader, Operation, ReadMethod, WriteMethod},
};
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{Instant, timeout_at},
};
use tokio_util::sync::CancellationToken;

const LIMIT: usize = 64;
const MAX_ID: u64 = (1 << 53) - 1;

fn read_name(method: ReadMethod) -> &'static str {
    match method {
        ReadMethod::GetApiList => "getApiList",
        ReadMethod::GetBackupConfig => "getBackupConfig",
        ReadMethod::GetBackupList => "getBackupList",
        ReadMethod::GetBackupProgress => "getBackupProgress",
        ReadMethod::GetDevList => "getDevList",
        ReadMethod::GetGraph => "getGraph",
        ReadMethod::GetGraphList => "getGraphList",
        ReadMethod::GetLog => "getLog",
        ReadMethod::GetVarConfig => "getVarConfig",
        ReadMethod::GetVarList => "getVarList",
        ReadMethod::GetVarScopeList => "getVarScopeList",
        ReadMethod::GetVarValue => "getVarValue",
    }
}

fn write_name(method: WriteMethod) -> &'static str {
    match method {
        WriteMethod::SaveGraph => "setGraph",
        WriteMethod::ChangeGraphConfig => "changeGraphConfig",
        WriteMethod::DeleteGraph => "deleteGraph",
        WriteMethod::CreateVariable => "createVar",
        WriteMethod::SetVariable => "setVarValue",
        WriteMethod::DeleteVariable => "deleteVar",
    }
}

pub(crate) trait Peer: Send + 'static {
    type Frame: Send;
    fn encode(&mut self, request: Value) -> Result<Self::Frame>;
    /// The transport owns its send deadline. Dropping an in-flight send when
    /// just one RPC expires could leave a partial frame on the shared socket.
    fn send(&mut self, frame: Self::Frame) -> impl Future<Output = Result<()>> + Send;
    fn receive(&mut self) -> impl Future<Output = Result<Value>> + Send;
}

struct Call {
    method: &'static str,
    params: Value,
    deadline: Instant,
    reply: oneshot::Sender<Result<Value>>,
    // 写入发送权只能由调用者（超时撤销）和驱动（开始发送）中的一方取得。
    queued_write: Option<Arc<AtomicBool>>,
    _permit: OwnedSemaphorePermit,
}

pub(crate) struct Client {
    queue: mpsc::Sender<Call>,
    stop: CancellationToken,
    stopped: CancellationToken,
    permits: Arc<Semaphore>,
}

impl Client {
    pub(crate) fn spawn(peer: impl Peer) -> Arc<Self> {
        let (queue, requests) = mpsc::channel(LIMIT);
        let stop = CancellationToken::new();
        let stopped = CancellationToken::new();
        let finish = stopped.clone().drop_guard();
        let abort = stop.clone();
        tokio::spawn(async move {
            let _finish = finish;
            tokio::select! {
                biased;
                _ = abort.cancelled() => (),
                result = run(peer, requests) => {
                    if let Err(err) = result {
                        let cause = match err {
                            Error::Timeout(_) => "timeout",
                            Error::Disconnected => "connection closed",
                            Error::Protocol(_) => "invalid gateway response",
                            _ => "transport failure",
                        };
                        eprintln!("hub session: {cause}");
                    }
                },
            }
        });
        Arc::new(Self {
            queue,
            stop,
            stopped,
            permits: Arc::new(Semaphore::new(LIMIT)),
        })
    }

    async fn request(
        &self,
        method: &'static str,
        params: Value,
        timeout: Duration,
        write: bool,
    ) -> Result<Value> {
        let disconnected = || {
            if write {
                Error::NotSent(method)
            } else {
                Error::Disconnected
            }
        };
        if !self.is_connected() {
            return Err(disconnected());
        }
        if !params.is_object() || timeout.is_zero() || timeout > Duration::from_secs(120) {
            return Err(Error::Invalid("RPC parameters"));
        }
        let permit = self
            .permits
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::Busy("gateway queue"))?;
        let (reply, receipt) = oneshot::channel();
        let deadline = Instant::now() + timeout;
        let queued_write = write.then(|| Arc::new(AtomicBool::new(true)));
        self.queue
            .try_send(Call {
                method,
                params,
                deadline,
                reply,
                queued_write: queued_write.clone(),
                _permit: permit,
            })
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => Error::Busy("gateway queue"),
                mpsc::error::TrySendError::Closed(_) => disconnected(),
            })?;
        match timeout_at(deadline, receipt).await {
            Ok(Ok(response)) => response,
            _ if queued_write.is_some_and(|queued| !queued.swap(false, Ordering::AcqRel)) => {
                Err(Error::Unknown(method.to_owned()))
            }
            Ok(Err(_)) if Instant::now() < deadline => Err(disconnected()),
            _ if write => Err(Error::Busy("gateway queue deadline")),
            _ => Err(Error::Timeout(method)),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl HubReader for Client {
    fn read(&self, method: ReadMethod, params: Value, timeout: Duration) -> Operation<'_, Value> {
        Box::pin(self.request(read_name(method), params, timeout, false))
    }
}

impl Hub for Client {
    fn editor(
        &self,
        method: mijia_service::ports::EditorMethod,
        params: Value,
        timeout: Duration,
    ) -> Operation<'_, Value> {
        Box::pin(self.request(method.name(), params, timeout, true))
    }
    fn is_connected(&self) -> bool {
        !self.stop.is_cancelled() && !self.stopped.is_cancelled() && !self.queue.is_closed()
    }
    fn close(&self) -> Operation<'_, ()> {
        self.stop.cancel();
        Box::pin(async {
            self.stopped.cancelled().await;
            Ok(())
        })
    }
    fn write(&self, method: WriteMethod, params: Value, timeout: Duration) -> Operation<'_, Value> {
        Box::pin(self.request(write_name(method), params, timeout, true))
    }
}

async fn run(mut peer: impl Peer, mut queue: mpsc::Receiver<Call>) -> Result<()> {
    let mut pending: HashMap<u64, Call> = HashMap::new();
    let mut next = 0;
    let mut expire = tokio::time::interval(Duration::from_millis(100));
    expire.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            request = queue.recv() => {
                let Some(mut request) = request else { return Ok(()); };
                if request.reply.is_closed() || request.deadline <= Instant::now() { continue; }
                if next > MAX_ID { return Err(Error::Protocol("request ID exhausted")); }
                let id = next;
                next += 1;
                let message = json!({"jsonrpc":"2.0","id":id,"method":format!("/api/{}",request.method),"params":request.params.take()});
                let frame = match peer.encode(message) {
                    Ok(frame) => frame,
                    Err(error @ Error::Invalid(_)) => {
                        let _ = request.reply.send(Err(error));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if request.reply.is_closed() || request.deadline <= Instant::now() { continue; }
                if let Some(queued) = request.queued_write.take()
                    && !queued.swap(false, Ordering::AcqRel)
                {
                    continue;
                }
                peer.send(frame).await?;
                pending.insert(id,request);
            },
            incoming = peer.receive() => {
                let mut message = incoming?;
                // 网关也会主动发请求，两个方向上的数字 ID 可以重合。
                if message.get("method").is_some() { continue; }
                let Some(id) = message["id"].as_u64() else { continue; };
                let result = match (message.get("result"), message.get("error")) {
                    (Some(_), None) => Some(message["result"].take()),
                    // 仅把参考客户端也能精确表示的整数错误码视为明确拒绝。
                    (None, Some(error)) if error["code"].as_i64().is_some_and(|n| n.unsigned_abs() <= MAX_ID)
                        && error["message"].as_str().is_some_and(|s| !s.is_empty()) => None,
                    _ => continue,
                };
                let Some(call) = pending.remove(&id) else { continue; };
                if call.reply.is_closed() || call.deadline <= Instant::now() { continue; }
                let _ = call.reply.send(result.ok_or(Error::Rejected(call.method)));
            },
            _ = expire.tick(), if !pending.is_empty() => {
                let now = Instant::now();
                pending.retain(|_,call|!call.reply.is_closed() && call.deadline > now);
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        requests: mpsc::Sender<Value>,
        replies: mpsc::Receiver<Value>,
    }
    impl Peer for Fake {
        type Frame = Value;
        fn encode(&mut self, request: Value) -> Result<Value> {
            if request["params"]["oversized"] == true {
                return Err(Error::Invalid("oversized RPC"));
            }
            Ok(request)
        }
        async fn send(&mut self, request: Value) -> Result<()> {
            let hold = request["params"]["holdSend"] == true;
            self.requests
                .send(request)
                .await
                .map_err(|_| Error::Disconnected)?;
            if hold {
                self.replies.recv().await.ok_or(Error::Disconnected)?;
            }
            Ok(())
        }
        async fn receive(&mut self) -> Result<Value> {
            self.replies.recv().await.ok_or(Error::Disconnected)
        }
    }

    fn fake() -> (Arc<Client>, mpsc::Receiver<Value>, mpsc::Sender<Value>) {
        let (requests, rx) = mpsc::channel(LIMIT);
        let (tx, replies) = mpsc::channel(LIMIT);
        (Client::spawn(Fake { requests, replies }), rx, tx)
    }

    #[tokio::test]
    async fn unrelated_frames_and_local_errors_leave_pending_calls_intact() {
        let (client, mut requests, replies) = fake();
        let timeout = Duration::from_secs(2);
        let exchange = async {
            let request = tokio::time::timeout(timeout, requests.recv())
                .await
                .unwrap()
                .unwrap();
            let id = &request["id"];
            assert!(matches!(
                client
                    .write(WriteMethod::SaveGraph, json!({"oversized":true}), timeout)
                    .await,
                Err(Error::Invalid(_))
            ));
            for message in [
                json!({"id":id,"method":"push","params":{}}),
                json!({"id":id,"method":"push","result":"unexpected"}),
                json!({"id":id,"result":null,"error":{}}),
                json!({"id":id,"error":{}}),
                json!({"id":id,"error":{"message":"missing code"}}),
                json!({"id":id,"error":{"code":9007199254740992_i64,"message":"out of range"}}),
                json!({"id":id,"error":{"code":i64::MIN,"message":"out of range"}}),
                json!({"id":id,"result":"confirmed"}),
            ] {
                replies.send(message).await.unwrap();
            }
        };
        let (result, _) = tokio::join!(
            client.write(WriteMethod::SaveGraph, json!({}), timeout),
            exchange
        );
        assert_eq!(result.unwrap(), "confirmed");
        assert!(requests.try_recv().is_err());
        client.close().await.unwrap();
        assert!(matches!(
            client
                .write(WriteMethod::SaveGraph, json!({}), timeout)
                .await,
            Err(Error::NotSent(_))
        ));
        assert!(matches!(
            client.read(ReadMethod::GetLog, json!({}), timeout).await,
            Err(Error::Disconnected)
        ));
    }

    #[tokio::test]
    async fn deadline_distinguishes_queued_and_dispatched_writes_without_closing_peer() {
        let (client, mut requests, replies) = fake();
        let timeout = Duration::from_secs(2);
        let queue_behind_send = async {
            tokio::time::timeout(timeout, requests.recv())
                .await
                .unwrap()
                .unwrap();
            client
                .write(
                    WriteMethod::DeleteGraph,
                    json!({}),
                    Duration::from_millis(25),
                )
                .await
        };
        let (sent, queued) = tokio::join!(
            client.write(
                WriteMethod::SaveGraph,
                json!({"holdSend":true}),
                Duration::from_millis(150)
            ),
            queue_behind_send
        );
        assert!(matches!(sent, Err(Error::Unknown(_))));
        assert!(matches!(queued, Err(Error::Busy(_))));
        replies.send(Value::Null).await.unwrap();
        let exchange = async {
            let request = tokio::time::timeout(timeout, requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(request["method"], "/api/getLog");
            replies
                .send(json!({"id":request["id"],"result":[]}))
                .await
                .unwrap();
        };
        let (result, _) = tokio::join!(
            client.read(ReadMethod::GetLog, json!({}), timeout),
            exchange
        );
        assert_eq!(result.unwrap(), json!([]));
        client.close().await.unwrap();
    }

    #[tokio::test]
    async fn reversed_replies_and_late_frames() {
        let (client, mut requests, replies) = fake();
        let deadline = Duration::from_secs(2);
        let exchange = async {
            let first = requests.recv().await.unwrap();
            let second = requests.recv().await.unwrap();
            for msg in [second, first] {
                replies
                    .send(json!({"id":msg["id"],"result":msg["params"]["id"]}))
                    .await
                    .unwrap();
            }
        };
        let (a, b, _) = tokio::join!(
            client.read(ReadMethod::GetGraph, json!({"id":"a"}), deadline),
            client.read(ReadMethod::GetGraph, json!({"id":"b"}), deadline),
            exchange
        );
        assert_eq!(a.unwrap(), "a");
        assert_eq!(b.unwrap(), "b");
        assert!(
            client
                .read(ReadMethod::GetLog, json!({}), Duration::from_millis(15))
                .await
                .is_err()
        );
        let late = requests.recv().await.unwrap();
        replies
            .send(json!({"id":late["id"],"result":"late"}))
            .await
            .unwrap();
        let close = async {
            requests.recv().await.unwrap();
            client.close().await.unwrap();
        };
        let (stopped, _) = tokio::join!(
            client.write(WriteMethod::SaveGraph, json!({}), deadline),
            close
        );
        assert!(matches!(stopped, Err(Error::Unknown(_))));
        assert!(!client.is_connected());
    }

    #[tokio::test]
    async fn queue_is_bounded_and_caller_cancellation_releases_capacity() {
        let (client, mut requests, _replies) = fake();
        let mut tasks = Vec::new();
        for _ in 0..LIMIT {
            let client = client.clone();
            tasks.push(tokio::spawn(async move {
                client
                    .read(ReadMethod::GetLog, json!({}), Duration::from_secs(10))
                    .await
            }));
        }
        for _ in 0..LIMIT {
            requests.recv().await.unwrap();
        }
        assert!(matches!(
            client
                .read(ReadMethod::GetLog, json!({}), Duration::from_secs(1))
                .await,
            Err(Error::Busy(_))
        ));
        for task in tasks {
            task.abort();
        }
        tokio::time::timeout(Duration::from_secs(2), async {
            let _permit = client.permits.acquire().await.unwrap();
        })
        .await
        .unwrap();
        client.close().await.unwrap();
    }
}
