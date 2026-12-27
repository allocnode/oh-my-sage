use super::*;
use mijia_service::telemetry::Reader;

pub(super) fn config() -> Value {
    json!({
        "hub_did":"42","parent":"123","host":"192.168.1.9","token":"0102030405060708090a0b0c0d0e0f10",
        "units":[{"did":"proxy.123.1","name":"West","roomName":"Room"}],
        "controls":[{"did":"proxy.123.1","siid":2,"piid":4}]
    })
}

pub(super) fn build(c: &Value) -> Result<Vrf> {
    Vrf::new(c.to_string().as_bytes(), "42")
}

pub(super) fn address(siid: u32, piid: u32) -> Address {
    Address::Property {
        did: "proxy.123.1".into(),
        siid,
        piid,
    }
}

#[test]
fn strict_config_and_hub_binding() {
    let cfg = config();
    let native = build(&cfg).unwrap();
    assert_eq!(native.parent(), "123");
    assert!(native.owns(&address(2, 3)));
    assert!(native.allows(&address(2, 4)));
    assert!(!native.allows(&address(2, 3)));
    let mut legacy = cfg.clone();
    legacy.as_object_mut().unwrap().remove("controls");
    assert!(!build(&legacy).unwrap().allows(&address(2, 4)));
    for (key, bad) in [
        ("host", json!("127.0.0.1")),
        ("host", json!("example.invalid")),
        ("host", json!("203.0.113.1")),
        ("host", json!("224.0.0.1")),
        ("port", json!(54321)),
        ("parent", json!("+123")),
        ("parent", json!("0123")),
        ("parent", json!("4294967296")),
        ("hub_did", json!("44")),
        ("token", json!("00000000000000000000000000000000")),
        ("token", json!("ffffffffffffffffffffffffffffffff")),
        ("token", json!("invalid")),
        ("units", json!([])),
        ("units", json!([cfg["units"][0], cfg["units"][0]])),
        ("controls", json!([cfg["controls"][0], cfg["controls"][0]])),
        ("controls", json!([{"did":"proxy.123.2","siid":2,"piid":4}])),
        ("controls", json!([{"did":"proxy.123.1","siid":2,"aiid":1}])),
        ("controls", json!([{"did":"proxy.123.1","siid":2,"piid":3}])),
    ] {
        let mut altered = cfg.clone();
        altered[key] = bad;
        assert!(build(&altered).is_err(), "{key}");
    }
    for bad in [
        "proxy.124.1",
        "proxy.123.1.x",
        "proxy.123.",
        "proxy.123.A",
        "123",
    ] {
        let mut altered = legacy.clone();
        altered["units"][0]["did"] = json!(bad);
        assert!(build(&altered).is_err());
    }
}

#[tokio::test]
async fn invalid_requests_fail_before_dispatch() {
    let mut v = build(&config()).unwrap();
    v.peer.loopback(0);
    for bad in [
        json!({"op":"control"}),
        json!({"op":"read"}),
        json!({"op":"vrf_read","did":"proxy.123.2"}),
        json!({"op":"vrf_read","host":"127.0.0.1"}),
        json!({"op":"vrf_read","did":1}),
    ] {
        assert!(matches!(v.fetch(bad).await, Err(Error::Invalid(_))));
    }
    for value in [json!(33), json!(15), json!(26.5), json!("25"), json!(true)] {
        assert!(matches!(
            v.write(&address(2, 4), &value).await,
            Err(Error::NotSent(_))
        ));
    }
    assert!(matches!(
        v.write(&address(2, 2), &json!(1)).await,
        Err(Error::NotSent(_))
    ));
    assert!(!valid((2, 1), &json!(1)));
    assert!(!valid((3, 2), &json!(true)));
    assert!(!valid((2, 2), &json!(4)));
    assert!(!valid((2, 4), &json!(15)));
    assert!(valid((2, 4), &json!(32.0)));
    assert!(!writable(2, 3));
    assert!(!writable(4, 2));
}
