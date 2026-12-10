/**
 * oh-my-sage MCP Server
 * 米家自动化极客版 MCP 服务：编程使用的导出入口
 *
 * 导入本文件不会启动任何服务；命令行入口见 cli.ts。
 */

import { getConfig, type Config } from "./config.js";
import { resolveHttpOptions, startHttpServer } from "./http.js";
import { createServer, SERVER_VERSION } from "./server.js";

export { createServer, getConfig, resolveHttpOptions, startHttpServer, SERVER_VERSION };
export type { Config };

// 兼容旧的启动方式：已安装的常驻服务和旧配置直接运行 index.js 时转交命令行入口；被导入时不启动任何服务
if (require.main === module) void import("./cli.js");
