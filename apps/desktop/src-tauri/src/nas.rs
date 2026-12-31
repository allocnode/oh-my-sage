//! The compose template is shared by manual export and the SSH installer.
//! Neither path sends SSH credentials, a reusable bearer token or a host
//! directory into Docker. Existing installations retain their own volumes.
#[path = "nas_ssh.rs"]
mod ssh;

use crate::Reply;
use semver::Version;
use serde_json::{Value, json};
use std::{net::Ipv4Addr, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

use ssh::Target;
pub use ssh::askpass;

const TEMPLATE: &str = include_str!("../../../../deploy/desktop/compose.yml");
const PROBE: &str = include_str!("../../../../deploy/desktop/probe.sh");
const INSTALL: &str = include_str!("../../../../deploy/desktop/install.sh");
const COMPOSE: &str = include_str!("../../../../deploy/desktop/compose.sh");
const MAINTAIN: &str = include_str!("../../../../deploy/desktop/maintain.sh");
const INVALID: &str = "nas_invalid";
const CHANGED: &str = "nas_plan_changed";
const RESUME: &str = "nas_resume";
const BAD_REPLY: &str = "nas_invalid_response";

fn probe_script() -> String {
    PROBE
        .replace("@SAGE_TEMPLATE@", TEMPLATE.trim_end())
        .replace('\r', "")
}

fn mutation(body: &str) -> String {
    // Serialize the inventory check and change across two desktop clients.
    let lock = r#"if command -v flock >/dev/null 2>&1; then
  exec 9<"$HOME" || exit 1
  flock -n 9 || { echo SAGE_ERROR nas_busy; exit 1; }
fi"#;
    format!("{lock}\n{}\n{COMPOSE}\n{body}", probe_script()).replace('\r', "")
}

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

    fn script(&self, port: u16, resume: bool) -> Zeroizing<String> {
        let body = if resume {
            // A failed transport may have left a running project behind.
            // Never send YAML or any mutating command on this path.
            format!(
                r#"project='{}'
[ "$existing" = "$project" ] && [ "$port" = '{port}' ] || fail nas_resume
check_health"#,
                self.project
            )
        } else {
            INSTALL
                .replace("@PROJECT@", &self.project)
                .replace("@PORT@", &port.to_string())
                .replace("@YAML@", self.yaml(&port.to_string()).trim_end())
        };
        Zeroizing::new(if resume {
            format!("{}\n{body}", probe_script())
        } else {
            mutation(&body)
        })
    }

    fn receipt(&self, port: u16) -> Value {
        json!({
            "project":self.project,
            "endpoint":format!("http://{}:{port}/mcp", self.address),
            "pairCode":self.pair.to_string(),
        })
    }

    fn installed(&self, stdout: &str, port: u16) -> Reply<Value> {
        if probe(stdout)?["port"] != port {
            return Err(BAD_REPLY);
        }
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
        Some("nas_existing") => "nas_existing",
        Some("nas_ambiguous") => "nas_ambiguous",
        Some("nas_busy") => "nas_busy",
        Some("nas_rollback") => "nas_rollback",
        Some("nas_recovery") => "nas_recovery",
        Some("nas_maintenance") => "nas_maintenance",
        Some(CHANGED) => CHANGED,
        Some(RESUME) => RESUME,
        Some("nas_compose") => "nas_compose",
        Some("nas_start") => "nas_start",
        Some("nas_health") => "nas_health",
        _ if stdout.lines().any(|s| s.starts_with("SAGE_PROBE ")) => RESUME,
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
    let mut projects = stdout
        .lines()
        .filter_map(|s| s.strip_prefix("SAGE_EXISTING "));
    let project = projects.next();
    if projects.next().is_some()
        || project.is_some_and(|s| {
            s != "oh-my-sage-mcp"
                && !s
                    .strip_prefix("oms-")
                    .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(BAD_REPLY);
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|v| matches!(v, 3790 | 13790..=13853) || project.is_some() && *v >= 1024)
        .ok_or(BAD_REPLY)?;
    let mut data = json!({"arch":arch,"compose":compose,"docker":docker,"imageReady":*cached=="1","port":port,
        "project":project,"existing":project.is_some(), "targetVersion":env!("CARGO_PKG_VERSION")});
    let mut records = stdout
        .lines()
        .filter_map(|v| v.strip_prefix("SAGE_INSTANCE "));
    let Some(line) = records.next() else {
        return if project.is_some() {
            Err(BAD_REPLY)
        } else {
            Ok(data)
        };
    };
    let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
    let [kind, version, id] = fields.as_slice() else {
        return Err(BAD_REPLY);
    };
    if records.next().is_some()
        || project.is_none()
        || !matches!(*kind, "custom" | "external" | "managed")
        || id.len() != 12
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || version.len() > 100
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
    {
        return Err(BAD_REPLY);
    }
    data["kind"] = json!(kind);
    if *version != "-" {
        data["version"] = json!(version);
    }
    if *kind == "managed" {
        if project == Some("oh-my-sage-mcp") {
            return Err(BAD_REPLY);
        }
        let from = Version::parse(version).map_err(|_| BAD_REPLY)?;
        let to = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|_| BAD_REPLY)?;
        if from <= to {
            data["action"] = json!(if from == to { "repair" } else { "upgrade" });
            data["instance"] = json!(id);
        }
    }
    Ok(data)
}

enum Operation {
    Install {
        plan: Plan,
        submitted: bool,
    },
    Maintain {
        project: String,
        version: String,
        instance: String,
    },
}

struct Pending {
    identity: (String, u16, String, String),
    operation: Operation,
    port: u16,
}
static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

impl Pending {
    fn stage(slot: &mut Option<Self>, target: &Target, mut info: Value) -> Reply<Value> {
        let identity = target.identity();
        let port = info["port"].as_u64().ok_or(BAD_REPLY)? as u16;
        if let Some(prior) = slot.as_ref().filter(|v| v.identity == identity)
            && let Operation::Install {
                plan,
                submitted: true,
            } = &prior.operation
            && (info["project"].is_null()
                || (info["project"] == plan.project && port == prior.port))
        {
            info["project"] = json!(plan.project);
            info["port"] = json!(prior.port);
            info["existing"] = json!(false);
            info["resume"] = json!(true);
            let record = info.as_object_mut().ok_or(BAD_REPLY)?;
            record.remove("action");
            record.remove("instance");
            return Ok(info);
        }
        let operation = if info["existing"] == true {
            let Some(instance) = info.as_object_mut().and_then(|obj| obj.remove("instance")) else {
                *slot = None;
                return Ok(info);
            };
            Operation::Maintain {
                project: info["project"].as_str().ok_or(BAD_REPLY)?.to_owned(),
                version: info["version"].as_str().ok_or(BAD_REPLY)?.to_owned(),
                instance: instance.as_str().ok_or(BAD_REPLY)?.to_owned(),
            }
        } else {
            let plan = Plan::new(address(&target.host)?);
            info["project"] = json!(plan.project);
            Operation::Install {
                plan,
                submitted: false,
            }
        };
        *slot = Some(Self {
            identity,
            operation,
            port,
        });
        Ok(info)
    }

    fn verify(&self, target: &Target, project: &str) -> Reply<()> {
        if target.project.as_deref() != Some(project)
            || target.expected_port != Some(self.port)
            || target.identity() != self.identity
        {
            return Err(CHANGED);
        }
        Ok(())
    }

    fn maintain(
        self,
        target: Target,
        send: impl FnOnce(&Target, &[u8], Duration) -> Reply<String>,
    ) -> Reply<Value> {
        let Operation::Maintain {
            project,
            version,
            instance,
        } = &self.operation
        else {
            return Err(CHANGED);
        };
        self.verify(&target, project)?;
        let script = mutation(
            &MAINTAIN
                .replace("@PROJECT@", project)
                .replace("@VERSION@", version)
                .replace("@ID@", instance)
                .replace("@PORT@", &self.port.to_string()),
        );
        let output =
            send(&target, script.as_bytes(), Duration::from_secs(540)).map_err(|error| {
                if error == RESUME {
                    "nas_maintenance"
                } else {
                    error
                }
            })?;
        let expected = format!("SAGE_MAINTAINED {project} {}", self.port);
        let before = probe(&output)?;
        if output.lines().last() != Some(expected.as_str())
            || before["instance"] != *instance
            || before["version"] != *version
            || before["project"] != *project
            || before["port"] != self.port
        {
            return Err("nas_maintenance");
        }
        let host = address(&target.host)?;
        Ok(json!({"endpoint":format!("http://{host}:{}/mcp",self.port)}))
    }

    fn run(
        &mut self,
        target: Target,
        send: impl FnOnce(&Target, &[u8], Duration) -> Reply<String>,
    ) -> Reply<Value> {
        let Operation::Install { plan, .. } = &self.operation else {
            return Err(CHANGED);
        };
        self.verify(&target, &plan.project)?;
        let Operation::Install { plan, submitted } = &mut self.operation else {
            return Err(CHANGED);
        };
        let script = plan.script(self.port, *submitted);
        let result = send(
            &target,
            script.as_bytes(),
            Duration::from_secs(if *submitted { 100 } else { 420 }),
        );
        match result {
            Err("nas_health" | "nas_start" | RESUME) => {
                *submitted = true;
                Err(RESUME)
            }
            Err(error) => Err(error),
            Ok(stdout) => {
                *submitted = true;
                plan.installed(&stdout, self.port).map_err(|_| RESUME)
            }
        }
    }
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
        let stdout = ssh::execute(&target, probe_script().as_bytes(), Duration::from_secs(35))?;
        let mut pending = PENDING.lock().map_err(|_| "nas_busy")?;
        Pending::stage(&mut pending, &target, probe(&stdout)?)
    })
    .await
}

#[tauri::command]
pub async fn nas_install(target: Target) -> Reply<Value> {
    task(move || {
        let mut pending = PENDING.lock().map_err(|_| "nas_busy")?;
        pending.as_mut().ok_or(CHANGED)?.run(target, ssh::execute)
    })
    .await
}

#[tauri::command]
pub async fn nas_maintain(target: Target) -> Reply<Value> {
    task(move || {
        let pending = PENDING
            .lock()
            .map_err(|_| "nas_busy")?
            .take()
            .ok_or(CHANGED)?;
        pending.maintain(target, ssh::execute)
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
        let script = plan.script(13792, false);
        assert!(!script.contains('\r'));
        assert!(script.contains("up -d --no-build --no-recreate"));
        assert!(script.contains("docker image inspect"));
        assert!(script.contains(&format!(
            "image='ghcr.io/allocnode/oh-my-sage:{}'",
            env!("CARGO_PKG_VERSION")
        )));
        assert!(script.contains(plan.yaml("13792").trim_end()));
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
            plan.installed(&format!("SAGE_HOST fnos\n{good}"), 13792)
                .unwrap()["platform"],
            "fnos"
        );
        assert!(
            plan.installed(&format!("SAGE_HOST arbitrary\n{good}"), 13792)
                .unwrap()
                .get("platform")
                .is_none()
        );
        assert_eq!(
            plan.installed(&good, 13792).unwrap()["endpoint"],
            "http://172.16.3.4:13792/mcp"
        );
        assert!(
            plan.installed(&good.replace("SAGE_READY", "SAGE_PROBE"), 13792)
                .is_err()
        );
        assert!(
            plan.installed(
                &format!("{probe_line}\nSAGE_READY {} 13790", plan.project),
                13792
            )
            .is_err()
        );
        assert!(
            plan.installed(
                &format!("{probe_line}\nSAGE_READY someone-else 13792"),
                13792
            )
            .is_err()
        );
        assert!(plan.installed(&good, 13792).unwrap().get("yaml").is_none());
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
        fs::write(home.path().join("tcp"), "0: 00000000:0ECE 00000000:0000 0A\n1: 00000000:35DF 00000000:0000 06\n2: 00000000:1111 00000000:35DF 01\n").unwrap();
        fs::write(home.path().join("tcp6"), "").unwrap();
        let body = plan
            .script(13791, false)
            .replace("/proc/net/tcp", "$HOME/tcp");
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
            plan.installed(&stdout, 13791).unwrap()["endpoint"],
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
    fn retries_check_the_original_install_and_preserve_its_receipt() {
        let target = || {
            serde_json::from_value::<Target>(json!({
                "host":"10.1.2.3","port":22,"user":"fixture","fingerprint":"example"
            }))
            .unwrap()
        };
        let reply = "SAGE_PROBE arm64 plugin 26.0.1 1 3790";
        let mut slot = None;
        let preview = Pending::stage(&mut slot, &target(), probe(reply).unwrap()).unwrap();
        let pending = slot.as_mut().unwrap();
        let install = || {
            let mut t = target();
            t.project = Some(preview["project"].as_str().unwrap().into());
            t.expected_port = Some(3790);
            t
        };
        let mut changed = install();
        changed.expected_port = Some(13790);
        assert_eq!(pending.run(changed, |_, _, _| panic!()), Err(CHANGED));
        let mut other = install();
        other.host = "10.1.2.4".into();
        assert_eq!(pending.run(other, |_, _, _| panic!()), Err(CHANGED));
        assert_eq!(
            pending.run(install(), |_, script, _| {
                assert!(std::str::from_utf8(script).unwrap().contains("up -d"));
                Err(RESUME)
            }),
            Err(RESUME)
        );
        let Operation::Install { plan, .. } = &pending.operation else {
            panic!()
        };
        let project = plan.project.clone();
        let expected = plan.receipt(3790);
        let stdout = format!(
            "SAGE_EXISTING {project}\nSAGE_INSTANCE managed 0.8.0 1234567890ab\n{reply}\nSAGE_READY {project} 3790"
        );
        let info = Pending::stage(&mut slot, &target(), probe(&stdout).unwrap()).unwrap();
        assert!(info["resume"] == true && info["project"] == project && info["existing"] == false);
        let result = slot
            .as_mut()
            .unwrap()
            .run(install(), |_, script, _| {
                let body = std::str::from_utf8(script).unwrap();
                for fragment in [
                    "up -d",
                    "mkdir ",
                    "docker pull",
                    "cat > compose.yml",
                    expected["pairCode"].as_str().unwrap(),
                ] {
                    assert!(!body.contains(fragment));
                }
                Ok(stdout.clone())
            })
            .unwrap();
        assert_eq!(result, expected);
        let info = Pending::stage(&mut None, &target(), probe(&stdout).unwrap()).unwrap();
        assert!(
            info["existing"] == true
                && info["project"] == project
                && info.get("pairCode").is_none()
        );
        assert!(probe(&format!("SAGE_EXISTING arbitrary\n{reply}")).is_err());
    }

    fn choice_target() -> Target {
        serde_json::from_value(json!({
            "host":"10.1.2.3", "port":22, "user":"fixture", "fingerprint":"example",
            "project":"oms-0123456789abcdef", "expectedPort":13790
        }))
        .unwrap()
    }

    fn inventory(kind: &str, version: &str) -> String {
        format!(
            "SAGE_EXISTING oms-0123456789abcdef\nSAGE_INSTANCE {kind} {version} 012345abcdef\nSAGE_PROBE amd64 plugin 29.7.2 1 13790"
        )
    }

    #[test]
    fn only_matching_wizard_projects_offer_maintenance() {
        let target = choice_target();
        let mut slot = None;
        let release = env!("CARGO_PKG_VERSION");
        for (kind, version, action) in [
            ("managed", release, Some("repair")),
            ("managed", "0.8.0-preview.5", Some("upgrade")),
            ("managed", "0.10.0", None),
            ("external", release, None),
            ("custom", "1.1.0-custom-amd64", None),
        ] {
            let item = probe(&inventory(kind, version)).unwrap();
            let info = Pending::stage(&mut slot, &target, item).unwrap();
            assert_eq!(info["action"].as_str(), action);
            assert_eq!(info["targetVersion"], release);
            assert!(info.get("instance").is_none());
            assert_eq!(slot.is_some(), action.is_some());
        }
        let host = inventory("custom", "1.1.0-custom-amd64")
            .replace("oms-0123456789abcdef", "oh-my-sage-mcp")
            .replace("13790", "3790");
        let found = probe(&host).unwrap();
        assert!(
            found["existing"] == true && found["port"] == 3790 && found.get("action").is_none()
        );
        assert!(probe(&host.replace("custom", "managed")).is_err());
        assert!(probe(&inventory("managed", "1.2.3;bad")).is_err());
        assert!(
            probe(&inventory("managed", "1.2.3").replace("012345abcdef\n", "bad-id\n")).is_err()
        );
    }

    #[test]
    fn maintenance_is_bound_to_the_selected_installation_and_has_no_pairing_step() {
        let baseline = inventory("managed", "0.8.0-preview.5");
        let stage = || {
            let mut slot = None;
            Pending::stage(&mut slot, &choice_target(), probe(&baseline).unwrap()).unwrap();
            slot.unwrap()
        };
        let mut other = choice_target();
        other.host = "10.1.2.4".into();
        assert_eq!(stage().maintain(other, |_, _, _| panic!()), Err(CHANGED));
        assert_eq!(
            stage().run(choice_target(), |_, _, _| panic!()),
            Err(CHANGED)
        );
        assert_eq!(
            stage().maintain(choice_target(), |_, _, _| Err(RESUME)),
            Err("nas_maintenance")
        );
        assert!(
            stage()
                .maintain(choice_target(), |_, _, _| Ok(baseline.clone()))
                .is_err()
        );
        let output = format!("{baseline}\nSAGE_MAINTAINED oms-0123456789abcdef 13790");
        let receipt = stage()
            .maintain(choice_target(), |_, input, _| {
                let body = std::str::from_utf8(input).unwrap();
                assert!(body.contains("--force-recreate") && body.contains("012345abcdef"));
                assert!(!body.contains("compose down") && !body.contains("docker volume rm"));
                Ok(output.clone())
            })
            .unwrap();
        assert_eq!(receipt, json!({"endpoint":"http://10.1.2.3:13790/mcp"}));
        assert!(
            stage()
                .maintain(choice_target(), |_, _, _| Ok(
                    output.replace("012345abcdef\n", "f12345abcdef\n")
                ))
                .is_err()
        );
        for reason in [
            "nas_maintenance",
            "nas_rollback",
            "nas_recovery",
            "nas_ambiguous",
        ] {
            assert_eq!(failure(&format!("SAGE_ERROR {reason}")), reason);
        }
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
