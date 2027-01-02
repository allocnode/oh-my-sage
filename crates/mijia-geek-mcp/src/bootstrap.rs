use mijia_gateway::{miot::Miot, session::Sessions, transport::WebSocketConnector};
use mijia_mcp::{Handler, http, stdio, tools::Operations};
use mijia_service::{
    Error,
    ports::{Connector, Hub, LoginCode, Operation, RandomIds, WallClock},
};
use mijia_state::{FileState, paths::state_directory};
use std::sync::Arc;

use crate::config::Command;

#[path = "local.rs"]
pub(crate) mod local;

struct Offline;
impl Connector for Offline {
    fn connect(&self, _: String, _: LoginCode) -> Operation<'_, Arc<dyn Hub>> {
        Box::pin(async {
            Err(Error::Unavailable(
                "live gateway disabled; set MIJIA_LIVE_GATEWAY=1 before startup",
            ))
        })
    }
}

fn connector(live: Option<WebSocketConnector>) -> Arc<dyn Connector> {
    if let Some(transport) = live {
        Arc::new(transport)
    } else {
        Arc::new(Offline)
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminated) = signal(SignalKind::terminate()) {
            tokio::select! { _ = terminated.recv() => (), _ = tokio::signal::ctrl_c() => () }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

// HTTP workers launched by the desktop inherit a pipe. If the launcher is
// killed, EOF closes this helper too. A detached reader allows binding or a
// signal to exit while the parent still holds the pipe (Tokio stdin would
// keep its blocking pool alive).
fn http_shutdown() -> std::io::Result<impl Future<Output = ()>> {
    let owner = if std::env::var_os("OH_MY_SAGE_DESKTOP_STDIN").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let (send, closed) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("desktop-parent".into())
            .spawn(move || {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                let _ = send.send(());
            })?;
        Some(closed)
    } else {
        None
    };
    Ok(async move {
        match owner {
            Some(closed) => tokio::select! { _ = closed => (), _ = shutdown() => () },
            None => shutdown().await,
        }
    })
}

pub async fn run(command: Command) -> std::io::Result<()> {
    let (mut gateway, options) = match command {
        Command::Files(files) => {
            return files
                .run()
                .await
                .map_err(|e| std::io::Error::other(e.user_message()));
        }
        Command::Stdio(gateway) => (gateway, None),
        Command::Http(options, gateway) => (gateway, Some(options)),
        Command::Help | Command::Version | Command::Rehearsal(_) => {
            unreachable!("handled before server initialization")
        }
    };
    // Start automatic login only after the transport is ready.
    let sessions = Arc::new(Sessions::new(connector(gateway.connector)));
    let root = state_directory().map_err(std::io::Error::other)?;
    let state = FileState::new(root.clone());
    let models = Miot::new().map_err(std::io::Error::other)?.with_cache(root);
    let maintain = sessions.clone();
    let auto = gateway.automatic.zip(gateway.address.clone());
    let schedule = gateway.camera.as_mut().and_then(|s| s.schedule.take());
    let camera = gateway
        .camera
        .map(|settings| {
            settings.build(state.clone(), gateway.local.as_ref().map(|l| l.hub.clone()))
        })
        .transpose()
        .map_err(|e| std::io::Error::other(e.user_message()))?;
    let operations = Operations::new(
        sessions,
        Arc::new(models),
        Arc::new(state),
        Arc::new(WallClock),
        Arc::new(RandomIds),
        gateway.address,
    )
    .with_camera(camera);
    let operations = Arc::new(match &gateway.local {
        Some(local) => operations
            .with_automation(
                local.automation.as_ref().map(|(p, _)| p.clone()),
                local.automation.as_ref().map(|(_, d)| d.clone()),
            )
            .with_local(local.hub.clone())
            .with_reader(Some(local.reader.clone())),
        None => operations,
    });
    let handler = Handler::with_operations(operations.clone())
        .map_err(|_| std::io::Error::other("cannot load MCP catalog"))?;
    let startup = move || {
        if let Some((source, address)) = auto {
            tokio::spawn(maintain.maintain(address, Arc::new(source)));
        }
        if let Some(s) = schedule {
            for (h, m) in [Some((s.hour, s.minute)), s.extra].into_iter().flatten() {
                tokio::spawn(
                    operations
                        .clone()
                        .run_camera_schedule(s.graph.clone(), h, m),
                );
            }
        }
        if let Some(local) = gateway.local {
            local.start(operations);
        }
    };
    match options {
        None => {
            stdio::serve_with_startup(handler, tokio::io::stdin(), tokio::io::stdout(), startup)
                .await
        }
        Some(options) => {
            http::serve_managed(
                handler,
                options,
                http_shutdown()?,
                startup,
                Some(|op, input| Box::pin(crate::account::setup(op, input))),
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mijia_service::ports::Connections;

    #[tokio::test]
    async fn only_the_opted_in_connector_reaches_address_validation() {
        for live in [false, true] {
            let sessions = Sessions::new(connector(
                live.then(|| WebSocketConnector::new(None, None).unwrap()),
            ));
            assert!(sessions.active().is_none());
            let result = sessions
                .login(
                    String::new(),
                    LoginCode::parse("0".repeat(6)).unwrap(),
                    false,
                )
                .await;
            if live {
                assert!(matches!(result, Err(Error::Invalid("GATEWAY_URL"))));
            } else {
                assert!(matches!(result, Err(Error::Unavailable(_))));
            }
            assert!(sessions.active().is_none());
        }
    }
}
