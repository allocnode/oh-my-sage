//! A bounded, in-memory trace for the sign-in screen. Only typed status fields
//! and local codes are retained. Never forward raw service replies or stderr.
use crate::Reply;
use mijia_service::ports::LoginDiagnostic;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{BufRead, Read},
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Default, Clone)]
pub(crate) struct LoginLog(Arc<Mutex<VecDeque<String>>>);

pub(crate) fn diagnostic(value: &Value) -> Option<LoginDiagnostic> {
    serde_json::from_value(value.get("loginDiagnostic")?.clone()).ok()
}

impl LoginLog {
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    fn push(&self, event: Value) {
        let mut log = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if log.len() == 24 {
            log.pop_front();
        }
        log.push_back(event.to_string());
    }

    pub fn export(&self) -> String {
        let log = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = format!(
            "Oh My Sage {} {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        for line in log.iter() {
            out.push('\n');
            out.push_str(line);
        }
        out
    }

    pub fn record(&self, stage: &'static str, start: Instant, reply: &Reply<Value>) {
        let mut entry = json!({"stage":stage,"elapsedMs":start.elapsed().as_millis() as u64});
        match reply {
            Err(code) => entry["code"] = json!(code), // local static Reply codes
            Ok(row) if stage == "bind" => {
                entry["code"] = json!(match row["status"].as_str() {
                    Some(s @ ("bound" | "cancelled" | "expired")) => s,
                    _ => match row["error"].as_str() {
                        Some(
                            s @ ("account_storage" | "account_busy" | "hub_unavailable"
                            | "invalid_request" | "xiaomi_login" | "setup_failed"),
                        ) => s,
                        _ => "bind_failed",
                    },
                });
            }
            Ok(row) => {
                for key in ["connected", "responsive"] {
                    if let Some(value) = row[key].as_bool() {
                        entry[key] = json!(value);
                    }
                }
                if let Some(state @ ("active" | "pending" | "paused" | "stopped")) =
                    row["autoLogin"].as_str()
                {
                    entry["autoLogin"] = json!(state);
                }
                if let Some(info) = diagnostic(row) {
                    entry["loginDiagnostic"] = json!(info);
                }
            }
        }
        self.push(entry);
    }

    pub fn drain(&self, mut reader: impl BufRead) {
        const LIMIT: usize = 512;
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader
                .by_ref()
                .take(LIMIT as u64)
                .read_until(b'\n', &mut line)
            {
                Ok(0) | Err(_) => break,
                Ok(LIMIT) if !line.ends_with(b"\n") => {
                    if reader.skip_until(b'\n').is_err() {
                        break;
                    }
                }
                _ => {
                    if let Some(body) = line.strip_prefix(b"hub login diagnostic: ")
                        && let Ok(info) = serde_json::from_slice::<LoginDiagnostic>(body)
                    {
                        self.push(json!({"stage":"worker","loginDiagnostic":info}));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_only_typed_fields_even_with_malformed_stderr_and_service_replies() {
        let log = LoginLog::default();
        let msg = r#"hub login diagnostic: {"stage":"connect","code":"timeout","elapsedMs":8210}"#;
        log.drain(
            format!(
                "secret\n{}{}\n{}\n{}\n",
                "z".repeat(512),
                msg,
                msg.replace("timeout", "secret"),
                msg
            )
            .as_bytes(),
        );
        log.record(
            "bind",
            Instant::now(),
            &Ok(json!({"status":"error","error":"secret"})),
        );
        let remote = json!({
            "connected":false, "responsive":false, "endpoint":"secret", "autoLogin":"secret",
            "loginDiagnostic":{"stage":"connect","code":"secret","elapsedMs":9}
        });
        log.record("verify", Instant::now(), &Ok(remote));
        let text = log.export();
        assert!(!text.contains("secret"));
        assert!(text.contains("8210"));
        assert!(text.contains("bind_failed"));
        assert!(text.contains("\"connected\":false"));
        assert_eq!(text.matches("timeout").count(), 1);
        for _ in 0..30 {
            log.record("verify", Instant::now(), &Err("unavailable"));
        }
        assert_eq!(log.export().lines().count(), 25);
        log.clear();
        assert_eq!(log.export().lines().count(), 1);
    }
}
