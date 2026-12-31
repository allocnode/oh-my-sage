//! Owner-only setup. A CLI invocation and the dedicated setup transport share
//! this state machine. Public replies never contain grant data or the poll URL.
use super::{pending, read};
use mijia_gateway::cloud::enroll;
use mijia_state::private_file;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::ErrorKind,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

type Reply<T> = Result<T, &'static str>;
const STORAGE: &str = "account_storage";
const BUSY: &str = "account_busy";
const BAD: &str = "invalid_request";
const EXPIRED: &str = enroll::EXPIRED;
const CANCELLED: &str = "cancelled";
const CHOOSE_TIMEOUT: u64 = 300;
const LIMIT: u64 = 128 * 1024;
const UNAVAILABLE: &str = "hub_unavailable";

fn time() -> Reply<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "setup_failed")?
        .as_secs())
}

fn path_check(path: &Path) -> Reply<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .to_str()
            .is_none_or(|s| s.chars().any(char::is_control))
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(STORAGE);
    }
    // Inherit the user's private ACL on Windows. Reject junctions in the
    // configured directory chain as well as reparse points on account files.
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        for dir in path.ancestors().filter(|s| s.is_absolute()) {
            if let Ok(m) = dir.symlink_metadata()
                && m.file_attributes() & 0x400 != 0
            {
                return Err(STORAGE);
            }
        }
    }
    private_file::directory(path.parent().ok_or(STORAGE)?).map_err(|_| STORAGE)
}

fn pin(data: &Value) -> Reply<(String, Ipv4Addr)> {
    let did = data["did"]
        .as_str()
        .filter(|s| (5..=18).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(UNAVAILABLE)?;
    let ip = data["ip"]
        .as_str()
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(Ipv4Addr::is_private)
        .ok_or(UNAVAILABLE)?;
    Ok((did.to_owned(), ip))
}

pub(super) fn verify_pin(raw: &[u8], did: &str, ip: Ipv4Addr) -> mijia_service::Result<()> {
    let data: Value = serde_json::from_slice(raw)
        .map_err(|_| mijia_service::Error::Invalid("private Xiaomi Home account file"))?;
    // Older Web enrollments use an explicit host pin from the administrator.
    if let Some(stored) = data.get("binding")
        && !pin(stored).is_ok_and(|(d, i)| d == did && i == ip)
    {
        return Err(mijia_service::Error::Conflict(
            "Xiaomi Home setup identity mismatch",
        ));
    }
    Ok(())
}

// Staging the chosen hub and the pending grant in a single atomic file also
// preserves the verified binding when the existing connector promotes it.
pub(crate) fn binding(path: &Path) -> Reply<Option<(String, Ipv4Addr)>> {
    path_check(path)?;
    let paths = Paths::new(path);
    let _lock = paths.lock()?;
    for source in [&pending(path), path] {
        match source.symlink_metadata() {
            Ok(m) if m.is_file() => {}
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            _ => return Err(STORAGE),
        }
        let raw = read(source).map_err(|_| STORAGE)?;
        let data: Value = serde_json::from_slice(&raw).map_err(|_| STORAGE)?;
        if data["account"].as_str().is_none_or(str::is_empty)
            || data["pass_token"].as_str().is_none_or(str::is_empty)
        {
            return Err(STORAGE);
        }
        return pin(&data["binding"]).map(Some).map_err(|_| STORAGE);
    }
    Ok(None)
}

struct Paths<'a> {
    account: &'a Path,
    state: PathBuf,
    guard: PathBuf,
}

// Dropping the HTTP request must also release the wait claim. A per-attempt
// claim prevents delayed cleanup from interfering with a newer enrollment.
struct Waiting<'a> {
    paths: &'a Paths<'a>,
    attempt: &'a str,
    release: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.release
            && let Ok(_lock) = self.paths.lock()
            && let Ok(mut data) = self.paths.current(self.attempt)
            && data["waiting"] == true
        {
            data["waiting"] = json!(false);
            let _ = self.paths.save(&data);
        }
    }
}

impl<'a> Paths<'a> {
    fn new(account: &'a Path) -> Self {
        let sibling = |ext: &str| {
            let mut name = account.as_os_str().to_owned();
            name.push(ext);
            PathBuf::from(name)
        };
        Self {
            account,
            state: sibling(".setup"),
            guard: sibling(".setup.lock"),
        }
    }

    fn lock(&self) -> Reply<File> {
        private_file::lock(&self.guard, false).map_err(|e| match e {
            mijia_service::Error::Busy(_) => BUSY,
            _ => STORAGE,
        })
    }

    fn save(&self, value: &Value) -> Reply<()> {
        private_file::replace(&self.state, value).map_err(|_| STORAGE)
    }

    fn clear(&self) -> Reply<()> {
        private_file::clear(&self.state).map_err(|_| STORAGE)
    }

    fn load(&self) -> Reply<Value> {
        if self.state.symlink_metadata().is_ok_and(|m| m.len() > LIMIT) {
            return Err(STORAGE);
        }
        private_file::load(&self.state).map_err(|_| STORAGE)
    }

    fn current(&self, attempt: &str) -> Reply<Value> {
        let data = self.load()?;
        if data["attempt"] != attempt {
            return Err(CANCELLED);
        }
        if data["expires"].as_u64().ok_or(STORAGE)? <= time()? {
            self.clear()?;
            return Err(EXPIRED);
        }
        Ok(data)
    }

    fn cancel(&self, attempt: &str) -> Reply<()> {
        let _lock = self.lock()?;
        if self.load()?["attempt"] == attempt {
            self.clear()?
        }
        Ok(())
    }

    async fn begin(&self) -> Reply<Value> {
        let attempt = enroll::attempt_id()?;
        let now = time()?;
        {
            let _lock = self.lock()?;
            let prev = self.load()?;
            if prev["start"]
                .as_u64()
                .is_some_and(|last| now < last.saturating_add(5))
            {
                return Err(BUSY);
            }
            // Supersede abandoned dialogs before any network wait.
            self.save(&json!({"attempt":attempt,"start":now,"expires":now+30}))?;
        }
        let challenge = match enroll::begin().await {
            Ok(t) => t,
            Err(reason) => {
                self.cancel(&attempt)?;
                return Err(reason);
            }
        };
        let _lock = self.lock()?;
        let mut data = self.current(&attempt)?;
        data["expires"] = json!(time()? + challenge.expires_in);
        data["poll"] = json!(challenge.poll.as_str());
        self.save(&data)?;
        Ok(
            json!({"status":"pending","attempt":attempt,"qr":challenge.display,"expiresIn":challenge.expires_in}),
        )
    }

    // Other processes may cancel this attempt, including while the cloud is
    // waiting for approval. No network operation ever owns the document lock.
    async fn until_revoked<T>(
        &self,
        attempt: &str,
        job: impl Future<Output = Reply<T>>,
    ) -> Reply<T> {
        tokio::pin!(job);
        loop {
            tokio::select! {
                result=&mut job=>return result,
                _=tokio::time::sleep(Duration::from_secs(1))=>{
                    let _lock=match self.lock(){
                        Err(BUSY)=>continue,
                        other=>other?,
                    };
                    self.current(attempt)?;
                }
            }
        }
    }

    async fn wait(&self, attempt: &str) -> Reply<Value> {
        self.wait_with(attempt, enroll::wait, enroll::hubs).await
    }

    async fn wait_with(
        &self,
        attempt: &str,
        poll: impl AsyncFnOnce(&str, Duration) -> Reply<Zeroizing<Vec<u8>>>,
        hubs: impl AsyncFnOnce(&[u8]) -> Reply<Vec<enroll::Hub>>,
    ) -> Reply<Value> {
        let mut data = {
            let _lock = self.lock()?;
            let mut state = self.current(attempt)?;
            if state["waiting"] == true {
                return Err(BUSY);
            }
            state["waiting"] = json!(true);
            // A failed refresh must not leave stale, previously online pins.
            state.as_object_mut().ok_or(STORAGE)?.remove("pins");
            self.save(&state)?;
            state
        };
        let mut lease = Waiting {
            paths: self,
            attempt,
            release: true,
        };
        let result = self.await_hubs(attempt, &mut data, poll, hubs).await;
        // Re-read after all asynchronous work so a stale task can never
        // resurrect an expired, cancelled or superseded login.
        let _lock = self.lock()?;
        let mut state = self.current(attempt)?;
        lease.release = false;
        state["waiting"] = json!(false);
        match result {
            Ok(hubs) => {
                let mut pins = serde_json::Map::new();
                for hub in &hubs {
                    if hub.online {
                        pins.insert(hub.did.clone(), Value::String(hub.ip.clone()));
                    }
                }
                state["pins"] = Value::Object(pins);
                self.save(&state)?;
                if hubs.is_empty() {
                    return Err("no_hub");
                }
                Ok(json!({"status":"choose","hubs":hubs}))
            }
            Err(reason) => {
                if matches!(reason, enroll::LOGIN | EXPIRED | CANCELLED) {
                    self.clear()?;
                } else {
                    self.save(&state)?;
                }
                Err(reason)
            }
        }
    }

    async fn await_hubs(
        &self,
        attempt: &str,
        data: &mut Value,
        poll_reply: impl AsyncFnOnce(&str, Duration) -> Reply<Zeroizing<Vec<u8>>>,
        hubs: impl AsyncFnOnce(&[u8]) -> Reply<Vec<enroll::Hub>>,
    ) -> Reply<Vec<enroll::Hub>> {
        let raw = if let Some(grant) = data.get("grant") {
            Zeroizing::new(serde_json::to_vec(grant).map_err(|_| STORAGE)?)
        } else {
            let poll = data["poll"].as_str().ok_or(STORAGE)?;
            let seconds = data["expires"]
                .as_u64()
                .ok_or(STORAGE)?
                .saturating_sub(time()?);
            let raw = self
                .until_revoked(attempt, poll_reply(poll, Duration::from_secs(seconds)))
                .await?;
            let _lock = self.lock()?;
            self.current(attempt)?;
            data.as_object_mut().ok_or(STORAGE)?.remove("poll");
            data["grant"] = serde_json::from_slice(&raw).map_err(|_| STORAGE)?;
            data["expires"] = json!(time()? + CHOOSE_TIMEOUT);
            self.save(data)?;
            raw
        };
        self.until_revoked(attempt, hubs(&raw)).await
    }

    fn bind(&self, attempt: &str, did: &str) -> Reply<Value> {
        let _lock = self.lock()?;
        let mut state = self.current(attempt)?;
        if state["waiting"] == true {
            return Err(BUSY);
        }
        let mut grant = state["grant"].take();
        if !grant.is_object() {
            return Err(BAD);
        }
        let selected = json!({"did":did,"ip":state["pins"][did]});
        let (did, ip) = pin(&selected)?;
        grant["binding"] = selected;
        private_file::replace(&pending(self.account), &grant).map_err(|_| STORAGE)?;
        self.clear()?;
        Ok(bound(&did, ip))
    }
}

fn bound(did: &str, ip: Ipv4Addr) -> Value {
    json!({"status":"bound","did":did,"ip":ip})
}

async fn run(path: &Path, op: &str, input: Value) -> Reply<Value> {
    path_check(path)?;
    if op == "mobile_scenes" {
        // A .pending grant belongs to the next hub connection. The current
        // desktop session only uses a grant already promoted by Automatic.
        let path = path.to_owned();
        let Ok(Ok(raw)) = tokio::task::spawn_blocking(move || read(&path)).await else {
            return Err("login_required");
        };
        return Ok(mijia_gateway::cloud::scenes::execute(&raw, input).await);
    }
    let paths = Paths::new(path);
    if op == "status" {
        {
            let _lock = paths.lock()?;
            if paths.load()?["expires"]
                .as_u64()
                .is_some_and(|t| t <= time().unwrap_or(0))
            {
                paths.clear()?;
            }
        }
        return Ok(match binding(path)? {
            Some((did, ip)) => bound(&did, ip),
            None => json!({"status":"idle"}),
        });
    }
    if op == "begin" {
        return paths.begin().await;
    }
    let attempt = input["attempt"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(BAD)?;
    match op {
        "wait" => paths.wait(attempt).await,
        "cancel" => {
            paths.cancel(attempt)?;
            Ok(json!({"status":"cancelled"}))
        }
        "bind" => paths.bind(attempt, input["did"].as_str().ok_or(BAD)?),
        _ => Err(BAD),
    }
}

fn error(reason: &'static str) -> Value {
    match reason {
        EXPIRED | CANCELLED => json!({"status":reason}),
        _ => json!({"status":"error","error":reason}),
    }
}

pub async fn setup(op: &str, input: Value) -> Value {
    let Some(path) = std::env::var_os("MIJIA_ACCOUNT_FILE") else {
        return error(if op == "mobile_scenes" {
            "login_required"
        } else {
            STORAGE
        });
    };
    run(Path::new(&path), op, input).await.unwrap_or_else(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Command, parse};

    const ATTEMPT: &str = "10101010101010101010101010101010";

    fn create(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("private").join("account.json");
        path_check(&path).unwrap();
        let paths = Paths::new(&path);
        paths
            .save(&json!({"attempt":ATTEMPT,"expires":time().unwrap()+40,
            "poll":"private-lookup"}))
            .unwrap();
        path
    }

    #[tokio::test]
    async fn scenes_never_consume_or_promote_an_unverified_binding() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let candidate = pending(&path);
        private_file::replace(&candidate, &json!({"account":"pending"})).unwrap();
        let result = run(&path, "mobile_scenes", json!({"op":"list"})).await;
        assert_eq!(result, Err("login_required"));
        assert!(!path.exists());
        assert_eq!(
            private_file::load(&candidate).unwrap()["account"],
            "pending"
        );
    }

    async fn accept(poll: &str, timeout: Duration) -> Reply<Zeroizing<Vec<u8>>> {
        assert_eq!(poll, "private-lookup");
        assert!(timeout.as_secs() <= 40);
        Ok(Zeroizing::new(
            br#"{"account":"1234","pass_token":"private-grant"}"#.to_vec(),
        ))
    }
    async fn hubs(raw: &[u8]) -> Reply<Vec<enroll::Hub>> {
        assert_eq!(
            serde_json::from_slice::<Value>(raw).unwrap()["account"],
            "1234"
        );
        Ok([(true, "12345"), (false, "12346")]
            .map(|(online, did)| enroll::Hub {
                did: did.into(),
                ip: "10.0.0.2".into(),
                name: "Example".into(),
                online,
                home: Some("Home".into()),
                model: "xiaomi.gateway.hub1".into(),
            })
            .into())
    }

    #[tokio::test]
    async fn only_a_selected_online_candidate_is_staged_and_no_secret_reaches_callers() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let paths = Paths::new(&path);
        let old = json!({"account":"321","pass_token":"previous","binding":{"did":"54321","ip":"10.0.0.1"}});
        private_file::replace(&path, &old).unwrap();
        let choose = paths.wait_with(ATTEMPT, accept, hubs).await.unwrap();
        assert_eq!(choose["status"], "choose");
        assert!(!choose.to_string().contains("private-"));
        assert!(paths.load().unwrap().get("poll").is_none());
        for denied in ["12346", "12347", "x", ""] {
            assert_eq!(paths.bind(ATTEMPT, denied), Err(UNAVAILABLE));
            assert!(!pending(&path).exists());
        }
        let bound = run(
            &path,
            "bind",
            json!({"attempt":ATTEMPT,"did":"12345","ip":"10.2.3.4"}),
        )
        .await
        .unwrap();
        assert_eq!(
            bound,
            json!({"status":"bound","did":"12345","ip":"10.0.0.2"})
        );
        assert_eq!(run(&path, "status", json!({})).await.unwrap(), bound);
        assert_eq!(private_file::load(&path).unwrap(), old);
        assert!(!paths.state.exists());
        assert_eq!(paths.bind(ATTEMPT, "12345"), Err(CANCELLED));
        let raw = read(&pending(&path)).unwrap();
        assert!(verify_pin(&raw, "12345", "10.0.0.2".parse().unwrap()).is_ok());
        assert!(verify_pin(&raw, "54321", "10.0.0.2".parse().unwrap()).is_err());
        assert!(verify_pin(&raw, "12345", "10.0.0.4".parse().unwrap()).is_err());
        assert_eq!(
            serde_json::from_slice::<Value>(&raw).unwrap()["pass_token"],
            "private-grant"
        );
    }

    #[tokio::test]
    async fn a_late_consent_does_not_restore_a_cancelled_scan() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let paths = Paths::new(&path);
        let cancelling = async |url: &str, timeout: Duration| {
            paths.cancel(ATTEMPT)?;
            accept(url, timeout).await
        };
        assert_eq!(
            paths.wait_with(ATTEMPT, cancelling, hubs).await,
            Err(CANCELLED)
        );
        assert!(!paths.state.exists());
        assert!(!pending(&path).exists());
        assert!(!path.exists());
        assert_eq!(
            run(&path, "status", json!({})).await.unwrap()["status"],
            "idle"
        );
    }

    #[tokio::test]
    async fn an_aborted_wait_can_be_resumed_and_only_the_owner_can_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let paths = Paths::new(&path);
        let slow = async |_: &str, _: Duration| std::future::pending().await;
        {
            let wait = paths.wait_with(ATTEMPT, slow, hubs);
            tokio::pin!(wait);
            tokio::select! {
                result=&mut wait=>panic!("unexpected {result:?}"),
                _=tokio::time::sleep(Duration::from_millis(5))=>{}
            }
            assert_eq!(paths.wait_with(ATTEMPT, accept, hubs).await, Err(BUSY));
            paths.cancel("not-the-owner").unwrap();
            assert!(paths.state.exists());
        }
        assert_eq!(
            paths.wait_with(ATTEMPT, accept, hubs).await.unwrap()["status"],
            "choose"
        );
    }

    #[tokio::test]
    async fn recovering_from_network_failure_does_not_repeat_the_single_use_login() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let paths = Paths::new(&path);
        assert_eq!(
            paths
                .wait_with(ATTEMPT, accept, async |_: &[u8]| Err(enroll::RETRY))
                .await,
            Err(enroll::RETRY)
        );
        let should_not_poll = async |_: &str, _: Duration| panic!("already signed in");
        assert_eq!(
            paths
                .wait_with(ATTEMPT, should_not_poll, hubs)
                .await
                .unwrap()["status"],
            "choose"
        );
        let mut state = paths.load().unwrap();
        state["expires"] = json!(time().unwrap());
        paths.save(&state).unwrap();
        assert_eq!(paths.bind(ATTEMPT, "12345"), Err(EXPIRED));
        assert!(!pending(&path).exists());
        assert!(!paths.state.exists());
    }

    #[tokio::test]
    async fn first_launch_is_offline_until_explicit_pairing_and_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = create(&dir);
        let paths = Paths::new(&path);
        let env = |k: &str| match k {
            "MIJIA_USE_SETUP" | "MIJIA_LIVE_GATEWAY" | "MIJIA_AUTO_LOGIN" => Some("1".into()),
            "MIJIA_ACCOUNT_FILE" => Some(path.to_string_lossy().into_owned()),
            _ => None,
        };
        let Command::Stdio(empty) = parse(&[], env).unwrap() else {
            panic!()
        };
        assert!(empty.automatic.is_none() && empty.connector.is_none() && empty.address.is_none());
        paths.wait_with(ATTEMPT, accept, hubs).await.unwrap();
        paths.bind(ATTEMPT, "12345").unwrap();
        let Command::Http(_, next) = parse(&["--http".into()], env).unwrap() else {
            panic!()
        };
        assert!(next.connector.is_some() && next.automatic.is_some());
        assert_eq!(next.address.as_deref(), Some("http://10.0.0.2"));
        for forbidden in [
            "GATEWAY_URL",
            "MIJIA_TRUSTED_HUB_DID",
            "MIJIA_AUTO_LOGIN",
            "MIJIA_LIVE_GATEWAY",
        ] {
            assert!(
                parse(&[], |key| if forbidden == key {
                    Some("0".into())
                } else {
                    env(key)
                })
                .is_err()
            );
        }
    }
}
