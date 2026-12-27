#!/usr/bin/env node
/**
 * 规则文件同步命令行（客户端）
 *
 * MCP 服务可能运行在私有服务器上，读不到本机文件。本脚本在本机运行，
 * 通过 Streamable HTTP 调用 MCP 工具，把规则拉成文本文件，或把改好的文件推回网关。
 * Agent 用普通的文件编辑只改需要的几行，再执行一次 push，避免在对话里来回传整张规则。
 *
 * 环境变量：
 *   OH_MY_SAGE_URL    MCP 地址，例如 http://127.0.0.1:3790/mcp
 *   OH_MY_SAGE_TOKEN  Bearer token（服务端设置了 MCP_AUTH_TOKEN 时必填）
 *
 * 用法：
 *   node scripts/rules.mjs pull [规则ID...] [--dir rules]   拉取规则（缺省为全部）
 *   node scripts/rules.mjs push <文件...> [--dry-run]       推送修改；--dry-run 只预览差异
 *   node scripts/rules.mjs status [--dir rules]              对比本地文件与网关是否一致
 *   node scripts/rules.mjs call <工具名> [JSON参数]          直接调用任意 MCP 工具
 */

import { cliText } from "./native-artifact.mjs";
import { readFile, writeFile, mkdir, readdir, lstat, rename, unlink } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import { pathToFileURL } from "node:url";
import { join, resolve } from "node:path";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";

const REVISION = /^[0-9a-f]{16}$/;

// 与原生 rules 的 check_id 一致，另拒绝 Windows 上即使带扩展名仍指向设备的名称。
function checkId(id) {
  if (typeof id !== "string" || !/^[a-zA-Z0-9_-]+$/.test(id) || id === "undefined" ||
      /^(con|prn|aux|nul|com[0-9]|lpt[0-9])$/i.test(id)) {
    throw new Error(cliText("无效的规则文件 ID", "Invalid rule file ID"));
  }
}

function parseRule(content) {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  const headers = new Map();
  let i = 0;
  while (i < lines.length && (!lines[i].trim() || lines[i].trimStart().startsWith("#"))) {
    if (!lines[i].trim()) { i++; continue; }
    const match = /^# (id|base|layout|name|enable):\s*(.*)$/.exec(lines[i].trim());
    if (!match) break;
    i++;
    if (headers.has(match[1])) throw new Error(cliText("文件头重复", "Duplicate rule header"));
    headers.set(match[1], match[2]);
  }
  const id = headers.get("id"), baseHash = headers.get("base"), baseLayoutHash = headers.get("layout");
  checkId(id);
  const text = lines.slice(i).join("\n").trimEnd();
  const hasNode = text.split("\n").some(line => line.trim() && !/^\s*(#|var\s+\$)/.test(line));
  if (!REVISION.test(baseHash) || (baseLayoutHash !== undefined && !REVISION.test(baseLayoutHash)) || !hasNode) {
    throw new Error(cliText("规则内容或版本号无效", "Invalid rule body or revision"));
  }
  return { id, baseHash, baseLayoutHash, text, name: headers.get("name"), enable: headers.get("enable") };
}

async function readRule(file, optional = false) {
  const info = await lstat(file).catch((e) => {
    if (optional && e.code === "ENOENT") return null;
    throw e;
  });
  if (!info) return;
  if (!info.isFile() || info.nlink !== 1) throw new Error(cliText("规则必须是普通文件", "Expected a regular rule file without links"));
  return readFile(file, "utf8");
}

function fail(message) {
  console.error(message);
  process.exit(1);
}

function parseArgs(argv) {
  const positional = [];
  const flags = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--dir") flags.dir = argv[++i];
    else if (arg === "--dry-run") flags.dryRun = true;
    else positional.push(arg);
  }
  return { positional, flags };
}

async function connect() {
  const url = process.env.OH_MY_SAGE_URL;
  if (!url) fail(cliText("请设置 OH_MY_SAGE_URL，例如 http://127.0.0.1:3790/mcp", "Set OH_MY_SAGE_URL, for example http://127.0.0.1:3790/mcp"));
  const token = process.env.OH_MY_SAGE_TOKEN;
  const transport = new StreamableHTTPClientTransport(new URL(url), {
    requestInit: token ? { headers: { Authorization: `Bearer ${token}` } } : undefined,
  });
  const client = new Client({ name: "oh-my-sage-rules", version: "1.0.0" });
  await client.connect(transport);
  return client;
}

/** 调用工具并返回结构化结果；工具报错时直接退出 */
async function callTool(client, name, args) {
  const result = await client.callTool({ name, arguments: args });
  const text = (result.content || []).map((item) => item.text || "").join("\n");
  if (result.isError) fail(text);
  if (result.structuredContent) return result.structuredContent;
  try {
    return JSON.parse(text);
  } catch {
    return { text };
  }
}

async function saveRule(file, id, data, prior, pulling) {
  if (data.truncated || (data.id ?? data.graphId) !== id || (data.graphId !== undefined && data.graphId !== id) ||
      typeof data.text !== "string" || typeof data.hash !== "string" || !REVISION.test(data.hash) ||
      (data.layoutHash !== undefined && (typeof data.layoutHash !== "string" || !REVISION.test(data.layoutHash))) ||
      (data.enable !== undefined && typeof data.enable !== "boolean")) {
    throw new Error(cliText("规则回执不完整或 ID 不符", "Incomplete or mismatched rule receipt"));
  }
  const previous = prior === undefined ? undefined : parseRule(prior);
  const name = String(data.name ?? previous?.name ?? id).replace(/[\r\n]/g, " ");
  const enabled = data.enable ?? previous?.enable;
  const enable = enabled === undefined ? "" : `# enable: ${enabled}\n`;
  const layout = data.layoutHash ? `# layout: ${data.layoutHash}\n` : "";
  const content = `# id: ${id}\n# name: ${name}\n${enable}# base: ${data.hash}\n${layout}\n${data.text.trimEnd()}\n`;
  const current = parseRule(content);
  if (current.text !== data.text.trim().replace(/\r\n/g, "\n") || current.baseLayoutHash !== data.layoutHash || (previous && (previous.id !== id ||
      (previous.baseLayoutHash && !data.layoutHash) || (pulling && previous.text !== current.text)))) {
    throw new Error(cliText("本地规则与网关不同，保留原文件", "Local rule differs from hub, file retained"));
  }
  if (prior === undefined) return writeFile(file, content, {flag: "wx", mode: 0o600});
  if (content === prior) return;
  const tmp = `${file}.${randomUUID()}.tmp`;
  await writeFile(tmp, content, {flag: "wx", mode: 0o600});
  try {
    if (await readRule(file) !== prior) throw new Error(cliText("本地规则已被修改", "Local rule changed"));
    await rename(tmp, file);
  } catch (error) {
    await unlink(tmp).catch(() => {});
    throw error;
  }
}

export async function pull(client, ids, dir) {
  let targets = ids;
  if (targets.length === 0) {
    const list = await callTool(client, "mijia_get_graphs", { response_format: "json" });
    if (list.truncated) throw new Error(cliText("规则列表不完整", "Incomplete rule list"));
    targets = list.graphs.map((graph) => graph.id);
  }
  targets.forEach(checkId);
  await mkdir(dir, { recursive: true });
  if (!(await lstat(dir)).isDirectory()) throw new Error(cliText("规则目录无效", "Invalid rules directory"));
  for (const id of targets) {
    const file = join(dir, `${id}.rule`);
    const prior = await readRule(file, true);
    const data = await callTool(client, "mijia_get_graph", { id, format: "text" });
    await saveRule(file, id, data, prior, true);
    console.log(cliText("拉取 {0} {1}（{2} 个节点）", "Pulled {0} {1} ({2} nodes)", id, String(data.name ?? id).replace(/[\r\n]/g, ' '), data.nodeCount));
  }
}

async function push(client, files, dryRun) {
  for (const file of files) {
    const content = await readRule(file);
    const {id, baseHash, baseLayoutHash, text} = parseRule(content);
    const data = await callTool(client, "mijia_put_graph_text", {id, baseHash, baseLayoutHash, text, dryRun: Boolean(dryRun)});
    console.log(`${file}: ${data.message}`);
    if (data.added?.length) console.log(cliText("  新增: {0}", "  Added: {0}", data.added.join(", ")));
    if (data.changed?.length) console.log(cliText("  修改: {0}", "  Changed: {0}", data.changed.join(", ")));
    if (data.removed?.length) console.log(cliText("  删除: {0}", "  Removed: {0}", data.removed.join(", ")));
    if (data.noteChanged) console.log(cliText("  备注已更新", "  Note updated"));
    if (!dryRun && data.text) await saveRule(file, id, data, content, false);
  }
}

async function status(client, dir) {
  const files = (await readdir(dir)).filter((name) => name.endsWith(".rule"));
  for (const name of files) {
    const {id, baseHash, baseLayoutHash} = parseRule(await readRule(join(dir, name)));
    const data = await callTool(client, "mijia_get_graph", baseLayoutHash ? {id, format:"text"} : {id, ifNoneMatch:baseHash});
    const unchanged = baseLayoutHash ? data.id === id && data.hash === baseHash && data.layoutHash === baseLayoutHash : data.unchanged;
    console.log(`${unchanged ? cliText("一致", "In sync") : cliText("网关已变化", "Gateway changed")}  ${name}`);
  }
}

async function main() {
  const [command, ...rest] = process.argv.slice(2);
  if (command === "--help" || command === "-h") {
    console.log(cliText(
      "米家极客版规则文件。设置 OH_MY_SAGE_URL 和可选的 OH_MY_SAGE_TOKEN，语言由 OH_MY_SAGE_LANG 指定。",
      "Xiaomi Home rule files. Set OH_MY_SAGE_URL and optionally OH_MY_SAGE_TOKEN. Select a language with OH_MY_SAGE_LANG."
    ));
    console.log("node scripts/rules.mjs pull [ID...] [--dir PATH]\n"
      + "node scripts/rules.mjs status [--dir PATH]\n"
      + "node scripts/rules.mjs push FILE... [--dry-run]\n"
      + "node scripts/rules.mjs call TOOL [JSON]");
    return;
  }
  const { positional, flags } = parseArgs(rest);
  const dir = resolve(flags.dir || "rules");
  if (!command) fail(cliText("用法见文件头注释：pull | push | status | call", "Usage: node scripts/rules.mjs pull | push | status | call"));
  if (command === "pull") positional.forEach(checkId);
  const client = await connect();
  try {
    if (command === "pull") await pull(client, positional, dir);
    else if (command === "push") {
      if (positional.length === 0) fail(cliText("push 需要至少一个 .rule 文件", "push requires at least one .rule file"));
      await push(client, positional, flags.dryRun);
    } else if (command === "status") await status(client, dir);
    else if (command === "call") {
      const [name, json] = positional;
      if (!name) fail(cliText("call 需要工具名", "call requires a tool name"));
      const result = await client.callTool({ name, arguments: json ? JSON.parse(json) : {} });
      process.stdout.write(`${(result.content || []).map((item) => item.text || "").join("\n")}\n`);
      if (result.isError) process.exitCode = 1;
    } else fail(cliText("未知命令 {0}", "Unknown command {0}", command));
  } finally {
    await client.close();
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => fail(String(error?.stack || error)));
}
