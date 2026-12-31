mod account;
mod bootstrap;
mod camera;
mod config;
mod files;

use config::Command;
use mijia_service::language::msg;
use std::process::ExitCode;

fn main() -> ExitCode {
    mijia_mcp::locale::initialize();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|s| s == "setup") {
        return account::setup_cli(&args[1..]);
    }
    match config::parse(&args, |key| std::env::var(key).ok()) {
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::FAILURE;
        }
        Ok(Command::Version) => println!("{}", env!("CARGO_PKG_VERSION")),
        Ok(Command::Rehearsal(job)) => match job.run() {
            Ok(result) => println!("{result}"),
            Err(reason) => {
                eprintln!("{reason}");
                return ExitCode::FAILURE;
            }
        },
        Ok(Command::Help) => println!(
            "{}{}",
            concat!(
                "mijia-geek-mcp [--http | --env-file PATH --http | --version | --help]\n",
                "mijia-geek-mcp setup begin|wait|bind|cancel|status\n",
                "mijia-geek-mcp rules pull [ID...] [--dir PATH]\n",
                "mijia-geek-mcp rules status [--dir PATH]\n",
                "mijia-geek-mcp rules recovery [reconcile ID | review ID | keep ID CHECKPOINT]\n",
                "mijia-geek-mcp rules push FILE... [--dry-run]\n",
                "mijia-geek-mcp rules call TOOL [JSON]\n",
                "mijia-geek-mcp rules check [ID...]\n",
                "mijia-geek-mcp rules simulate GRAPH.json SCENARIO.json [--json]\n",
                "mijia-geek-mcp rules compare BEFORE.json AFTER.json SCENARIO.json [--json]\n",
                "mijia-geek-mcp rules scan [DID...] [--details] [--shared] [--local] [--verify]\n",
                "\n"
            ),
            msg(
                concat!(
                    "recovery 只限服务所在机器，地址使用 127.0.0.1。reconcile 核对结果，review 列出已删规则的剩余变量，keep 保留变量并解除记录。不会重发写入。\n",
                    "pull 保留与中枢内容不同的本地文件，同步前请先检查差异。\n",
                    "simulate 和 compare 仅读取本地 JSON 文件，输出预计动作，不连接中枢或执行设备指令。\n",
                    "scan 对照设备规格和已存卡片。仅 --local 会通过已配对的 Rust 服务读取本地属性。\n",
                    "--verify 按型号校验原生卡片样例并查看已保存卡片近七天的日志，含明细，不写设备或规则。\n",
                    "--shared 沿用旧服务的只读工具和现有连接，由本机匹配公开规格。\n",
                    "--details 逐项列出接口、卡片和验证结果，隐藏原始属性值。checkedAt 为扫描结束的 Unix 毫秒时间。\n",
                    "请在 MCP 客户端使用 mijia_auth 和 mijia_disconnect，rules call 不支持这两项操作。\n",
                    "默认使用 stdio 离线运行。连接真实中枢需设置 MIJIA_LIVE_GATEWAY=1。\n",
                    "要写入中枢，请设置 GATEWAY_URL 和已核实的 MIJIA_TRUSTED_HUB_DID。\n",
                    "使用 --env-file 时，把这些选项写入配置文件。手动获取的新登录码只交给 mijia_auth。\n",
                    "联网的规则命令使用 OH_MY_SAGE_URL 和 OH_MY_SAGE_TOKEN。"
                ),
                concat!(
                    "Recovery requires 127.0.0.1 on the service host. Reconcile confirms outcomes. Review lists variables of a deleted rule. Keep retains them and releases its journal without replay.\n",
                    "Pull keeps files whose rule bodies differ from the hub. Review those edits before syncing.\n",
                    "Simulate and compare read local JSON files only. They preview intents without contacting a hub or sending commands.\n",
                    "Scan compares specifications and saved cards. Only --local requests property reads through a paired Rust service.\n",
                    "--verify checks native card samples and the last seven days of saved card logs. Includes details, no device or rule writes.\n",
                    "--shared uses a legacy server's read-only tools and matches public specifications on this computer.\n",
                    "--details lists capabilities, cards and outcomes without raw readings. checkedAt is the Unix completion time in milliseconds.\n",
                    "Use mijia_auth and mijia_disconnect in your MCP client. Neither is available via rules call.\n",
                    "Default: stdio, offline. MIJIA_LIVE_GATEWAY=1 allows explicit gateway login.\n",
                    "Hub writes require GATEWAY_URL and a verified MIJIA_TRUSTED_HUB_DID.\n",
                    "With --env-file, set these options in the file. Supply a fresh login code only to mijia_auth.\n",
                    "Online rule commands use OH_MY_SAGE_URL and OH_MY_SAGE_TOKEN."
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
