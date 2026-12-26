//! 网关地址的公共输入规则。保留 MCP 回执使用的 HTTP 地址和固定端点比较所需的解析结果。
use std::net::{Ipv4Addr, SocketAddrV4};
use url::Url;

use crate::{Error, Result};

const INVALID: Error = Error::Invalid("gateway_url");

pub fn parse(input: &str) -> Result<(String, Url)> {
    let value = input.trim();
    let bare = value.strip_suffix('/').unwrap_or(value);
    let address = if bare.parse::<Ipv4Addr>().is_ok() || bare.parse::<SocketAddrV4>().is_ok() {
        format!("http://{bare}")
    } else {
        // Url 会修复 http:///path、反斜杠和空端口，不能把修复后的主机当作登录目标。
        let (scheme, rest) = value.split_once("://").ok_or(INVALID)?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || authority.is_empty()
            || authority.contains('@')
            || authority.ends_with(':')
            || value.contains(['\\', '\r', '\n', '\t'])
        {
            return Err(INVALID);
        }
        value.to_owned()
    };
    let parsed = Url::parse(&address).map_err(|_| INVALID)?;
    if parsed.host().is_none()
        || parsed.port() == Some(0)
        || parsed.password().is_some()
        || !parsed.username().is_empty()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(INVALID);
    }
    Ok((address, parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_address_keeps_the_existing_http_representation() {
        for (input, expected) in [
            (" 127.0.0.1:1234/ ", "http://127.0.0.1:1234"),
            ("127.0.0.1", "http://127.0.0.1"),
            ("http://hub.invalid", "http://hub.invalid"),
            ("HTTPS://hub.invalid", "HTTPS://hub.invalid"),
            ("https://[::1]:443/path/", "https://[::1]:443/path/"),
        ] {
            let (address, parsed) = parse(input).unwrap();
            assert_eq!(address, expected);
            assert_eq!(parsed, Url::parse(expected).unwrap());
        }
        for invalid in [
            "http:///missing",
            "http:wrong.invalid://hub.invalid",
            "https://hub.invalid:/",
            "https://hub.invalid:0",
            "http://@hub.invalid",
            "http://name@hub.invalid",
            "http://hub.invalid/?parameter",
            "http://hub.invalid/#fragment",
            "http://hub.invalid\\path",
            "http://hub.\ninvalid",
            "http://hub.\tinvalid",
            "ws://hub.invalid",
            "hub.invalid:80",
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
    }
}
