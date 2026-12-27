use super::*;
use bytes::BytesMut;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rumqttc::v5::mqttbytes::{
    QoS,
    v5::{
        ConnAck, ConnectReturnCode, Packet, PubComp, PubRec, Publish, SubAck, SubscribeReasonCode,
    },
};
use rustls::{RootCertStore, ServerConfig, server::WebPkiClientVerifier};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

fn property() -> Address {
    Address::Property {
        did: "lamp".into(),
        siid: 2,
        piid: 1,
    }
}

#[test]
fn framed_utf8_and_truncated_or_duplicate_tlvs() {
    let speech = json!({"in":["米家"]});
    let packet = wire::encode(0x01020304, "nas/reply", &speech).unwrap();
    assert_eq!(&packet[..9], &[4, 0, 0, 0, 0, 4, 3, 2, 1]);
    assert_eq!(wire::decode(&packet), Some((Some(0x01020304), speech)));
    for size in 0..packet.len() {
        assert!(wire::decode(&packet[..size]).is_none());
    }
    assert!(wire::decode(&[packet.clone(), packet].concat()).is_none());
    assert!(wire::decode(&[255, 255, 255, 255, 2, 1]).is_none());
}

#[test]
fn roster_preserves_unknown_state_without_granting_capabilities() {
    let roster=wire::roster(&json!({"devList":{
        "unconfirmed":{"model":"fixture","urn":"fixture","specV2Access":true,"pushAvailable":true},
        "off":{"model":"fixture","urn":"fixture","online":0,"specV2Access":true,"pushAvailable":true},
        "missing":{"urn":"fixture","online":true,"specV2Access":true,"pushAvailable":true},
        "ok":{"model":"fixture","urn":"fixture","online":1,"specV2Access":true,"pushAvailable":true},
    }})).unwrap();
    assert_eq!(roster["unconfirmed"].online, None);
    assert_eq!(roster["off"].online, Some(false));
    assert_eq!(roster["missing"].model, None);
    assert_eq!(roster["ok"].online, Some(true));
    for did in ["unconfirmed", "off", "missing"] {
        assert!(!roster[did].read);
        assert!(!roster[did].push);
    }
}

#[test]
fn transient_event_is_strictly_addressed_and_never_carries_its_arguments() {
    let topic = "appMsg/notify/iot/button/event/5.2";
    let payload = json!({"did":"button","siid":5,"eiid":2,"arguments":[{"piid":1,"value":"private"}],"extra":"discard"});
    assert_eq!(
        wire::signal(topic, &payload),
        Some(json!({"did":"button","siid":5,"eiid":2,"source":"hub_signal"}))
    );
    for invalid in [
        json!({"did":"other","siid":5,"eiid":2}),
        json!({"did":"button","siid":5,"eiid":3}),
        json!({"did":"button","siid":0,"eiid":2}),
        json!({"did":"button","siid":5,"piid":2}),
        json!({"did":"button","siid":5,"eiid":2,"code":-1}),
    ] {
        assert!(wire::signal(topic, &invalid).is_none());
    }
}

#[test]
fn failed_reports_and_overlapping_namespaces_never_count_as_observations() {
    for (field, value) in [
        ("error", json!(null)),
        ("code", json!(1)),
        ("code", json!(-1)),
        ("code", json!("0")),
        ("aiid", json!(2)),
    ] {
        let mut property = json!({"did":"lamp","siid":2,"piid":1,"value":true});
        let mut event = json!({"did":"lamp","siid":2,"eiid":1});
        property[field] = value.clone();
        event[field] = value;
        assert!(wire::event("appMsg/notify/iot/lamp/property/2.1", &property).is_none());
        assert!(wire::signal("appMsg/notify/iot/lamp/event/2.1", &event).is_none());
    }
    let ambiguous = json!({"did":"lamp","siid":2,"piid":1,"eiid":1,"value":true});
    assert!(wire::event("appMsg/notify/iot/lamp/property/2.1", &ambiguous).is_none());
    assert!(wire::signal("appMsg/notify/iot/lamp/event/2.1", &ambiguous).is_none());
}

#[test]
fn strict_reply_correlation_and_device_routing() {
    let payload = json!({"did":"lamp","siid":2,"piid":1,"value":false});
    assert_eq!(
        wire::read_value(&json!({"value":false}), &payload),
        Some(json!(false))
    );
    assert!(wire::read_value(&json!({"value":true,"did":"other"}), &payload).is_none());
    assert!(wire::event("appMsg/notify/iot/lamp/property/2.1", &payload).is_some());
    assert!(wire::event("appMsg/notify/iot/lamp/property/2.2", &payload).is_none());
    assert!(wire::event("appMsg/notify/iot/other/property/2.1", &payload).is_none());
    let address = property();
    let response = json!({"id":7,"result":[{"did":"lamp","siid":2,"piid":1,"code":1}]});
    assert_eq!(wire::receipt(&response, &address, 7)["status"], "accepted");
    let rewritten = wire::receipt(&response, &address, 8);
    assert_eq!(rewritten["status"], "accepted");
    assert_eq!(rewritten["rpcIdRewritten"], true);
    for bad in [
        json!({"id":8,"result":[{"did":"lamp","code":0}]}),
        json!({"id":8,"result":[{"did":"lamp","siid":2,"piid":3,"code":0}]}),
        json!({"id":"invalid","result":[{"did":"lamp","siid":2,"piid":1,"code":0}]}),
        json!({"result":[{"did":"wrong","code":0}]}),
        json!({"result":[{"did":"lamp","siid":4,"code":0}]}),
        json!({"result":[{"did":"lamp","code":0},{"did":"lamp","code":0}]}),
        json!({"error":{"code":-1}}),
    ] {
        assert_eq!(wire::receipt(&bad, &address, 7)["status"], "uncertain");
    }
    let action = Address::Action {
        did: "speaker".to_owned(),
        siid: 7,
        aiid: 3,
    };
    let request = wire::command(
        json!({"op":"control","did":"speaker","siid":7,"aiid":3,"in":["文字"]}),
        9,
    );
    assert_eq!(request["rpc"]["method"], "action");
    assert_eq!(request["rpc"]["params"]["in"][0], "文字");
    assert_eq!(
        wire::receipt(&json!({"result":{"code":0}}), &action, 9)["status"],
        "accepted"
    );
    assert_eq!(
        wire::receipt(&json!({"result":{"code":0,"aiid":4}}), &action, 9)["status"],
        "uncertain"
    );
}

fn ca() -> CertifiedIssuer<'static, KeyPair> {
    let mut p = CertificateParams::default();
    p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    CertifiedIssuer::self_signed(p, KeyPair::generate().unwrap()).unwrap()
}

fn fixture() -> (Config, TlsAcceptor) {
    let issuer = ca();
    let sk = KeyPair::generate().unwrap();
    let ck = KeyPair::generate().unwrap();
    let server = CertificateParams::default()
        .signed_by(&sk, &issuer)
        .unwrap();
    let client = CertificateParams::default()
        .signed_by(&ck, &issuer)
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(issuer.der().clone()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .unwrap();
    let server_cfg = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(
            vec![server.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(sk.serialize_der()).into(),
        )
        .unwrap();
    let config = Config {
        addr: "10.0.0.8:8883".parse().unwrap(),
        hub_did: "456".into(),
        client_did: "123".into(),
        ca_pem: issuer.pem().into_bytes(),
        cert_pem: client.pem().into_bytes(),
        key_pem: Zeroizing::new(ck.serialize_pem().into_bytes()),
        server_cert_sha256: Sha256::digest(server.der()).into(),
        controls: grants(vec![property()]).unwrap(),
    };
    (config, TlsAcceptor::from(Arc::new(server_cfg)))
}

#[test]
fn bad_provisioning_fails_before_connect() {
    assert!(grants(vec![property(), property()]).is_err());
    let (mut cfg, _) = fixture();
    cfg.client_did = cfg.hub_did.clone();
    assert!(Mips::new(cfg).is_err());
    let (mut cfg, _) = fixture();
    cfg.addr = "192.0.2.1:8883".parse().unwrap();
    assert!(Mips::new(cfg).is_err());
    let (mut cfg, _) = fixture();
    cfg.server_cert_sha256 = [0; 32];
    assert!(Mips::new(cfg).is_err());
}

#[tokio::test]
async fn exact_pin_and_valid_chain_are_independently_mandatory() {
    for wrong_pin in [true, false] {
        let (mut cfg, acceptor) = fixture();
        if wrong_pin {
            cfg.server_cert_sha256[0] ^= 1;
        } else {
            cfg.ca_pem = ca().pem().into_bytes();
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connector = tokio_rustls::TlsConnector::from(tls::client(&cfg).unwrap().0);
        let (client, server) = tokio::join!(
            async {
                connector
                    .connect(addr.ip().into(), TcpStream::connect(addr).await.unwrap())
                    .await
            },
            async { acceptor.accept(listener.accept().await.unwrap().0).await }
        );
        assert!(client.is_err());
        assert!(server.is_err());
    }
}

// Only the synthetic broker owns this socket. It never connects to a gateway.
struct Broker {
    socket: TlsStream<TcpStream>,
    buffer: BytesMut,
}
impl Broker {
    async fn next(&mut self) -> Packet {
        loop {
            match Packet::read(&mut self.buffer, Some(wire::MAX as u32)) {
                Ok(p) => return p,
                Err(rumqttc::v5::mqttbytes::Error::InsufficientBytes(_)) => {
                    assert!(self.socket.read_buf(&mut self.buffer).await.unwrap() > 0)
                }
                Err(e) => panic!("invalid MQTT: {e:?}"),
            }
        }
    }
    async fn send(&mut self, p: Packet) {
        let mut buf = BytesMut::new();
        p.write(&mut buf, None).unwrap();
        self.socket.write_all(&buf).await.unwrap();
        self.socket.flush().await.unwrap();
    }
    async fn subscribe(&mut self, topic: &str) {
        self.subscribe_ack(topic, SubscribeReasonCode::Success(QoS::ExactlyOnce))
            .await;
    }
    async fn subscribe_ack(&mut self, topic: &str, grant: SubscribeReasonCode) {
        let Packet::Subscribe(s) = self.next().await else {
            panic!("expected subscribe")
        };
        assert_eq!(s.filters[0].path, topic);
        self.send(Packet::SubAck(SubAck {
            pkid: s.pkid,
            return_codes: vec![grant],
            properties: None,
        }))
        .await;
    }
    async fn rpc(&mut self, topic: &str) -> (u32, Value) {
        self.batch(topic, 1).await.pop().unwrap()
    }

    async fn batch(&mut self, topic: &str, count: usize) -> Vec<(u32, Value)> {
        let mut pending = HashSet::new();
        let mut result = Vec::new();
        while result.len() < count || !pending.is_empty() {
            match self.next().await {
                Packet::Publish(p) => {
                    assert_eq!(p.topic.as_ref(), topic.as_bytes());
                    assert!(!p.dup && !p.retain);
                    assert_eq!(p.qos, QoS::ExactlyOnce);
                    assert!(pending.insert(p.pkid));
                    assert!(result.len() < count);
                    let (id, v) = wire::decode(&p.payload).unwrap();
                    result.push((id.unwrap(), v));
                    self.send(Packet::PubRec(PubRec::new(p.pkid, None))).await;
                }
                Packet::PubRel(release) => {
                    assert!(pending.remove(&release.pkid));
                    self.send(Packet::PubComp(PubComp::new(release.pkid, None)))
                        .await;
                }
                _ => panic!("expected MQTT publish or release"),
            }
        }
        result
    }
    async fn publish(&mut self, topic: &str, mid: u32, v: Value) {
        self.send(Packet::Publish(Publish::new(
            topic,
            QoS::AtMostOnce,
            wire::encode(mid, "master/reply", &v).unwrap(),
            None,
        )))
        .await;
    }
    async fn start(listener: &TcpListener, acceptor: &TlsAcceptor) -> Self {
        Self::start_with_event_grant(
            listener,
            acceptor,
            SubscribeReasonCode::Success(QoS::ExactlyOnce),
        )
        .await
    }
    async fn start_with_event_grant(
        listener: &TcpListener,
        acceptor: &TlsAcceptor,
        event_grant: SubscribeReasonCode,
    ) -> Self {
        Self::with_device(
            listener,
            acceptor,
            event_grant,
            "lamp",
            "pmfbj.light.xsx340",
        )
        .await
    }
    async fn with_device(
        listener: &TcpListener,
        acceptor: &TlsAcceptor,
        event_grant: SubscribeReasonCode,
        did: &str,
        model: &str,
    ) -> Self {
        let (tcp, _) = listener.accept().await.unwrap();
        tcp.set_nodelay(true).unwrap();
        let socket = acceptor.accept(tcp).await.unwrap();
        assert!(socket.get_ref().1.peer_certificates().is_some());
        let mut b = Self {
            socket,
            buffer: BytesMut::new(),
        };
        let Packet::Connect(c, None, None) = b.next().await else {
            panic!("expected connect")
        };
        assert_eq!(c.client_id, "123");
        assert!(c.clean_start);
        b.send(Packet::ConnAck(ConnAck {
            session_present: false,
            code: ConnectReturnCode::Success,
            properties: None,
        }))
        .await;
        b.subscribe("123/#").await;
        b.subscribe(wire::CHANGES).await;
        let (id, v) = b.rpc(wire::ROSTER).await;
        assert_eq!(v, json!({}));
        b.publish("123/reply",id,json!({"devList":{(did):{"model":model,"urn":"fixture","online":true,"specV2Access":true,"pushAvailable":true}}})).await;
        b.subscribe(&format!("master/appMsg/notify/iot/{did}/property/#"))
            .await;
        b.subscribe_ack(
            &format!("master/appMsg/notify/iot/{did}/event/#"),
            event_grant,
        )
        .await;
        b
    }
}

#[tokio::test]
async fn partial_event_registration_is_visible_and_cannot_accept_ungranted_signal() {
    let (cfg, acceptor) = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut reader = Mips::new(cfg).unwrap();
    let mut local = MqttOptions::new("123", "127.0.0.1", listener.local_addr().unwrap().port());
    local.set_transport(reader.options.transport());
    reader.options = local;
    // No property poll and no Geek connection is needed to start the service.
    reader.start();
    let mut broker = timeout(
        Duration::from_secs(5),
        Broker::start_with_event_grant(&listener, &acceptor, SubscribeReasonCode::NotAuthorized),
    )
    .await
    .unwrap();
    let snapshot = reader.fetch(json!({"op":"routes"})).await.unwrap();
    assert_eq!(snapshot["subscriptionsVerified"], false);
    assert_eq!(snapshot["subscriptions"], 1);
    assert_eq!(snapshot["signalSubscriptions"], 0);
    let server = async {
        broker
            .publish(
                "123/appMsg/notify/iot/lamp/event/2.7",
                1,
                json!({"did":"lamp","siid":2,"eiid":7}),
            )
            .await;
        let (id, _) = broker.rpc(wire::READ).await;
        broker.publish("123/reply", id, json!({"value":true})).await;
    };
    let consumer = async {
        for items in [
            json!([]),
            json!([property(), property()]),
            json!([{"did":"lamp","siid":2,"piid":1,"value":true}]),
            json!([{"did":"lamp","siid":2,"aiid":1}]),
        ] {
            assert!(matches!(
                reader.fetch(json!({"op":"read","items":items})).await,
                Err(Error::Invalid(_))
            ));
        }
        let read = reader
            .fetch(json!({"op":"read","items":[property()]}))
            .await
            .unwrap();
        assert_eq!(read["items"][0]["value"], true);
        let signals = reader.fetch(json!({"op":"signals"})).await.unwrap();
        assert_eq!(signals["items"], json!([]));
    };
    timeout(Duration::from_secs(5), async {
        tokio::join!(server, consumer);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mutual_tls_roster_push_control_readback_and_no_replay() {
    let (cfg, acceptor) = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut reader = Mips::new(cfg).unwrap();
    let action = Address::Action {
        did: "speaker".into(),
        siid: 1,
        aiid: 1,
    };
    reader.grants.insert(action.clone());
    assert!(reader.allows(&action));
    // An explicit action grant must never let the property bridge invoke it.
    assert!(matches!(
        reader.set(action, json!(1), "stale").await,
        Err(Error::NotSent(
            "MIPS property grant and scalar value required"
        ))
    ));
    // Replace the private production address with the isolated loopback endpoint.
    let mut local = MqttOptions::new("123", "127.0.0.1", listener.local_addr().unwrap().port());
    local.set_transport(reader.options.transport());
    reader.options = local;
    let broker = async {
        let mut b = Broker::start(&listener, &acceptor).await;
        let (id, q) = b.rpc(wire::READ).await;
        assert_eq!(q, json!(property()));
        b.publish("123/reply", id.wrapping_add(1), json!({"value":"foreign"}))
            .await;
        b.publish(
            "123/appMsg/notify/iot/lamp/event/2.7",
            4,
            json!({"did":"lamp","siid":2,"eiid":7,"arguments":[{"piid":3,"value":"secret"}]}),
        )
        .await;
        b.publish(
            "123/appMsg/notify/iot/lamp/property/2.1",
            5,
            json!({"did":"lamp","siid":2,"piid":1,"value":false}),
        )
        .await;
        b.publish("123/reply", id, json!({"value":false})).await;
        let (id, write) = b.rpc(wire::RPC).await;
        assert_eq!(write["rpc"]["method"], "set_properties");
        assert_eq!(write["rpc"]["params"][0]["value"], true);
        let receipt = json!({"did":"lamp","siid":2,"piid":1,"code":0});
        // A response with another envelope MID must have no effect,
        // even when the payload matches the original JSON-RPC id.
        b.publish(
            "123/reply",
            id.wrapping_add(15),
            json!({"id":write["rpc"]["id"],"error":{"code":-1}}),
        )
        .await;
        b.publish(
            "123/reply",
            id,
            json!({"id":id.wrapping_add(13),"result":[receipt],"exe_time":5}),
        )
        .await;
        let (id, _) = b.rpc(wire::READ).await;
        b.publish("123/reply", id, json!({"value":true})).await;
        // Drop the second command after dispatch and before its reply.
        let _ = b.rpc(wire::RPC).await;
        drop(b);
        let mut next = Broker::start(&listener, &acceptor).await;
        // The control coordinator might attempt a read to reconcile, never a write.
        loop {
            let mut scratch = [0u8; 1];
            if next.socket.read(&mut scratch).await.unwrap_or(0) == 0 {
                break;
            }
            next.buffer.extend_from_slice(&scratch);
            let (id, _) = next.rpc(wire::READ).await;
            next.publish("123/reply", id, json!({"value":false})).await;
        }
    };
    let caller = async {
        assert_eq!(reader.status(), "idle");
        let routes = reader.fetch(json!({"op":"routes"})).await.unwrap();
        assert_eq!(reader.status(), "ready");
        assert_eq!(routes["devices"][0]["hubRead"], true);
        assert_eq!(routes["devices"][0]["online"], true);
        assert_eq!(routes["devices"][0]["model"], "pmfbj.light.xsx340");
        assert_eq!(routes["subscriptions"], 1);
        assert_eq!(routes["signalSubscriptions"], 1);
        assert_eq!(routes["expectedSubscriptions"], 1);
        assert_eq!(routes["subscriptionsVerified"], true);
        let read = reader
            .fetch(json!({"op":"read","items":[property()]}))
            .await
            .unwrap();
        assert_eq!(read["items"][0]["value"], false);
        let events = reader.fetch(json!({"op":"events"})).await.unwrap();
        assert_eq!(events["items"][0]["source"], "hub_event");
        assert_eq!(events["items"][0]["value"], false);
        assert_eq!(events["items"].as_array().unwrap().len(), 1);
        let signals = reader.fetch(json!({"op":"signals"})).await.unwrap();
        assert_eq!(signals["items"].as_array().unwrap().len(), 1);
        assert_eq!(signals["items"][0]["source"], "hub_signal");
        assert_eq!(signals["items"][0]["eiid"], 7);
        assert!(signals["items"][0]["observedAt"].as_u64().unwrap() > 0);
        assert_eq!(signals["items"][0]["eventId"], signals["cursor"]);
        assert!(signals["items"][0].get("arguments").is_none());
        assert_ne!(signals["cursor"], events["cursor"]);
        let prefix = |page: &Value| {
            page["cursor"]
                .as_str()
                .unwrap()
                .split_once('.')
                .unwrap()
                .0
                .to_owned()
        };
        let tag = prefix(&signals);
        let epoch = tag.as_str();
        assert!(epoch.starts_with('s'));
        for stale in ["", "stale", &prefix(&events)] {
            assert!(matches!(
                reader.set(property(), json!(true), stale).await,
                Err(Error::NotSent("MIPS session changed"))
            ));
        }
        for invalid in [
            Address::Property {
                did: "other".into(),
                siid: 2,
                piid: 1,
            },
            Address::Property {
                did: "lamp".into(),
                siid: 2,
                piid: 2,
            },
            Address::Action {
                did: "lamp".into(),
                siid: 2,
                aiid: 1,
            },
        ] {
            assert!(matches!(
                reader.set(invalid, json!(true), epoch).await,
                Err(Error::NotSent(_))
            ));
        }
        assert!(matches!(
            reader.set(property(), json!({"bad":true}), epoch).await,
            Err(Error::NotSent(_))
        ));
        let result = reader.set(property(), json!(true), epoch).await.unwrap();
        assert_eq!(result["status"], "accepted");
        let read = reader
            .fetch(json!({"op":"read","items":[property()]}))
            .await
            .unwrap();
        assert_eq!(read["items"][0]["value"], true);
        let result = reader.set(property(), json!(false), epoch).await.unwrap();
        assert_eq!(result["status"], "uncertain");
        let refreshed = reader
            .fetch(json!({"op":"events","cursor":events["cursor"]}))
            .await
            .unwrap();
        assert!(refreshed["items"].as_array().unwrap().is_empty());
        assert_eq!(refreshed["gap"], true);
        assert!(matches!(
            reader.set(property(), json!(true), epoch).await,
            Err(Error::NotSent("MIPS session changed"))
        ));
        reader.lease.expire();
        assert_eq!(reader.status(), "certificate_expired");
        assert!(!reader.allows(&property()));
        assert!(matches!(
            reader.set(property(), json!(true), epoch).await,
            Err(Error::NotSent(_))
        ));
        assert!(reader.fetch(json!({"op":"routes"})).await.is_err());
        reader.retire();
        assert_eq!(reader.status(), "retired");
        assert!(reader.fetch(json!({"op":"routes"})).await.is_err());
    };
    timeout(Duration::from_secs(15), async {
        tokio::join!(caller, broker);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn local_presets_pin_model_and_grant_then_read_back_one_dispatch() {
    use crate::camera::presets::access_bound;
    const DID: &str = "42";
    const MODEL: &str = "xiaomi.camera.pc02";
    let (mut cfg, acceptor) = fixture();
    cfg.controls = grants(vec![Address::Property {
        did: DID.into(),
        siid: 10,
        piid: 2,
    }])
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = Mips::new(cfg).unwrap();
    let mut local = MqttOptions::new("123", "127.0.0.1", listener.local_addr().unwrap().port());
    local.set_transport(client.options.transport());
    client.options = local;
    let caller = async move {
        client.fetch(json!({"op":"routes"})).await.unwrap();
        let hub = Central::isolated(client);
        let args = json!({"op":"goto","index":2,"execute":true});
        assert!(
            access_bound(&hub, DID, MODEL, "goto", &args, false)
                .await
                .is_err()
        );
        assert!(
            access_bound(&hub, DID, "xiaomi.camera.083ac1", "goto", &args, true)
                .await
                .is_err()
        );
        let add = json!({"name":"B","angle":11,"elevation":10,"execute":true});
        assert!(
            access_bound(&hub, DID, MODEL, "add", &add, true)
                .await
                .is_err()
        );
        let result = access_bound(&hub, DID, MODEL, "goto", &args, true)
            .await
            .unwrap();
        assert_eq!(result["status"], "verified");
        assert_eq!(result["activeIndex"], 2);
        assert_eq!(result["transport"], "native_mips");
    };
    let server = async {
        let mut b = Broker::with_device(
            &listener,
            &acceptor,
            SubscribeReasonCode::Success(QoS::ExactlyOnce),
            DID,
            MODEL,
        )
        .await;
        for stage in 0..3 {
            if stage == 2 {
                let (id, write) = b.rpc(wire::RPC).await;
                assert_eq!(write["rpc"]["method"], "set_properties");
                assert_eq!(
                    write["rpc"]["params"],
                    json!([{"did":DID,"siid":10,"piid":2,"value":2}])
                );
                b.publish("123/reply",id,json!({"id":write["rpc"]["id"],"result":[{"did":DID,"siid":10,"piid":2,"code":0}]})).await;
            }
            for (id, query) in b.batch(wire::READ, 2).await {
                assert_eq!(query["did"], DID);
                assert_eq!(query["siid"], 10);
                let value = match query["piid"].as_u64() {
                    Some(1) => json!(r#"[{"idx":2,"location":4,"name":"QQ==","pos":"[10,20]"}]"#),
                    Some(2) => json!(if stage == 2 { 2 } else { 0 }),
                    _ => panic!("unexpected camera property"),
                };
                b.publish("123/reply", id, json!({"value":value})).await;
            }
        }
        // Keep the socket open until the final reply has been consumed.
        let mut data = [0u8; 1];
        assert_eq!(b.socket.read(&mut data).await.unwrap_or(0), 0);
    };
    timeout(Duration::from_secs(10), async {
        tokio::join!(caller, server);
    })
    .await
    .unwrap();
}
