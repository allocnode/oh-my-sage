mod account;
mod bootstrap;
mod config;
mod files;

use config::Command;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match config::parse(&args, |key| std::env::var(key).ok()) {
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::FAILURE;
        }
        Ok(Command::Version) => println!("{}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Help) => println!(concat!(
            "mijia-geek-mcp [--http | --env-file PATH --http | --version | --help]\n",
            "mijia-geek-mcp rules pull [ID...] [--dir PATH]\n",
            "mijia-geek-mcp rules status [--dir PATH]\n",
            "mijia-geek-mcp rules push FILE... [--dry-run]\n",
            "mijia-geek-mcp rules call TOOL [JSON]\n",
            "mijia-geek-mcp rules check [ID...]\n",
            "Pull keeps files whose rule bodies differ from the hub. Review those edits before syncing.\n",
            "Use mijia_auth and mijia_disconnect in your MCP client. Neither is available via rules call.\n",
            "Default: stdio, offline. MIJIA_LIVE_GATEWAY=1 allows explicit gateway login.\n",
            "Hub writes require GATEWAY_URL and a verified MIJIA_TRUSTED_HUB_DID.\n",
            "With --env-file, set these options in the file. Supply a fresh login code only to mijia_auth.\n",
            "File commands use OH_MY_SAGE_URL and OH_MY_SAGE_TOKEN."
        )),
        Ok(command) => {
            let result = tokio::runtime::Runtime::new()
                .and_then(|runtime| runtime.block_on(bootstrap::run(command)));
            if let Err(error) = result {
                eprintln!("MCP: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
