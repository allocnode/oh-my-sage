/**
 * MCP 服务 - 变量管理工具
 */

import { mcpText, toolText } from "../../i18n/mcp.js";
import { z } from "zod";
import type { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import type { GatewayManager } from "../../core/gateway/manager.js";
import { getVariables, setVariable, createVariable, deleteVariable, getVariableValue, getVariableConfig, coerceVariableValue } from "../../core/index.js";
import {
  ResponseFormatSchema,
  formatJson,
  textResult,
  jsonResult,
  writeResult,
  WriteReceiptSchema,
  errorResult,
  formatVariableListMarkdown,
} from "../utils.js";

export const CreateVariableToolInputSchema = z.object({
  id: z.string().regex(/^[a-zA-Z0-9]+$/, mcpText("id 必须是纯字母数字，不能含下划线/连字符")).describe(mcpText("变量ID，纯字母数字")),
  type: z.enum(["number", "string"]).describe(mcpText("变量类型")),
  // number 放在前面：部分客户端按 anyOf 的第一个类型转换参数，string 在前时数字会被当作字符串传来
  value: z.union([z.number(), z.string()]).describe(mcpText("初始值；type=number 时传数字")),
  name: z.string().trim().min(1, mcpText("name 不能为空")).optional().describe(mcpText("显示名称，可选，默认与 id 相同")),
  scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
});

export const CreateVariableInputSchema = CreateVariableToolInputSchema
  .transform((input) => ({ ...input, value: coerceVariableValue(input.type, input.value) }))
  .refine(
    ({ type, value }) => typeof value === type,
    { message: mcpText("value 必须与 type 匹配"), path: ["value"] }
  );

const VARIABLE_HINT = mcpText("变量过多，请用 mijia_get_variable_value 按 id 单独查询");
const VariableValue = z.union([z.number(), z.string()]);
const VariableRef = z.object({ id: z.string(), scope: z.string() });
const VariableWrite = WriteReceiptSchema.extend({ success: z.literal(true), id: z.string().optional(), scope: z.string().optional() });

/** 把核心层返回值包装为对象，便于作为 structuredContent */
function asRecord(data: unknown): Record<string, unknown> {
  return data && typeof data === "object" && !Array.isArray(data) ? (data as Record<string, unknown>) : { value: data };
}

export function registerVariableTools(
  server: McpServer,
  gatewayManager: GatewayManager
): void {
  // ==================== mijia_get_variables ====================
  server.registerTool(
    "mijia_get_variables",
    {
      title: toolText("mijia_get_variables", "title", "获取变量列表"),
      outputSchema: z.object({
        count: z.number(), scope: z.string(),
        variables: z.array(z.object({
          id: z.string().optional(), scope: z.string().optional(), type: z.string().optional(), value: VariableValue.optional(),
          userData: z.object({ name: z.string().optional() }).passthrough().optional(),
        }).passthrough()),
      }),
      description: toolText("mijia_get_variables", "description", `获取自动化变量列表。

变量可用于规则间的数据传递和状态存储。

参数：
  - scope (string, optional): 变量作用域，默认 "global"
  - response_format: markdown 每个变量一行；json 为紧凑 JSON {count, scope, variables}`),
      inputSchema: z.object({
        scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
        response_format: ResponseFormatSchema.optional().default("markdown").describe(mcpText("输出格式")),
      }),
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ scope = "global", response_format = "markdown" }) => {
      try {
        gatewayManager.ensureConnected();
        const result = await getVariables(gatewayManager.gateway!, scope);
        if (!result.success) return errorResult(new Error(result.error), "get_variables");

        const variables = result.data ?? [];
        const output = { count: variables.length, scope, variables };

        if (response_format === "json") return jsonResult(output, { hint: VARIABLE_HINT });
        return textResult(formatVariableListMarkdown(variables, scope), output, false, { hint: VARIABLE_HINT });
      } catch (error) {
        return errorResult(error, "get_variables");
      }
    }
  );

  // ==================== mijia_set_variable ====================
  server.registerTool(
    "mijia_set_variable",
    {
      title: toolText("mijia_set_variable", "title", "设置变量值"),
      outputSchema: VariableWrite.extend({ value: VariableValue.optional() }),
      description: toolText("mijia_set_variable", "description", `设置自动化变量的值。

参数：
  - id (string): 变量ID
  - value (string | number): 变量值
  - scope (string, optional): 变量作用域，默认 "global"`),
      inputSchema: z.object({
        id: z.string().describe(mcpText("变量ID")),
        value: z.union([z.number(), z.string()]).describe(mcpText("变量值")),
        scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
      }),
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ id, value, scope = "global" }) => {
      try {
        gatewayManager.ensureConnected();
        const result = await setVariable(gatewayManager.gateway!, id, value, scope);
        if (!result.success) return errorResult(new Error(result.error), "set_variable");

        return writeResult({ success: true, id, value, scope }, result.message || mcpText("变量 {0} 已更新为 {1}", id, value));
      } catch (error) {
        return errorResult(error, "set_variable");
      }
    }
  );

  // ==================== mijia_create_variable ====================
  server.registerTool(
    "mijia_create_variable",
    {
      title: toolText("mijia_create_variable", "title", "创建变量"),
      outputSchema: VariableWrite.extend({ type: z.enum(["number", "string"]).optional(), value: VariableValue.optional() }),
      description: toolText("mijia_create_variable", "description", `创建一个新的自动化变量。

注意：网关要求 id 必须是纯字母数字（不能含下划线、连字符或中文），否则返回 "Invalid id format"。

参数：
  - id (string): 变量ID，纯字母数字
  - type (string): "number" 或 "string"
  - value (string | number): 初始值
  - name (string, optional): 显示名称（可含中文），默认与 id 相同
  - scope (string, optional): 变量作用域，默认 "global"`),
      inputSchema: CreateVariableToolInputSchema,
      annotations: {
        readOnlyHint: false,
        destructiveHint: false,
        idempotentHint: false,
        openWorldHint: true,
      },
    },
    async ({ id, type, value, name, scope = "global" }) => {
      try {
        const parsed = CreateVariableInputSchema.safeParse({ id, type, value, name, scope });
        if (!parsed.success) {
          return textResult(parsed.error.issues.map((issue) => issue.message).join(mcpText("；")), undefined, true);
        }
        const input = parsed.data;
        gatewayManager.ensureConnected();
        const result = await createVariable(gatewayManager.gateway!, input.id, input.type, input.value, input.name, input.scope);
        if (!result.success) return errorResult(new Error(result.error), "create_variable");

        return writeResult({ success: true, id, type, value: input.value, scope: input.scope }, result.message || mcpText("变量 {0} 创建成功", id));
      } catch (error) {
        return errorResult(error, "create_variable");
      }
    }
  );

  // ==================== mijia_delete_variable ====================
  server.registerTool(
    "mijia_delete_variable",
    {
      title: toolText("mijia_delete_variable", "title", "删除变量"),
      outputSchema: VariableWrite,
      description: toolText("mijia_delete_variable", "description", `删除一个自动化变量。删除前会扫描全部规则；仍被引用或无法完成引用检查时会拒绝删除。

参数：
  - id (string): 变量ID
  - scope (string, optional): 变量作用域，默认 "global"`),
      inputSchema: z.object({
        id: z.string().describe(mcpText("变量ID")),
        scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
      }),
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ id, scope = "global" }) => {
      try {
        gatewayManager.ensureConnected();
        const result = await deleteVariable(gatewayManager.gateway!, id, scope);
        if (!result.success) return errorResult(new Error(result.error), "delete_variable");

        return writeResult({ success: true, id, scope }, result.message || mcpText("变量 {0} 删除成功", id));
      } catch (error) {
        return errorResult(error, "delete_variable");
      }
    }
  );

  // ==================== mijia_get_variable_value ====================
  server.registerTool(
    "mijia_get_variable_value",
    {
      title: toolText("mijia_get_variable_value", "title", "获取变量当前值"),
      outputSchema: VariableRef.extend({ value: VariableValue }),
      description: toolText("mijia_get_variable_value", "description", `获取单个变量的当前值。

参数：
  - id (string): 变量ID
  - scope (string, optional): 变量作用域，默认 "global"`),
      inputSchema: z.object({
        id: z.string().describe(mcpText("变量ID")),
        scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
      }),
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ id, scope = "global" }) => {
      try {
        gatewayManager.ensureConnected();
        const result = await getVariableValue(gatewayManager.gateway!, id, scope);
        if (!result.success) return errorResult(new Error(result.error), "get_variable_value");

        return textResult(formatJson(result.data), asRecord(result.data));
      } catch (error) {
        return errorResult(error, "get_variable_value");
      }
    }
  );

  // ==================== mijia_get_variable_config ====================
  server.registerTool(
    "mijia_get_variable_config",
    {
      title: toolText("mijia_get_variable_config", "title", "获取变量配置"),
      outputSchema: VariableRef.extend({ config: z.unknown() }),
      description: toolText("mijia_get_variable_config", "description", `获取单个变量的配置（类型、显示名称等）。

参数：
  - id (string): 变量ID
  - scope (string, optional): 变量作用域，默认 "global"`),
      inputSchema: z.object({
        id: z.string().describe(mcpText("变量ID")),
        scope: z.string().default("global").describe(mcpText("变量作用域，默认 global")),
      }),
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: true,
      },
    },
    async ({ id, scope = "global" }) => {
      try {
        gatewayManager.ensureConnected();
        const result = await getVariableConfig(gatewayManager.gateway!, id, scope);
        if (!result.success) return errorResult(new Error(result.error), "get_variable_config");

        return textResult(formatJson(result.data), asRecord(result.data));
      } catch (error) {
        return errorResult(error, "get_variable_config");
      }
    }
  );
}
