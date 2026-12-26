/**
 * MCP Server - 配置管理
 */

import { mcpText } from "../i18n/mcp.js";
import { z } from "zod";
import { DEFAULT_CONNECT_TIMEOUT_MS } from "../core/gateway/client.js";

// 默认配置
// 注意：不为 GATEWAY_URL 设置硬编码默认地址。每个家庭的网关地址都不同，
// 静默回退到某个固定 IP 会导致连接错误的设备并超时。缺省时应提示用户提供地址。
export const DEFAULT_CONFIG = {
  /** WebSocket 握手超时（毫秒），传给网关客户端 */
  CONNECT_TIMEOUT: DEFAULT_CONNECT_TIMEOUT_MS,
} as const;

// 配置 Schema（gatewayUrl 的格式由 normalizeGatewayUrl 检查，以便给出指明变量名的中文提示）
export const ConfigSchema = z.object({
  gatewayUrl: z.string().optional(),
  connectTimeout: z.number().positive().optional(),
});

export type Config = z.infer<typeof ConfigSchema>;

/** 配置无效（例如 GATEWAY_URL 格式错误）；message 可直接展示给用户 */
export class ConfigError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ConfigError";
  }
}

const IPV4_WITH_PORT = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?::(\d{1,5}))?\/?$/;

/**
 * 规范化网关地址：空值返回 ""（由调用方提示用户提供地址）。
 * 只接受 http:// 或 https://；没写协议时只有「纯 IPv4（可带端口）」这种没有歧义的写法会自动补 http://，
 * 主机名等其他写法一律报错，避免把 "gateway:80" 之类当成协议名。
 */
export function normalizeGatewayUrl(raw: string | undefined, source = "GATEWAY_URL"): string {
  const value = (raw ?? "").trim();
  if (!value) return "";
  const example = mcpText("请写成 http://<网关 IP>，例如 http://192.168.0.5");
  const ipv4 = IPV4_WITH_PORT.exec(value);
  if (ipv4) {
    const octetsValid = ipv4.slice(1, 5).every((octet) => Number(octet) <= 255);
    const portValid = ipv4[5] === undefined || (Number(ipv4[5]) >= 1 && Number(ipv4[5]) <= 65535);
    if (!octetsValid || !portValid) throw new ConfigError(mcpText("{0} 无效：「{1}」不是有效的 IP 地址。{2}", source, value, example));
    return `http://${value.replace(/\/$/, "")}`;
  }
  let parsed: URL;
  try {
    parsed = new URL(value);
  } catch {
    throw new ConfigError(mcpText("{0} 无效：「{1}」缺少 http:// 或格式错误。{2}", source, value, example));
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw new ConfigError(mcpText("{0} 无效：「{1}」必须以 http:// 或 https:// 开头。{2}", source, value, example));
  }
  if (!parsed.hostname || !/^https?:\/\/[^/?#]/i.test(value)) {
    throw new ConfigError(mcpText("{0} 无效：「{1}」缺少主机地址。{2}", source, value, example));
  }
  return value;
}

/**
 * 获取配置值
 * 优先级：传入参数 > 环境变量 > 空（缺省时由调用方提示用户提供地址）
 * 地址格式错误时抛出 ConfigError（命令行入口在启动服务前调用一次，出错即退出）
 */
export function getConfig(userConfig?: Config): Required<Config> {
  const config = ConfigSchema.parse(userConfig || {});
  const gatewayUrl = config.gatewayUrl
    ? normalizeGatewayUrl(config.gatewayUrl, "gatewayUrl")
    : normalizeGatewayUrl(process.env.GATEWAY_URL, "GATEWAY_URL");

  return {
    gatewayUrl,
    connectTimeout: config.connectTimeout || DEFAULT_CONFIG.CONNECT_TIMEOUT,
  };
}
