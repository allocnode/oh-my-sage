/**
 * Core - 变量工具
 */

import { mcpText } from "../../i18n/mcp.js";
import { GatewayClient } from '../gateway/client';
import type { Variable } from '../types';
import type { ToolResponse } from '../types';
import { graphReferencesVariable } from './capabilityValidation';
import { scanGraphs } from './gatewayCache';

/** type=number 时把数字字符串（如 "0"、"1.5"）转成数字；非数字字符串保持原样，由类型检查拒绝 */
export function coerceVariableValue(type: 'number' | 'string', value: number | string): number | string {
    if (type !== 'number' || typeof value !== 'string') return value;
    const trimmed = value.trim();
    if (!trimmed) return value;
    const number = Number(trimmed);
    return Number.isFinite(number) ? number : value;
}

export async function getVariables(gateway: GatewayClient, scope: string = 'global'): Promise<ToolResponse<Variable[]>> {
    try {
        const variables = await gateway.callApi<Variable[] | Record<string, Variable>>('getVarList', { scope }, 10000);
        const data = Array.isArray(variables)
            ? variables
            : Object.entries(variables || {}).map(([id, variable]) => ({ ...variable, id, scope }));
        return { success: true, data };
    } catch (error) {
        return { success: false, error: mcpText("获取变量列表失败: {0}", error) };
    }
}

export async function setVariable(gateway: GatewayClient, id: string, value: string | number, scope: string = 'global'): Promise<ToolResponse> {
    try {
        await gateway.callApi('setVarValue', { scope, id, value }, 10000);
        return { success: true, message: mcpText("变量 {0} 已更新为 {1}", id, value) };
    } catch (error) {
        return { success: false, error: mcpText("设置变量值失败: {0}", error) };
    }
}

/**
 * 创建变量。
 * 注意：网关要求 id 必须是纯字母数字（不能含下划线/连字符），否则返回 "Invalid id format"。
 */
export async function createVariable(
    gateway: GatewayClient,
    id: string,
    type: 'number' | 'string',
    value: number | string,
    name?: string,
    scope: string = 'global'
): Promise<ToolResponse> {
    try {
        const displayName = name?.trim() || id;
        await gateway.callApi('createVar', { scope, id, type, value, userData: { name: displayName } }, 10000);
        return { success: true, message: mcpText("变量 {0} 创建成功", id) };
    } catch (error) {
        return { success: false, error: mcpText("创建变量失败: {0}", error) };
    }
}

export async function deleteVariable(gateway: GatewayClient, id: string, scope: string = 'global'): Promise<ToolResponse> {
    try {
        // 安全相关：忽略缓存全部重读；任一规则读取失败即整体失败，避免误删仍被引用的变量
        const scanned = await scanGraphs(gateway, { fresh: true });
        const unreadable = scanned.filter((item) => !item.nodes).map((item) => item.summary.id);
        if (unreadable.length > 0) throw new Error(mcpText("读取规则失败: {0}", unreadable.join(', ')));
        const references = scanned.filter((item) => graphReferencesVariable(item.nodes!, id, scope)).map((item) => item.summary.id);
        if (references.length > 0) return { success: false, error: mcpText("变量 {0}/{1} 仍被规则引用: {2}", scope, id, references.join(', ')) };
        await gateway.callApi('deleteVar', { scope, id }, 10000);
        return { success: true, message: mcpText("变量 {0} 删除成功", id) };
    } catch (error) {
        return { success: false, error: mcpText("删除变量失败: {0}", error) };
    }
}

export async function getVariableValue(gateway: GatewayClient, id: string, scope: string = 'global'): Promise<ToolResponse> {
    try {
        const result = await gateway.callApi<{ value: string | number }>('getVarValue', { scope, id }, 10000);
        return { success: true, data: { id, scope, value: result.value } };
    } catch (error) {
        return { success: false, error: mcpText("获取变量值失败: {0}", error) };
    }
}

export async function getVariableConfig(gateway: GatewayClient, id: string, scope: string = 'global'): Promise<ToolResponse> {
    try {
        const config = await gateway.callApi('getVarConfig', { scope, id }, 10000);
        return { success: true, data: { id, scope, config } };
    } catch (error) {
        return { success: false, error: mcpText("获取变量配置失败: {0}", error) };
    }
}
