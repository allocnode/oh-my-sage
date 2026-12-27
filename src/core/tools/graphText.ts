/**
 * Core - 紧凑文本读写、规则查询与日志过滤
 *
 * 这些函数把「读规则、改规则、找引用、看执行记录」都收敛为一次调用，
 * 并且只返回 Agent 需要的那部分，避免整图 JSON 在对话里来回传。
 */

import { mcpText } from "../../i18n/mcp.js";
import { GatewayClient } from '../gateway/client';
import type { Graph, GraphNode, ValidationError } from '../types/graph';
import type { DeviceListResponse } from '../types/device';
import type { ToolResponse, Variable } from '../types';
import { validateGraph } from './base';
import { validateGraphCapabilitiesWithGateway } from './capabilityValidation';
import { fetchMiotSpec } from './device';
import { getGraph, writeGraphNodes } from './graph';
import { applyGraphPatch, type GraphPatch } from './graphEdit';
import { graphHash, layoutHash, positionChangedIds, positionKey } from './graphHash';
import { arrangeNodes, type LayoutOptions, type LayoutReport } from './layout';
import { applyNoteOperations, markdownToNoteContents, noteHeight, noteToMarkdown, type NoteOperation } from './ruleNote';
import { collectDeviceTokens, describeDayFilter, nodeLines, nodesToText, sameNode, textToNodes, tokenize, type RuleTextContext, type RuleTextVariable } from './ruleText';
import { getDeviceList, getDeviceListFor, invalidateGraph, scanGraphs } from './gatewayCache';

/** 同时读取规则与设备表（设备表走短时缓存） */
async function loadGraphAndDevices(gateway: GatewayClient, id: string): Promise<{ graph?: Graph; devList?: DeviceListResponse['devList']; error?: string }> {
    const [current, devList] = await Promise.all([getGraph(gateway, id), getDeviceList(gateway).catch(() => undefined)]);
    if (!current.success) return { error: current.error };
    const graph = current.data!;
    graph.nodes = graph.nodes || [];
    return { graph, devList };
}

/** 文本里引用了缓存设备表中没有的设备时强制刷新一次（有效期内只刷新一次） */
async function devListFor(gateway: GatewayClient, devList: DeviceListResponse['devList'] | undefined, nodes: GraphNode[], text?: string): Promise<DeviceListResponse['devList']> {
    const tokens = [...(text ? collectDeviceTokens(text) : []), ...nodes.map((node) => node.props?.did).filter((did): did is string => typeof did === 'string')];
    return getDeviceListFor(gateway, tokens, devList);
}


// ==================== 上下文 ====================

/** 构建文本编解码上下文：设备表（短时缓存）+ 用到的设备能力（能力拉取失败时降级为按取值推断） */
export async function buildTextContext(gateway: GatewayClient, graphId: string, nodes: GraphNode[], text?: string, devListIn?: DeviceListResponse['devList']): Promise<RuleTextContext> {
    const tokens = text ? collectDeviceTokens(text) : [];
    const nodeDids = nodes.map((node) => node.props?.did).filter((did): did is string => typeof did === 'string');
    const devList = devListIn ?? await getDeviceListFor(gateway, [...new Set([...tokens, ...nodeDids])]);
    const devices = new Map(Object.entries(devList).map(([did, device]) => [did, { name: device.name, urn: device.urn }]));
    const dids = new Set(nodeDids);
    for (const token of tokens) {
        if (devices.has(token)) dids.add(token);
        for (const [did, device] of devices) if (device.name.trim() === token.trim()) dids.add(did);
    }
    const urns = [...new Set([...dids].map((did) => devices.get(did)?.urn).filter((urn): urn is string => Boolean(urn)))];
    const specs = new Map<string, { properties: NonNullable<Awaited<ReturnType<typeof fetchMiotSpec>>['properties']>; actions: Array<{ siid: number; aiid?: number; desc: string; type: string }> }>();
    await Promise.all(urns.map(async (urn) => {
        try {
            const spec = await fetchMiotSpec(urn);
            specs.set(urn, { properties: spec.properties || [], actions: spec.actions || [] });
        } catch {
            // 能力不可用时文本仍可无损往返，只是 dtype 等字段会出现在差异里
        }
    }));
    return { scope: `R${graphId}`, devices, specs };
}

// ==================== 读取 ====================

export interface GraphTextResult {
    id: string;
    name: string;
    enable: boolean;
    hash: string;
    /** 卡片坐标哈希；只改位置时传给 baseLayoutHash */
    layoutHash: string;
    nodeCount: number;
    text: string;
}

/** 老规则允许节点 ID 含句点，最后一个句点才分隔端口。 */
function endpointId(endpoint: string): string {
    const dot = endpoint.lastIndexOf('.');
    return dot < 0 ? endpoint : endpoint.slice(0, dot);
}

/** 按 focus 节点取上下游 depth 步内的节点 ID */
export function focusIds(nodes: GraphNode[], focus: string[], depth: number): Set<string> {
    const downstream = new Map<string, Set<string>>();
    const upstream = new Map<string, Set<string>>();
    for (const node of nodes) {
        for (const targets of Object.values(node.outputs || {})) {
            if (!Array.isArray(targets)) continue;
            for (const target of targets) {
                const id = endpointId(String(target));
                if (!downstream.has(node.id)) downstream.set(node.id, new Set());
                downstream.get(node.id)!.add(id);
                if (!upstream.has(id)) upstream.set(id, new Set());
                upstream.get(id)!.add(node.id);
            }
        }
    }
    const result = new Set(focus);
    let frontier = new Set(focus);
    for (let step = 0; step < depth; step++) {
        const next = new Set<string>();
        for (const id of frontier) {
            for (const neighbor of [...(downstream.get(id) || []), ...(upstream.get(id) || [])]) {
                if (!result.has(neighbor)) next.add(neighbor);
            }
        }
        for (const id of next) result.add(id);
        frontier = next;
    }
    return result;
}

export async function getGraphText(
    gateway: GatewayClient,
    id: string,
    options: { focus?: string[]; depth?: number; graph?: Graph } = {}
): Promise<ToolResponse<GraphTextResult & { missingIds?: string[] }>> {
    // 调用方已读过规则时直接复用，只补读设备表
    const loaded = options.graph
        ? { graph: { ...options.graph, nodes: options.graph.nodes || [] }, devList: await getDeviceList(gateway).catch(() => undefined), error: undefined }
        : await loadGraphAndDevices(gateway, id);
    if (!loaded.graph) return { success: false, error: loaded.error! };
    const graph = loaded.graph;
    const nodes = graph.nodes;
    try {
        const ctx = await buildTextContext(gateway, id, nodes, undefined, await devListFor(gateway, loaded.devList, nodes));
        let text: string;
        let missingIds: string[] | undefined;
        if (options.focus && options.focus.length > 0) {
            const known = new Set(nodes.map((node) => node.id));
            missingIds = options.focus.filter((item) => !known.has(item));
            const ids = focusIds(nodes, options.focus.filter((item) => known.has(item)), options.depth ?? 1);
            text = nodeLines(nodes, [...ids], ctx);
        } else {
            text = nodesToText(nodes, ctx);
        }
        return {
            success: true,
            data: {
                id,
                name: graph.cfg?.userData?.name || id,
                enable: graph.cfg?.enable ?? false,
                hash: graphHash(nodes),
                layoutHash: layoutHash(nodes),
                nodeCount: nodes.length,
                text,
                ...(missingIds && missingIds.length > 0 ? { missingIds } : {}),
            },
        };
    } catch (error) {
        return { success: false, error: mcpText("生成规则文本失败: {0}", error) };
    }
}

// ==================== 写入 ====================

export interface GraphChangeReport {
    graphId: string;
    hash: string;
    /** 只反映卡片坐标与尺寸的哈希，挪动卡片时传给 baseLayoutHash */
    layoutHash: string;
    nodeCount: number;
    added: string[];
    changed: string[];
    removed: string[];
    /** 已有节点中坐标或尺寸变化的节点（含本次自动避让移动的） */
    moved: string[];
    /** 本次由布局引擎摆放的节点 */
    placed: string[];
    noteChanged: boolean;
    createdVariables: string[];
    /** 改动节点的文本（删除的节点不在其中） */
    diff: string;
    /** 写入后的布局检查：重叠、可能重叠、穿卡连线、交叉估计（估计值，未经原生网页验证） */
    layout?: LayoutSummary;
    /** 写入后的完整文本，仅 put 返回 */
    text?: string;
    /** 需要留意的语义变化，例如定时/时间段的日期过滤被改掉 */
    warnings?: string[];
    /** 本次改动后的规则名称与启用状态（只在请求里给出时返回） */
    name?: string;
    enable?: boolean;
    message: string;
}

/** 布局检查摘要：只列有问题的条目，避免把整份报告传回对话 */
export interface LayoutSummary {
    overlaps: Array<[string, string]>;
    possibleOverlaps: number;
    edgesThroughCards: number;
    crossings: number;
    regions: number;
    /** verifyLayout=true 时回读确认网关保存的坐标与写入一致；不代表原生网页显示已验证 */
    savedPositionsVerified?: boolean;
    note: string;
}

export function summarizeLayout(report: LayoutReport): LayoutSummary {
    return {
        overlaps: report.overlaps.slice(0, 20),
        possibleOverlaps: report.possibleOverlaps.length,
        edgesThroughCards: report.edgesThroughCards.length,
        crossings: report.crossings,
        regions: report.regions.length,
        note: mcpText("穿卡与交叉为估计值；保存会整条重写规则，规则可能重新加载，进行中的延时不保证延续"),
    };
}

// ==================== 布局检查 ====================

export interface LayoutCheckInput {
    /** 预览这些卡片的位置修改 */
    positions?: Record<string, { x: number; y: number; width?: number; height?: number }>;
    /** 预览布局方式，如 {mode:'full'} */
    layout?: LayoutOptions;
    /** 每类问题最多列出几条，默认 30 */
    limit?: number;
}

export interface LayoutCheckResult {
    id: string;
    /** 网关上已保存坐标的 layoutHash，可直接作为 baseLayoutHash */
    layoutHash: string;
    /** 预览（positions / layout）后的 layoutHash；与已保存的不同时才返回 */
    previewLayoutHash?: string;
    nodeCount: number;
    placed: string[];
    moved: string[];
    overlaps: Array<[string, string]>;
    overlapCount: number;
    possibleOverlaps: LayoutReport['possibleOverlaps'];
    possibleOverlapCount: number;
    edgesThroughCards: LayoutReport['edgesThroughCards'];
    edgesThroughCardCount: number;
    crossings: number;
    backEdges: number;
    regions: Array<{ count: number; first: string; box: LayoutReport['regions'][number]['box'] }>;
    missingPositions: LayoutReport['missingPositions'];
    model: LayoutReport['model'];
}

/** 只读检查规则卡片布局；可预览位置修改或重排效果，不写入网关 */
export async function checkGraphLayout(gateway: GatewayClient, id: string, input: LayoutCheckInput = {}): Promise<ToolResponse<LayoutCheckResult>> {
    try {
        const current = await getGraph(gateway, id);
        if (!current.success) return { success: false, error: current.error };
        const saved = current.data!.nodes || [];
        const positions = input.positions;
        let nodes = saved;
        if (positions) {
            const missing = Object.keys(positions).filter((nodeId) => !saved.some((node) => node.id === nodeId));
            if (missing.length > 0) return { success: false, error: mcpText("positions 中的节点 {0} 不存在", missing.join(', ')) };
            nodes = saved.map((node) => positions[node.id]
                ? { ...node, cfg: { ...node.cfg, pos: { ...((node.cfg as Record<string, unknown>).pos as object || {}), ...positions[node.id] } } }
                : node);
        }
        const limit = input.limit ?? 30;
        const arranged = arrangeNodes(nodes, input.layout);
        const report = arranged.report;
        // layoutHash 必须对应网关上已保存的坐标，才能当作 baseLayoutHash 使用；预览结果另给 previewLayoutHash
        const savedLayoutHash = layoutHash(saved);
        const previewLayoutHash = layoutHash(arranged.nodes);
        return {
            success: true,
            data: {
                id,
                layoutHash: savedLayoutHash,
                ...(previewLayoutHash !== savedLayoutHash ? { previewLayoutHash } : {}),
                nodeCount: report.nodeCount,
                placed: arranged.placedIds,
                moved: positionChangedIds(saved, arranged.nodes),
                overlaps: report.overlaps.slice(0, limit),
                overlapCount: report.overlaps.length,
                possibleOverlaps: report.possibleOverlaps.slice(0, limit),
                possibleOverlapCount: report.possibleOverlaps.length,
                edgesThroughCards: report.edgesThroughCards.slice(0, limit),
                edgesThroughCardCount: report.edgesThroughCards.length,
                crossings: report.crossings,
                backEdges: report.backEdges,
                regions: report.regions.map((region) => ({ count: region.ids.length, first: region.ids[0], box: region.box })),
                missingPositions: report.missingPositions,
                model: report.model,
            },
        };
    } catch (error) {
        return { success: false, error: mcpText("布局检查失败: {0}", error) };
    }
}

function diffIds(before: GraphNode[], after: GraphNode[]): { added: string[]; changed: string[]; removed: string[] } {
    const old = new Map(before.map((node) => [node.id, node]));
    const now = new Map(after.map((node) => [node.id, node]));
    const added = after.filter((node) => !old.has(node.id)).map((node) => node.id);
    const removed = before.filter((node) => !now.has(node.id)).map((node) => node.id);
    const changed = after.filter((node) => old.has(node.id) && !sameNode(old.get(node.id)!, node)).map((node) => node.id);
    return { added, changed, removed };
}

/** 保留原坐标与简化卡片状态（cfg.simplified）；备注正文变化时按行数调整高度 */
function carryPositions(before: GraphNode[], after: GraphNode[]): GraphNode[] {
    const old = new Map(before.map((node) => [node.id, node]));
    return after.map((node) => {
        const previous = old.get(node.id);
        const previousCfg = previous?.cfg as Record<string, unknown> | undefined;
        const pos = previousCfg?.pos as Record<string, unknown> | undefined;
        const cfg = { ...node.cfg } as Record<string, unknown>;
        if (cfg.pos === undefined && pos) cfg.pos = { ...pos };
        // simplified 与 pos 一样是 UI 状态：文本没写时沿用原值，否则原生页面会按完整卡片渲染并溢出；同类型节点才继承
        if (cfg.simplified === undefined && previousCfg?.simplified !== undefined && previous!.type === node.type) cfg.simplified = previousCfg.simplified;
        // 已有坐标的备注正文变化时按行数调整高度；新备注没有坐标，交给自动布局
        if (node.type === 'nop' && cfg.pos && typeof cfg.pos === 'object') {
            const md = noteToMarkdown(cfg.contents);
            const previousMd = previous ? noteToMarkdown((previous.cfg as Record<string, unknown>).contents) : null;
            if (md !== null && md !== previousMd) cfg.pos = { ...(cfg.pos as Record<string, unknown>), height: noteHeight(md) };
        }
        return { ...node, cfg };
    });
}

/**
 * 只读检查要创建的变量：读取各作用域变量表，已存在且类型一致时跳过，类型不一致时报错。
 * 读不到变量表的作用域不能当作空表：否则会对已有变量 createVar 失败，回滚时再把原有变量删掉。
 * 只有本规则作用域（ownScope）允许读取失败，它在创建第一个变量前可能还不存在。
 */
async function planVariables(gateway: GatewayClient, variables: RuleTextVariable[], ownScope: string): Promise<{ toCreate: RuleTextVariable[]; error?: string }> {
    // 各作用域的变量表同时读取
    const scopes = [...new Set(variables.map((variable) => variable.scope))];
    const lists = await Promise.all(scopes.map(async (scope) => {
        try {
            const response = await gateway.callApi<Variable[] | Record<string, Variable>>('getVarList', { scope }, 10000);
            const entries = Array.isArray(response)
                ? response.flatMap((item) => typeof item.id === 'string' ? [[item.id, item] as const] : [])
                : Object.entries(response || {});
            return { scope, vars: new Map<string, Variable>(entries) };
        } catch (error) {
            // 本规则作用域还不存在：创建第一个变量时网关会自动建立
            if (scope === ownScope) return { scope, vars: new Map<string, Variable>() };
            return { scope, error: mcpText("读取变量作用域 {0} 失败，未创建任何变量: {1}", scope, error instanceof Error ? error.message : error) };
        }
    }));
    const failed = lists.find((item) => item.error);
    if (failed) return { toCreate: [], error: failed.error };
    const byScope = new Map(lists.map((item) => [item.scope, item.vars!]));
    const toCreate: RuleTextVariable[] = [];
    for (const variable of variables) {
        const existing = byScope.get(variable.scope)!.get(variable.id);
        if (existing) {
            if (existing.type !== variable.type) return { toCreate: [], error: mcpText("变量 {0}/{1} 已存在且类型为 {2}，与声明的 {3} 不一致", variable.scope, variable.id, existing.type, variable.type) };
            continue;
        }
        toCreate.push(variable);
    }
    return { toCreate };
}

/** 创建尚不存在的变量（先经 planVariables 检查） */
async function ensureVariables(gateway: GatewayClient, variables: RuleTextVariable[], ownScope: string): Promise<{ created: RuleTextVariable[]; error?: string }> {
    const created: RuleTextVariable[] = [];
    const plan = await planVariables(gateway, variables, ownScope);
    if (plan.error) return { created, error: plan.error };
    const toCreate = plan.toCreate;
    // 仅清理已经确认由本次请求创建的变量。丢失响应时无法确定归属。
    const results = await Promise.allSettled(toCreate.map((variable) => gateway.callApi('createVar', { scope: variable.scope, id: variable.id, type: variable.type, value: variable.value, userData: { name: variable.name?.trim() || variable.id } }, 10000)));
    let error: string | undefined;
    results.forEach((result, index) => {
        if (result.status === 'fulfilled') created.push(toCreate[index]);
        if (result.status === 'rejected' && !error) error = mcpText("变量 {0}/{1} 的创建结果未确认。请在原中枢核对，核对前不要重复提交或清理。", toCreate[index].scope, toCreate[index].id);
    });
    return error ? { created, error } : { created };
}

async function rollbackVariables(gateway: GatewayClient, created: RuleTextVariable[]): Promise<string[]> {
    const results = await Promise.allSettled(created.map((variable) => gateway.callApi('deleteVar', { scope: variable.scope, id: variable.id }, 10000)));
    return results.flatMap((result, index) => result.status === 'rejected' ? [`${created[index].scope}/${created[index].id}: ${result.reason}`] : []);
}

function structuralIssues(id: string, nodes: GraphNode[]): ValidationError[] {
    const graph = { id, nodes, cfg: { id, enable: true, uiType: 'graph', userData: { name: id, lastUpdateTime: 0, transform: { x: 0, y: 0, scale: 1, rotate: 0 } } } } as Graph;
    return validateGraph(graph);
}

/** 本次改动新出现的结构警告（规则里原有的同一条警告不重复提示）；警告从不阻止写入 */
function newStructuralWarnings(id: string, before: GraphNode[], issues: ValidationError[]): string[] {
    const known = new Set(structuralIssues(id, before).filter((item) => item.level === 'warn').map((item) => item.message));
    return issues.filter((item) => item.level === 'warn' && !known.has(item.message)).map((item) => `[${item.nodeId}] ${item.message}`);
}

function formatErrors(errors: ValidationError[]): string {
    return errors.slice(0, 10).map((item) => `[${item.nodeId}] ${item.message}`).join(mcpText("；")) + (errors.length > 10 ? mcpText("；…") : '');
}

/** 定时与时间段节点的日期过滤语义变化（如法定工作日被改成每天），只在 diff 里列 changed 不够显眼 */
function filterWarnings(before: GraphNode[], after: GraphNode[], changed: string[]): string[] {
    const old = new Map(before.map((node) => [node.id, node]));
    const warnings: string[] = [];
    for (const id of changed) {
        const node = after.find((item) => item.id === id);
        const previous = old.get(id);
        if (!node || !previous || node.type !== previous.type) continue;
        if (node.type !== 'alarmClock' && node.type !== 'timeRange') continue;
        const was = describeDayFilter((previous.props as Record<string, unknown>)?.filter);
        const now = describeDayFilter((node.props as Record<string, unknown>)?.filter);
        if (was !== now) warnings.push(mcpText("{0} 的日期过滤由「{1}」改为「{2}」；如需保留，请沿用原节点的日期写法（省略 days= 表示每天，其他设置保留原来的 days= 或 +{...}）", id, was, now));
    }
    return warnings;
}

/**
 * 改动明细：普通节点给出写入后的整行；已有备注只给出增删的行（+ / -），避免把整篇备注传回对话。
 */
function changeText(before: GraphNode[], after: GraphNode[], ids: string[], ctx: RuleTextContext): string {
    const old = new Map(before.map((node) => [node.id, node]));
    const plain: string[] = [];
    const notes: string[] = [];
    for (const id of ids) {
        const node = after.find((item) => item.id === id);
        const previous = old.get(id);
        if (node?.type === 'nop' && previous?.type === 'nop') {
            const oldMd = noteToMarkdown((previous.cfg as Record<string, unknown>).contents);
            const newMd = noteToMarkdown((node.cfg as Record<string, unknown>).contents);
            if (oldMd !== null && newMd !== null) {
                const oldLines = oldMd.split('\n');
                const newLines = newMd.split('\n');
                const removedLines = oldLines.filter((line) => line.trim() && !newLines.includes(line)).map((line) => `- ${line}`);
                const addedLines = newLines.filter((line) => line.trim() && !oldLines.includes(line)).map((line) => `+ ${line}`);
                notes.push(mcpText("<<< {0} 改动", id), ...removedLines, ...addedLines, '>>>');
                continue;
            }
        }
        plain.push(id);
    }
    return [nodeLines(after, plain, ctx), ...notes].filter(Boolean).join('\n');
}

/**
 * 统一的写入事务：保留坐标 → 布局（只摆放没有坐标的卡片，或按 layout.mode=full 重排）→ 校验 → 建变量 → 写入（含能力校验）。
 * 仅在确认未写图时清理本次新建的变量。逻辑变化和位置变化分开统计，只改位置也会写入。
 */
async function commitNodes(
    gateway: GatewayClient,
    existing: Graph,
    nextNodes: GraphNode[],
    variables: RuleTextVariable[],
    options: { dryRun?: boolean; returnText?: boolean; ctx: RuleTextContext; layout?: LayoutOptions; verifyLayout?: boolean; name?: string; enable?: boolean }
): Promise<ToolResponse<GraphChangeReport>> {
    const id = existing.id;
    const before = existing.nodes || [];
    const arranged = arrangeNodes(carryPositions(before, nextNodes), options.layout);
    const nodes = arranged.nodes;
    const { added, changed, removed } = diffIds(before, nodes);
    const moved = positionChangedIds(before, nodes);
    const noteChanged = [...added, ...changed, ...removed].some((nodeId) => (nodes.find((node) => node.id === nodeId) || before.find((node) => node.id === nodeId))?.type === 'nop');
    const diff = changeText(before, nodes, [...added, ...changed], options.ctx);
    const issues = structuralIssues(id, nodes);
    const warnings = [...filterWarnings(before, nodes, changed), ...newStructuralWarnings(id, before, issues)];
    // 名称与启用状态和节点一起写入，只调用一次 setGraph
    const nameChanged = options.name !== undefined && options.name !== existing.cfg?.userData?.name;
    const enableChanged = options.enable !== undefined && options.enable !== existing.cfg?.enable;
    const meta = { ...(options.name !== undefined ? { name: options.name } : {}), ...(options.enable !== undefined ? { enable: options.enable } : {}) };
    const base = { graphId: id, added, changed, removed, moved, placed: arranged.placedIds, noteChanged, diff, ...(warnings.length ? { warnings } : {}), ...meta };

    const logicChanged = added.length + changed.length + removed.length > 0;
    const nodesWritten = logicChanged || moved.length > 0;
    // 只改名称或启用状态时不重写节点，也不因规则里原有的结构问题拒绝
    const errors = issues.filter((item) => item.level === 'error');
    if ((nodesWritten || variables.length > 0) && errors.length > 0) return { success: false, error: mcpText("规则校验失败（{0} 个错误）：{1}", errors.length, formatErrors(errors)) };

    // 本次摆放或移动的卡片不允许与任何卡片重叠；原有卡片之间的重叠属于既有布局，只报告
    const touched = new Set([...arranged.placedIds, ...moved]);
    const newOverlaps = arranged.report.overlaps.filter(([a, b]) => touched.has(a) || touched.has(b));
    if (newOverlaps.length > 0) {
        return { success: false, error: mcpText("卡片重叠：{0}；请调整坐标，或用 layout.mode=\"full\" 重排", newOverlaps.slice(0, 10).map(([a, b]) => `${a}↔${b}`).join(mcpText("，"))) };
    }
    const layout = summarizeLayout(arranged.report);

    if (!nodesWritten && variables.length === 0 && !nameChanged && !enableChanged) {
        return { success: true, data: { ...base, hash: graphHash(before), layoutHash: layoutHash(before), nodeCount: before.length, createdVariables: [], message: mcpText("无变化"), ...(options.returnText ? { text: nodesToText(before, options.ctx) } : {}) }, message: mcpText("无变化") };
    }
    if (options.dryRun) {
        // 预览与真实写入走同样的变量检查和设备能力/变量校验，只是不写网关；本次将创建的变量视为已存在
        if (variables.length > 0) {
            const plan = await planVariables(gateway, variables, options.ctx.scope);
            if (plan.error) return { success: false, error: plan.error };
        }
        const previewWarnings = [...warnings];
        if (nodesWritten) {
            const capability = await validateGraphCapabilitiesWithGateway(gateway, { ...existing, id, nodes }, { declaredVariables: variables });
            if (!capability.valid) return { success: false, error: mcpText("规则能力校验失败: {0}", capability.errors.map((item) => item.message).join(mcpText("；"))) };
            previewWarnings.push(...capability.warnings.map((item) => `[${item.nodeId}] ${item.message}`));
        }
        const message = mcpText("预览，未写入（已做结构、设备能力与变量校验）");
        return { success: true, data: { ...base, ...(previewWarnings.length ? { warnings: previewWarnings } : {}), hash: graphHash(nodes), layoutHash: layoutHash(nodes), nodeCount: nodes.length, createdVariables: [], layout, message }, message };
    }

    const ensured = await ensureVariables(gateway, variables, options.ctx.scope);
    if (ensured.error) {
        const failures = await rollbackVariables(gateway, ensured.created);
        return { success: false, error: `${ensured.error}${failures.length ? mcpText("；回滚失败: {0}", failures.join(mcpText("，"))) : ''}` };
    }
    let finalNodes = before;
    if (nodesWritten || nameChanged || enableChanged) {
        const written = await writeGraphNodes(gateway, id, existing, { ...(nodesWritten ? { nodes } : {}), ...meta, variables });
        if (!written.success) {
            if (written.writeUncertain) return written;
            const failures = await rollbackVariables(gateway, ensured.created);
            return { success: false, error: `${written.error}${failures.length ? mcpText("；变量回滚失败: {0}", failures.join(mcpText("，"))) : ''}` };
        }
        if (written.data?.warnings?.length) base.warnings = [...new Set([...warnings, ...written.data.warnings])];
        // 用已确认的内容计算 hash，无需额外读取。
        finalNodes = written.data?.nodes || (nodesWritten ? nodes : before);
    }
    invalidateGraph(gateway, id);
    // verifyLayout=true 时回读一次，确认网关保存的坐标与写入一致（多一次网关往返，默认不做；写入成功即已保存）
    let layoutVerified: boolean | undefined;
    if (options.verifyLayout && touched.size > 0 && nodesWritten) {
        const reread = await getGraph(gateway, id);
        if (reread.success) {
            const saved = new Map((reread.data!.nodes || []).map((node) => [node.id, positionKey(node)]));
            layoutVerified = finalNodes.filter((node) => touched.has(node.id)).every((node) => saved.get(node.id) === positionKey(node));
        }
    }
    const created = ensured.created.map((variable) => `${variable.scope}/${variable.id}`);
    const parts = [mcpText("新增 {0}", added.length), mcpText("修改 {0}", changed.length), mcpText("删除 {0}", removed.length)];
    if (moved.length) parts.push(mcpText("移动 {0}", moved.length));
    if (created.length) parts.push(mcpText("新建变量 {0}", created.length));
    if (nameChanged) parts.push(mcpText("名称改为「{0}」", options.name));
    if (enableChanged) parts.push(options.enable ? mcpText("已启用") : mcpText("已停用"));
    const message = mcpText("规则 {0} 已更新：{1}", id, parts.join(mcpText("，")));
    return {
        success: true,
        data: {
            ...base,
            hash: graphHash(finalNodes),
            layoutHash: layoutHash(finalNodes),
            nodeCount: finalNodes.length,
            createdVariables: created,
            layout: layoutVerified === undefined ? layout : { ...layout, savedPositionsVerified: layoutVerified },
            message,
            ...(options.returnText ? { text: nodesToText(finalNodes, options.ctx) } : {}),
        },
        message,
    };
}

/** 读取时的并发检查：逻辑 hash 与布局 hash */
function staleError(existing: Graph, input: { baseHash?: string; baseLayoutHash?: string }): string | null {
    const currentHash = graphHash(existing.nodes);
    if (input.baseHash !== undefined && input.baseHash !== currentHash) return mcpText("规则已被修改（hash 不一致），请重新读取后再改；当前 hash={0}", currentHash);
    const currentLayout = layoutHash(existing.nodes);
    if (input.baseLayoutHash !== undefined && input.baseLayoutHash !== currentLayout) return mcpText("卡片位置已被修改（layoutHash 不一致），请重新读取后再改；当前 layoutHash={0}", currentLayout);
    return null;
}

/** 用一份完整的紧凑文本替换规则（规则文件 push 的服务端实现） */
export async function putGraphText(
    gateway: GatewayClient,
    id: string,
    input: { text: string; baseHash?: string; baseLayoutHash?: string; dryRun?: boolean; layout?: LayoutOptions; verifyLayout?: boolean }
): Promise<ToolResponse<GraphChangeReport>> {
    try {
        const loaded = await loadGraphAndDevices(gateway, id);
        if (!loaded.graph) return { success: false, error: loaded.error! };
        const existing = loaded.graph;
        const stale = staleError(existing, input);
        if (stale) return { success: false, error: stale };
        const ctx = await buildTextContext(gateway, id, existing.nodes, input.text, await devListFor(gateway, loaded.devList, existing.nodes, input.text));
        const parsed = textToNodes(input.text, ctx);
        return await commitNodes(gateway, existing, parsed.nodes, parsed.variables, { dryRun: input.dryRun, returnText: true, ctx, layout: input.layout, verifyLayout: input.verifyLayout });
    } catch (error) {
        return { success: false, error: mcpText("写入规则文本失败: {0}", error instanceof Error ? error.message : error) };
    }
}

export interface PatchV2Input extends GraphPatch {
    baseHash?: string;
    /** 读取时的 layoutHash；卡片位置在此期间被别人挪动过时拒绝写入 */
    baseLayoutHash?: string;
    /** 新增节点（紧凑文本，可含宏与 var 声明）；ID 已存在时拒绝 */
    add?: string;
    /** 整行替换已有节点（紧凑文本）；ID 不存在时拒绝 */
    replace?: string;
    /** 备注操作；note 指定备注节点 ID，缺省为规则中第一个备注节点，不存在时新建 note1 */
    note?: NoteOperation[];
    noteId?: string;
    /** 需要创建的变量（已存在且类型一致时跳过） */
    variables?: RuleTextVariable[];
    /** 只改卡片位置：{节点ID: {x, y, width?, height?}}，只允许改这几个字段 */
    positions?: Record<string, { x: number; y: number; width?: number; height?: number }>;
    /** 布局方式：默认只摆放没有坐标的卡片；mode=full 全图重排（pinned 不动） */
    layout?: LayoutOptions;
    /** 写入后回读确认坐标（多一次网关往返） */
    verifyLayout?: boolean;
    dryRun?: boolean;
    /** 新规则名称；与节点改动一起写入，只调用一次 setGraph */
    name?: string;
    /** 启用或停用；与节点改动一起写入 */
    enable?: boolean;
}

/** 应用位置修改：只改 cfg.pos 的 x/y/width/height */
function applyPositions(nodes: GraphNode[], positions: PatchV2Input['positions']): { nodes: GraphNode[]; error?: string } {
    if (!positions) return { nodes };
    const known = new Set(nodes.map((node) => node.id));
    for (const [nodeId, pos] of Object.entries(positions)) {
        if (!known.has(nodeId)) return { nodes, error: mcpText("positions 中的节点 {0} 不存在", nodeId) };
        const values = [pos.x, pos.y, pos.width, pos.height].filter((value) => value !== undefined);
        if (!values.every((value) => typeof value === 'number' && Number.isFinite(value))) return { nodes, error: mcpText("节点 {0} 的坐标必须是数字", nodeId) };
        if ((pos.width !== undefined && pos.width <= 0) || (pos.height !== undefined && pos.height <= 0)) return { nodes, error: mcpText("节点 {0} 的宽高必须大于 0", nodeId) };
    }
    return {
        nodes: nodes.map((node) => {
            const pos = positions[node.id];
            if (!pos) return node;
            const previous = ((node.cfg as Record<string, unknown>)?.pos || {}) as Record<string, unknown>;
            const next = { ...previous, x: pos.x, y: pos.y, ...(pos.width !== undefined ? { width: pos.width } : {}), ...(pos.height !== undefined ? { height: pos.height } : {}) };
            return { ...node, cfg: { ...node.cfg, pos: next } };
        }),
    };
}

/** 合并重复的变量声明（同一作用域/ID 只建一次）；类型冲突时报错 */
function dedupeVariables(variables: RuleTextVariable[]): { variables: RuleTextVariable[]; error?: string } {
    const byKey = new Map<string, RuleTextVariable>();
    for (const variable of variables) {
        const key = `${variable.scope}/${variable.id}`;
        const previous = byKey.get(key);
        if (!previous) byKey.set(key, variable);
        else if (previous.type !== variable.type) return { variables, error: mcpText("变量 {0} 声明了两次且类型不一致（{1} / {2}）", key, previous.type, variable.type) };
    }
    return { variables: [...byKey.values()] };
}

/**
 * 增强版增量修改：在原 upsert/merge/removeIds 之外，支持文本新增与替换、备注操作、变量声明和卡片位置修改，
 * 一次完成校验、建变量、布局和写入。
 */
export async function patchGraphV2(gateway: GatewayClient, id: string, input: PatchV2Input): Promise<ToolResponse<GraphChangeReport>> {
    try {
        const loaded = await loadGraphAndDevices(gateway, id);
        if (!loaded.graph) return { success: false, error: loaded.error! };
        const existing = loaded.graph;
        const stale = staleError(existing, input);
        if (stale) return { success: false, error: stale };
        const batchText = [input.add, input.replace].filter(Boolean).join('\n');
        const ctx = await buildTextContext(gateway, id, existing.nodes, batchText, await devListFor(gateway, loaded.devList, existing.nodes, batchText));
        const known = new Set(existing.nodes.map((node) => node.id));
        const variables: RuleTextVariable[] = [...(input.variables || [])].map((variable) => ({ ...variable, scope: variable.scope === 'rule' ? ctx.scope : variable.scope }));
        const upsert: GraphNode[] = [...(input.upsert || [])];

        // add 与 replace 一起解析，二者可以互相连线（如 replace 已有节点连到本次 add 的新节点）
        const addIds = input.add ? batchNodeIds(input.add, ctx) : new Set<string>();
        const replaceIds = input.replace ? batchNodeIds(input.replace, ctx) : new Set<string>();
        for (const nodeId of addIds) {
            if (replaceIds.has(nodeId)) return { success: false, error: mcpText("节点 {0} 同时出现在 add 和 replace 中", nodeId) };
            if (known.has(nodeId)) return { success: false, error: mcpText("add 中的节点 {0} 已存在；修改已有节点请用 replace 或 merge", nodeId) };
        }
        for (const nodeId of replaceIds) {
            if (!known.has(nodeId)) return { success: false, error: mcpText("replace 中的节点 {0} 不存在；新增节点请用 add", nodeId) };
        }
        if (batchText) upsert.push(...parseBatchAdd(batchText, existing.nodes, ctx, variables));

        const patched = applyGraphPatch(existing.nodes, { upsert, merge: input.merge, removeIds: input.removeIds });
        if (patched.error) return { success: false, error: patched.error };
        let nodes = patched.nodes;

        if (input.note && input.note.length > 0) {
            const noteIndex = input.noteId ? nodes.findIndex((node) => node.id === input.noteId) : nodes.findIndex((node) => node.type === 'nop');
            if (noteIndex === -1) {
                const noteId = input.noteId || 'note1';
                if (nodes.some((node) => node.id === noteId)) return { success: false, error: mcpText("节点 {0} 已存在且不是备注", noteId) };
                const md = applyNoteOperations('', input.note);
                nodes = [...nodes, { id: noteId, type: 'nop', cfg: { name: 'nop', version: 0, background: '#80CAFF', contents: markdownToNoteContents(md) }, props: {}, inputs: {}, outputs: { output: [] } }];
            } else {
                const note = nodes[noteIndex];
                const md = noteToMarkdown((note.cfg as Record<string, unknown>).contents);
                if (md === null) return { success: false, error: mcpText("备注 {0} 含有不支持的格式，无法按段落操作；请用 merge 改 cfg.contents", note.id) };
                const nextMd = applyNoteOperations(md, input.note);
                nodes = nodes.map((node, index) => index === noteIndex ? { ...node, cfg: { ...node.cfg, contents: markdownToNoteContents(nextMd) } } : node);
            }
        }

        const positioned = applyPositions(nodes, input.positions);
        if (positioned.error) return { success: false, error: positioned.error };
        nodes = positioned.nodes;

        const unique = dedupeVariables(variables);
        if (unique.error) return { success: false, error: unique.error };

        return await commitNodes(gateway, existing, nodes, unique.variables, { dryRun: input.dryRun, ctx, layout: input.layout, verifyLayout: input.verifyLayout, name: input.name, enable: input.enable });
    } catch (error) {
        return { success: false, error: mcpText("修改规则失败: {0}", error instanceof Error ? error.message : error) };
    }
}

/** 去掉每行第一个 -> 记号之后的连线部分（按词法切分，引号里的 -> 不算）；备注块内的行原样保留 */
function stripTargets(text: string): string {
    let inNote = false;
    return text.split(/\r?\n/).map((line) => {
        const trimmed = line.trim();
        if (inNote) {
            if (trimmed === '>>>') inNote = false;
            return line;
        }
        if (trimmed.startsWith('<<<')) {
            inNote = true;
            return line;
        }
        const arrow = tokenize(line).find((token) => token.text === '->');
        return arrow ? line.slice(0, arrow.start) : line;
    }).join('\n');
}

/** 一段批量文本里定义的节点 ID（不看连线） */
function batchNodeIds(text: string, ctx: RuleTextContext): Set<string> {
    return new Set(textToNodes(stripTargets(text), ctx).nodes.map((node) => node.id));
}

/** 解析一批节点文本；连线可以指向已有节点（用已有节点类型解析默认端口） */
function parseBatchAdd(text: string, existingNodes: GraphNode[], ctx: RuleTextContext, variables: RuleTextVariable[]): GraphNode[] {
    // 为已有节点生成占位行，只用于提供类型信息，解析后丢弃
    const batchIds = batchNodeIds(text, ctx);
    const placeholders = existingNodes
        .filter((node) => !batchIds.has(node.id))
        .map((node) => `${node.id} raw ${JSON.stringify({ type: node.type, cfg: {}, props: {}, inputs: {}, outputs: {} })}`)
        .join('\n');
    const parsed = textToNodes(`${placeholders}\n${text}`, ctx);
    variables.push(...parsed.variables);
    return parsed.nodes.filter((node) => batchIds.has(node.id));
}

// ==================== 查询 ====================

export interface RuleQuery {
    /** 变量，写法同文本格式：$名、$R.名（需配合 graph）、$作用域.名，或只写 ID 匹配任意作用域 */
    variable?: string;
    /** 设备 did 或名称 */
    device?: string;
    /** siid/piid，配合 device 使用 */
    property?: string;
    /** 节点类型 */
    nodeType?: string;
    /** 节点文本中包含的字符串 */
    contains?: string;
    /** 只查这些规则 */
    graphs?: string[];
}

export interface RuleQueryHit {
    graphId: string;
    name: string;
    enable: boolean;
    lines: string;
}

function variableMatches(node: GraphNode, query: string, scope: string): boolean {
    const match = /^\$?(?:([A-Za-z0-9_]+)\.)?([A-Za-z0-9]+)$/.exec(query);
    if (!match) return false;
    const wantedScope = match[1] === undefined ? (query.startsWith('$') ? 'global' : undefined) : match[1] === 'R' ? scope : match[1];
    const id = match[2];
    let found = false;
    const visit = (value: unknown): void => {
        if (found || !value || typeof value !== 'object') return;
        if (Array.isArray(value)) {
            value.forEach(visit);
            return;
        }
        const record = value as Record<string, unknown>;
        if (record.id === id && typeof record.scope === 'string' && (wantedScope === undefined || record.scope === wantedScope)) {
            found = true;
            return;
        }
        Object.values(record).forEach(visit);
    };
    visit(node.props);
    return found;
}

export async function queryRules(gateway: GatewayClient, query: RuleQuery): Promise<ToolResponse<{ scanned: number; hits: RuleQueryHit[] }>> {
    if (!query.variable && !query.device && !query.nodeType && !query.contains) {
        return { success: false, error: mcpText("至少提供 variable、device、nodeType、contains 之一") };
    }
    try {
        // 设备表与规则扫描同时进行；规则按更新时间缓存，只重读有变化的
        const [devList, scanned] = await Promise.all([query.device ? getDeviceListFor(gateway, [query.device]) : getDeviceList(gateway), scanGraphs(gateway, { ids: query.graphs })]);
        const summaries = scanned.map((item) => item.summary);
        let did: string | undefined;
        if (query.device) {
            if (devList[query.device]) did = query.device;
            else {
                const byName = Object.entries(devList).filter(([, device]) => device.name.trim() === query.device!.trim());
                if (byName.length > 1) return { success: false, error: mcpText("设备名称「{0}」不唯一：{1}", query.device, byName.map(([key]) => key).join(', ')) };
                did = byName[0]?.[0] ?? query.device;
            }
        }
        const property = query.property ? /^(\d+)\/(\d+)$/.exec(query.property) : null;
        if (query.property && !property) return { success: false, error: mcpText("property 写法为 siid/piid") };

        const fetched = scanned.map((item) => item.nodes);
        const hits: RuleQueryHit[] = [];
        // 设备表映射对所有规则相同，只建一次
        const devices: RuleTextContext['devices'] = new Map(Object.entries(devList).map(([key, device]) => [key, { name: device.name, urn: device.urn }]));
        for (const [index, summary] of summaries.entries()) {
            const nodes = fetched[index];
            if (!nodes) continue;
            const scope = `R${summary.id}`;
            const ctx: RuleTextContext = { scope, devices, specs: new Map() };
            const matched = nodes.filter((node) => {
                if (query.nodeType && node.type !== query.nodeType) return false;
                if (did && node.props?.did !== did) return false;
                if (property && (node.props?.siid !== Number(property[1]) || node.props?.piid !== Number(property[2]))) return false;
                if (query.variable && !variableMatches(node, query.variable, scope)) return false;
                return true;
            });
            if (matched.length === 0) continue;
            let lines = nodeLines(nodes, matched.map((node) => node.id), ctx);
            if (query.contains) lines = lines.split('\n').filter((line) => line.includes(query.contains!)).join('\n');
            if (!lines) continue;
            hits.push({ graphId: summary.id, name: summary.userData?.name || summary.id, enable: summary.enable ?? false, lines });
        }
        return { success: true, data: { scanned: summaries.length, hits } };
    } catch (error) {
        return { success: false, error: mcpText("查询规则失败: {0}", error) };
    }
}

// ==================== 日志 ====================

export interface LogQuery {
    graph?: string;
    nodes?: string[];
    /** 最近多少分钟，默认 60 */
    minutes?: number;
    /** 最多返回多少行，默认 200（取最新的） */
    limit?: number;
    /** true 时只返回原计数和节点活动分类 */
    summary?: boolean;
}

interface NodeActivity {
    incoming: number;
    outgoing: number;
    values: number;
    success: number;
    failure: number;
}

interface LogSummary {
    counts: Record<string, number>;
    activity: Record<string, NodeActivity>;
}

export interface LogEntry {
    time: string;
    graph: string;
    kind: 'link' | 'node';
    node: string;
    detail: string;
}

function localTime(ms: number, offsetMinutes: number): string {
    const date = new Date(ms + offsetMinutes * 60000);
    return date.toISOString().replace('T', ' ').slice(0, 23);
}

/** 解析网关日志文本。格式：3|毫秒时间戳|l|规则|源.端口|目标.端口|… 或 3|时间戳|i|规则|节点|值 */
export function parseGatewayLog(raw: string, query: LogQuery, now: number, offsetMinutes = 480): LogSummary & { entries: LogEntry[] } {
    const since = now - (query.minutes ?? 60) * 60000;
    const nodes = query.nodes && query.nodes.length > 0 ? new Set(query.nodes) : undefined;
    const entries: LogEntry[] = [];
    const counts: Record<string, number> = {};
    const activity: LogSummary['activity'] = {};
    const record = (graph: string, id: string, kind: keyof NodeActivity) => {
        if (!id || (nodes && !nodes.has(id))) return;
        const current = activity[graph + '/' + id] ??= { incoming: 0, outgoing: 0, values: 0, success: 0, failure: 0 };
        current[kind]++;
    };
    for (const line of raw.split(/\r?\n/)) {
        const parts = line.split('|');
        if (parts.length < 5) continue;
        const time = Number(parts[1]);
        if (!Number.isFinite(time) || time < since) continue;
        const graph = parts[3];
        if (query.graph && graph !== query.graph) continue;
        if (parts[2] === 'l') {
            const source = endpointId(parts[4]);
            const target = endpointId(parts[5] || '');
            if (nodes && !nodes.has(source) && !nodes.has(target)) continue;
            if (query.summary) {
                record(graph, source, 'outgoing');
                record(graph, target, 'incoming');
            } else {
                entries.push({ time: localTime(time, offsetMinutes), graph, kind: 'link', node: parts[4], detail: parts[5] || '' });
            }
        } else if (parts[2] === 'i') {
            const node = parts[4];
            if (nodes && !nodes.has(node)) continue;
            const detail = parts.slice(5).join('|');
            if (query.summary) {
                // 只识别整行标记。带分隔符的值和包含错误字样的普通文本均作为取值。
                const failure = ['error', 'failed', 'fail', 'failure'].includes(detail);
                record(graph, node, detail === 'success' ? 'success' : failure ? 'failure' : 'values');
            } else {
                entries.push({ time: localTime(time, offsetMinutes), graph, kind: 'node', node, detail });
            }
            if (detail !== 'success') counts[`${graph}/${node}`] = (counts[`${graph}/${node}`] || 0) + 1;
        }
    }
    const limit = query.limit ?? 200;
    return { entries: entries.slice(Math.max(0, entries.length - limit)), counts, activity };
}

export async function getGraphLog(gateway: GatewayClient, query: LogQuery): Promise<ToolResponse<Partial<LogSummary> & { lines?: string; total: number }>> {
    try {
        const raw = await gateway.callApi<string>('getLog', { num: 0 }, 15000);
        const { entries, counts, activity } = parseGatewayLog(typeof raw === 'string' ? raw : '', query, Date.now());
        if (query.summary) return { success: true, data: { counts, activity, total: Object.values(counts).reduce((sum, value) => sum + value, 0) } };
        const lines = entries.map((entry) => entry.kind === 'link'
            ? `${entry.time} ${query.graph ? '' : `${entry.graph} `}${entry.node} -> ${entry.detail}`
            : `${entry.time} ${query.graph ? '' : `${entry.graph} `}${entry.node} = ${entry.detail}`).join('\n');
        return { success: true, data: { lines, total: entries.length } };
    } catch (error) {
        return { success: false, error: mcpText("读取日志失败: {0}", error) };
    }
}
