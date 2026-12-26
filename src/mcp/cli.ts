#!/usr/bin/env node
/**
 * oh-my-sage MCP Server 命令行入口（package bin）
 * 米家自动化极客版 MCP 服务
 *
 * 默认 stdio 传输；传 --http 或设置 MCP_TRANSPORT=http 时改用 Streamable HTTP。
 * 编程使用请导入 index.js，导入它不会启动服务。
 */

import { systemLocale } from "../i18n/system.js";
import { mcpText } from "../i18n/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { ConfigError, getConfig, type Config } from "./config.js";
import { resolveHttpOptions, startHttpServer } from "./http.js";
import { createServer, SERVER_VERSION } from "./server.js";

const HELP = systemLocale() === "en" ? `oh-my-sage-mcp ${SERVER_VERSION}
MCP server for Xiaomi Home Geek Mode automations

Usage:
  oh-my-sage-mcp              Use stdio (launched by your agent)
  oh-my-sage-mcp --http       Serve Streamable HTTP at http://127.0.0.1:3790/mcp
  oh-my-sage-mcp --version    Print the version
  oh-my-sage-mcp --help       Show this help

Environment:
  GATEWAY_URL                 Xiaomi Home hub URL, e.g. http://<hub IP>. Bare IPv4 addresses use HTTP.
  MCP_TRANSPORT=http          Same as --http
  MCP_HTTP_HOST / MCP_HTTP_PORT / MCP_AUTH_TOKEN / MCP_ALLOWED_HOSTS  HTTP options
  MCP_SESSION_TTL_MINUTES     Idle client session lifetime in minutes (default 30)
  OH_MY_SAGE_LANG             zh or en (default: system language)

Documentation: https://github.com/allocnode/oh-my-sage/blob/main/README.en.md` : `oh-my-sage-mcp ${SERVER_VERSION}
米家自动化极客版 MCP Server

用法：
  oh-my-sage-mcp              以 stdio 方式运行（由 AI Agent 启动）
  oh-my-sage-mcp --http       以 Streamable HTTP 方式运行，地址 http://127.0.0.1:3790/mcp
  oh-my-sage-mcp --version    显示版本号
  oh-my-sage-mcp --help       显示本帮助

环境变量：
  GATEWAY_URL                 米家中枢网关地址，写成 http://<网关 IP>；只写 IP（可带端口）时自动补 http://
  MCP_TRANSPORT=http          等同于 --http
  MCP_HTTP_HOST / MCP_HTTP_PORT / MCP_AUTH_TOKEN / MCP_ALLOWED_HOSTS  HTTP 模式参数
  MCP_SESSION_TTL_MINUTES     HTTP 模式下客户端会话空闲多少分钟后回收，默认 30

  OH_MY_SAGE_LANG             zh 或 en，默认跟随系统语言

文档：https://github.com/allocnode/oh-my-sage`;

function isHttpTransport(): boolean {
  return process.argv.slice(2).includes("--http") || (process.env.MCP_TRANSPORT || "").toLowerCase() === "http";
}

/**
 * 启动 MCP Server
 */
async function main(): Promise<void> {
  const args = process.argv.slice(2);
  if (args.includes("--version") || args.includes("-v")) {
    console.log(SERVER_VERSION);
    return;
  }
  if (args.includes("--help") || args.includes("-h")) {
    console.log(HELP);
    return;
  }

  // 启动前先校验配置：地址写错时直接退出并说明原因，而不是等到登录时才报错
  let userConfig: Config | undefined;
  try {
    const config = getConfig();
    userConfig = config.gatewayUrl ? { gatewayUrl: config.gatewayUrl } : undefined;
  } catch (error) {
    if (error instanceof ConfigError) {
      console.error(mcpText("配置错误：{0}", error.message));
      // 不用 process.exit：让 stderr 在 macOS 管道上也能写完；此时还没有启动任何服务，进程会自然退出
      process.exitCode = 1;
      return;
    }
    throw error;
  }

  if (isHttpTransport()) {
    const running = await startHttpServer({ ...resolveHttpOptions(process.env), userConfig });
    console.error(`oh-my-sage MCP Server running on ${running.url}`);

    // ==================== 优雅退出 ====================
    let stopping = false;
    const shutdown = (signal: string): void => {
      if (stopping) return;
      stopping = true;
      console.error(mcpText("收到 {0}，正在关闭 MCP Server", signal));
      const force = setTimeout(() => process.exit(1), 5000);
      force.unref();
      running.close().then(
        () => process.exit(0),
        (error: unknown) => {
          console.error(mcpText("关闭失败:"), error);
          process.exit(1);
        }
      );
    };
    process.on("SIGINT", () => shutdown("SIGINT"));
    process.on("SIGTERM", () => shutdown("SIGTERM"));
    return;
  }

  const server = createServer(userConfig);
  const transport = new StdioServerTransport();

  await server.connect(transport);
  console.error("oh-my-sage MCP Server running on stdio");
}

// 启动服务器
main().catch((error) => {
  console.error("Fatal error:", error instanceof Error ? error.message : error);
  process.exit(1);
});
