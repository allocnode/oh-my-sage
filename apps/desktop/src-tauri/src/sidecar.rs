//! One loopback-only helper, ephemeral or managed. The webview never chooses a program,
//! supplies arguments, sees the temporary token or reads the child's logs.
use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, SocketAddrV4},
    process::{Child, Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::sync::oneshot;

use crate::{Reply, UNAVAILABLE};

pub(crate) fn account_file(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("account").join("mijia.json")
}

struct Process {
    child: Child,
    state: Option<TempDir>,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Local {
    current: Mutex<Option<Process>>,
    closed: AtomicBool,
    pub(crate) login: crate::login_log::LoginLog,
}

impl Local {
    fn process(&self) -> MutexGuard<'_, Option<Process>> {
        self.current.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn managed(&self) -> bool {
        self.process().as_ref().is_some_and(|p| p.state.is_none())
    }

    pub fn running(&self) -> bool {
        let mut process = self.process();
        if process
            .as_mut()
            .is_some_and(|p| matches!(p.child.try_wait(), Ok(Some(_))))
        {
            process.take();
        }
        // A failed OS query isn't proof that a live helper can be replaced.
        process.is_some()
    }

    pub fn exiting(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.stop();
    }

    #[cfg(test)]
    pub(crate) fn interrupt(&self) {
        let mut process = self.process();
        let child = &mut process.as_mut().unwrap().child;
        child.kill().unwrap();
        child.wait().unwrap();
    }

    pub fn stop(&self) {
        self.process().take();
    }

    pub fn spawn(
        &self,
        token: &str,
        profile: Option<&std::path::Path>,
    ) -> Reply<oneshot::Receiver<String>> {
        let mut current = self.process();
        if self.exiting() || current.is_some() {
            return Err(UNAVAILABLE);
        }
        #[cfg(test)]
        let executable = std::env::var_os("SAGE_TEST_CLI").ok_or(UNAVAILABLE)?;
        #[cfg(not(test))]
        let executable = std::env::current_exe()
            .map_err(|_| UNAVAILABLE)?
            .with_file_name(format!("mijia-geek-mcp{}", std::env::consts::EXE_SUFFIX));
        let state = if profile.is_none() {
            Some(tempfile::tempdir().map_err(|_| UNAVAILABLE)?)
        } else {
            None
        };
        let dir = profile
            .or_else(|| state.as_ref().map(TempDir::path))
            .ok_or(UNAVAILABLE)?;
        std::fs::create_dir_all(dir).map_err(|_| "account_storage")?;
        let mut command = Command::new(executable);
        let language = match mijia_service::language::current() {
            mijia_service::language::Language::Chinese => "zh",
            mijia_service::language::Language::English => "en",
        };
        command
            .env_clear()
            .env("OH_MY_SAGE_LANG", language)
            .env("OH_MY_SAGE_STATE_DIR", dir.join("state"))
            .env("MCP_HTTP_HOST", "127.0.0.1")
            .env("MCP_HTTP_PORT", "0")
            .env("MCP_AUTH_TOKEN", token)
            .env("MIJIA_LIVE_GATEWAY", "0")
            .arg("--http")
            .current_dir(dir)
            // Keeping Child.stdin open ties this HTTP helper to this process,
            // including abnormal desktop exit. Detached CLI/NAS runs opt out.
            .env("OH_MY_SAGE_DESKTOP_STDIN", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if profile.is_some() {
            command
                .env("OH_MY_SAGE_SETUP", "1")
                .env("MIJIA_USE_SETUP", "1")
                .env("MIJIA_LIVE_GATEWAY", "1")
                .env("MIJIA_AUTO_LOGIN", "1")
                .env("OH_MY_SAGE_HISTORY_DAYS", "7")
                .env("OH_MY_SAGE_HISTORY_MAX_ROWS", "200000")
                .env("MIJIA_ACCOUNT_FILE", account_file(dir));
            #[cfg(test)]
            for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
                command.env(key, dir);
            }
            #[cfg(not(test))]
            for key in [
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "LOCALAPPDATA",
                "PATH",
                "LANG",
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
                "MIJIA_LOCAL_CONTROL",
                "MIJIA_VRF_FILE",
                "MIJIA_MIPS_IDENTITY_DIR",
                "MIJIA_MIPS_AUTO_RENEW",
                "MIJIA_CAMERA_DID",
                "MIJIA_CAMERA_FILE",
                "MIJIA_CAMERA_PEERS",
                "OH_MY_SAGE_HISTORY_DAYS",
                "OH_MY_SAGE_HISTORY_MAX_ROWS",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            for name in ["SystemRoot", "TEMP", "TMP"] {
                if let Some(value) = std::env::var_os(name) {
                    command.env(name, value);
                }
            }
        }
        let mut process = Process {
            child: command.spawn().map_err(|_| UNAVAILABLE)?,
            state,
        };
        let stderr = process.child.stderr.take().ok_or(UNAVAILABLE)?;
        let login = self.login.clone();
        let (send, recv) = oneshot::channel();
        std::thread::Builder::new()
            .name("local-mcp-startup".into())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                if let Some(endpoint) = startup_endpoint(&mut reader) {
                    let _ = send.send(endpoint);
                }
                login.drain(reader);
            })
            .map_err(|_| UNAVAILABLE)?;
        *current = Some(process);
        Ok(recv)
    }
}

// Ignore warnings before the bind notification, with a strict startup budget.
fn startup_endpoint(reader: impl BufRead) -> Option<String> {
    reader
        .take(8192)
        .lines()
        .take(32)
        .map_while(Result::ok)
        .find_map(|line| listener(&line))
}

// The helper binds port zero itself. Read the selected port only after bind,
// instead of closing a probe socket and inviting a race with another process.
fn listener(line: &str) -> Option<String> {
    let address = line
        .trim_end()
        .strip_prefix("mijia-geek-mcp listening on ")?
        .strip_suffix("/mcp")?
        .parse::<SocketAddrV4>()
        .ok()?;
    (*address.ip() == Ipv4Addr::LOCALHOST && address.port() != 0)
        .then(|| format!("http://{address}/mcp"))
}

pub async fn endpoint(receiver: oneshot::Receiver<String>) -> Reply<String> {
    tokio::time::timeout(Duration::from_secs(12), receiver)
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_ignores_non_listener_diagnostics() {
        let ready = "mijia-geek-mcp listening on 127.0.0.1:61234/mcp\n";
        assert_eq!(
            startup_endpoint(format!("warning\n{ready}").as_bytes()).as_deref(),
            Some("http://127.0.0.1:61234/mcp")
        );
        assert!(startup_endpoint(format!("{}{ready}", "x\n".repeat(32)).as_bytes()).is_none());
    }
    #[test]
    fn only_accept_bound_sidecar_loopback() {
        assert_eq!(
            listener("mijia-geek-mcp listening on 127.0.0.1:47852/mcp\n").as_deref(),
            Some("http://127.0.0.1:47852/mcp")
        );
        for addr in [
            "127.0.0.1:0",
            "0.0.0.0:2000",
            "10.0.0.2:2000",
            "localhost:1000",
            "127.0.0.1:8080/path",
        ] {
            assert!(listener(&format!("mijia-geek-mcp listening on {addr}/mcp")).is_none());
        }
    }
}
