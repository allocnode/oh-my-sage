use std::{sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use mijia_service::{
    Error, Result,
    ports::{
        Connector, Hub, HubIdentity, HubReader, LoginCode, Operation, ReadMethod, WriteMethod,
    },
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use tokio_tungstenite::{
    WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    protocol::{self, Channel, FirstRound, SecondRound},
    rpc::{Client, Peer},
};

const DEADLINE: Duration = Duration::from_secs(10);
const BAD_URL: Error = Error::Invalid("GATEWAY_URL");

pub fn endpoint(input: &str) -> Result<Url> {
    let (_, mut url) = mijia_service::gateway_url::parse(input).map_err(|_| BAD_URL)?;
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => return Err(BAD_URL),
    };
    url.set_scheme(scheme).map_err(|_| BAD_URL)?;
    url.set_path(&format!(
        "{}/centrallinkws/",
        url.path().trim_end_matches('/')
    ));
    Ok(url)
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    message: Vec<u8>,
) -> Result<()> {
    timeout(DEADLINE, socket.send(Message::Binary(message.into())))
        .await
        .map_err(|_| Error::Timeout("gateway send"))?
        .map_err(|_| Error::Disconnected)
}

async fn receive<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
) -> Result<Vec<u8>> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Binary(bytes))) => return Ok(bytes.to_vec()),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Text(_) | Message::Frame(_))) => {
                return Err(Error::Protocol("expected binary WebSocket"));
            }
            _ => return Err(Error::Disconnected),
        }
    }
}

async fn handshake_frame<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
) -> Result<Vec<u8>> {
    timeout(DEADLINE, receive(socket))
        .await
        .map_err(|_| Error::Timeout("gateway authentication"))?
}

struct EncryptedPeer<S> {
    socket: WebSocketStream<S>,
    channel: Channel,
}
impl<S: AsyncRead + AsyncWrite + Send + Unpin + 'static> Peer for EncryptedPeer<S> {
    type Frame = Vec<u8>;
    fn encode(&mut self, request: Value) -> Result<Self::Frame> {
        let bytes = serde_json::to_vec(&request).map_err(|_| Error::Invalid("RPC JSON"))?;
        self.channel.encode(&bytes).map_err(|error| match error {
            Error::Protocol("oversized frame") => Error::Invalid("oversized RPC"),
            other => other,
        })
    }
    async fn send(&mut self, frame: Self::Frame) -> Result<()> {
        send(&mut self.socket, frame).await
    }
    async fn receive(&mut self) -> Result<Value> {
        let message = receive(&mut self.socket).await?;
        let data = self.channel.decode(&message)?;
        serde_json::from_slice(&data).map_err(|_| Error::Protocol("invalid RPC JSON"))
    }
}

// 连接建立后的帧顺序、等待时限与错误处理由真实套接字和内存夹具共用。
async fn authenticate<S: AsyncRead + AsyncWrite + Unpin>(
    mut socket: WebSocketStream<S>,
    begin: impl FnOnce() -> Result<(FirstRound, Vec<u8>)>,
    advance: impl FnOnce(FirstRound, &[u8]) -> Result<(SecondRound, Vec<u8>)>,
) -> Result<EncryptedPeer<S>> {
    send(&mut socket, protocol::OFFER.to_vec()).await?;
    protocol::accept_protocol(&handshake_frame(&mut socket).await?)?;
    let (first, bytes) = begin()?;
    send(&mut socket, bytes).await?;
    let (second, bytes) = advance(first, &handshake_frame(&mut socket).await?)?;
    send(&mut socket, bytes).await?;
    let mut exchange = second.accept(&handshake_frame(&mut socket).await?)?;
    // Only silence selects the local-first variant. Invalid frames
    // and explicit rejections terminate the login immediately.
    match timeout(Duration::from_secs(3), receive(&mut socket)).await {
        Ok(message) => {
            exchange.receive(&message?)?;
            send(&mut socket, exchange.send()?).await?;
        }
        Err(_) => {
            send(&mut socket, exchange.send()?).await?;
            exchange.receive(&handshake_frame(&mut socket).await?)?;
        }
    }
    Ok(EncryptedPeer {
        socket,
        channel: exchange.finish()?,
    })
}

// 认证成功只表明通道可用。没有稳定、可验证的中枢标识时，物理适配器
// 不提供身份，也不允许任何写 RPC 进入队列。连接地址不能充当中枢身份。
struct PhysicalHub {
    client: Arc<dyn Hub>,
    identity: Option<HubIdentity>,
}

impl HubReader for PhysicalHub {
    fn read(&self, method: ReadMethod, params: Value, timeout: Duration) -> Operation<'_, Value> {
        self.client.read(method, params, timeout)
    }
}

impl Hub for PhysicalHub {
    fn editor(
        &self,
        method: mijia_service::ports::EditorMethod,
        params: Value,
        timeout: Duration,
    ) -> Operation<'_, Value> {
        if self.identity.is_some() {
            return self.client.editor(method, params, timeout);
        }
        Box::pin(async { Err(Error::NotSent("unverified hub")) })
    }
    fn identity(&self) -> Option<HubIdentity> {
        self.identity
    }

    fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    fn close(&self) -> Operation<'_, ()> {
        self.client.close()
    }

    fn write(&self, method: WriteMethod, params: Value, timeout: Duration) -> Operation<'_, Value> {
        if self.identity.is_some() {
            return self.client.write(method, params, timeout);
        }
        Box::pin(async {
            Err(Error::NotSent(
                "read-only gateway: no verified hub identity",
            ))
        })
    }
}

pub(crate) const MODEL: &str = "xiaomi.gateway.hub1";

pub(crate) fn hub_model(model: Option<&str>) -> Option<&str> {
    model.filter(|m| matches!(*m, MODEL | "xiaomi.router.rp02"))
}

// MODEL here is the original v1 identity namespace. Keep existing bindings stable.
pub(crate) fn hub_identity(did: &str) -> HubIdentity {
    let mut hash = Sha256::new();
    hash.update(b"mijia-geek-mcp/hub/v1\0");
    hash.update(MODEL.as_bytes());
    hash.update([0]);
    hash.update(did.as_bytes());
    HubIdentity(hash.finalize().into())
}

pub struct WebSocketConnector {
    configured: Option<Url>,
    trusted: Option<Zeroizing<String>>,
    enrolled: bool,
}

impl WebSocketConnector {
    pub fn new(address: Option<&str>, did: Option<String>) -> Result<Self> {
        let configured = address.map(endpoint).transpose()?;
        let did = did.filter(|s| !s.is_empty()).map(Zeroizing::new);
        if let Some(value) = &did
            && (!(5..=18).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(Error::Invalid("MIJIA_TRUSTED_HUB_DID"));
        }
        Ok(Self {
            trusted: configured.as_ref().and(did),
            configured,
            enrolled: false,
        })
    }

    // Setup pins a user selection to an account-verified DID and IPv4 pair.
    pub fn enrolled(ip: std::net::Ipv4Addr, did: String) -> Result<Self> {
        let mut connector = Self::new(Some(&format!("http://{ip}")), Some(did))?;
        if !ip.is_private() || connector.trusted.is_none() {
            return Err(Error::Invalid("invalid enrollment"));
        }
        connector.enrolled = true;
        Ok(connector)
    }

    fn target(&self, address: &str) -> Result<Url> {
        let url = endpoint(address)?;
        if self
            .configured
            .as_ref()
            .is_some_and(|pinned| pinned != &url)
        {
            return Err(Error::Conflict(
                "gateway does not match configured endpoint",
            ));
        }
        Ok(url)
    }

    // 只校验部署时独立确认过的 DID，不从设备列表自动选定网关。
    async fn verify(&self, client: &dyn Hub) -> Result<Option<HubIdentity>> {
        let Some(expected) = &self.trusted else {
            return Ok(None);
        };
        let response = client
            .read(ReadMethod::GetDevList, serde_json::json!({}), DEADLINE)
            .await?;
        let devices = response["devList"]
            .as_object()
            .ok_or(Error::Protocol("device list"))?;
        if devices
            .iter()
            .any(|(did, entry)| did.trim().is_empty() || !entry.is_object())
        {
            return Err(Error::Protocol("invalid device list"));
        }
        let Some((did, hub)) = devices.get_key_value(expected.as_str()) else {
            return Err(Error::Conflict("cannot verify configured hub identity"));
        };
        let Some(model) = hub_model(hub["model"].as_str()) else {
            return Err(Error::Unavailable("configured hub identity"));
        };
        // Manual pins historically required a unique hub of their model.
        // Adding support for a router must not invalidate an existing hub1 pin.
        if (!self.enrolled
            && devices
                .iter()
                .any(|(id, d)| id != did && d["model"] == model))
            || hub
                .get("did")
                .is_some_and(|id| id != did && !id.as_u64().is_some_and(|n| n.to_string() == *did))
        {
            return Err(Error::Conflict("cannot verify configured hub identity"));
        }
        match hub["online"].as_bool() {
            Some(true) => {}
            Some(false) => return Err(Error::Disconnected),
            None => return Err(Error::Protocol("invalid hub availability")),
        }
        Ok(Some(hub_identity(did)))
    }

    async fn bind(&self, client: Arc<dyn Hub>) -> Result<Arc<dyn Hub>> {
        match self.verify(client.as_ref()).await {
            Ok(identity) => Ok(Arc::new(PhysicalHub { client, identity })),
            Err(error) => {
                // Sessions 仅在本方法成功返回后替换已有连接。
                let _ = client.close().await;
                Err(error)
            }
        }
    }
}

impl Connector for WebSocketConnector {
    fn connect(&self, address: String, code: LoginCode) -> Operation<'_, Arc<dyn Hub>> {
        Box::pin(async move {
            let url = self.target(&address)?;
            let config = WebSocketConfig::default()
                .max_frame_size(Some(protocol::MAX_FRAME))
                .max_message_size(Some(protocol::MAX_FRAME));
            let (socket, _) = timeout(
                DEADLINE,
                connect_async_with_config(url.as_str(), Some(config), true),
            )
            .await
            .map_err(|_| Error::Timeout("gateway handshake"))?
            .map_err(|_| Error::Disconnected)?;
            let peer = authenticate(socket, || FirstRound::begin(code), FirstRound::accept).await?;
            self.bind(Client::spawn(peer)).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::wire_frame;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::{io::DuplexStream, time::Instant};
    use tokio_tungstenite::tungstenite::protocol::Role;

    struct Simulated {
        devices: Value,
        closed: AtomicBool,
        reads: AtomicUsize,
        writes: AtomicUsize,
    }
    impl Simulated {
        fn new(devices: Value) -> Arc<Self> {
            Arc::new(Self {
                devices,
                closed: AtomicBool::default(),
                reads: AtomicUsize::default(),
                writes: AtomicUsize::default(),
            })
        }
    }
    impl HubReader for Simulated {
        fn read(&self, method: ReadMethod, params: Value, _: Duration) -> Operation<'_, Value> {
            assert_eq!(method, ReadMethod::GetDevList);
            assert_eq!(params, json!({}));
            self.reads.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(self.devices.clone()) })
        }
    }
    impl Hub for Simulated {
        fn is_connected(&self) -> bool {
            !self.closed.load(Ordering::SeqCst)
        }
        fn close(&self) -> Operation<'_, ()> {
            self.closed.store(true, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
        fn write(&self, _: WriteMethod, _: Value, _: Duration) -> Operation<'_, Value> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(Value::Null) })
        }
    }

    #[test]
    fn configured_endpoint_is_pinned_before_login_and_dids_are_strict() {
        let url = Some("http://fixture.invalid");
        for bad in [
            "1234",
            "1111111111111111111",
            "1234a",
            " 12345",
            "12345\n",
            "１２３４５",
        ] {
            assert!(matches!(
                WebSocketConnector::new(url, Some(bad.into())),
                Err(Error::Invalid("MIJIA_TRUSTED_HUB_DID"))
            ));
        }
        for count in [5, 10, 18] {
            let connector = WebSocketConnector::new(url, Some("1".repeat(count))).unwrap();
            assert!(connector.target("http://fixture.invalid:80/").is_ok());
            for other in [
                "https://fixture.invalid",
                "http://other.invalid",
                "http://fixture.invalid:81",
                "http://fixture.invalid/path",
            ] {
                assert!(matches!(connector.target(other), Err(Error::Conflict(_))));
            }
        }
    }

    #[tokio::test]
    async fn only_a_matching_offline_hub_is_a_transient_disconnect() {
        let connector =
            WebSocketConnector::new(Some("http://fixture.invalid"), Some("12345".into())).unwrap();
        let offline = json!({"model":MODEL, "online":false});
        let client = Simulated::new(json!({"devList":{"12345":offline}}));
        assert!(matches!(
            connector.bind(client.clone()).await,
            Err(Error::Disconnected)
        ));
        assert!(!client.is_connected());
        for wrong in [
            json!({"devList":{"99999":offline}}),
            json!({"devList":{"12345":offline,"99999":offline}}),
            json!({"devList":{"12345":{"model":MODEL,"online":false,"did":"99999"}}}),
        ] {
            let client = Simulated::new(wrong);
            assert!(matches!(
                connector.bind(client.clone()).await,
                Err(Error::Conflict(_))
            ));
            assert!(!client.is_connected());
        }
    }

    #[tokio::test]
    async fn binding_needs_independent_configuration_and_a_unique_online_match() {
        let url = Some("http://fixture.invalid");
        let record = json!({"model":MODEL, "online":true});
        let inventory = json!({"devList":{"12345":record,"lamp":{"model":"test.lamp"}}});
        for (address, did) in [
            (None, Some("12345".into())),
            (url, None),
            (url, Some(String::new())),
        ] {
            let client = Simulated::new(inventory.clone());
            let hub = WebSocketConnector::new(address, did)
                .unwrap()
                .bind(client.clone())
                .await
                .unwrap();
            assert!(hub.identity().is_none());
            assert_eq!(client.reads.load(Ordering::SeqCst), 0);
            assert!(matches!(
                hub.write(WriteMethod::SaveGraph, json!({}), DEADLINE).await,
                Err(Error::NotSent(_))
            ));
            assert_eq!(client.writes.load(Ordering::SeqCst), 0);
        }
        let connector = WebSocketConnector::new(url, Some("12345".into())).unwrap();
        for wrong in [
            json!({}),
            json!({"devList":[]}),
            json!({"devList":{"99999":record}}),
            json!({"devList":{"12345":record,"99999":record}}),
            json!({"devList":{"12345":record,"other":null}}),
            json!({"devList":{"12345":{"model":"other","online":true}}}),
            json!({"devList":{"12345":{"model":MODEL,"online":false}}}),
            json!({"devList":{"12345":{"model":MODEL,"online":1}}}),
            json!({"devList":{"12345":{"model":MODEL,"online":true,"did":"99999"}}}),
        ] {
            let client = Simulated::new(wrong);
            assert!(connector.bind(client.clone()).await.is_err());
            assert!(!client.is_connected());
            assert_eq!(client.reads.load(Ordering::SeqCst), 1);
            assert_eq!(client.writes.load(Ordering::SeqCst), 0);
        }
        let client = Simulated::new(inventory.clone());
        let hub = connector.bind(client.clone()).await.unwrap();
        let key = hub.identity().unwrap();
        assert_eq!(client.reads.load(Ordering::SeqCst), 1);
        hub.write(WriteMethod::SaveGraph, json!({}), DEADLINE)
            .await
            .unwrap();
        assert_eq!(client.writes.load(Ordering::SeqCst), 1);
        let moved =
            WebSocketConnector::new(Some("http://replacement.invalid"), Some("12345".into()))
                .unwrap();
        assert_eq!(
            moved
                .bind(Simulated::new(inventory))
                .await
                .unwrap()
                .identity(),
            Some(key)
        );
        let other = WebSocketConnector::new(url, Some("99999".into())).unwrap();
        assert_ne!(
            other
                .bind(Simulated::new(json!({"devList":{"99999":record}})))
                .await
                .unwrap()
                .identity(),
            Some(key)
        );
    }

    #[tokio::test]
    async fn manual_pin_counts_only_other_hubs_of_the_pinned_model() {
        let mut roster = json!({"devList":{
            "12345":{"model":MODEL,"online":true},
            "12346":{"model":"xiaomi.router.rp02","online":true}
        }});
        for id in ["12345", "12346"] {
            let pin =
                WebSocketConnector::new(Some("http://fixture.invalid"), Some(id.into())).unwrap();
            assert_eq!(
                pin.bind(Simulated::new(roster.clone()))
                    .await
                    .unwrap()
                    .identity(),
                Some(hub_identity(id))
            );
            let mut duplicate = roster.clone();
            duplicate["devList"]["12347"] = roster["devList"][id].clone();
            assert!(matches!(
                pin.bind(Simulated::new(duplicate)).await,
                Err(Error::Conflict(_))
            ));
        }
        roster["devList"]["12345"]["online"] = json!(false);
        let pin =
            WebSocketConnector::new(Some("http://fixture.invalid"), Some("12345".into())).unwrap();
        assert!(matches!(
            pin.bind(Simulated::new(roster)).await,
            Err(Error::Disconnected)
        ));
    }

    #[tokio::test]
    async fn selected_router_can_share_a_roster_but_never_falls_back_to_standby() {
        let pin =
            WebSocketConnector::enrolled("10.0.0.3".parse().unwrap(), "12346".into()).unwrap();
        let mut roster = json!({"devList":{
            "12345":{"model":MODEL,"online":true},
            "12346":{"model":"xiaomi.router.rp02","online":true}
        }});
        assert_eq!(
            pin.bind(Simulated::new(roster.clone()))
                .await
                .unwrap()
                .identity(),
            Some(hub_identity("12346"))
        );
        for bad in [
            json!({"model":"xiaomi.router.rp02","online":false}),
            json!({"model":"other","online":true}),
            json!({"model":"xiaomi.router.rp02","online":true,"did":"12345"}),
        ] {
            roster["devList"]["12346"] = bad;
            assert!(pin.bind(Simulated::new(roster.clone())).await.is_err());
        }
    }

    type Socket = WebSocketStream<DuplexStream>;

    async fn pair() -> (Socket, Socket) {
        let (client, server) = tokio::io::duplex(4096);
        tokio::join!(
            WebSocketStream::from_raw_socket(client, Role::Client, None),
            WebSocketStream::from_raw_socket(server, Role::Server, None)
        )
    }

    async fn through_rounds(server: &mut Socket) {
        for (expected, reply) in [
            ("offer", "selected"),
            ("clientFirst", "serverFirst"),
            ("clientSecond", "serverSecond"),
        ] {
            assert_eq!(handshake_frame(server).await.unwrap(), wire_frame(expected));
            send(server, wire_frame(reply)).await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reference_frames_negotiate_both_orders_and_deliver_the_first_rpc() {
        for local_first in [false, true] {
            let (client, mut server) = pair().await;
            let peer = async {
                through_rounds(&mut server).await;
                let start = Instant::now();
                if !local_first {
                    send(&mut server, wire_frame("serverExchange"))
                        .await
                        .unwrap();
                }
                let response = handshake_frame(&mut server).await.unwrap();
                assert_eq!(response[0], protocol::SESSION_KEY);
                assert_eq!(response.len(), 45);
                assert_eq!(start.elapsed() >= Duration::from_secs(3), local_first);
                if local_first {
                    send(&mut server, wire_frame("serverExchange"))
                        .await
                        .unwrap();
                }
                send(&mut server, wire_frame("serverData")).await.unwrap();
            };
            let (result, ()) = tokio::join!(
                authenticate(
                    client,
                    FirstRound::fixture_begin,
                    FirstRound::fixture_accept
                ),
                peer
            );
            let mut connected = result.unwrap();
            assert_eq!(
                connected.receive().await.unwrap(),
                serde_json::json!({"id":7,"result":[]})
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unpinned_physical_adapter_cannot_send_a_write() {
        let (client, mut server) = pair().await;
        let peer = async {
            through_rounds(&mut server).await;
            send(&mut server, wire_frame("serverExchange"))
                .await
                .unwrap();
            assert_eq!(
                handshake_frame(&mut server).await.unwrap()[0],
                protocol::SESSION_KEY
            );
        };
        let (authenticated, ()) = tokio::join!(
            authenticate(
                client,
                FirstRound::fixture_begin,
                FirstRound::fixture_accept
            ),
            peer
        );
        let hub = WebSocketConnector::new(None, None)
            .unwrap()
            .bind(Client::spawn(authenticated.unwrap()))
            .await
            .unwrap();
        assert!(hub.is_connected());
        assert!(hub.identity().is_none());
        for method in [
            WriteMethod::SaveGraph,
            WriteMethod::ChangeGraphConfig,
            WriteMethod::DeleteGraph,
            WriteMethod::CreateVariable,
            WriteMethod::SetVariable,
            WriteMethod::DeleteVariable,
        ] {
            assert!(matches!(
                hub.write(method, serde_json::json!({}), DEADLINE).await,
                Err(Error::NotSent(_))
            ));
        }
        assert!(
            timeout(Duration::from_millis(1), receive(&mut server))
                .await
                .is_err()
        );
        hub.close().await.unwrap();
        assert!(!hub.is_connected());
    }

    #[tokio::test(start_paused = true)]
    async fn rejection_and_unexpected_frames_end_authentication_without_switching_order() {
        for rejected in [true, false] {
            let (client, mut server) = pair().await;
            let peer = async {
                through_rounds(&mut server).await;
                let reply = if rejected { "rejected" } else { "serverData" };
                send(&mut server, wire_frame(reply)).await.unwrap();
                assert!(matches!(
                    handshake_frame(&mut server).await,
                    Err(Error::Disconnected)
                ));
            };
            let start = Instant::now();
            let (result, ()) = tokio::join!(
                authenticate(
                    client,
                    FirstRound::fixture_begin,
                    FirstRound::fixture_accept
                ),
                peer
            );
            assert!(start.elapsed() < Duration::from_secs(3));
            if rejected {
                assert!(matches!(result, Err(Error::LoginRejected)));
            } else {
                assert!(matches!(result, Err(Error::Protocol(_))));
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn silence_after_local_exchange_is_a_timeout_not_a_rejected_login() {
        let (client, mut server) = pair().await;
        let peer = async {
            through_rounds(&mut server).await;
            let start = Instant::now();
            let local = handshake_frame(&mut server).await.unwrap();
            assert_eq!(local[0], protocol::SESSION_KEY);
            assert!(start.elapsed() >= Duration::from_secs(3));
            Instant::now()
        };
        let (result, sent) = tokio::join!(
            authenticate(
                client,
                FirstRound::fixture_begin,
                FirstRound::fixture_accept
            ),
            peer
        );
        assert!(sent.elapsed() >= DEADLINE);
        assert!(matches!(
            result,
            Err(Error::Timeout("gateway authentication"))
        ));
        assert!(matches!(
            handshake_frame(&mut server).await,
            Err(Error::Disconnected)
        ));
    }

    #[test]
    fn websocket_endpoint() {
        assert_eq!(
            endpoint("127.0.0.1:1234").unwrap().as_str(),
            "ws://127.0.0.1:1234/centrallinkws/"
        );
        assert_eq!(
            endpoint("https://hub.invalid/path/").unwrap().as_str(),
            "wss://hub.invalid/path/centrallinkws/"
        );
        for bad in [
            "",
            "http:///missing",
            "https://hub.invalid/path/?x=y",
            "https://hub.invalid/path/#section",
            "http://hub.invalid\\path",
            "http://hub.\tinvalid",
            "http://name@hub.invalid",
            "ftp://hub.invalid",
            "bad.local:123",
            "127.0.0.1:0",
        ] {
            assert!(endpoint(bad).is_err());
        }
    }
}
