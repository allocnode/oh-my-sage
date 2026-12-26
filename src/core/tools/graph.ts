/**
 * Core - 规则工具
 */

import { mcpText } from "../../i18n/mcp.js";
import { GatewayClient } from '../gateway/client';
import { randomInt } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import type { Graph, GraphNode, GraphSummary, CreateGraphInput, UpdateGraphInput, ValidationError, DeviceUsageNode, DeviceUsageReport, DeviceUsage } from '../types/graph';
import type { ToolResponse } from '../types';
import { validateGraph } from './base';
import { arrangeNodes, type LayoutMode, type LayoutReport } from './layout';
import { validateGraphCapabilitiesWithGateway, validateGraphVariablesWithGateway } from './capabilityValidation';
import { getDeviceList, getDeviceListFor, invalidateGraph, scanGraphs } from './gatewayCache';

function nextGraphId(): string {
    return String(randomInt(1_000_000_000_000, 10_000_000_000_000));
}

function replaceRuleScope(value: unknown, scope: string): unknown {
    if (Array.isArray(value)) return value.map((item) => replaceRuleScope(item, scope));
    if (!value || typeof value !== 'object') return value;
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, key === 'scope' && item === 'rule' ? scope : replaceRuleScope(item, scope)]));
}

function comparableNodes(nodes: Graph['nodes']): unknown {
    return nodes.map((node) => {
        const { pos: _pos, ...cfg } = node.cfg || {};
        return { ...node, cfg };
    });
}

function isSetupShell(graph: Graph, info?: GraphListInfo): boolean {
    if ((graph.cfg?.enable ?? info?.enable) !== false || graph.nodes.length !== 1) return false;
    const node = graph.nodes[0];
    return node.id === 'setup'
        && node.type === 'onLoad'
        && node.cfg?.name === 'onLoad'
        && Object.keys(node.props || {}).length === 0
        && Object.keys(node.inputs || {}).length === 0
        && JSON.stringify(node.outputs) === JSON.stringify({ output: [] });
}

interface ExpectedVariable {
    scope: string;
    id: string;
    type: string;
}

// 不使用 getGraph() 的默认配置，也不切换连接。缺失的元数据不能当成禁用或名称匹配。
async function matchesSavedGraph(gateway: GatewayClient, expected: Graph, variables: ExpectedVariable[] = []): Promise<boolean> {
    try {
        const scopes = [...new Set(variables.map((item) => item.scope))];
        const [saved, list, vars] = await Promise.all([
            gateway.callApi<Graph>('getGraph', { id: expected.id }, 10000),
            gateway.callApi<Array<GraphListInfo & { id: string }>>('getGraphList', {}, 10000),
            Promise.all(scopes.map(async (scope) => {
                const rows = await gateway.callApi<Array<{ id: string; type: string }> | Record<string, { type: string }>>('getVarList', { scope }, 10000);
                const items = new Map(Array.isArray(rows) ? rows.map((item) => [item.id, item] as const) : Object.entries(rows));
                return [scope, items] as const;
            })),
        ]);
        const entries = list.filter((item) => item.id === expected.id);
        if (entries.length !== 1 || saved.id !== expected.id || !Array.isArray(saved.nodes)) return false;
        const info = entries[0];
        if (info.enable !== expected.cfg.enable || info.userData?.name !== expected.cfg.userData.name) return false;
        if (saved.cfg && (saved.cfg.id !== expected.id || saved.cfg.enable !== info.enable || saved.cfg.userData?.name !== info.userData.name)) return false;
        // 按实际发送的 JSON 比较，保留坐标、连线和卡片顺序。规则运行后变量的值可能已变化。
        const byScope = new Map(vars);
        return isDeepStrictEqual(saved.nodes, JSON.parse(JSON.stringify(expected.nodes)))
            && variables.every((item) => byScope.get(item.scope)?.get(item.id)?.type === item.type);
    } catch {
        return false;
    }
}

async function saveGraphOnce(gateway: GatewayClient, graph: Graph, variables?: ExpectedVariable[]): Promise<boolean> {
    try {
        await gateway.callApi('setGraph', { ...graph }, 10000);
        return true;
    } catch {
        // 写入可能已经生效，未确认的结果绝不能触发补写或删除。
        return await matchesSavedGraph(gateway, graph, variables);
    } finally {
        invalidateGraph(gateway, graph.id);
    }
}

function uncertainGraph(id: string): { success: false; writeUncertain: true; error: string } {
    return { success: false, writeUncertain: true, error: mcpText("规则 {0} 的写入结果未确认。请在原中枢核对规则和变量，核对前不要重复提交或清理。", id) };
}

function validateVariableDefinitions(variables: NonNullable<CreateGraphInput['variables']>): string | undefined {
    const ids = new Set<string>();
    for (const variable of variables) {
        if (!/^[a-zA-Z0-9]+$/.test(variable.id)) return mcpText("变量 ID {0} 必须是纯字母数字", variable.id);
        if (ids.has(variable.id)) return mcpText("变量 ID {0} 重复", variable.id);
        if (typeof variable.value !== variable.type) return mcpText("变量 {0} 的初始值类型必须是 {1}", variable.id, variable.type);
        if (variable.name !== undefined && !variable.name.trim()) return mcpText("变量 {0} 的显示名称不能为空", variable.id);
        ids.add(variable.id);
    }
    return undefined;
}

async function deleteGraphConfirmed(gateway: GatewayClient, id: string): Promise<void> {
    try {
        await gateway.callApi('deleteGraph', { id }, 10000);
    } catch (deleteError) {
        const graphList = await gateway.callApi<Array<{ id: string }>>('getGraphList', {}, 10000);
        if (!Array.isArray(graphList) || graphList.some((graph) => graph.id === id)) throw deleteError;
    }
}

export async function getGraphs(gateway: GatewayClient): Promise<ToolResponse<GraphSummary[]>> {
    try {
        const graphs = await gateway.callApi<Array<{ id: string; enable?: boolean; userData?: { name?: string; lastUpdateTime?: number }; createTime?: number }>>('getGraphList', {}, 10000);
        const graphList = Array.isArray(graphs) ? graphs : [];
        return {
            success: true,
            data: graphList.map((graph) => ({
                id: graph.id,
                name: graph.userData?.name || graph.id,
                enable: graph.enable ?? false,
                createTime: graph.createTime,
                updateTime: graph.userData?.lastUpdateTime,
            })),
        };
    } catch (error) {
        return { success: false, error: mcpText("获取规则列表失败: {0}", error) };
    }
}

export async function getGraph(gateway: GatewayClient, id: string): Promise<ToolResponse<Graph>> {
    try {
        // 网关的 getGraph 只返回 {id, nodes}，名称与启用状态在规则列表里；两次请求同时发
        const [graph, graphList] = await Promise.all([
            gateway.callApi<Graph>('getGraph', { id }, 10000),
            gateway.callApi<Array<{
                id: string;
                enable?: boolean;
                userData?: Graph['cfg']['userData'];
            }>>('getGraphList', {}, 10000).catch(() => undefined),
        ]);
        if (graph.id !== id) return { success: false, error: mcpText("中枢返回的规则 ID 与请求的 {0} 不一致，请重新读取。", id) };
        if (!graph.cfg) {
            const info = Array.isArray(graphList) ? graphList.find((item) => item.id === id) : undefined;
            graph.cfg = {
                id,
                enable: info?.enable ?? false,
                uiType: 'graph',
                userData: {
                    name: info?.userData?.name || id,
                    lastUpdateTime: info?.userData?.lastUpdateTime || 0,
                    transform: info?.userData?.transform || { x: 0, y: 0, scale: 1, rotate: 0 },
                },
            };
        }
        return { success: true, data: graph };
    } catch (error) {
        return { success: false, error: mcpText("获取规则详情失败: {0}", error) };
    }
}

export async function createGraph(gateway: GatewayClient, input: CreateGraphInput): Promise<ToolResponse<{ graphId: string; warnings?: string[] }>> {
    let graphId = input.graphId || nextGraphId();
    let variableScope = `R${graphId}`;
    const variables = input.variables || [];
    const createdVariables: string[] = [];
    let shellCreatedHere: Graph | undefined;
    let resumedExisting = false;
    let alreadySaved = false;
    try {
        const [existingGraphs, scopeResult] = await Promise.all([
            gateway.callApi<Array<GraphListInfo & { id: string }>>('getGraphList', {}, 10000),
            gateway.callApi<{ scopes?: string[] } | string[]>('getVarScopeList', {}, 10000),
        ]);
        const existingIds = new Set((Array.isArray(existingGraphs) ? existingGraphs : []).map((graph) => graph.id));
        const existingScopes = new Set(Array.isArray(scopeResult) ? scopeResult : scopeResult?.scopes || []);
        while (!input.graphId && (existingIds.has(graphId) || existingScopes.has(`R${graphId}`))) graphId = nextGraphId();
        variableScope = `R${graphId}`;
        const definitionError = validateVariableDefinitions(variables);
        if (definitionError) return { success: false, error: definitionError };

        const processedNodes = input.nodes.map((node) => ({
            ...node,
            cfg: {
                ...node.cfg,
                name: (node.cfg as Record<string, unknown>)?.name || node.type,
                version: (node.cfg as Record<string, unknown>)?.version ?? 1,
            },
            props: replaceRuleScope(node.props || {}, variableScope) as Record<string, unknown>,
        }));

        processedNodes.splice(0, processedNodes.length, ...arrangeNodes(processedNodes).nodes as typeof processedNodes);

        const graph = {
            id: graphId,
            nodes: processedNodes,
            cfg: {
                id: graphId,
                enable: input.enable ?? true,
                uiType: 'graph',
                userData: {
                    name: input.name,
                    lastUpdateTime: Date.now(),
                    transform: { x: 0, y: 0, scale: 1, rotate: 0 },
                },
            },
        };

        const errors = validateGraph(graph);
        const errorList = errors.filter((e: { level: string }) => e.level === 'error');
        if (errorList.length > 0) {
            return {
                success: false,
                error: mcpText("规则校验失败（{0} 个错误）：{1}", errorList.length, errorList.map((item) => `[${item.nodeId}] ${item.message}`).join(mcpText("；"))),
            };
        }
        // 警告不阻止创建，随结果返回
        const warnings = errors.filter((e) => e.level === 'warn').map((item) => `[${item.nodeId}] ${item.message}`);

        // 设备能力与变量无关，先于任何写入校验：设备不对时不创建占位规则和变量
        const deviceReport = await validateGraphCapabilitiesWithGateway(gateway, graph, { skipVariables: true });
        if (!deviceReport.valid) return { success: false, error: mcpText("创建规则失败: 规则能力校验失败: {0}", deviceReport.errors.map((item) => item.message).join(mcpText("；"))) };
        warnings.push(...deviceReport.warnings.map((item) => `[${item.nodeId}] ${item.message}`));

        if (input.graphId && existingIds.has(graphId)) {
            const existing = await gateway.callApi<Graph>('getGraph', { id: graphId }, 10000);
            const info = existingGraphs.find((item) => item.id === graphId);
            if (existing.id !== graphId) return { success: false, error: mcpText("中枢返回的规则 ID 与请求的 {0} 不一致，请重新读取。", graphId) };
            if (isDeepStrictEqual(comparableNodes(existing.nodes), comparableNodes(graph.nodes))) {
                alreadySaved = (info?.enable ?? existing.cfg?.enable) === graph.cfg.enable
                    && (info?.userData?.name ?? existing.cfg?.userData?.name) === input.name;
            } else if (!isSetupShell(existing, info)) {
                return { success: false, error: mcpText("指定的规则 ID {0} 已被其他规则占用", graphId) };
            }
            resumedExisting = true;
        } else if (input.graphId && existingScopes.has(variableScope)) {
            return { success: false, error: mcpText("指定的规则作用域 {0} 已存在", variableScope) };
        }

        if (variables.length > 0) {
            if (!resumedExisting) {
                const shell = {
                    ...graph,
                    nodes: [{ id: 'setup', type: 'onLoad', cfg: { name: 'onLoad', version: 1 }, props: {}, inputs: {}, outputs: { output: [] } }],
                    cfg: { ...graph.cfg, enable: false },
                };
                if (!await saveGraphOnce(gateway, shell)) return uncertainGraph(graphId);
                shellCreatedHere = shell;
            }
            const variableResponse = resumedExisting
                ? await gateway.callApi<Array<{ id?: string; type?: string }> | Record<string, { type?: string }>>('getVarList', { scope: variableScope }, 10000)
                : {};
            const existingVariables = new Map(Array.isArray(variableResponse)
                ? variableResponse.flatMap((variable) => typeof variable.id === 'string' ? [[variable.id, variable] as const] : [])
                : Object.entries(variableResponse || {}));
            const toCreate: typeof variables = [];
            for (const variable of variables) {
                const existingVariable = existingVariables.get(variable.id);
                if (existingVariable) {
                    if (existingVariable.type !== variable.type) throw new Error(mcpText("变量 {0} 类型与草稿不一致", variable.id));
                    continue;
                }
                toCreate.push(variable);
            }
            // 响应丢失时无法确认变量归属，保留现场供按同一规则 ID 恢复。
            const results = await Promise.allSettled(toCreate.map((variable) => gateway.callApi('createVar', {
                scope: variableScope,
                id: variable.id,
                type: variable.type,
                value: variable.value,
                userData: { name: variable.name?.trim() || variable.id },
            }, 10000)));
            const failed = results.findIndex((result) => result.status === 'rejected');
            if (failed >= 0) {
                return { success: false, error: mcpText("变量 {0}/{1} 的创建结果未确认。请在原中枢核对，核对前不要重复提交或清理。", variableScope, toCreate[failed].id) };
            }
            createdVariables.push(...toCreate.map((variable) => variable.id));
        }
        // 变量校验放在作用域与变量创建之后
        const variableErrors = await validateGraphVariablesWithGateway(gateway, graph.nodes);
        if (variableErrors.length > 0) throw new Error(mcpText("规则能力校验失败: {0}", variableErrors.map((item) => item.message).join(mcpText("；"))));

        if (!alreadySaved && !await saveGraphOnce(gateway, graph, variables.map(({ id, type }) => ({ scope: variableScope, id, type })))) {
            return uncertainGraph(graphId);
        }

        return { success: true, data: { graphId, ...(warnings.length ? { warnings: [...new Set(warnings)] } : {}) }, message: mcpText("规则 \"{0}\" 创建成功", input.name) };
    } catch (error) {
        const cleanupErrors: string[] = [];
        if (shellCreatedHere) {
            if (!await matchesSavedGraph(gateway, shellCreatedHere)) return uncertainGraph(graphId);
            try {
                await deleteGraphConfirmed(gateway, graphId);
                invalidateGraph(gateway, graphId);
                for (const id of createdVariables) await gateway.callApi('deleteVar', { scope: variableScope, id }, 10000);
            } catch (cleanupError) {
                cleanupErrors.push(mcpText("自动清理失败，可能残留规则 {0} 或作用域 {1}: {2}", graphId, variableScope, cleanupError));
            }
        } else if (createdVariables.length > 0) {
            for (const id of createdVariables) {
                try {
                    await gateway.callApi('deleteVar', { scope: variableScope, id }, 10000);
                } catch (cleanupError) {
                    cleanupErrors.push(mcpText("补建变量 {0}/{1} 清理失败: {2}", variableScope, id, cleanupError));
                }
            }
        }
        return { success: false, error: mcpText("创建规则失败: {0}{1}", error, cleanupErrors.length ? mcpText("；") + cleanupErrors.join(mcpText("；")) : '') };
    }
}

export async function updateGraph(gateway: GatewayClient, id: string, input: UpdateGraphInput): Promise<ToolResponse> {
    try {
        const [existing, graphList] = await Promise.all([
            gateway.callApi<Graph>('getGraph', { id }, 10000),
            gateway.callApi('getGraphList', {}, 10000),
        ]);
        const graphInfo = Array.isArray(graphList)
            ? graphList.find((g: Graph) => g.id === id) as GraphListInfo | undefined
            : null;
        return await writeGraphNodes(gateway, id, existing, { ...input, graphInfo: graphInfo ?? null });
    } catch (error) {
        return { success: false, error: mcpText("更新规则失败: {0}", error) };
    }
}

/** getGraphList 中单条规则的元信息 */
export interface GraphListInfo {
    enable?: boolean;
    userData?: { name?: string; transform?: { x: number; y: number; scale: number; rotate: number } };
}

/**
 * 基于已读取的规则写入：规范化 → 保留坐标 → 布局 → 结构校验 → 能力校验 → setGraph，响应异常时只读核对。
 * 提供 graphInfo 键（可为 null）时，name/enable/transform 回退值取自规则列表（updateGraph 语义）；
 * 未提供时回退到 existing.cfg（调用方已用 getGraph 补全 cfg）。
 */
export async function writeGraphNodes(
    gateway: GatewayClient,
    id: string,
    existing: Graph,
    input: UpdateGraphInput & { graphInfo?: GraphListInfo | null; layout?: { mode?: LayoutMode; pinned?: string[] }; variables?: ExpectedVariable[] }
): Promise<ToolResponse<{ nodes: GraphNode[]; placedIds: string[]; layout?: LayoutReport; warnings?: string[] }> & { writeUncertain?: true }> {
    try {
        if (existing.id !== id) return { success: false, error: mcpText("中枢返回的规则 ID 与请求的 {0} 不一致，请重新读取。", id) };
        const warnings: string[] = [];
        const graphInfo: GraphListInfo | null | undefined = 'graphInfo' in input
            ? input.graphInfo
            : { enable: existing.cfg?.enable, userData: existing.cfg?.userData };

        const inputNodes = input.nodes || existing.nodes;
        const processedNodes = inputNodes.map((node) => ({
            ...node,
            cfg: {
                ...node.cfg,
                name: (node.cfg as Record<string, unknown>)?.name || node.type,
                version: (node.cfg as Record<string, unknown>)?.version ?? 1,
            },
            props: node.props || {},
        }));

        let layout: LayoutReport | undefined;
        let placedIds: string[] = [];
        if (input.nodes) {
            // 已有卡片的坐标：调用方给出的优先，否则沿用网关上的；再交给布局引擎只摆放没有坐标的卡片
            const existingPos = new Map(existing.nodes.flatMap((node) => {
                const pos = (node.cfg as Record<string, unknown>)?.pos;
                return pos && typeof pos === 'object' ? [[node.id, pos] as const] : [];
            }));
            for (const node of processedNodes) {
                const cfg = node.cfg as Record<string, unknown>;
                if ((!cfg.pos || typeof cfg.pos !== 'object') && existingPos.has(node.id)) cfg.pos = existingPos.get(node.id);
            }
            const arranged = input.layout?.mode === 'full'
                ? arrangeNodes(processedNodes, { mode: 'full', pinned: input.layout.pinned })
                : arrangeNodes(processedNodes);
            processedNodes.splice(0, processedNodes.length, ...arranged.nodes as typeof processedNodes);
            placedIds = arranged.placedIds;
            layout = arranged.report;
            // 碰撞复检：本次摆放的卡片不允许与任何卡片重叠（原有卡片之间的重叠属于既有布局，只报告不拦截）
            const placed = new Set(placedIds);
            const newOverlaps = layout.overlaps.filter(([a, b]) => placed.has(a) || placed.has(b));
            if (newOverlaps.length > 0) {
                return { success: false, error: mcpText("布局失败：新摆放的卡片与已有卡片重叠：{0}", newOverlaps.slice(0, 10).map(([a, b]) => `${a}↔${b}`).join(mcpText("，"))) };
            }
        }

        const graph = {
            id,
            nodes: processedNodes,
            cfg: {
                id,
                enable: input.enable ?? existing.cfg?.enable ?? graphInfo?.enable ?? false,
                uiType: 'graph',
                userData: {
                    name: input.name || graphInfo?.userData?.name || existing.cfg?.userData?.name || '规则',
                    lastUpdateTime: Date.now(),
                    transform: graphInfo?.userData?.transform || existing.cfg?.userData?.transform || { x: 0, y: 0, scale: 1, rotate: 0 },
                },
            },
        };

        if (input.nodes) {
            const errors = validateGraph(graph);
            const errorList = errors.filter((e: { level: string }) => e.level === 'error');
            if (errorList.length > 0) {
                const details = errorList.slice(0, 10).map((item) => `[${item.nodeId}] ${item.message}`).join(mcpText("；"));
                return { success: false, error: mcpText("规则校验失败（{0} 个错误）：{1}{2}", errorList.length, details, errorList.length > 10 ? mcpText("；…") : '') };
            }
            const capabilityReport = await validateGraphCapabilitiesWithGateway(gateway, graph);
            if (!capabilityReport.valid) return { success: false, error: mcpText("规则能力校验失败: {0}", capabilityReport.errors.map((item) => item.message).join(mcpText("；"))) };
            warnings.push(...new Set(capabilityReport.warnings.map((item) => `[${item.nodeId}] ${item.message}`)));
        }

        if (!await saveGraphOnce(gateway, graph, input.variables)) return uncertainGraph(id);

        const message = [mcpText("规则 {0} 更新成功", id), ...warnings].join('\n');
        return { success: true, message, data: { nodes: graph.nodes, placedIds, ...(layout ? { layout } : {}), ...(warnings.length ? { warnings } : {}) } };
    } catch (error) {
        return { success: false, error: mcpText("更新规则失败: {0}", error) };
    }
}

export async function deleteGraph(gateway: GatewayClient, id: string): Promise<ToolResponse> {
    try {
        const scope = `R${id}`;
        const scopeResult = await gateway.callApi<{ scopes?: string[] } | string[]>('getVarScopeList', {}, 10000);
        const scopes = Array.isArray(scopeResult) ? scopeResult : scopeResult?.scopes || [];
        const hasRuleVariables = scopes.includes(scope);
        await deleteGraphConfirmed(gateway, id);
        invalidateGraph(gateway, id);
        if (!hasRuleVariables) return { success: true, message: mcpText("规则 {0} 删除成功", id) };
        try {
            await gateway.callApi('deleteVar', { scope, all: true }, 10000);
            return { success: true, message: mcpText("规则 {0} 及本规则变量已删除", id) };
        } catch (cleanupError) {
            return { success: false, error: mcpText("规则 {0} 已删除，但变量作用域 {1} 清理失败: {2}", id, scope, cleanupError) };
        }
    } catch (error) {
        return { success: false, error: mcpText("删除规则失败: {0}", error) };
    }
}

export async function toggleGraph(gateway: GatewayClient, id: string, enable: boolean): Promise<ToolResponse> {
    try {
        const graphList = await gateway.callApi('getGraphList', {}, 10000);
        const graphInfo = Array.isArray(graphList)
            ? graphList.find((g: Graph) => g.id === id)
            : null;

        if (!graphInfo) {
            return { success: false, error: mcpText("规则 {0} 不存在", id) };
        }

        await gateway.callApi('changeGraphConfig', {
            id,
            enable,
            userData: {
                name: (graphInfo as unknown as { userData?: { name?: string } })?.userData?.name || '未命名规则',
                lastUpdateTime: Date.now(),
                transform: (graphInfo as unknown as { userData?: { transform?: { x: number; y: number; scale: number; rotate: number } } })?.userData?.transform || { x: 0, y: 0, scale: 1, rotate: 0 },
            },
        }, 10000);

        return { success: true, message: mcpText("规则 {0} 已{1}", id, enable ? mcpText("启用") : mcpText("禁用")) };
    } catch (error) {
        return { success: false, error: mcpText("切换规则状态失败: {0}", error) };
    }
}

// ==================== 设备引用扫描 ====================

/** 会携带 did 的节点类型 → 该设备在节点中扮演的角色 */
const DEVICE_NODE_ROLES: Record<string, DeviceUsageNode['role']> = {
    deviceInput: 'trigger',
    deviceInputSetVar: 'trigger',
    deviceGet: 'read',
    deviceGetSetVar: 'read',
    deviceOutput: 'write',
};

function nodeTarget(props: GraphNode['props']): string {
    const parts = (['siid', 'piid', 'eiid', 'aiid'] as const)
        .filter((key) => typeof props[key] === 'number')
        .map((key) => `${key}=${String(props[key])}`);
    return parts.join(' ') || '-';
}

/**
 * 扫描全部规则，找出引用了指定设备的规则与节点。
 * 传入的 did 即使已从网关设备表中删除也会照常扫描，用于排查残留引用。
 * 需要逐条拉取规则，规则较多时耗时数秒。
 */
export async function findDeviceUsage(
    gateway: GatewayClient,
    input: { dids?: string[]; query?: string }
): Promise<ToolResponse<DeviceUsageReport>> {
    const explicitDids = (input.dids || []).map((did) => did.trim()).filter(Boolean);
    const query = input.query?.trim().toLowerCase() || '';
    if (explicitDids.length === 0 && !query) {
        return { success: false, error: mcpText("必须提供 dids 或 query 之一") };
    }

    try {
        // 设备表与规则扫描互不依赖，同时进行；规则按更新时间缓存，只重读有变化的。指定的 did 不在缓存中时刷新设备表
        const [devList, scanned] = await Promise.all([explicitDids.length > 0 ? getDeviceListFor(gateway, explicitDids) : getDeviceList(gateway), scanGraphs(gateway)]);

        const targets = new Map<string, { name: string; found: boolean }>();
        for (const did of explicitDids) {
            const device = devList[did];
            targets.set(did, { name: device?.name || mcpText("(设备表中不存在)"), found: Boolean(device) });
        }
        if (query) {
            for (const [did, device] of Object.entries(devList)) {
                const haystack = `${did} ${device.name} ${device.model} ${device.modelName} ${device.roomName}`.toLowerCase();
                if (haystack.includes(query)) targets.set(did, { name: device.name, found: true });
            }
        }
        if (targets.size === 0) {
            return { success: false, error: mcpText("没有匹配 \"{0}\" 的设备，请改用 mijia_get_devices 确认名称", input.query) };
        }

        const summaries = scanned.map((item) => item.summary);

        const hits = new Map<string, DeviceUsage>();
        for (const [did, info] of targets) {
            hits.set(did, { did, name: info.name, found: info.found, nodeCount: 0, graphs: [] });
        }
        const orphanGraphs = new Map<string, string[]>();
        const unreadableGraphs: string[] = [];

        const fetched = scanned.map((item) => item.nodes);

        for (const [index, summary] of summaries.entries()) {
            const graphName = summary.userData?.name || summary.id;
            const nodes = fetched[index];
            if (!nodes) {
                unreadableGraphs.push(summary.id);
                continue;
            }

            const perDevice = new Map<string, DeviceUsageNode[]>();
            for (const node of nodes) {
                const role = DEVICE_NODE_ROLES[node.type];
                const did = node.props?.did;
                if (!role || typeof did !== 'string') continue;
                if (!devList[did] && !orphanGraphs.has(did)) orphanGraphs.set(did, []);
                if (!devList[did]) {
                    const list = orphanGraphs.get(did)!;
                    if (!list.includes(graphName)) list.push(graphName);
                }
                if (!hits.has(did)) continue;
                if (!perDevice.has(did)) perDevice.set(did, []);
                perDevice.get(did)!.push({ nodeId: node.id, nodeType: node.type, role, target: nodeTarget(node.props) });
            }

            for (const [did, usageNodes] of perDevice) {
                const usage = hits.get(did)!;
                usage.nodeCount += usageNodes.length;
                usage.graphs.push({ graphId: summary.id, name: graphName, enable: summary.enable ?? false, nodes: usageNodes });
            }
        }

        return {
            success: true,
            data: {
                devices: [...hits.values()].sort((a, b) => b.nodeCount - a.nodeCount),
                orphans: [...orphanGraphs].map(([did, graphs]) => ({ did, graphs })),
                scannedGraphs: summaries.length,
                unreadableGraphs,
            },
        };
    } catch (error) {
        return { success: false, error: mcpText("扫描设备引用失败: {0}", error) };
    }
}

