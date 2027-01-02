use mijia_gateway::transport::WebSocketConnector;
use mijia_mcp::{http::Options, tools::gateway_url};
use mijia_service::language::msg;
use std::collections::HashMap;
use zeroize::Zeroizing;

pub struct Gateway {
    pub camera: Option<crate::camera::Settings>,
    pub local: Option<crate::bootstrap::local::Configured>,
    pub automatic: Option<crate::account::Automatic>,
    pub address: Option<String>,
    pub connector: Option<WebSocketConnector>,
}

pub enum Command {
    Version,
    Help,
    Stdio(Gateway),
    Http(Options, Gateway),
    Files(crate::files::Command),
    Rehearsal(crate::files::Rehearsal),
}

pub fn parse(
    args: &[String],
    env: impl Fn(&str) -> Option<String>,
) -> Result<Command, &'static str> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--version" | "-v" | "-V"))
    {
        return Ok(Command::Version);
    }
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        return Ok(Command::Help);
    }
    if let [verb, args @ ..] = args
        && verb == "rules"
    {
        if matches!(
            args.first().map(String::as_str),
            Some("simulate" | "compare")
        ) {
            return crate::files::Rehearsal::parse(args).map(Command::Rehearsal);
        }
        return crate::files::Command::parse(args).map(Command::Files);
    }
    if let [flag, path, mode] = args
        && flag == "--env-file"
        && mode == "--http"
    {
        let file = std::fs::File::open(path).map_err(|_| {
            msg(
                "无法读取本地服务配置",
                "cannot read local service configuration",
            )
        })?;
        if !file
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() < 65_536)
        {
            return Err(msg("本地服务配置文件无效", "invalid local service file"));
        }
        let mut input = Zeroizing::new(String::new());
        use std::io::Read;
        file.take(65_536)
            .read_to_string(&mut input)
            .map_err(|_| msg("配置文件编码无效", "invalid configuration encoding"))?;
        let settings = service_settings(&input)?;
        return server(true, |key| settings.get(key).map(|v| v.to_string()));
    }
    if args.iter().any(|arg| arg != "--http") {
        return Err(msg(
            "不支持的启动参数，请查看 --help",
            "unsupported argument; see --help",
        ));
    }
    server(!args.is_empty(), env)
}

fn server(http: bool, env: impl Fn(&str) -> Option<String>) -> Result<Command, &'static str> {
    let mut waiting = false;
    let binding = if env("MIJIA_USE_SETUP").as_deref() == Some("1") {
        let invalid = msg(
            "安装向导需独立账号目录和自动登录，不能覆盖手工配置的中枢",
            "Setup requires a private account path, live mode and auto-login without a manual hub pin",
        );
        if env("MIJIA_LIVE_GATEWAY").as_deref() != Some("1")
            || env("MIJIA_AUTO_LOGIN").as_deref() != Some("1")
            || ["GATEWAY_URL", "MIJIA_TRUSTED_HUB_DID"]
                .iter()
                .any(|k| env(k).is_some_and(|v| !v.trim().is_empty()))
        {
            return Err(invalid);
        }
        let path = env("MIJIA_ACCOUNT_FILE").ok_or(invalid)?;
        let pin = crate::account::binding(std::path::Path::new(&path)).map_err(|_| invalid)?;
        waiting = pin.is_none();
        pin
    } else {
        None
    };
    // Do not enable a live connector until the user has chosen a specific
    // cloud-verified hub. Restart just this instance after first pairing.
    let env = |key: &str| match (key, &binding) {
        ("MIJIA_LIVE_GATEWAY" | "MIJIA_AUTO_LOGIN", None) if waiting => Some("0".to_owned()),
        ("GATEWAY_URL", Some((_, ip))) => Some(format!("http://{ip}")),
        ("MIJIA_TRUSTED_HUB_DID", Some((did, _))) => Some(did.clone()),
        _ => env(key),
    };
    let address = env("GATEWAY_URL")
        .filter(|s| !s.trim().is_empty())
        .as_deref()
        .map(gateway_url)
        .transpose()
        .map_err(|_| msg("GATEWAY_URL 无效", "invalid GATEWAY_URL"))?;
    let live = env("MIJIA_LIVE_GATEWAY").as_deref() == Some("1");
    let trusted = live.then(|| env("MIJIA_TRUSTED_HUB_DID")).flatten();
    let connector = if live {
        Some(
            match &binding {
                Some((did, ip)) => WebSocketConnector::enrolled(*ip, did.clone()),
                None => WebSocketConnector::new(address.as_deref(), trusted.clone()),
            }
            .map_err(|_| {
                msg(
                    "GATEWAY_URL 或 MIJIA_TRUSTED_HUB_DID 无效",
                    "invalid GATEWAY_URL or MIJIA_TRUSTED_HUB_DID",
                )
            })?,
        )
    } else {
        None
    };
    let gateway = Gateway {
        local: if waiting {
            None
        } else {
            crate::bootstrap::local::configure(env, address.as_ref().and(trusted.as_deref()))?
        },
        camera: if waiting {
            None
        } else {
            crate::camera::configured(env, address.as_ref().and(trusted.as_deref()))?
        },
        automatic: crate::account::configured(env, address.as_deref(), connector.is_some())?,
        address,
        connector,
    };
    if http || env("MCP_TRANSPORT").is_some_and(|v| v.eq_ignore_ascii_case("http")) {
        return Ok(Command::Http(Options::parse_with_setup(env)?, gateway));
    }
    Ok(Command::Stdio(gateway))
}

// Read only the installer's literal fields without process-wide environment
// mutation, shell expansion, inherited bearer tokens or arbitrary .env keys.
fn service_settings(input: &str) -> Result<HashMap<&str, &str>, &'static str> {
    let mut settings = HashMap::new();
    for line in input.trim_start_matches('\u{feff}').lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, value) = line
            .split_once('=')
            .ok_or(msg("本地服务配置项无效", "invalid local service setting"))?;
        if !matches!(
            name,
            "MCP_HTTP_HOST"
                | "MCP_HTTP_PORT"
                | "GATEWAY_URL"
                | "MCP_AUTH_TOKEN"
                | "MIJIA_LIVE_GATEWAY"
                | "MIJIA_TRUSTED_HUB_DID"
                | "MIJIA_MIPS_IDENTITY_DIR"
                | "MIJIA_MIPS_AUTO_RENEW"
                | "MIJIA_LOCAL_BRIDGE_FILE"
                | "MIJIA_AUTO_LOGIN"
                | "MIJIA_USE_SETUP"
                | "MIJIA_ACCOUNT_FILE"
        ) || settings.insert(name, value).is_some()
        {
            return Err(msg(
                "存在不支持或重复的服务配置项",
                "unexpected or duplicate service setting",
            ));
        }
    }
    if settings.get("MCP_HTTP_HOST") != Some(&"127.0.0.1")
        || !settings.contains_key("MCP_HTTP_PORT")
    {
        return Err(msg(
            "请为本机服务设置回环地址和端口",
            "local services require loopback and port settings",
        ));
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn options_do_not_start_the_server_or_require_login() {
        assert!(matches!(
            parse(&[], |_| None),
            Ok(Command::Stdio(Gateway {
                address: None,
                connector: None,
                automatic: None,
                camera: None,
                local: None
            }))
        ));
        assert!(matches!(
            parse(&["--http".into()], |_| None),
            Ok(Command::Http(
                _,
                Gateway {
                    address: None,
                    connector: None,
                    automatic: None,
                    camera: None,
                    local: None
                }
            ))
        ));
        assert!(matches!(
            parse(&[], |key| (key == "MCP_TRANSPORT").then(|| "http".into())),
            Ok(Command::Http(
                _,
                Gateway {
                    address: None,
                    connector: None,
                    automatic: None,
                    camera: None,
                    local: None
                }
            ))
        ));
        assert!(matches!(
            parse(&["--version".into()], |_| panic!()),
            Ok(Command::Version)
        ));
        assert!(matches!(
            parse(&["--help".into()], |_| panic!()),
            Ok(Command::Help)
        ));
        assert!(parse(&[], |key| (key == "GATEWAY_URL").then(|| "invalid".into())).is_err());
        let bare = |key: &str| (key == "GATEWAY_URL").then(|| "127.0.0.1:4321/".into());
        assert!(
            matches!(parse(&[],bare),Ok(Command::Stdio(Gateway {address:Some(s), connector:None,automatic:None,camera:None,local:None})) if s=="http://127.0.0.1:4321")
        );
        assert!(
            matches!(parse(&["--http".into()],bare),Ok(Command::Http(_,Gateway {address:Some(s), connector:None,automatic:None,camera:None,local:None})) if s=="http://127.0.0.1:4321")
        );
        for bad in [
            "http:///missing",
            "hub.invalid:80",
            "127.0.0.1:0",
            "ftp://hub.invalid",
        ] {
            assert!(parse(&[], |key| (key == "GATEWAY_URL").then(|| bad.to_owned())).is_err());
        }
    }

    #[test]
    fn real_gateway_requires_exact_opt_in_and_never_reads_a_login_code() {
        for value in ["1", "0", "", "true", "yes", " 1", "1 "] {
            let env = |key: &str| match key {
                "MIJIA_LIVE_GATEWAY" => Some(value.to_string()),
                "GATEWAY_URL" => Some("http://test.invalid".into()),
                "MIJIA_TRUSTED_HUB_DID"
                | "MIJIA_USE_SETUP"
                | "OH_MY_SAGE_SETUP"
                | "MIJIA_AUTO_LOGIN"
                | "MIJIA_MIPS_IDENTITY_DIR"
                | "MIJIA_MIPS_AUTO_RENEW"
                | "MIJIA_VRF_FILE"
                | "MIJIA_LOCAL_CONTROL"
                | "MIJIA_CAMERA_DID"
                | "MIJIA_AUTOMATION_FILE"
                | "MIJIA_CAMERA_FILE"
                | "MIJIA_CAMERA_CREDENTIALS"
                | "MIJIA_CAMERA_CALIBRATION"
                | "MIJIA_CAMERA_PEERS"
                | "MIJIA_LOCAL_BRIDGE_FILE" => None,
                other if other.starts_with("MCP_") => None,
                _ => panic!("unexpected gateway setting"),
            };
            let Command::Stdio(stdio) = parse(&[], env).unwrap() else {
                panic!()
            };
            let Command::Http(_, http) = parse(&["--http".into()], env).unwrap() else {
                panic!()
            };
            for gateway in [stdio, http] {
                assert_eq!(gateway.connector.is_some(), value == "1");
                assert_eq!(gateway.address.as_deref(), Some("http://test.invalid"));
            }
        }
    }

    #[test]
    fn installer_requires_its_own_live_opt_in() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("service.env");
        let args = [
            "--env-file".into(),
            path.to_str().unwrap().into(),
            "--http".into(),
        ];
        for extra in ["", "MIJIA_LIVE_GATEWAY=0", "MIJIA_LIVE_GATEWAY=1"] {
            std::fs::write(
                &path,
                format!("MCP_HTTP_HOST=127.0.0.1\nMCP_HTTP_PORT=3790\n{extra}\n"),
            )
            .unwrap();
            let Command::Http(_, gateway) =
                parse(&args, |_| panic!("read process settings")).unwrap()
            else {
                panic!()
            };
            assert_eq!(gateway.connector.is_some(), extra == "MIJIA_LIVE_GATEWAY=1");
        }
    }

    #[test]
    fn installer_settings_are_literal_and_scoped() {
        let settings = "MCP_HTTP_HOST=127.0.0.1\r\nMCP_HTTP_PORT=3790\r\n";
        assert!(service_settings(settings).is_ok());
        assert!(service_settings(&format!("{settings}MCP_HTTP_PORT=3791")).is_err());
        assert!(service_settings(&format!("{settings}OTHER=value")).is_err());
    }

    #[test]
    fn installer_skips_blank_lines_and_whole_line_comments_only() {
        let input = concat!(
            "\u{feff}# service settings\r\n\r\nMCP_HTTP_HOST=127.0.0.1\r\n",
            " \t\n#MCP_HTTP_PORT=3791\nMCP_HTTP_PORT=3790\n",
            "MCP_AUTH_TOKEN=sample#literal=value\n# end",
        );
        let settings = service_settings(input).unwrap();
        assert_eq!(settings.len(), 3);
        assert_eq!(settings["MCP_HTTP_PORT"], "3790");
        assert_eq!(settings["MCP_AUTH_TOKEN"], "sample#literal=value");
        assert!(service_settings(&format!("{input}\nMCP_HTTP_PORT=3792")).is_err());
        assert!(service_settings(&format!("{input}\nno assignment")).is_err());
        assert!(service_settings("#MCP_HTTP_HOST=127.0.0.1\nMCP_HTTP_PORT=3790").is_err());
    }
}
