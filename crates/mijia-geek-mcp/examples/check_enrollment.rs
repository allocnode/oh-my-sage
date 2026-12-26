//! Explicit, interactive enrollment acceptance. Use a private pipe from the
//! consenting Web login process. Never print the grant or one-time code.
//! This example checks issuance without opening a second hub connection.
use std::io::{IsTerminal, Read};
use zeroize::Zeroizing;

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let did = std::env::var("MIJIA_TRUSTED_HUB_DID").unwrap_or_default();
    let addr = std::env::var("GATEWAY_URL").unwrap_or_default();
    let ip = mijia_service::gateway_url::parse(&addr)
        .ok()
        .and_then(|(_, url)| url.host_str()?.parse::<std::net::Ipv4Addr>().ok());
    let mut data = Zeroizing::new(Vec::new());
    let mut input = std::io::stdin();
    if std::env::var("MIJIA_VERIFY_ENROLLMENT").as_deref() != Ok("1")
        || input.is_terminal()
        || ip.is_none()
        || input.by_ref().take(8193).read_to_end(&mut data).is_err()
        || data.is_empty()
        || data.len() > 8192
    {
        eprintln!("Check enrollment settings and private input");
        return std::process::ExitCode::FAILURE;
    }
    match mijia_gateway::cloud::gateway_code(&data, &did, ip.unwrap()).await {
        Ok(_) => {
            println!("Authorized hub issued a login code. No hub session was opened.");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!(
                "{}",
                match error {
                    mijia_service::Error::Conflict(_) => "Hub identity mismatch",
                    mijia_service::Error::Disconnected => "Account service unreachable",
                    mijia_service::Error::Unavailable(
                        "Xiaomi Home could not issue a hub login code",
                    ) => "Account and hub verified, code unavailable",
                    _ => "Account or inventory authorization unavailable",
                }
            );
            std::process::ExitCode::FAILURE
        }
    }
}
