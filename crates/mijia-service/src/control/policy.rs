//! A model specification describes what exists. It never grants permission.
//! Only these model/service/field combinations can be paired for this release.

use mijia_rules::validation::accepts_literal;
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub(super) enum Rule {
    Bool,
    OffOnly,
    Number(i64, i64),
    Modes,
    Single,
    Media,
    Speech,
}

fn contains(port: &Value, key: &str) -> bool {
    port["access"]
        .as_array()
        .is_some_and(|a| a.iter().any(|k| k == key))
}

pub(super) fn group(model: &str) -> bool {
    model == "mijia.light.group3"
}

fn family(model: &str, expected: &str) -> bool {
    let mut parts = model.split('.');
    matches!((parts.next(),parts.next(),parts.next(),parts.next()), (Some(vendor),Some(kind),Some(product),None) if !vendor.is_empty() && !product.is_empty() && kind == expected)
}

fn property(model: &str, service: &str, name: &str, standard: bool) -> Option<Rule> {
    use Rule::*;
    let light =
        standard && family(model, "light") && !model.rsplit('.').next()?.starts_with("group");
    let speaker = standard && family(model, "wifispeaker");
    Some(match (model, service, name) {
        (m, "light", n)
            if light
                || matches!(
                    m,
                    "pmfbj.light.xsx340"
                        | "pmfbj.light.xsx341"
                        | "mijia.light.group3"
                        | "hoto.light.lamp"
                        | "yeelink.light.bslamp2"
                        | "yeelink.light.lamp22"
                ) =>
        {
            match n {
                "on" => Bool,
                "brightness" => Number(1, 100),
                "color-temperature" => Number(1000, 10000),
                "color" => Number(0, 0xffffff),
                "mode" => Modes,
                _ => return None,
            }
        }
        ("xiaomi.switch.w1" | "zimi.switch.dhkg01" | "linp.switch.s5db", "switch", "on") => Bool,
        ("hipc.plug.m1" | "cuco.plug.v3", "switch", "on") => Single,
        (m, "speaker", "volume") if speaker || m == "xiaomi.wifispeaker.oh2p" => Number(0, 60),
        (m, "speaker", "mute") if speaker || m == "xiaomi.wifispeaker.oh2p" => Bool,
        ("topwit.bhf_light.rz01", "light", "on") => Bool,
        ("topwit.bhf_light.rz01", "ptc-bath-heater", "blow" | "ventilation") => Bool,
        // No verified hardware timer for heating on this model.
        ("topwit.bhf_light.rz01", "ptc-bath-heater", "heating") => OffOnly,
        ("topwit.bhf_light.rz01", "ventilation-cnt-down", "ventilation-cnt-down") => {
            Number(1, 3600)
        }
        ("xiaomi.pet_waterer.70m2", "pet-drinking-fountain", "mode") => Modes,
        ("xiaomi.pet_waterer.70m2", "pet-drinking-fountain", "out-water-interval") => {
            Number(15, 120)
        }
        ("xiaomi.pet_waterer.70m2", "no-disturb", "no-disturb") => Bool,
        ("xiaomi.pet_waterer.70m2", "physical-controls-locked", "physical-controls-locked") => Bool,
        (
            "xiaomi.pet_waterer.70m2",
            "pet-waterer-costom",
            "time-period-start" | "time-period-end",
        ) => Number(0, 86399),
        _ => return None,
    })
}

// These settings share names across unrelated services. Require the actual
// typed address as well as the model, so an updated spec cannot silently
// redirect an existing grant (notably the two HDR ports and two chimes).
fn paired_settings(model: &str, port: &Value) -> Option<Rule> {
    const PRO: &str = "chuangmi.camera.061a01";
    const ZOOM: &str = "xiaomi.camera.083ac1";
    const MAX: &str = "xiaomi.camera.pc02";
    const BELL: &str = "midr.cateye.sd400";

    let field = (port["serviceName"].as_str()?, port["name"].as_str()?);
    let address = (port["siid"].as_u64()?, port["piid"].as_u64()?);
    let dtype = port["dtype"].as_str()?;
    // Keep the model's actual labels. The on/off codes for night vision
    // are reversed on some devices. Do not translate labels to constants.
    let choices = |codes: &[u64]| {
        let list = port["list"].as_array()?;
        (list.len() == codes.len() && codes.iter().all(|c| list.iter().any(|v| v["value"] == *c)))
            .then_some(Rule::Modes)
    };
    let numeric = |min: i64, max: i64| {
        let range = &port["range"];
        (range["min"] == min && range["max"] == max && range["step"] == 1)
            .then_some(Rule::Number(min.max(1), max))
    };

    match (model, field, address, dtype) {
        (PRO | ZOOM | MAX, ("camera-control", "night-shot"), (2, 3), "uint8")
        | (BELL, ("video-doorbell", "night-shot"), (2, 3), "uint8")
        | (PRO, ("camera-control", "hdr-mode"), (2, 15), "uint8")
        | (MAX, ("filter-mode", "filter-mode"), (29, 1), "uint8")
        | (BELL, ("ambient-light", "brightness"), (12, 2), "uint8") => choices(&[0, 1, 2]),
        (BELL, ("video-doorbell", "ringtone"), (2, 7), "uint8")
        | (BELL, ("receiver", "ringtone"), (9, 1), "uint8") => choices(&[1, 2, 3]),
        (PRO | ZOOM | MAX, ("camera-control", "time-watermark"), (2, 4), "bool")
        | (PRO | ZOOM | MAX, ("camera-control", "glimmer-full-color"), (2, 6), "bool")
        | (PRO, ("camera-control", "hdr-mode"), (2, 13), "bool")
        | (MAX, ("camera-control", "hdr-mode"), (2, 11), "bool")
        | (MAX, ("camera-control", "wdr-mode"), (2, 5), "bool")
        | (PRO | ZOOM, ("camera-control", "image-distortion-correction"), (2, 14), "bool")
        | (MAX, ("camera-control", "image-distortion-correction"), (2, 13), "bool")
        | (BELL, ("video-doorbell", "image-distortion-correction"), (2, 5), "bool")
        | (BELL, ("video-doorbell", "time-watermark"), (2, 4), "bool")
        | (BELL, ("ambient-light", "on"), (12, 1), "bool")
        | ("yeelink.remote.contrl", ("settings", "quick-mode"), (4, 1), "bool")
        | ("xiaomi.gateway.hub1", ("indicator-light", "on"), (3, 1), "bool") => Some(Rule::Bool),
        // Tracking can move a lens. Exclude it from every scene, including
        // saved scenes that happen to contain just one command.
        (PRO | ZOOM, ("camera-control", "human-tracking"), (2, 11), "bool")
        | (MAX, ("camera-control", "human-tracking"), (2, 9), "bool") => Some(Rule::Single),
        (ZOOM, ("camera-control", "zoom-ratio"), (2, 21), "uint8") => numeric(10, 90),
        (MAX, ("camera-control", "zoom-ratio"), (2, 20), "uint8") => numeric(10, 120),
        // Do not permit silent volume on a doorbell or camera.
        (PRO | MAX, ("speaker", "volume"), (6, 1), "uint8")
        | (ZOOM | BELL, ("speaker", "volume"), (6, 2), "uint8") => numeric(0, 100),
        _ => None,
    }
}

pub(super) fn rule(model: &str, port: &Value) -> Option<Rule> {
    let standard = port["standardControl"] == true;
    let service = port["serviceName"].as_str()?;
    let name = port["name"].as_str()?;
    if port.get("aiid").is_some() {
        if model != "xiaomi.wifispeaker.oh2p"
            && !(standard && service == "play-control" && family(model, "wifispeaker"))
        {
            return None;
        }
        return match (service, name, port["in"].as_array()?.as_slice()) {
            ("play-control", "play" | "pause" | "previous" | "next", []) => Some(Rule::Media),
            ("intelligent-speaker", "play-text", [arg])
                if arg["dtype"] == "string" && arg.get("typeError").is_none() =>
            {
                Some(Rule::Speech)
            }
            _ => None,
        };
    }
    if !contains(port, "write") || !contains(port, "read") || port.get("typeError").is_some() {
        return None;
    }
    let rule = property(model, service, name, standard).or_else(|| paired_settings(model, port))?;
    match rule {
        Rule::OffOnly | Rule::Bool | Rule::Single if port["dtype"] != "bool" => None,
        Rule::Modes if !port["list"].as_array().is_some_and(|l| !l.is_empty()) => None,
        Rule::Number(_, _)
            if !matches!(
                port["dtype"].as_str(),
                Some(
                    "uint8" | "uint16" | "uint32" | "int8" | "int16" | "int32" | "int64" | "float"
                )
            ) =>
        {
            None
        }
        _ => Some(rule),
    }
}

impl Rule {
    pub(super) fn limits(self) -> Value {
        match self {
            Self::Number(min, max) => json!({"min":min,"max":max}),
            Self::OffOnly => json!({"only":false}),
            Self::Single => json!({"singleOnly":true}),
            Self::Speech => json!({"maxChars":256,"contentMayRequireNetwork":true}),
            _ => json!({}),
        }
    }

    pub(super) fn accepts(self, port: &Value, input: &Value, batch: bool) -> bool {
        match self {
            Self::Media => return input.as_array().is_some_and(Vec::is_empty),
            Self::Speech => {
                return input.as_array().is_some_and(|args| {
                    args.len() == 1
                        && args[0].as_str().is_some_and(|text| {
                            !text.trim().is_empty()
                                && text.chars().count() <= 256
                                && !text.chars().any(char::is_control)
                                && accepts_literal(&port["in"][0], &args[0])
                        })
                });
            }
            Self::Number(min, max) if !input.as_i64().is_some_and(|i| (min..=max).contains(&i)) => {
                return false;
            }
            Self::OffOnly if input != false => return false,
            Self::Single if batch => return false,
            Self::Modes if !input.is_i64() => return false,
            _ => {}
        }
        accepts_literal(port, input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_controls_require_both_namespaces_and_model_family() {
        let mut spec = json!({"services":[{"iid":2,"type":"urn:miot-spec-v2:service:light:1",
            "properties":[{"iid":1,"type":"urn:miot-spec-v2:property:on:1","format":"bool","access":["read","write"]}]}]});
        let port = |s: &Value| crate::inventory::normalize(s).unwrap()["properties"][0].clone();
        let p = port(&spec);
        assert!(
            rule("new.light.lamp", &p)
                .unwrap()
                .accepts(&p, &json!(true), false)
        );
        assert!(rule("new.light.group7", &p).is_none());
        assert!(rule("new.camera.lamp", &p).is_none());
        spec["services"][0]["type"] = json!("urn:vendor:service:light:1");
        assert!(rule("new.light.lamp", &port(&spec)).is_none());
        let action = json!({"siid":1,"aiid":2,"in":[],"name":"pause","serviceName":"play-control","standardControl":true});
        assert!(
            rule("new.wifispeaker.v2", &action)
                .unwrap()
                .accepts(&action, &json!([]), false)
        );
        assert!(rule("new.speaker.v2", &action).is_none());
    }
}
