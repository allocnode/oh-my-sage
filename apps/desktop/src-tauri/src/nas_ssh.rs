//! One explicit destination. Use the OS OpenSSH client for key/agent support
//! and host authentication. A temporary host file contains only the confirmed
//! key; we never write to a user's configuration or known_hosts.
use super::{INVALID, Reply, address, failure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

const SSH: &str = "nas_ssh";
const KEY: &str = "nas_host_key";
const MISSING: &str = "nas_ssh_missing";
const ASK: &str = "OH_MY_SAGE_ASKPASS_CHANNEL";
const MAX_REPLY: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub host: String,
    port: u16,
    user: String,
    fingerprint: String,
    password: Option<String>,
    key_path: Option<PathBuf>,
    pub project: Option<String>,
    pub expected_port: Option<u16>,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

impl Target {
    pub fn identity(&self) -> (String, u16, String, String) {
        (
            self.host.clone(),
            self.port,
            self.user.clone(),
            self.fingerprint.clone(),
        )
    }

    fn validate(&self) -> Reply<Ipv4Addr> {
        if self.user.is_empty()
            || self.user.len() > 128
            || self.user.starts_with('-')
            || !self
                .user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || self.port == 0
            || !valid_digest(&self.fingerprint)
        {
            return Err(INVALID);
        }
        if let Some(password) = self.password.as_deref()
            && (password.is_empty()
                || password.len() > 1024
                || password.contains(['\0', '\n', '\r'])
                || self.key_path.is_some())
        {
            return Err(INVALID);
        }
        if let Some(path) = &self.key_path
            && (!path.is_absolute() || !path.is_file())
        {
            return Err(INVALID);
        }
        address(&self.host)
    }
}

fn openssh(program: &str) -> Command {
    // Windows searches the current directory before PATH. Resolve the OS
    // client explicitly so a file beside an exported project cannot win.
    #[cfg(windows)]
    let executable = {
        let default =
            PathBuf::from(env::var_os("SystemRoot").unwrap_or_default()).join("System32/OpenSSH");
        let packaged =
            PathBuf::from(env::var_os("ProgramFiles").unwrap_or_default()).join("OpenSSH");
        let name = format!("{program}.exe");
        [packaged, default]
            .into_iter()
            .map(|p| p.join(&name))
            .find(|p| p.is_absolute() && p.is_file())
            .unwrap_or_else(|| PathBuf::from("C:/Windows/System32/OpenSSH").join(name))
    };
    #[cfg(not(windows))]
    let executable = Path::new("/usr/bin").join(program);
    let mut cmd = Command::new(executable);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.env_clear().env("LANG", "C").env("LC_ALL", "C");
    for name in [
        "PATH",
        "HOME",
        "USER",
        "USERPROFILE",
        "LOGNAME",
        "SystemRoot",
        "TEMP",
        "TMP",
        "TMPDIR",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "SSH_AUTH_SOCK",
    ] {
        if let Some(v) = env::var_os(name) {
            cmd.env(name, v);
        }
    }
    cmd
}

// The child receives a one-use loopback capability, never the password itself.
// Its only consumer is this application re-entering in SSH_ASKPASS mode.
struct Prompt {
    listener: TcpListener,
    challenge: Zeroizing<String>,
}

impl Prompt {
    fn open(cmd: &mut Command) -> Reply<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| SSH)?;
        listener.set_nonblocking(true).map_err(|_| SSH)?;
        let port = listener.local_addr().map_err(|_| SSH)?.port();
        let challenge = Zeroizing::new(Uuid::new_v4().simple().to_string());
        let exe = env::current_exe().map_err(|_| SSH)?;
        cmd.env("SSH_ASKPASS", exe)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", ":0")
            .env(ASK, format!("{port}:{}", challenge.as_str()));
        Ok(Self {
            listener,
            challenge,
        })
    }

    fn answer(&self, password: &str) -> bool {
        let Ok((mut peer, _)) = self.listener.accept() else {
            return false;
        };
        let timeout = Some(Duration::from_millis(600));
        let mut challenge = Zeroizing::new([0u8; 32]);
        if peer.set_nonblocking(false).is_err()
            || peer.set_read_timeout(timeout).is_err()
            || peer.set_write_timeout(timeout).is_err()
            || peer.read_exact(&mut challenge[..]).is_err()
            || challenge.as_slice() != self.challenge.as_bytes()
        {
            return false;
        }
        peer.write_all(password.as_bytes()).is_ok()
    }
}

fn receive(channel: &str) -> Option<Zeroizing<Vec<u8>>> {
    let (port, challenge) = channel.split_once(':')?;
    if challenge.len() != 32 || !challenge.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let socket = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.parse().ok()?);
    let timeout = Duration::from_secs(3);
    let mut peer = TcpStream::connect_timeout(&socket.into(), timeout).ok()?;
    peer.set_read_timeout(Some(timeout)).ok()?;
    peer.set_write_timeout(Some(timeout)).ok()?;
    peer.write_all(challenge.as_bytes()).ok()?;
    let mut password = Zeroizing::new(Vec::new());
    peer.take(1025).read_to_end(&mut password).ok()?;
    if password.is_empty() || password.len() > 1024 {
        return None;
    }
    Some(password)
}

pub fn askpass() -> bool {
    let Ok(channel) = env::var(ASK) else {
        return false;
    };
    if env::args_os().nth(1).is_some_and(|s| {
        s.to_string_lossy()
            .to_ascii_lowercase()
            .contains("password")
    }) && let Some(mut answer) = receive(&channel)
    {
        answer.push(b'\n');
        let _ = std::io::stdout().lock().write_all(&answer);
    }
    true
}

// Login and remote commands are bounded. Drain stdout even for unexpected
// banners, retaining at most MAX_REPLY. Never show subprocess output to the UI.
fn run(
    mut cmd: Command,
    input: &[u8],
    password: Option<&str>,
    timeout: Duration,
) -> Reply<(bool, String)> {
    let mut prompt = if password.is_some() {
        Some(Prompt::open(&mut cmd)?)
    } else {
        None
    };
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| MISSING)?;
    let mut stdin = child.stdin.take().ok_or(SSH)?;
    let mut stdout = child.stdout.take().ok_or(SSH)?;
    let started = Instant::now();
    thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let reader = scope.spawn(move || {
            let mut bytes = Vec::new();
            stdout
                .by_ref()
                .take(MAX_REPLY + 1)
                .read_to_end(&mut bytes)?;
            std::io::copy(&mut stdout, &mut std::io::sink())?;
            Ok::<_, std::io::Error>(bytes)
        });
        let code = loop {
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err("nas_timeout");
            }
            if let (Some(p), Some(password)) = (&prompt, password)
                && p.answer(password)
            {
                prompt = None
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SSH);
                }
            }
        };
        let wrote = writer.join().map_err(|_| SSH)?;
        if code.success() && wrote.is_err() {
            return Err(SSH);
        }
        let bytes = reader.join().map_err(|_| SSH)?.map_err(|_| SSH)?;
        if bytes.len() > MAX_REPLY as usize {
            return Err(SSH);
        }
        Ok((code.success(), String::from_utf8_lossy(&bytes).into_owned()))
    })
}

fn valid_digest(s: &str) -> bool {
    s.strip_prefix("SHA256:").is_some_and(|hash| {
        hash.len() == 43
            && hash
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
    })
}

struct HostKey {
    line: String,
    algorithm: &'static str,
    digest: String,
}

fn host_entry(host: Ipv4Addr, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

fn existing_keys(entry: &str) -> Reply<Vec<String>> {
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok_or(KEY)?;
    let path = PathBuf::from(home).join(".ssh/known_hosts");
    if !path.try_exists().map_err(|_| KEY)? {
        return Ok(vec![]);
    }
    if !path.is_file() || fs::File::open(&path).is_err() {
        return Err(KEY);
    }
    let mut query = openssh("ssh-keygen");
    query.args(["-F", entry, "-f"]).arg(path);
    let (_, found) = run(query, b"", None, Duration::from_secs(6))?;
    let mut keys = vec![];
    for line in found
        .lines()
        .filter(|v| !v.starts_with('#') && !v.trim().is_empty())
    {
        let mut parts = line.split_ascii_whitespace();
        if parts.next().ok_or(KEY)?.starts_with('@') {
            return Err(KEY);
        }
        keys.push(format!(
            "{} {}",
            parts.next().ok_or(KEY)?,
            parts.next().ok_or(KEY)?
        ));
    }
    Ok(keys)
}

fn select_key(scan: &str, known: &[String]) -> Reply<(&'static str, String)> {
    for alg in ["ssh-ed25519", "ecdsa-sha2-nistp256", "ssh-rsa"] {
        for line in scan.lines().filter(|s| !s.starts_with('#')) {
            let mut parts = line.split_ascii_whitespace();
            let _host = parts.next();
            if parts.next() != Some(alg) {
                continue;
            }
            let key = parts.next().ok_or(KEY)?;
            if key.is_empty()
                || key.len() > 8192
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
            {
                return Err(KEY);
            }
            let raw = format!("{alg} {key}");
            if known.is_empty() || known.contains(&raw) {
                return Ok((alg, raw));
            }
        }
    }
    Err(KEY)
}

fn scan(host: Ipv4Addr, port: u16) -> Reply<HostKey> {
    if port == 0 {
        return Err(INVALID);
    }
    let entry = host_entry(host, port);
    let known = existing_keys(&entry)?;
    let mut keyscan = openssh("ssh-keyscan");
    keyscan.args([
        "-4",
        "-T",
        "5",
        "-t",
        "ed25519,ecdsa,rsa",
        "-p",
        &port.to_string(),
        &host.to_string(),
    ]);
    let (ok, rows) = run(keyscan, b"", None, Duration::from_secs(15))?;
    if !ok || rows.trim().is_empty() {
        return Err(SSH);
    }
    let (algorithm, raw) = select_key(&rows, &known)?;
    let line = format!("{entry} {raw}\n");
    let mut keygen = openssh("ssh-keygen");
    keygen.args(["-l", "-E", "sha256", "-f", "-"]);
    let (ok, out) = run(keygen, line.as_bytes(), None, Duration::from_secs(6))?;
    let digest = out
        .split_ascii_whitespace()
        .nth(1)
        .filter(|s| valid_digest(s))
        .ok_or(KEY)?;
    if !ok {
        return Err(KEY);
    }
    Ok(HostKey {
        line,
        algorithm,
        digest: digest.into(),
    })
}

pub(super) fn fingerprint(host: Ipv4Addr, port: u16) -> Reply<Value> {
    let key = scan(host, port)?;
    Ok(json!({"fingerprint":key.digest,"algorithm":key.algorithm}))
}

fn command(target: &Target, path: &Path, algorithm: &str) -> Reply<Command> {
    let file = path
        .to_str()
        .filter(|s| !s.contains(['"', '\r', '\n', '%', '$']))
        .ok_or(KEY)?;
    #[cfg(windows)]
    let file = file.replace('\\', "/");
    let mut cmd = openssh("ssh");
    let alg = if algorithm == "ssh-rsa" {
        "rsa-sha2-512,rsa-sha2-256"
    } else {
        algorithm
    };
    cmd.args([
        "-F",
        "none",
        "-T",
        "-4",
        "-p",
        &target.port.to_string(),
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=2",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "UpdateHostKeys=no",
        "-o",
        "GlobalKnownHostsFile=none",
        "-o",
        &format!("UserKnownHostsFile=\"{file}\""),
        "-o",
        &format!("HostKeyAlgorithms={alg}"),
        "-o",
        "ForwardAgent=no",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "NumberOfPasswordPrompts=1",
        "-o",
        "LogLevel=ERROR",
    ]);
    if target.password.is_some() {
        cmd.args([
            "-o",
            "PreferredAuthentications=password",
            "-o",
            "PubkeyAuthentication=no",
            "-o",
            "BatchMode=no",
        ]);
    } else {
        cmd.args([
            "-o",
            "PreferredAuthentications=publickey",
            "-o",
            "BatchMode=yes",
        ]);
        if let Some(path) = &target.key_path {
            cmd.args(["-o", "IdentitiesOnly=yes", "-i"]).arg(path);
        }
    }
    cmd.args(["-l", &target.user, &target.host, "sh", "-s"]);
    Ok(cmd)
}

pub(super) fn execute(target: &Target, script: &[u8], timeout: Duration) -> Reply<String> {
    let key = scan(target.validate()?, target.port)?;
    if key.digest != target.fingerprint {
        return Err(KEY);
    }
    let tmp = tempfile::tempdir().map_err(|_| KEY)?;
    let path = tmp.path().join("known_hosts");
    fs::write(&path, key.line).map_err(|_| KEY)?;
    let cmd = command(target, &path, key.algorithm)?;
    let (success, out) = run(cmd, script, target.password.as_deref(), timeout).map_err(|e| {
        // Host-key checks before this point cannot have dispatched an install.
        if matches!(e, SSH | "nas_timeout") && target.project.is_some() {
            super::RESUME
        } else {
            e
        }
    })?;
    if !success {
        return Err(failure(&out));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            host: "10.1.2.3".into(),
            port: 22,
            user: "local-user".into(),
            fingerprint: format!("SHA256:{}", "A".repeat(43)),
            password: Some("mock-password".into()),
            key_path: None,
            project: None,
            expected_port: None,
        }
    }

    #[test]
    fn no_secret_in_command_or_ambient_authority() {
        let v = target();
        assert!(v.validate().is_ok());
        let cmd = command(&v, Path::new("safe test path"), "ssh-ed25519").unwrap();
        let args = cmd
            .get_args()
            .map(|v| v.to_string_lossy())
            .collect::<Vec<_>>();
        assert!(args.iter().any(|s| s == "StrictHostKeyChecking=yes"));
        assert!(args.iter().any(|s| s == "GlobalKnownHostsFile=none"));
        assert!(
            args.iter()
                .any(|s| s == "UserKnownHostsFile=\"safe test path\"")
        );
        assert!(!args.iter().any(|s| s.contains("mock-password")));
        assert_eq!(args.last().unwrap(), "-s");
    }

    #[test]
    fn askpass_delivers_one_ephemeral_response_without_argv_or_password_environment() {
        let mut cmd = openssh("ssh");
        let prompt = Prompt::open(&mut cmd).unwrap();
        let channel = cmd
            .get_envs()
            .find(|(name, _)| *name == ASK)
            .unwrap()
            .1
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let sample = "dummy-login-only";
        assert!(!channel.contains(sample));
        assert!(!cmd.get_envs().any(|(_, v)| v.is_some_and(|s| s == sample)));
        let helper = thread::spawn(move || receive(&channel));
        let start = Instant::now();
        while !prompt.answer(sample) {
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(10));
        }
        drop(prompt);
        assert_eq!(
            helper.join().unwrap().unwrap().as_slice(),
            sample.as_bytes()
        );
    }

    #[test]
    fn no_fallback_to_different_known_key_or_ambiguous_credentials() {
        let rows = "name ssh-ed25519 AAAA\nname ssh-rsa BBBB";
        assert_eq!(select_key(rows, &[]).unwrap().0, "ssh-ed25519");
        assert_eq!(
            select_key(rows, &["ssh-rsa BBBB".into()]).unwrap().0,
            "ssh-rsa"
        );
        assert!(select_key(rows, &["ssh-rsa CCCC".into()]).is_err());
        assert!(select_key("name ssh-rsa invalid;id", &[]).is_err());
        let mut v = target();
        v.user = "-q".into();
        assert!(v.validate().is_err());
        v.user = "alice".into();
        v.key_path = Some("untrusted".into());
        assert!(v.validate().is_err());
        v.key_path = None;
        v.password = Some("bad\nvalue".into());
        assert!(v.validate().is_err());
    }
}
