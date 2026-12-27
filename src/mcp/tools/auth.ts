/**
 * MCP Server - 认证相关工具
 */

import { mcpText, toolText } from "../../i18n/mcp.js";
import { z } from "zod";
import type { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import type { GatewayManager } from "../../core/gateway/manager.js";
import { getConfig, normalizeGatewayUrl, type Config } from "../config.js";
import { formatJson, textResult, writeResult, WriteReceiptSchema } from "../utils.js";

export function registerAuthTools(
  server: McpServer,
  gatewayManager: GatewayManager,
  config: Required<Config> = getConfig()
): void {
  // ==================== mijia_auth ====================
  server.registerTool(
    "mijia_auth",
    {
      title: toolText("mijia_auth", "title", "连接米家网关"),
      outputSchema: WriteReceiptSchema.extend({ success: z.literal(true), connected: z.literal(true), gateway_url: z.string().optional() }),
      description: toolText("mijia_auth", "description", `连接米家网关并建立认证 Session。

此工具必须在调用其他任何工具之前调用，用于建立与米家网关的安全连接。
建议先调用 mijia_status：若已连接（例如 HTTP 模式下其他会话已登录），可直接使用，无需登录码。

注意：登录码是一次性的：一个登录码只能用于一次认证尝试（成功或失败后即作废）。
每次连接都必须向用户索取一个【新的】登录码，不可复用旧码。

已连接时如需更换网关或重新登录，传 reconnect=true，不要先调用 mijia_disconnect：
新连接认证成功后才会替换现有连接；失败时现有连接保持可用，不影响其他客户端。

Args:
  - passcode (string): 6位数字登录码，从网关设备上获取
  - gateway_url (string, optional): 网关地址。未提供时使用 MCP 配置的 GATEWAY_URL 环境变量；两者都没有时会返回错误，请提供地址
  - reconnect (boolean, optional): 已连接时仍重新登录（更换网关或刷新登录），默认 false

Returns:
  - success: boolean - 连接是否成功
  - message: string - 连接状态信息

Error Handling:
  - "登录码格式错误" - passcode 不是6位数字
  - "未配置网关地址" - 未提供 gateway_url 且未设置 GATEWAY_URL，请提供网关地址
  - "网关已连接且可直接使用" - 已有连接（可能来自其他会话），直接调用其他工具即可
  - "网关连接失败" - 无法连接到网关地址
  - "登录码已被使用或无效" - 登录码一次性，需重新获取新登录码`),
      inputSchema: z.object({
        passcode: z.string().regex(/^\d{6}$/, mcpText("必须是6位数字")).describe(mcpText("6位数字登录码（一次性，每次连接都需新的）")),
        gateway_url: z.string().min(1).optional().describe(mcpText("网关地址，可选；缺省时使用 GATEWAY_URL 环境变量，两者都无则报错")),
        reconnect: z.boolean().optional().describe(mcpText("已连接时仍重新登录（更换网关或刷新登录）；新连接成功后才替换现有连接，默认 false")),
      }),
      annotations: {
        readOnlyHint: false,
        destructiveHint: false,
        idempotentHint: false,
        openWorldHint: true,
      },
    },
    async ({ passcode, gateway_url, reconnect }) => {
      if (gatewayManager.isConnected() && !reconnect) {
        // HTTP 模式下多个客户端共享同一网关连接：新会话无需登录码即可直接使用
        return textResult(
          formatJson({
            success: false,
            connected: true,
            error: mcpText("网关已连接且可直接使用，无需再次认证（不需要登录码）；如确需更换网关或重新登录，传 reconnect=true（新连接成功后才替换现有连接）"),
          }),
          undefined,
          true
        );
      }
      try {
        const url = gateway_url === undefined ? config.gatewayUrl : normalizeGatewayUrl(gateway_url, "gateway_url");
        if (!url) {
          return textResult(formatJson({ success: false, error: mcpText("未配置网关地址：请在 gateway_url 参数中提供网关地址，或在 MCP 配置里设置 GATEWAY_URL 环境变量") }), undefined, true);
        }
        // reconnect=false 时在登录队列里再确认一次：排在另一次登录之后时不重复消耗登录码
        await gatewayManager.connect(passcode, url, { skipIfConnected: !reconnect });
        return writeResult(
          { success: true, connected: true, gateway_url: url },
          formatJson({ success: true, message: mcpText("连接成功"), gateway_url: url })
        );
      } catch (error) {
        const connected = gatewayManager.isConnected();
        return textResult(
          formatJson({
            success: false,
            error: String(error),
            ...(connected ? { connected: true, message: mcpText("新连接失败，原有网关连接保持可用") } : {}),
          }),
          undefined,
          true
        );
      }
    }
  );

  // ==================== mijia_disconnect ====================
  server.registerTool(
    "mijia_disconnect",
    {
      title: toolText("mijia_disconnect", "title", "断开网关连接"),
      outputSchema: z.object({ success: z.literal(true), connected: z.literal(false) }),
      description: toolText("mijia_disconnect", "description", `断开与米家网关的连接。

仅在用户明确要求断开时调用；完成任务后不要调用。
HTTP 常驻模式下所有客户端共享这一个连接，断开会让所有客户端同时失去连接，且需要用户提供新的登录码才能重新连接。
更换网关或重新登录请用 mijia_auth 的 reconnect=true，不需要先断开。`),
      inputSchema: z.object({}),
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async () => {
      try {
        await gatewayManager.disconnect();
        return textResult(formatJson({ success: true, message: mcpText("已断开") }), { success: true, connected: false });
      } catch (error) {
        return textResult(formatJson({ success: false, error: String(error) }), undefined, true);
      }
    }
  );

  // ==================== mijia_status ====================
  server.registerTool(
    "mijia_status",
    {
      title: toolText("mijia_status", "title", "检查连接状态"),
      outputSchema: z.object({
        autoLogin: z.enum(["pending", "active", "paused", "stopped"]).optional(),
        retryAfterSeconds: z.number().int().nonnegative().optional(),
        connected: z.boolean(), responsive: z.boolean().optional(), latencyMs: z.number().optional(), error: z.string().optional(),
      }),
      description: toolText("mijia_status", "description", `检查与米家网关的连接状态。

已连接时可直接调用其他工具。自动登录 pending 且提供 retryAfterSeconds 时等待重试，stopped 时检查授权和配置。手动登录才需要新的极客版登录码。

Args:
  - verify (boolean, optional): 向网关实际发一次轻量只读请求，确认连接确实可用（不消耗登录码、不重新登录），默认 false

Returns:
  - connected: boolean - 本地记录的连接状态
  - responsive: boolean - 仅 verify=true 时返回，网关是否实际响应
  - latencyMs: number - 仅 verify=true 时返回，请求耗时
  - error: string - 仅 verify=true 且未响应时返回`),
      inputSchema: z.object({
        verify: z.boolean().optional().describe(mcpText("向网关实际发一次只读请求确认连接可用，默认 false")),
      }),
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ verify }) => {
      if (verify && gatewayManager.verify) {
        const result = await gatewayManager.verify();
        return textResult(formatJson(result), { ...result });
      }
      const connected = gatewayManager.isConnected();
      return textResult(formatJson({ connected }), { connected });
    }
  );
}
