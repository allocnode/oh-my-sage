use super::*;
use crate::vrf::{
    Vrf,
    tests::{address, build, config},
};
use mijia_service::telemetry::Reader;
use std::net::SocketAddr;
use tokio::task::JoinHandle;

fn peer() -> Peer {
    Peer::new(
        Ipv4Addr::LOCALHOST,
        123,
        Zeroizing::new(std::array::from_fn(|i| i as u8 + 1)),
    )
}

const STAMP: u32 = 1_700_000_010;
const ID: u32 = 123_456_789;

// Independent fixture generated with Python cryptography, PKCS7, JSON+NUL.
#[test]
fn matches_reference_frames_and_refuses_invalid_responses() {
    let p = peer();
    let msg = json!({"id":ID,"method":"get_properties","params":[{"did":"proxy.123.1","siid":2,"piid":1}]});
    let sent = p.encode(STAMP, &msg).unwrap();
    assert_eq!(
        hex::encode(sent),
        concat!(
            "21310080000000000000007b6553f10a4c4de0304120752f3410be3bc6a09949",
            "e28aaeacd97510cc0585ac366eb8acf6322c539cfd5de0a3620dc2a47e0d8d8c",
            "2ebf7451dca5d8d497ed4b6cddd1822a356798e3cfda981b8f7f3177d25bbf3f",
            "ae3cb0bcfae17a47d26f44748f8badfc960ed022e7b497be997e0fd2a7429848"
        )
    );
    let raw = hex::decode(concat!(
        "21310080000000000000007b6553f10adc3ddc3aa699182be681b4396f409b8a",
        "e28aaeacd97510cc0585ac366eb8acf655a68b1d8d348f51408b7cc796d5acd2",
        "573679d3f860333a3d687429cb3cc8b4a2452fd7831b26e7b07ba499a0bcbb53",
        "8cb774c439fff56cd7daedcc42e0ce906cf9001a212375dc901ca558b3fbe925"
    ))
    .unwrap();
    let reply = p.reply(ID, STAMP, &mut raw.clone()).unwrap();
    assert_eq!(reply[0].value, Some(json!(false)));
    for index in [0, 3, 9, 17, 50] {
        let mut bad = raw.clone();
        bad[index] ^= 1;
        assert!(p.reply(ID, STAMP, &mut bad).is_err());
    }
    for len in [0, 1, 4, 10, 31, 32, 33, 127] {
        assert!(p.reply(ID, STAMP, &mut raw[..len].to_vec()).is_err());
    }
    assert!(p.reply(ID + 1, STAMP, &mut raw.clone()).is_err());
    assert!(p.reply(ID, STAMP - 20, &mut raw.clone()).is_err());
}

async fn recv(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut data = vec![0; MAX_RESPONSE];
    let (len, remote) = timeout(Duration::from_secs(4), socket.recv_from(&mut data))
        .await
        .unwrap()
        .unwrap();
    data.truncate(len);
    (data, remote)
}

async fn mock(mode: &'static str) -> (Vrf, JoinHandle<usize>) {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mut cfg = config();
    if mode == "read" {
        cfg["units"]
            .as_array_mut()
            .unwrap()
            .push(json!({"did":"proxy.123.2","name":"East","roomName":"Study"}));
    }
    let mut vrf = build(&cfg).unwrap();
    vrf.peer.loopback(socket.local_addr().unwrap().port());
    let task = tokio::spawn(async move {
        let server = peer();
        let (hello, from) = recv(&socket).await;
        assert_eq!(&hello[..4], &[0x21, 0x31, 0, 32]);
        assert_eq!(hello[4..], [0xff; 28]);
        let mut answer = [0; 32];
        answer[..4].copy_from_slice(&hello[..4]);
        let parent = if mode == "wrong_parent" {
            124u32
        } else {
            123u32
        };
        answer[8..12].copy_from_slice(&parent.to_be_bytes());
        answer[12..16].copy_from_slice(&STAMP.to_be_bytes());
        socket.send_to(&answer, from).await.unwrap();
        let mut writes = 0;
        let requests = match mode {
            "wrong_parent" => 0,
            "foreign_unit" | "bad_preflight" | "partial" | "stale" | "unchanged" => 1,
            _ => 2,
        };
        for i in 0..requests {
            let (mut frame, remote) = recv(&socket).await;
            assert_eq!(remote, from);
            let msg: Value =
                serde_json::from_slice(server.payload(STAMP, &mut frame).unwrap()).unwrap();
            let mut rows = msg["params"].as_array().unwrap().clone();
            let id = &msg["id"];
            if i == 0 || mode == "read" {
                assert_eq!(msg["method"], "get_properties");
                if mode == "read" || mode == "partial" {
                    assert_eq!(rows.len(), 6);
                    for (row, v) in rows.iter_mut().zip([
                        json!(false),
                        json!(1),
                        json!(0),
                        json!(24.0),
                        json!(1),
                        json!(20),
                    ]) {
                        assert_eq!(
                            row["did"],
                            if i == 0 { "proxy.123.1" } else { "proxy.123.2" }
                        );
                        row["value"] = v;
                        row["code"] = json!(0);
                    }
                    if mode == "partial" {
                        rows[2]["code"] = json!(-704042000);
                        rows[5]["value"] = json!("21");
                    }
                } else {
                    assert_eq!(rows, vec![json!({"did":"proxy.123.1","siid":2,"piid":4})]);
                    rows[0]["value"] = json!(24);
                    rows[0]["code"] = json!(0);
                    if mode == "foreign_unit" {
                        rows[0]["did"] = json!("proxy.123.9");
                    }
                }
            } else {
                assert_eq!(msg["method"], "set_properties");
                assert_eq!(
                    rows,
                    vec![json!({"did":"proxy.123.1","siid":2,"piid":4,"value":26})]
                );
                writes += 1;
                if mode == "lost" {
                    let mut buf = [0; 1024];
                    assert!(
                        timeout(
                            RPC_TIMEOUT + Duration::from_millis(100),
                            socket.recv_from(&mut buf)
                        )
                        .await
                        .is_err()
                    );
                    return writes;
                }
                rows[0]["code"] = json!(if mode == "rejected" { -4004 } else { 0 });
                if mode == "wrong_receipt" {
                    rows[0]["piid"] = json!(2);
                }
            }
            let mut reply = server
                .encode(STAMP, &json!({"id":id,"result":rows}))
                .unwrap();
            if mode == "bad_preflight" {
                reply[16] ^= 1;
            }
            socket.send_to(&reply, from).await.unwrap();
        }
        let mut pending = [0; 1024];
        assert!(
            timeout(Duration::from_millis(30), socket.recv_from(&mut pending))
                .await
                .is_err()
        );
        writes
    });
    (vrf, task)
}

#[tokio::test]
async fn equivalent_live_reads_share_one_physical_query() {
    let (vrf, server) = mock("read").await;
    let (a, b) = tokio::join!(
        vrf.fetch(json!({"op":"vrf_read"})),
        vrf.fetch(json!({"op":"vrf_read"}))
    );
    let result = a.unwrap();
    assert_eq!(result, b.unwrap());
    assert_eq!(result["devices"][1]["online"], true);
    assert_eq!(server.await.unwrap(), 0);
    assert_eq!(vrf.audit()["readBatches"], 1);
    assert_eq!(vrf.audit()["coalescedReads"], 1);
}
#[tokio::test]
async fn lost_observation_gets_one_read_only_retry_on_new_socket() {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mut vrf = build(&config()).unwrap();
    vrf.peer.loopback(socket.local_addr().unwrap().port());
    let server = tokio::spawn(async move {
        let s = peer();
        let mut first = None;
        for index in 0..2 {
            let (hello, remote) = recv(&socket).await;
            assert_eq!(&hello[..4], &[0x21, 0x31, 0, 32]);
            if let Some(prior) = first {
                assert_ne!(prior, remote)
            }
            first = Some(remote);
            let mut answer = [0; 32];
            answer[..4].copy_from_slice(&hello[..4]);
            answer[8..12].copy_from_slice(&123u32.to_be_bytes());
            answer[12..16].copy_from_slice(&STAMP.to_be_bytes());
            socket.send_to(&answer, remote).await.unwrap();
            let (mut raw, from) = recv(&socket).await;
            assert_eq!(from, remote);
            let q: Value = serde_json::from_slice(s.payload(STAMP, &mut raw).unwrap()).unwrap();
            assert_eq!(q["method"], "get_properties");
            if index == 0 {
                continue;
            }
            let mut result = q["params"].as_array().unwrap().clone();
            for (r, v) in result.iter_mut().zip([
                json!(false),
                json!(1),
                json!(0),
                json!(26),
                json!(2),
                json!(21),
            ]) {
                assert_eq!(r["did"], "proxy.123.1");
                r["code"] = json!(0);
                r["value"] = v;
            }
            socket
                .send_to(
                    &s.encode(STAMP, &json!({"id":q["id"],"result":result}))
                        .unwrap(),
                    from,
                )
                .await
                .unwrap();
        }
    });
    let value = vrf.fetch(json!({"op":"vrf_read"})).await.unwrap();
    server.await.unwrap();
    assert_eq!(value["devices"][0]["values"]["4/2"], 21);
    assert!(value["devices"][0].get("error").is_none());
    let stats = vrf.audit();
    assert_eq!(stats["retries"], 1);
    assert_eq!(stats["recovered"], 1);
    assert_eq!(stats["incompleteBatches"], 0);
}

#[tokio::test]
async fn direct_reads_preserve_unit_boundaries_and_partial_results() {
    let (v, s) = mock("read").await;
    let all = v.fetch(json!({"op":"vrf_read"})).await.unwrap();
    assert_eq!(all["devices"].as_array().unwrap().len(), 2);
    assert_eq!(all["devices"][1]["name"], "East");
    assert_eq!(all["devices"][0]["values"]["2/1"], false);
    assert_eq!(all["devices"][0]["values"]["2/4"], 24.0);
    assert_eq!(all["transport"], "native_miio");
    assert_eq!(all["parent"], "123");
    assert_eq!(s.await.unwrap(), 0);
    let (v, s) = mock("partial").await;
    let partial = v
        .fetch(json!({"op":"vrf_read","did":"proxy.123.1"}))
        .await
        .unwrap();
    assert_eq!(
        partial["devices"][0]["values"].as_object().unwrap().len(),
        4
    );
    assert_eq!(partial["devices"][0]["error"], "incomplete_properties");
    assert_eq!(s.await.unwrap(), 0);
}

#[tokio::test]
async fn parent_and_child_proof_precede_any_control() {
    for mode in ["wrong_parent", "foreign_unit", "bad_preflight"] {
        let (v, s) = mock(mode).await;
        assert!(matches!(
            v.write(&address(2, 4), &json!(26)).await,
            Err(Error::NotSent(_))
        ));
        assert_eq!(s.await.unwrap(), 0);
    }
}

#[tokio::test]
async fn same_socket_preflight_catches_stale_automation_and_avoids_noops() {
    for (mode, before, value, expected) in [
        ("stale", 25, 26, "rejected"),
        ("unchanged", 24, 24, "unchanged"),
        ("ok", 24, 26, "accepted"),
    ] {
        let (v, s) = mock(mode).await;
        let report = v
            .write_if(&address(2, 4), &json!(value), Some(&json!(before)))
            .await
            .unwrap();
        assert_eq!(report["status"], expected);
        assert_eq!(s.await.unwrap(), usize::from(mode == "ok"));
    }
}

#[tokio::test]
async fn one_send_even_on_ambiguous_receipts() {
    for (mode, expected) in [
        ("ok", "accepted"),
        ("rejected", "rejected"),
        ("wrong_receipt", "uncertain"),
        ("lost", "uncertain"),
    ] {
        let (v, s) = mock(mode).await;
        let result = v.write(&address(2, 4), &json!(26)).await.unwrap();
        assert_eq!(result["status"], expected);
        assert_eq!(s.await.unwrap(), 1);
    }
}
