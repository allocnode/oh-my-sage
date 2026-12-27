//! The compose template is shared by manual export and the SSH installer.
//! Neither path sends SSH credentials, a reusable bearer token or a host
//! directory into Docker. All resources belong to a fresh random project.
#[path = "nas_ssh.rs"]
mod ssh;

use crate::Reply;
use serde_json::{Value, json};
use std::{net::Ipv4Addr, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

use ssh::Target;
pub use ssh::askpass;

const TEMPLATE: &str = include_str!("../../../../deploy/desktop/compose.yml");
const PROBE: &str = include_str!("../../../../deploy/desktop/probe.sh");
const INSTALL: &str = include_str!("../../../../deploy/desktop/install.sh");
const INVALID: &str = "nas_invalid";
const BAD_REPLY: &str = "nas_invalid_response";

fn address(host: &str) -> Reply<Ipv4Addr> {
    host.parse::<Ipv4Addr>()
        .ok()
        .filter(|v| v.is_private() && v.to_string() == host)
        .ok_or(INVALID)
}

struct Plan {
    address: Ipv4Addr,
    project: String,
    pair: Uuid,
}

impl Plan {
    fn new(address: Ipv4Addr) -> Self {
        Self {
            address,
            project: format!("oms-{}", &Uuid::new_v4().simple().to_string()[..16]),
            pair: Uuid::new_v4(),
        }
    }

    fn yaml(&self, port: &str) -> String {
        TEMPLATE
            .replace('\r', "")
            .replace("@HOST@", &self.address.to_string())
            .replace("@PORT@", port)
            .replace("@PROJECT@", &self.project)
            .replace("@PAIR@", &self.pair.to_string())
    }

    fn script(&self) -> Zeroizing<String> {
        let body = INSTALL
            .replace("@PROJECT@", &self.project)
            .replace("@YAML@", self.yaml("$port").trim_end());
        Zeroizing::new(format!("{PROBE}\n{body}").replace('\r', ""))
    }

    fn receipt(&self, port: u16) -> Value {
        json!({
            "project":self.project,
            "endpoint":format!("http://{}:{port}/mcp", self.address),
            "pairCode":self.pair.to_string(),
        })
    }

    fn installed(&self, stdout: &str) -> Reply<Value> {
        let status = probe(stdout)?;
        let port = status["port"].as_u64().ok_or(BAD_REPLY)? as u16;
        let expected = format!("SAGE_READY {} {port}", self.project);
        if stdout.lines().last() != Some(&expected) {
            return Err(BAD_REPLY);
        }
        let mut receipt = self.receipt(port);
        if let Some(platform) = stdout.lines().find_map(|v| match v {
            "SAGE_HOST fnos" => Some("fnos"),
            "SAGE_HOST synology" => Some("synology"),
            _ => None,
        }) {
            receipt["platform"] = json!(platform);
        }
        Ok(receipt)
    }
}

// Only allow the fixed error vocabulary through the IPC boundary. Never
// surface raw command output, including Docker errors that may contain YAML.
fn failure(stdout: &str) -> &'static str {
    match stdout
        .lines()
        .last()
        .and_then(|line| line.strip_prefix("SAGE_ERROR "))
    {
        Some("nas_no_docker") => "nas_no_docker",
        Some("nas_docker_denied") => "nas_docker_denied",
        Some("nas_remote_context") => "nas_remote_context",
        Some("nas_arch") => "nas_arch",
        Some("nas_no_compose") => "nas_no_compose",
        Some("nas_directory") => "nas_directory",
        Some("nas_ports") => "nas_ports",
        Some("nas_conflict") => "nas_conflict",
        Some("nas_pull") => "nas_pull",
        Some("nas_compose") => "nas_compose",
        Some("nas_start") => "nas_start",
        Some("nas_health") => "nas_health",
        _ => "nas_ssh",
    }
}

fn probe(stdout: &str) -> Reply<Value> {
    let mut lines = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("SAGE_PROBE "));
    let parts = lines
        .next()
        .ok_or(BAD_REPLY)?
        .split_ascii_whitespace()
        .collect::<Vec<_>>();
    let [arch, compose, docker, cached, port] = parts.as_slice() else {
        return Err(BAD_REPLY);
    };
    if lines.next().is_some()
        || !matches!(*arch, "amd64" | "arm64")
        || !matches!(*compose, "plugin" | "standalone")
        || !matches!(*cached, "0" | "1")
        || docker.len() > 64
        || !docker
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+:~".contains(&b))
    {
        return Err(BAD_REPLY);
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|v| matches!(v, 3790 | 13790..=13853))
        .ok_or(BAD_REPLY)?;
    Ok(json!({"arch":arch,"compose":compose,"docker":docker,"imageReady":*cached=="1","port":port}))
}

async fn task(f: impl FnOnce() -> Reply<Value> + Send + 'static) -> Reply<Value> {
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = SLOT.try_acquire().map_err(|_| "nas_busy")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f()
    })
    .await
    .map_err(|_| "nas_ssh")?
}

#[tauri::command]
pub async fn nas_fingerprint(host: String, port: u16) -> Reply<Value> {
    task(move || ssh::fingerprint(address(&host)?, port)).await
}

#[tauri::command]
pub async fn nas_probe(target: Target) -> Reply<Value> {
    task(move || {
        let stdout = ssh::execute(
            target,
            PROBE.replace('\r', "").as_bytes(),
            Duration::from_secs(35),
        )?;
        probe(&stdout)
    })
    .await
}

#[tauri::command]
pub async fn nas_install(target: Target) -> Reply<Value> {
    task(move || {
        let plan = Plan::new(address(&target.host)?);
        let stdout = ssh::execute(target, plan.script().as_bytes(), Duration::from_secs(420))?;
        plan.installed(&stdout)
    })
    .await
}

#[tauri::command]
pub fn nas_manual(host: String, port: u16) -> Reply<Value> {
    if port < 1024 {
        return Err(INVALID);
    }
    let plan = Plan::new(address(&host)?);
    let mut receipt = plan.receipt(port);
    receipt["yaml"] = Value::String(plan.yaml(&port.to_string()));
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_project_per_install_and_no_reusable_credentials() {
        let host = Ipv4Addr::new(10, 0, 0, 12);
        let a = nas_manual(host.to_string(), 13790).unwrap();
        let b = nas_manual(host.to_string(), 13790).unwrap();
        assert_ne!(a["project"], b["project"]);
        assert_ne!(a["pairCode"], b["pairCode"]);
        let yaml = a["yaml"].as_str().unwrap();
        let pair = a["pairCode"].as_str().unwrap();
        assert_eq!(Uuid::parse_str(pair).unwrap().get_version_num(), 4);
        assert!(yaml.contains(pair));
        assert!(yaml.contains(&format!("{host}:13790:3790")));
        assert!(yaml.contains(&format!("OH_MY_SAGE_ADVERTISE: \"{host}:13790\"")));
        assert_eq!(a["endpoint"], format!("http://{host}:13790/mcp"));
        assert!(yaml.contains(&format!("oh-my-sage:{}", env!("CARGO_PKG_VERSION"))));
        assert!(yaml.contains("MIJIA_USE_SETUP: \"1\""));
        assert!(!yaml.contains('@'));
        for prohibited in [
            "privileged:",
            "MCP_AUTH_TOKEN",
            "/var/run/docker.sock",
            "container_name:",
            "external:",
            "build:",
        ] {
            assert!(!yaml.contains(prohibited));
        }
    }

    #[test]
    fn ssh_and_export_have_identical_settings() {
        let plan = Plan::new(Ipv4Addr::new(172, 16, 3, 4));
        let script = plan.script();
        assert!(!script.contains('\r'));
        assert!(script.contains("up -d --no-build --no-recreate"));
        assert!(script.contains("docker image inspect"));
        assert!(script.contains(&format!(
            "image='ghcr.io/allocnode/oh-my-sage:{}'",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(
            script
                .replace("$port", "13792")
                .contains(plan.yaml("13792").trim_end())
        );
        for prohibited in [
            "sudo ",
            "docker rm ",
            "docker stop ",
            "compose down",
            "docker system",
            "rm -rf",
        ] {
            assert!(!script.contains(prohibited));
        }
        let probe_line = "SAGE_PROBE arm64 plugin 26.0.1 1 13792";
        let good = format!("{probe_line}\nSAGE_READY {} 13792\n", plan.project);
        assert_eq!(
            plan.installed(&format!("SAGE_HOST fnos\n{good}")).unwrap()["platform"],
            "fnos"
        );
        assert!(
            plan.installed(&format!("SAGE_HOST arbitrary\n{good}"))
                .unwrap()
                .get("platform")
                .is_none()
        );
        assert_eq!(
            plan.installed(&good).unwrap()["endpoint"],
            "http://172.16.3.4:13792/mcp"
        );
        assert!(
            plan.installed(&good.replace("SAGE_READY", "SAGE_PROBE"))
                .is_err()
        );
        assert!(
            plan.installed(&format!("{probe_line}\nSAGE_READY {} 13790", plan.project))
                .is_err()
        );
        assert!(
            plan.installed(&format!("{probe_line}\nSAGE_READY someone-else 13792"))
                .is_err()
        );
        assert!(plan.installed(&good).unwrap().get("yaml").is_none());
    }

    #[test]
    #[cfg(unix)]
    fn installer_reuses_local_image_skips_busy_ports_and_rejects_project_reuse() {
        use std::{
            fs,
            io::Write,
            process::{Command, Stdio},
        };
        let home = tempfile::tempdir().unwrap();
        let plan = Plan::new(Ipv4Addr::new(10, 0, 0, 9));
        // Only the shell and a local mock are used; no daemon or socket.
        let docker = r#"
docker() {
  case "$1 $2" in
    'context show') echo default ;;
    'context inspect') echo 'unix:///run/mock.sock' ;;
    'version --format') case "$3" in *Version*) echo '26.1.0' ;; *) echo 'linux/amd64' ;; esac ;;
    'compose version') : ;;
    'image inspect') if [ "$3" = '--format' ]; then echo 'linux/amd64'; fi ;;
    'ps --format') echo '127.0.0.1:13790->3790/tcp' ;;
    'ps -aq'|'network ls'|'volume ls') : ;;
    'network inspect'|'volume inspect') return 1 ;;
    'compose -f') case "$6" in
       config) : ;;
       up) test "$7 $8 $9" = '-d --no-build --no-recreate' && touch created ;;
       ps) test -f created && echo 'fixture-id' ;;
       *) return 127 ;;
    esac ;;
    'inspect --format') echo 'healthy' ;;
    *) return 127 ;;
  esac
}
"#;
        fs::write(home.path().join("tcp"), " 00000000:0ECE ").unwrap();
        fs::write(home.path().join("tcp6"), "").unwrap();
        let body = plan.script().replace("/proc/net/tcp", "$HOME/tcp");
        let install = || {
            let mut sh = Command::new("/bin/sh")
                .args(["-s"])
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", "/bin:/usr/bin")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            sh.stdin
                .take()
                .unwrap()
                .write_all(format!("{docker}\n{body}").as_bytes())
                .unwrap();
            let result = sh.wait_with_output().unwrap();
            (
                result.status.success(),
                String::from_utf8(result.stdout).unwrap(),
            )
        };
        let (ok, stdout) = install();
        assert!(ok);
        assert_eq!(
            plan.installed(&stdout).unwrap()["endpoint"],
            "http://10.0.0.9:13791/mcp"
        );
        let location = home.path().join(&plan.project).join("compose.yml");
        let expected = fs::read_to_string(&location).unwrap();
        assert_eq!(expected.trim(), plan.yaml("13791").trim());
        let (ok, stdout) = install();
        assert!(!ok);
        assert_eq!(failure(&stdout), "nas_conflict");
        assert_eq!(fs::read_to_string(location).unwrap(), expected);
    }

    #[test]
    fn constrain_targets_and_reject_untrusted_output() {
        for host in [
            "127.0.0.1",
            "255.255.255.255",
            "8.8.8.8",
            "host.local",
            "10.1.2.3:80",
            "10.1.2.3\nwhoami",
            "10.1.2.3;id",
        ] {
            assert!(nas_manual(host.into(), 3790).is_err());
        }
        assert!(nas_manual("10.1.2.3".into(), 22).is_err());
        assert_eq!(failure("SAGE_ERROR nas_pull"), "nas_pull");
        assert_eq!(failure("SAGE_ERROR secret-do-not-return"), "nas_ssh");
        assert!(probe("SAGE_PROBE amd64 plugin 25.0 1 22").is_err());
        assert!(probe("SAGE_PROBE x86 plugin 25.0 1 3790").is_err());
        let valid = probe("greeting\nSAGE_PROBE amd64 standalone 25.0 0 3790").unwrap();
        assert_eq!(valid["imageReady"], false);
        assert_eq!(valid["compose"], "standalone");
    }
}
