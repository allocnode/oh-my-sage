//! Offline matching of resolved DNS-SD records for the local MIPS reader.
//!
//! Discovery is untrusted. The caller must provide a separately enrolled pin,
//! expire records and verify the authenticated peer before sending any RPC.
//! This module does not browse the LAN, connect, issue credentials or log TXT.

use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Instant,
};

pub const SERVICE: &str = "_miot-central._tcp.local.";

/// One complete RRset from the selected interface. Resolve and deduplicate
/// announcements upstream, preserving duplicate keys in the TXT strings.
/// The expiry is the earliest expiry of the component records.
pub struct Advertisement<'a> {
    pub service_type: &'a str,
    pub addresses: &'a [Ipv4Addr],
    pub port: u16,
    pub txt: &'a [&'a [u8]],
    pub expires_at: Instant,
}

pub struct GatewayPin {
    did: u64,
    group: [u8; 8],
    endpoint: SocketAddrV4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoveryError {
    InvalidPin,
    Missing,
    InvalidProfile,
    Unsupported,
    Conflict,
    Ambiguous,
}

struct Profile {
    did: u64,
    group: [u8; 8],
    primary: bool,
    mqtt: bool,
}

impl Profile {
    fn parse(txt: &[&[u8]]) -> Option<Self> {
        let mut encoded = None;
        for field in txt {
            let mut parts = field.splitn(2, |b| *b == b'=');
            if parts.next()?.eq_ignore_ascii_case(b"profile") {
                // A single DNS TXT character-string has a one-octet length.
                if field.len() > 255 || encoded.is_some() {
                    return None;
                }
                encoded = Some(parts.next()?);
            }
        }
        let raw = STANDARD.decode(encoded?).ok()?;
        // Layout checked against Xiaomi Home v0.5.0. Additional fields may
        // follow, so bound all offsets by the known prefix.
        let prefix = raw.get(..23)?;
        let mut group: [u8; 8] = prefix[9..17].try_into().ok()?;
        group.reverse();
        Some(Self {
            did: u64::from_be_bytes(prefix[1..9].try_into().ok()?),
            group,
            primary: prefix[20] >> 4 == 1,
            mqtt: prefix[22] & 2 != 0,
        })
    }
}

impl GatewayPin {
    /// The physical gateway DID and selected home group must come from an
    /// independent enrollment. A virtual client identifier cannot serve as a pin.
    pub fn new(did: &str, group_id: &str, endpoint: SocketAddrV4) -> Result<Self, DiscoveryError> {
        let physical = did.parse::<u64>().map_err(|_| DiscoveryError::InvalidPin)?;
        let mut group = [0; 8];
        if physical == 0
            || physical.to_string() != did
            || hex::decode_to_slice(group_id, &mut group).is_err()
            || group == [0; 8]
            || !endpoint.ip().is_private()
            || endpoint.port() == 0
        {
            return Err(DiscoveryError::InvalidPin);
        }
        Ok(Self {
            did: physical,
            group,
            endpoint,
        })
    }

    /// Return only the configured socket address. A moved or second primary
    /// requires review even if another record would match on its own.
    pub fn select(
        &self,
        records: &[Advertisement<'_>],
        now: Instant,
    ) -> Result<SocketAddrV4, DiscoveryError> {
        let mut found = false;
        for r in records {
            if r.expires_at <= now || !r.service_type.eq_ignore_ascii_case(SERVICE) {
                continue;
            }
            let at_pin = r.addresses.contains(self.endpoint.ip());
            let Some(profile) = Profile::parse(r.txt) else {
                if at_pin {
                    return Err(DiscoveryError::InvalidProfile);
                }
                continue;
            };
            if profile.did != self.did {
                if at_pin || (profile.primary && profile.group == self.group) {
                    return Err(DiscoveryError::Conflict);
                }
                continue;
            }
            if !at_pin || profile.group != self.group || r.port != self.endpoint.port() {
                return Err(DiscoveryError::Conflict);
            }
            if !profile.primary || !profile.mqtt {
                return Err(DiscoveryError::Unsupported);
            }
            if found {
                return Err(DiscoveryError::Ambiguous);
            }
            found = true;
        }
        found
            .then_some(self.endpoint)
            .ok_or(DiscoveryError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const IP: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 42);
    const OTHER: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 43);
    const PIN: SocketAddrV4 = SocketAddrV4::new(IP, 8883);
    const GROUP: &str = "0807060504030201";

    fn pin() -> GatewayPin {
        GatewayPin::new("258", GROUP, PIN).unwrap()
    }

    fn raw() -> [u8; 23] {
        let mut data = [0; 23];
        data[7..9].copy_from_slice(&[1, 2]);
        data[9..17].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        data[20] = 0x1f;
        data[22] = 0x82;
        data
    }

    fn profile(data: &[u8]) -> Vec<u8> {
        format!("profile={}", STANDARD.encode(data)).into_bytes()
    }

    fn entry<'a>(txt: &'a [&'a [u8]], now: Instant) -> Advertisement<'a> {
        Advertisement {
            service_type: SERVICE,
            addresses: &[OTHER, IP],
            port: PIN.port(),
            txt,
            expires_at: now + Duration::from_secs(1),
        }
    }

    #[test]
    fn matches_only_the_pinned_address_even_when_not_first() {
        let now = Instant::now();
        let mut extended = raw().to_vec();
        extended.push(0);
        let value = profile(&extended);
        let data = [b"other=abc".as_slice(), &value];
        let mut record = entry(&data, now);
        record.service_type = "_MIOT-central._TCP.local.";
        assert_eq!(pin().select(&[record], now), Ok(PIN));
    }

    #[test]
    fn unaffected_by_foreign_homes_and_secondary_gateways() {
        let now = Instant::now();
        let good = profile(&raw());
        let mut neighbor = raw();
        neighbor[7] += 1;
        neighbor[9] += 1;
        let other = profile(&neighbor);
        let mut secondary = raw();
        secondary[7] += 1;
        secondary[20] = 0x20;
        let standby = profile(&secondary);
        let unrelated = [other.as_slice()];
        let backup = [standby.as_slice()];
        let mut foreign_group = entry(&unrelated, now);
        let mut secondary_role = entry(&backup, now);
        foreign_group.addresses = &[OTHER];
        secondary_role.addresses = &[OTHER];
        assert_eq!(
            pin().select(&[foreign_group, entry(&[&good], now), secondary_role], now),
            Ok(PIN)
        );
    }

    #[test]
    fn invalid_or_unpinned_deployment_is_rejected() {
        for did in ["", "0", "+258", "0258", "18446744073709551616"] {
            assert!(GatewayPin::new(did, GROUP, PIN).is_err());
        }
        for group in ["", "08070605040302zz", "0000000000000000"] {
            assert!(GatewayPin::new("258", group, PIN).is_err());
        }
        for endpoint in [
            SocketAddrV4::new(IP, 0),
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8883),
        ] {
            assert!(GatewayPin::new("258", GROUP, endpoint).is_err());
        }
    }

    #[test]
    fn missing_duplicate_oversized_invalid_and_short_profiles_fail_closed() {
        let now = Instant::now();
        let good = profile(&raw());
        for txt in [
            vec![],
            vec![good.as_slice(), b"PROFILE=oops"],
            vec![b"profile=??"],
            vec![b"profile"],
            vec![&[b'a'; 256]],
        ] {
            assert_eq!(
                pin().select(&[entry(&txt, now)], now),
                Err(DiscoveryError::InvalidProfile)
            );
        }
        assert!(Profile::parse(&[&profile(&[1; 200])]).is_none());
        for len in 0..23 {
            assert!(Profile::parse(&[&profile(&raw()[..len])]).is_none());
        }
    }

    #[test]
    fn ignores_expired_and_wrong_services_and_requires_primary_mqtt() {
        let now = Instant::now();
        let good = profile(&raw());
        let data = [good.as_slice()];
        let mut wrong = entry(&data, now);
        wrong.service_type = "_miot-central._tcp.local.example.";
        let mut old = entry(&data, now);
        old.expires_at = now;
        assert_eq!(
            pin().select(&[old, wrong], now),
            Err(DiscoveryError::Missing)
        );
        for (index, byte) in [(20, 0x21), (22, 0x80)] {
            let mut raw = raw();
            raw[index] = byte;
            assert_eq!(
                pin().select(&[entry(&[&profile(&raw)], now)], now),
                Err(DiscoveryError::Unsupported)
            );
        }
    }

    #[test]
    fn rejects_port_address_did_group_or_primary_conflicts_in_either_order() {
        let now = Instant::now();
        let value = profile(&raw());
        let data = [value.as_slice()];
        let valid = || entry(&data, now);
        assert_eq!(
            pin().select(&[valid(), valid()], now),
            Err(DiscoveryError::Ambiguous)
        );
        for case in 0..5 {
            let mut other = raw();
            if case == 0 || case == 4 {
                other[8] += 1;
            }
            if case == 1 {
                other[9] += 1;
            }
            let value = profile(&other);
            let txt = [value.as_slice()];
            let conflict = || {
                let mut r = entry(&txt, now);
                if case == 2 {
                    r.port += 1;
                }
                if case >= 3 {
                    r.addresses = &[OTHER];
                }
                r
            };
            for records in [[valid(), conflict()], [conflict(), valid()]] {
                assert_eq!(pin().select(&records, now), Err(DiscoveryError::Conflict));
            }
        }
    }
}
