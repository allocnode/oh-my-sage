/**
 * MCP Server - 工具函数
 */

import { mcpText } from "../i18n/mcp.js";
import { z } from "zod";
import type { CallToolResult } from "@modelcontextprotocol/sdk/types.js";
import type { DeviceInfo, MiotActionCapability, MiotEventCapability, MiotPropertyCapability, MiotValueListItem, MiotValueRange } from "../core/types/device.js";
import { geekReasonLabel, restrictGeekCapabilities } from "../core/tools/device.js";
import { summarizeEvidence } from "../core/tools/deviceCards.js";
import type { Graph, GraphNode } from "../core/types/graph.js";
import { summarizeGraph, graphHash, layoutHash } from "../core/index.js";

// 响应格式枚举
export const ResponseFormatSchema = z.enum(["markdown", "json"]);

// ==================== 输出卫生 ====================

/** 单个工具结果文本的硬上限（UTF-8 字节） */
export const MAX_RESULT_BYTES = 40_000;
/** Maximum serialized size of structuredContent, in UTF-8 bytes. */
export const MAX_STRUCTURED_BYTES = 1_000_000;
/** 默认截断提示 */
export const DEFAULT_TRUNCATION_HINT = mcpText("请缩小查询范围后重试");

/**
 * 格式化 JSON 输出（紧凑，无缩进）
 */
export function formatJson(data: unknown): string {
  return JSON.stringify(data) ?? "null";
}

function byteLength(text: string): number {
  return Buffer.byteLength(text, "utf8");
}

/**
 * 按 UTF-8 字节硬截断文本。超限时在安全边界切断（不拆分代理对，优先最后一个换行），
 * 并追加一行截断说明（含如何缩小范围的提示）。返回结果总字节数不超过 maxBytes。
 */
export function capText(text: string, hint: string = DEFAULT_TRUNCATION_HINT, maxBytes: number = MAX_RESULT_BYTES): string {
  const limit = Math.max(0, Math.min(maxBytes, MAX_RESULT_BYTES));
  const total = byteLength(text);
  if (total <= limit) return text;

  const buildNote = (shown: number): string => mcpText("\n[已截断：原始 {0} 字节，仅显示前 {1} 字节。{2}]", total, shown, hint);
  // 用上限值估算说明行长度（位数只会更少），保证总长不超限
  const budget = Math.max(0, limit - byteLength(buildNote(limit)));

  // 按码点累加，天然不会拆开代理对
  let bytes = 0;
  let cut = 0;
  for (const ch of text) {
    const size = byteLength(ch);
    if (bytes + size > budget) break;
    bytes += size;
    cut += ch.length;
  }

  // 优先在最后一个换行处切断，但不丢弃超过一半的可用内容
  const newline = text.lastIndexOf("\n", cut - 1);
  if (newline > 0 && newline >= cut / 2) cut = newline;

  const head = text.slice(0, cut);
  return `${head}${buildNote(byteLength(head))}`;
}

export interface TextResultOptions {
  /** 截断时提示如何缩小范围 */
  hint?: string;
  /** 文本上限（字节），不超过 MAX_RESULT_BYTES */
  maxBytes?: number;
}

// A tool with an outputSchema must return structuredContent on success. A truncated
// string is not a usable substitute for a list or a graph in a client program.
export function textResult(
  text: string,
  structured?: Record<string, unknown>,
  isError?: boolean,
  options: TextResultOptions = {}
): CallToolResult {
  if (!isError && structured !== undefined && byteLength(formatJson(structured)) > MAX_STRUCTURED_BYTES) {
    const message = mcpText("Error: 结构化结果超过 {0} 字节。{1}", MAX_STRUCTURED_BYTES, options.hint ?? DEFAULT_TRUNCATION_HINT);
    return { isError: true, content: [{ type: "text", text: capText(message, options.hint, options.maxBytes) }] };
  }
  const content = [{ type: "text" as const, text: capText(text, options.hint, options.maxBytes) }];
  if (isError) return { content, isError: true };
  return structured === undefined ? { content } : { content, structuredContent: structured };
}

/** 紧凑 JSON 结果 */
export function jsonResult(data: Record<string, unknown>, options: TextResultOptions = {}): CallToolResult {
  return textResult(formatJson(data), data, false, options);
}

// A write may already have taken effect. Never turn a large diff, rule text or
// variable value into an apparent failure that invites a duplicate submission.
const WRITE_HINT = mcpText("结果过大，请先查询状态，不要重复提交");
export const WriteReceiptSchema = z.object({ truncated: z.literal(true).optional().describe(WRITE_HINT) });

export function writeResult(data: Record<string, unknown>, text?: string): CallToolResult {
  const json = formatJson(data);
  if (byteLength(json) <= MAX_STRUCTURED_BYTES) {
    return { content: [{ type: "text", text: capText(text ?? json, WRITE_HINT) }], structuredContent: data };
  }
  const receipt: Record<string, unknown> = { truncated: true };
  for (const key of ["success", "connected", "id", "scope", "graphId", "draftId", "hash", "layoutHash", "nodeCount", "enable"]) {
    const value = data[key];
    if (typeof value === "boolean" || typeof value === "number" || (typeof value === "string" && value.length <= 256)) {
      receipt[key] = value;
    }
  }
  if (typeof data.message === "string") receipt.message = `${capText(data.message, WRITE_HINT, 1024)}${mcpText("。")}${WRITE_HINT}`;
  return jsonResult(receipt);
}

/** 错误结果（仅 content） */
export function errorResult(error: unknown, context: string): CallToolResult {
  return textResult(handleError(error, context), undefined, true);
}

/**
 * 处理错误信息
 */
export function handleError(error: unknown, context: string): string {
  const msg = error instanceof Error ? error.message : String(error);
  if (msg.includes("timeout")) {
    return mcpText("Error: 请求超时。请检查网关连接或网络状态。原始错误: {0} ({1})", msg, context);
  }
  if (msg.includes("not connected") || msg.includes("未连接")) {
    return mcpText("Error: 网关未连接。请先调用 mijia_auth 进行认证。原始错误: {0} ({1})", msg, context);
  }
  return `Error: ${msg} (${context})`;
}

const onlineTag = (online?: boolean): string => online === undefined ? mcpText("[状态未知]") : online ? mcpText("[在线]") : mcpText("[离线]");
const enableTag = (enable?: boolean): string => (enable ? mcpText("[启用]") : mcpText("[禁用]"));

// ==================== 设备 ====================

/**
 * 格式化设备列表为 Markdown（每台设备一行）
 */
export function formatDeviceListMarkdown(devices: Array<{
  name: string;
  did: string;
  modelName?: string;
  online?: boolean;
  roomName?: string;
}>, count: number): string {
  const lines = [mcpText("## 设备列表（{0} 台）", count)];
  for (const device of devices) {
    lines.push(`- ${device.name} (${device.did}) | ${device.roomName || mcpText("未分组")} | ${device.modelName || mcpText("未知")} | ${onlineTag(device.online)}`);
  }
  return lines.join("\n");
}

/** 设备摘要中的属性 */
export interface DevicePropertySummary {
  siid: number;
  piid: number;
  desc: string;
  dtype: string;
  access: string;
  unit?: string;
  range?: MiotValueRange;
  values?: Array<{ v: MiotValueListItem["value"]; d: string }>;
  valuesTruncated?: number;
}

/** 设备摘要 */
export interface DeviceSummary {
  did: string;
  found: boolean;
  name?: string;
  model?: string;
  modelName?: string;
  online?: boolean;
  roomName?: string;
  urn?: string;
  properties?: DevicePropertySummary[];
  events?: Array<{ siid: number; eiid: number; desc: string; args: number[] }>;
  actions?: Array<{ siid: number; aiid: number; desc: string; in: number[] }>;
  specError?: string;
  geek?: DeviceInfo["geek"];
  evidence?: DeviceInfo["evidence"];
}

/** 枚举值最多展示条数 */
export const MAX_ENUM_VALUES = 30;

/** access 数组压缩为短字符串：r=read, w=write, n=notify */
export function accessShort(access: string[] | undefined): string {
  const list = access || [];
  return `${list.includes("read") ? "r" : ""}${list.includes("write") ? "w" : ""}${list.includes("notify") ? "n" : ""}`;
}

function summarizeProperty(property: MiotPropertyCapability): DevicePropertySummary {
  const summary: DevicePropertySummary = {
    siid: property.siid,
    piid: property.piid,
    desc: property.desc,
    dtype: property.dtype,
    access: accessShort(property.access),
  };
  if (property.unit) summary.unit = property.unit;
  if (property.range) summary.range = property.range;
  if (property.list && property.list.length > 0) {
    summary.values = property.list.slice(0, MAX_ENUM_VALUES).map((item) => ({ v: item.value, d: item.description }));
    if (property.list.length > MAX_ENUM_VALUES) summary.valuesTruncated = property.list.length - MAX_ENUM_VALUES;
  }
  return summary;
}

/**
 * 设备详情精简摘要：属性/事件/动作各出现一次，不重复 triggers/readable。
 * siids 非空时只保留这些服务。
 */
export function summarizeDevice(device: DeviceInfo, siids?: number[]): DeviceSummary {
  if (device.found === false) return { did: device.did, found: false };
  const filtered = filterDeviceBySiids(device, siids);
  const summary: DeviceSummary = {
    did: device.did,
    found: true,
    name: device.name,
    model: device.model,
    modelName: device.modelName,
    online: device.online,
    roomName: device.roomName,
    urn: device.urn,
    properties: (filtered.properties || []).map(summarizeProperty),
    events: (filtered.events || []).map((e) => ({ siid: e.siid, eiid: e.eiid, desc: e.desc, args: (e.arguments || []).map((a) => a.piid) })),
    actions: (filtered.actions || [])
      .filter((a) => a.type === "action" && typeof a.aiid === "number")
      .map((a) => ({ siid: a.siid, aiid: a.aiid as number, desc: a.desc, in: (a.in || []).map((p) => p.piid) })),
  };
  if (device.specError) summary.specError = device.specError;
  if (filtered.geek) summary.geek = filtered.geek;
  if (filtered.evidence) summary.evidence = filtered.evidence;
  return summary;
}

/** 完整模式下按 siid 过滤设备能力 */
export function filterDeviceBySiids(device: DeviceInfo, siids?: number[]): DeviceInfo {
  if (!siids || siids.length === 0 || device.found === false) return device;
  const keep = (item: { siid: number }): boolean => siids.includes(item.siid);
  const filtered = {
    ...device,
    properties: device.properties?.filter(keep),
    events: device.events?.filter(keep),
    triggers: device.triggers?.filter(keep),
    actions: device.actions?.filter(keep),
    readable: device.readable?.filter(keep),
  };
  if (device.geek) filtered.geek = restrictGeekCapabilities(device.geek, filtered);
  if (device.evidence) filtered.evidence = summarizeEvidence(device.evidence.items.filter(keep));
  return filtered;
}

function evidenceLines({ summary, items }: NonNullable<DeviceInfo["evidence"]>): string[] {
  return [
    mcpText("规格共 {0} 项，可选 {1} 项，未知 {2} 项，不可选 {3} 项，已引用 {4} 项。",
      summary.declared, summary.eligible, summary.unknown, summary.unavailable, summary.stored),
    ...items.map(({ siid, piid, eiid, aiid, desc, editor, visibility, cards, unconfirmedCards, reasons, stored }) => {
      const iid = piid ?? (eiid !== undefined ? "e" + eiid : "a" + aiid);
      const refs = stored.map((entry) => entry.graphId + "/" + entry.nodeId);
      const pending = unconfirmedCards?.length ? mcpText("待验证 {0}", unconfirmedCards.join(",")) : "";
      const menu = visibility === "nonstandard" ? mcpText("显示非标准功能") : "";
      return ["- " + siid + "." + iid + " " + desc, editor, menu, cards.join(","), pending, reasons.join(","), refs.join(",")].filter(Boolean).join(" | ");
    }),
  ];
}

function geekLine(geek: NonNullable<DeviceInfo["geek"]>): string {
  const states = [geek.trigger, geek.query, geek.set, geek.action, geek.capture].map((state) =>
    state === "available" ? mcpText("可选") : state === "unavailable" ? mcpText("不可选") : mcpText("未知"));
  const options = mcpText("触发 {0}、查询 {1}、设置 {2}、动作 {3}、触发赋值 {4}", ...states);
  const reasons = geek.reasons.length ? ` [${geek.reasons.map(geekReasonLabel).join(mcpText("、"))}]` : "";
  return mcpText("极客版可选性：{0}。下列为型号规格，未验证执行。", options + reasons);
}

function formatValues(values: DevicePropertySummary["values"], truncated?: number): string {
  if (!values) return "";
  const text = values.map((item) => `${item.v}:${item.d}`).join(",");
  return truncated ? `${text},...(+${truncated})` : text;
}

/**
 * 设备摘要 Markdown：每个属性/事件/动作一行
 */
export function formatDeviceSummaryMarkdown(devices: DeviceSummary[]): string {
  const lines: string[] = [];
  for (const device of devices) {
    if (!device.found) {
      lines.push(mcpText("## {0} [注意] 网关设备表中不存在该设备ID（不是设备离线），请核对设备ID", device.did));
      continue;
    }
    lines.push(`## ${device.name} (${device.did}) | ${device.model || mcpText("未知")} | ${device.modelName || mcpText("未知")} | ${device.roomName || mcpText("未分组")} | ${onlineTag(device.online)}`);
    lines.push(`urn: ${device.urn || mcpText("未知")}`);
    if (device.geek) lines.push(geekLine(device.geek));
    if (device.evidence) lines.push(...evidenceLines(device.evidence));
    if (device.specError) lines.push(mcpText("[注意] Spec 读取失败: {0}", device.specError));
    if (device.properties && device.properties.length > 0) {
      lines.push(mcpText("属性 (siid.piid 描述 | dtype | access r/w/n | 单位/范围/取值):"));
      for (const p of device.properties) {
        const extra = [
          p.unit && `unit=${p.unit}`,
          p.range && `range=${p.range.min}..${p.range.max}/${p.range.step}`,
          p.values && `values=${formatValues(p.values, p.valuesTruncated)}`,
        ].filter(Boolean).join(" ");
        lines.push(`- ${p.siid}.${p.piid} ${p.desc} | ${p.dtype} | ${p.access || "-"}${extra ? ` | ${extra}` : ""}`);
      }
    }
    if (device.events && device.events.length > 0) {
      lines.push(mcpText("事件 (siid.eiid 描述 args=参数piid):"));
      for (const e of device.events) lines.push(`- ${e.siid}.${e.eiid} ${e.desc}${e.args.length ? ` args=${e.args.join(",")}` : ""}`);
    }
    if (device.actions && device.actions.length > 0) {
      lines.push(mcpText("动作 (siid.aiid 描述 in=输入piid):"));
      for (const a of device.actions) lines.push(`- ${a.siid}.${a.aiid} ${a.desc}${a.in.length ? ` in=${a.in.join(",")}` : ""}`);
    }
    lines.push("");
  }
  return lines.join("\n").trimEnd();
}

/**
 * 格式化设备详情为 Markdown（完整模式）
 */
export function formatDeviceDetailsMarkdown(devices: Array<{
  name: string;
  geek?: DeviceInfo["geek"];
  evidence?: DeviceInfo["evidence"];
  specError?: string;
  did: string;
  found?: boolean;
  model?: string;
  modelName?: string;
  online?: boolean;
  roomName?: string;
  urn?: string;
  properties?: MiotPropertyCapability[];
  events?: MiotEventCapability[];
  triggers?: Array<{
    desc: string;
    type: string;
    siid?: number;
    piid?: number;
    eiid?: number;
    arguments?: Array<{ piid: number; desc: string; dtype: string; range?: unknown; list?: unknown }>;
  }>;
  actions?: Array<{ desc: string; type: string; siid?: number; piid?: number; aiid?: number; in?: MiotActionCapability["in"] }>;
}>): string {
  const lines = [mcpText("## 设备详情"), ""];

  for (const device of devices) {
    if (device.found === false) {
      lines.push(`### ${device.did}`);
      lines.push(mcpText("- [注意] 网关设备表中不存在该设备ID，无法读取任何能力"));
      lines.push(mcpText("- 这不是「设备离线」：离线设备仍会返回名称、型号和 MIOT 能力"));
      lines.push(mcpText("- 请核对设备ID是否正确，或该设备是否已从网关移除"));
      lines.push("");
      continue;
    }

    lines.push(`### ${device.name} (${device.did})`);
    lines.push(mcpText("- 型号: {0} - {1}", device.model || mcpText("未知"), device.modelName || mcpText("未知")));
    lines.push(mcpText("- 状态: {0}", onlineTag(device.online)));
    lines.push(mcpText("- 房间: {0}", device.roomName || mcpText("未分组")));
    lines.push(`- URN: ${device.urn || mcpText("未知")}`);
    if (device.geek) lines.push(`- ${geekLine(device.geek)}`);
    if (device.evidence) lines.push(...evidenceLines(device.evidence));
    if (device.specError) lines.push(mcpText("[注意] Spec 读取失败: {0}", device.specError));
    lines.push("");

    if (device.properties && device.properties.length > 0) {
      lines.push(mcpText("**属性能力（所有字段）:**"));
      for (const property of device.properties) {
        const details = [
          `siid=${property.siid}`,
          `piid=${property.piid}`,
          `dtype=${property.dtype}`,
          `access=${property.access.join(",") || "none"}`,
          property.unit && `unit=${property.unit}`,
          property.list && `values=${JSON.stringify(property.list)}`,
          property.range && `range=${JSON.stringify(property.range)}`,
        ].filter(Boolean).join(", ");
        lines.push(`  - ${property.desc} (${details})`);
      }
      lines.push("");
    }

    if (device.events && device.events.length > 0) {
      lines.push(mcpText("**事件能力:**"));
      for (const event of device.events) {
        lines.push(`  - ${event.desc} (siid=${event.siid}, eiid=${event.eiid})`);
        for (const arg of event.arguments) {
          const details = [
            `dtype=${arg.dtype}`,
            arg.unit && `unit=${arg.unit}`,
            arg.list && `values=${JSON.stringify(arg.list)}`,
            arg.range && `range=${JSON.stringify(arg.range)}`,
          ].filter(Boolean).join(", ");
          lines.push(mcpText("    - 参数 piid={0}: {1} ({2})", arg.piid, arg.desc, details));
        }
      }
      lines.push("");
    }

    if (device.triggers && device.triggers.length > 0) {
      lines.push(mcpText("**可触发能力:**"));
      for (const t of device.triggers) {
        const ids = [t.siid && `siid=${t.siid}`, t.piid && `piid=${t.piid}`, t.eiid && `eiid=${t.eiid}`].filter(Boolean).join(", ");
        lines.push(`  - ${t.desc} (${t.type}${ids ? `; ${ids}` : ""})`);
        for (const arg of (t.arguments || [])) {
          lines.push(mcpText("    - 参数 piid={0}: {1}, {2}{3}{4}", arg.piid, arg.desc, arg.dtype, arg.list ? `, values=${JSON.stringify(arg.list)}` : "", arg.range ? `, range=${JSON.stringify(arg.range)}` : ""));
        }
      }
      lines.push("");
    }

    if (device.actions && device.actions.length > 0) {
      lines.push(mcpText("**可执行动作:**"));
      for (const a of device.actions) {
        const ids = [a.siid && `siid=${a.siid}`, a.piid && `piid=${a.piid}`, a.aiid && `aiid=${a.aiid}`].filter(Boolean).join(", ");
        lines.push(`  - ${a.desc} (${a.type}${ids ? `; ${ids}` : ""})`);
        for (const input of a.in || []) {
          const details = [
            `dtype=${input.dtype}`,
            input.unit && `unit=${input.unit}`,
            input.list && `values=${JSON.stringify(input.list)}`,
            input.range && `range=${JSON.stringify(input.range)}`,
          ].filter(Boolean).join(", ");
          lines.push(mcpText("    - 参数 piid={0}: {1} ({2})", input.piid, input.desc, details));
        }
      }
      lines.push("");
    }
  }

  return lines.join("\n");
}

// ==================== 规则 ====================

/**
 * 格式化规则列表为 Markdown（每条规则一行）
 */
export function formatGraphListMarkdown(graphs: Array<{
  name: string;
  id: string;
  enable?: boolean;
}>): string {
  const lines = [mcpText("## 自动化规则列表（{0} 条）", graphs.length)];
  for (const g of graphs) lines.push(`- ${g.name} (${g.id}) ${enableTag(g.enable)}`);
  return lines.join("\n");
}

/**
 * mijia_get_graph 输出整形（纯函数）。
 * - node_ids 非空：规则头 + 指定节点完整 JSON（missingIds 列出不存在的节点）
 * - detail=full：{hash, graph}
 * - 默认 summary：summarizeGraph 紧凑摘要
 */
export function shapeGraphOutput(graph: Graph, options: { detail?: "summary" | "full"; nodeIds?: string[] } = {}): Record<string, unknown> {
  const nodes: GraphNode[] = graph.nodes || [];
  if (options.nodeIds && options.nodeIds.length > 0) {
    const wanted = new Set(options.nodeIds);
    const picked = nodes.filter((node) => wanted.has(node.id));
    const found = new Set(picked.map((node) => node.id));
    const missingIds = options.nodeIds.filter((id) => !found.has(id));
    return {
      id: graph.id,
      name: graph.cfg?.userData?.name || graph.id,
      enable: graph.cfg?.enable ?? false,
      hash: graphHash(nodes),
      layoutHash: layoutHash(nodes),
      nodeCount: nodes.length,
      nodes: picked,
      ...(missingIds.length > 0 ? { missingIds } : {}),
    };
  }
  if (options.detail === "full") return { hash: graphHash(nodes), layoutHash: layoutHash(nodes), graph };
  return { ...summarizeGraph({ ...graph, nodes }), layoutHash: layoutHash(nodes) };
}

/**
 * 格式化设备引用扫描结果为 Markdown
 */
export function formatDeviceUsageMarkdown(report: {
  devices: Array<{
    did: string;
    name: string;
    found: boolean;
    nodeCount: number;
    graphs: Array<{
      graphId: string;
      name: string;
      enable: boolean;
      nodes: Array<{ nodeId: string; nodeType: string; role: string; target: string }>;
    }>;
  }>;
  orphans: Array<{ did: string; graphs: string[] }>;
  scannedGraphs: number;
  unreadableGraphs: string[];
}): string {
  const ROLE_LABEL: Record<string, string> = { trigger: mcpText("触发"), read: mcpText("读取"), write: mcpText("控制") };
  const lines = [mcpText("## 设备引用扫描（扫描规则 {0} 条）", report.scannedGraphs)];

  for (const device of report.devices) {
    lines.push(`### ${device.name} (${device.did})${device.found ? "" : mcpText(" [注意] 该设备已不在网关设备表中")}`);
    if (device.graphs.length === 0) {
      lines.push(mcpText("- 没有任何规则引用此设备"));
      continue;
    }
    lines.push(mcpText("- 命中 {0} 条规则，共 {1} 个节点", device.graphs.length, device.nodeCount));
    for (const graph of device.graphs) {
      lines.push(`- ${graph.name} (${graph.graphId}) ${enableTag(graph.enable)}`);
      for (const node of graph.nodes) {
        lines.push(`  - ${node.nodeId} | ${node.nodeType} | ${ROLE_LABEL[node.role] || node.role} | ${node.target}`);
      }
    }
  }

  if (report.orphans.length > 0) {
    lines.push(mcpText("### [注意] 残留引用（设备已删除但规则仍在引用）"));
    for (const orphan of report.orphans) {
      lines.push(`- ${orphan.did} -> ${orphan.graphs.join(", ")}`);
    }
  }

  if (report.unreadableGraphs.length > 0) {
    lines.push(mcpText("### [注意] 读取失败的规则（引用情况未知）"), `- ${report.unreadableGraphs.join(", ")}`);
  }

  return lines.join("\n");
}

// ==================== 变量 ====================

/**
 * 格式化变量列表为 Markdown（每个变量一行）
 */
export function formatVariableListMarkdown(
  variables: Array<{ id?: string; userData?: { name?: string }; type?: string; value?: unknown }>,
  scope: string
): string {
  const lines = [mcpText("## 变量列表（作用域 {0}，{1} 个）", scope, variables.length)];
  for (const v of variables) {
    const name = v.userData?.name || mcpText("未命名");
    lines.push(mcpText("- {0}{1} | {2} | 值: {3}", name, v.id ? ` (${v.id})` : "", v.type || mcpText("未知"), typeof v.value === "string" ? v.value : JSON.stringify(v.value)));
  }
  return lines.join("\n");
}

// ==================== 校验结果 ====================

/** 校验条目精简为 {nodeId, type, message} */
export function compactIssues(items: Array<{ nodeId: string; type: string; message: string }>): Array<{ nodeId: string; type: string; message: string }> {
  // A graph submitted for validation can itself contain missing or non-string IDs.
  return items.map(({ nodeId, type, message }) => ({ nodeId: String(nodeId ?? "(empty)"), type, message }));
}
