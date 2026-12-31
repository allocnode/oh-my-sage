//! Exchange an access password in the native process. The webview never
//! receives the reusable service credential, including after initial setup.
use crate::{
    Reply,
    onboard::{http, send},
    service::{self, Services},
};
use serde_json::{Value, json};
use tauri::State;
use zeroize::Zeroizing;

fn password_error(error: &'static str) -> &'static str {
    if error == "pair_rejected" {
        "invalid_password"
    } else {
        error
    }
}

pub(crate) fn issued_token(mut response: Value) -> Reply<String> {
    let Some(Value::String(token)) = response.get_mut("token").map(Value::take) else {
        return Err("invalid_response");
    };
    let id = uuid::Uuid::parse_str(&token).map_err(|_| "invalid_response")?;
    if id.is_nil() || id.to_string() != token {
        return Err("invalid_response");
    }
    Ok(token)
}

async fn credential(url: &str, input: Option<String>) -> Reply<Option<String>> {
    let Some(password) = input.filter(|s| !s.is_empty()).map(Zeroizing::new) else {
        return Ok(None);
    };
    let hello = send(url, None, json!({"op":"hello"})).await;
    match hello {
        Ok(v) if v["application"] == "oh-my-sage" && v["passwordSet"] == true => {
            let auth = send(
                url,
                None,
                json!({"op":"password","password":password.as_str()}),
            )
            .await
            .map_err(password_error)?;
            issued_token(auth).map(Some)
        }
        // Older versions may protect every route, including unknown routes.
        // Never retry a rejected password as a bearer.
        Err("setup_unsupported" | "pair_rejected") => {
            service::validate_token(Some(password.to_string()))
        }
        Ok(v)
            if v["application"] == "oh-my-sage"
                && (v["passwordSet"] == false || v.get("passwordSet").is_none()) =>
        {
            service::validate_token(Some(password.to_string()))
        }
        Ok(_) => Err("invalid_response"),
        Err(e) => Err(e),
    }
}

#[tauri::command]
pub async fn connect_with_password(
    services: State<'_, Services>,
    endpoint: String,
    token: Option<String>,
) -> Reply<Value> {
    let url = service::endpoint(&endpoint)?;
    let token = credential(&url, token).await?.map(Zeroizing::new);
    let result = service::connect_shared(services, url.clone(), token.as_deref().cloned()).await;
    // Legacy MCP initialization collapses HTTP failures into one transport error.
    // Check the same origin with a non-mutating request before blaming the password.
    if matches!(result, Err(crate::UNAVAILABLE))
        && let Some(token) = token
        && let Ok(reply) = http(3)?.head(&url).bearer_auth(token.as_str()).send().await
        && reply.status() == reqwest::StatusCode::UNAUTHORIZED
    {
        return Err("invalid_password");
    }
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    // A pair-only server and a password-enabled NAS have the same MCP address.
    // Exercise their HTTP handshakes without starting a gateway or using a keychain.
    pub(crate) fn fixture(
        replies: Vec<(&'static str, Value)>,
    ) -> (String, thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let task = thread::spawn(move || {
            replies.into_iter().map(|(status,reply)|{
                let (mut stream,_) = listener.accept().unwrap();
                let mut request=Vec::new();
                let mut buf=[0u8;1024];
                let data=loop {
                    let n=stream.read(&mut buf).unwrap();
                    assert!(n>0);
                    request.extend_from_slice(&buf[..n]);
                    let Some(end) = request.windows(4).position(|w|w==b"\r\n\r\n") else {continue;};
                    let headers=String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    assert!(headers.starts_with("post /desktop/v1 "));
                    let len:usize=headers.lines().find_map(|s|s.strip_prefix("content-length: ")).unwrap().parse().unwrap();
                    if request.len()>=end+4+len{
                        let op: Value = serde_json::from_slice(&request[end+4..end+4+len]).unwrap();
                        if op["op"] == "invite" {
                            assert!(headers.lines().any(|line| line == "authorization: bearer fixture-only"));
                        } else {
                            assert!(!headers.contains("authorization:"));
                        }
                        break op;
                    }
                };
                let body=reply.to_string();
                write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                data
            }).collect()
        });
        (url, task)
    }

    #[tokio::test]
    async fn password_exchange_keeps_legacy_login_and_rejects_downgrade() {
        let hello = json!({"application":"oh-my-sage","passwordSet":true});
        let token = uuid::Uuid::new_v4().to_string();
        let pass = "test only 🔐";
        for (status, body, expected) in [
            ("200 OK", json!({"token":token}), Ok(Some(token.clone()))),
            (
                "200 OK",
                json!({"token":"invalid"}),
                Err("invalid_response"),
            ),
            ("401 Unauthorized", json!({}), Err("invalid_password")),
            ("429 Too Many Requests", json!({}), Err("password_locked")),
        ] {
            let (url, requests) = fixture(vec![("200 OK", hello.clone()), (status, body)]);
            assert_eq!(credential(&url, Some(pass.into())).await, expected);
            assert_eq!(
                requests.join().unwrap(),
                [
                    json!({"op":"hello"}),
                    json!({"op":"password","password":pass})
                ]
            );
        }
        // A transient outage never downgrades a password to a legacy bearer.
        for (status, expected) in [
            ("500 Internal Server Error", crate::UNAVAILABLE),
            ("502 Bad Gateway", crate::UNAVAILABLE),
            ("503 Service Unavailable", crate::UNAVAILABLE),
            ("429 Too Many Requests", "busy"),
        ] {
            let (url, requests) = fixture(vec![(status, json!({}))]);
            assert_eq!(
                credential(&url, Some("local-password".into())).await,
                Err(expected)
            );
            assert_eq!(requests.join().unwrap(), [json!({"op":"hello"})]);
        }
        let (url, requests) = fixture(vec![("404 Not Found", json!({}))]);
        assert_eq!(credential(&url, Some(token.clone())).await, Ok(Some(token)));
        assert_eq!(requests.join().unwrap(), [json!({"op":"hello"})]);
    }
}
