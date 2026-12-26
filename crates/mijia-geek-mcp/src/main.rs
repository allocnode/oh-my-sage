mod account;
mod bootstrap;
mod config;
mod files;

use config::Command;
use mijia_service::language::msg;
use std::process::ExitCode;

fn main() -> ExitCode {
    mijia_mcp::locale::initialize();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match config::parse(&args, |key| std::env::var(key).ok()) {
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::FAILURE;
        }
        Ok(Command::Version) => println!("{}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Help) => println!(
            "{}{}",
            concat!(
                "mijia-geek-mcp [--http | --env-file PATH --http | --version | --help]\n",
                "mijia-geek-mcp rules pull [ID...] [--dir PATH]\n",
                "mijia-geek-mcp rules status [--dir PATH]\n",
                "mijia-geek-mcp rules push FILE... [--dry-run]\n",
                "mijia-geek-mcp rules call TOOL [JSON]\n",
                "mijia-geek-mcp rules check [ID...]\n",
                "\n"
            ),
            msg(
                concat!(
                    "pull 保留与中枢内容不同的本地文件，同步前请先检查差异。\n",
                    "请在 MCP 客户端使用 mijia_auth 和 mijia_disconnect，rules call 不支持这两项操作。\n",
                    "默认使用 stdio 离线运行。连接真实中枢需设置 MIJIA_LIVE_GATEWAY=1。\n",
                    "要写入中枢，请设置 GATEWAY_URL 和已核实的 MIJIA_TRUSTED_HUB_DID。\n",
                    "使用 --env-file 时，把这些选项写入配置文件。手动获取的新登录码只交给 mijia_auth。\n",
                    "规则文件命令使用 OH_MY_SAGE_URL 和 OH_MY_SAGE_TOKEN。"
                ),
                concat!(
                    "Pull keeps files whose rule bodies differ from the hub. Review those edits before syncing.\n",
                    "Use mijia_auth and mijia_disconnect in your MCP client. Neither is available via rules call.\n",
                    "Default: stdio, offline. MIJIA_LIVE_GATEWAY=1 allows explicit gateway login.\n",
                    "Hub writes require GATEWAY_URL and a verified MIJIA_TRUSTED_HUB_DID.\n",
                    "With --env-file, set these options in the file. Supply a fresh login code only to mijia_auth.\n",
                    "File commands use OH_MY_SAGE_URL and OH_MY_SAGE_TOKEN."
                )
            )
        ),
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
