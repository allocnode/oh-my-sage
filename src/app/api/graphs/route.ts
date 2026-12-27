import {webJson} from '@/server/locale';
/**
 * 规则 API 路由
 * 从网关获取米家自动化规则 (Graph)
 */

import {NextRequest, NextResponse} from 'next/server';
import {getGateway} from '@/server/gateway/shared';
import {NativeGateway} from '@/server/gateway/native';
import {deleteGraph, getGraphs, toggleGraph} from '@/core';
import {GATEWAY_NOT_CONNECTED, toggleResultStatus} from '@/server/apiErrors';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';

function validTimestamp(value: unknown): value is number | undefined {
    return value === undefined || (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0);
}

function invalidTimestamp() {
    return webJson({success: false, error: '规则更新时间无效'}, {status: 400});
}

/** 网关未连接时的统一响应，前端据 code 回到登录页 */
function notConnected(extra: Record<string, unknown> = {}): NextResponse {
    return webJson({
        success: false,
        error: '未连接到网关',
        code: GATEWAY_NOT_CONNECTED,
        message: '请先登录连接网关',
        ...extra,
    }, {status: 400});
}

/**
 * GET 请求处理
 * 从网关获取规则列表
 */
export async function GET() {
    try {
        // 检查网关连接
        const gateway = await getGateway();
        if (!gateway) {
            return notConnected({graphs: []});
        }

        // 与 MCP 共用 core 的规则列表语义（缺少 enable 字段视为未启用）
        const result = gateway instanceof NativeGateway
            ? {success: true as const, data: await gateway.graphs()}
            : await getGraphs(gateway);
        if (!result.success) throw new Error(result.error);

        // 转换为页面使用的摘要格式
        const graphSummaries = (result.data || []).map((graph) => ({
            id: graph.id,
            name: graph.name,
            enable: graph.enable,
            lastUpdateTime: graph.updateTime,
        }));

        return webJson({
            success: true,
            count: graphSummaries.length,
            graphs: graphSummaries,
        });
    } catch (error) {
        console.error('获取规则列表错误:', error);

        return webJson({
            success: false,
            error: '获取规则列表失败',
            message: error instanceof Error ? error.message : '未知错误',
            graphs: [],
        }, {status: 500});
    }
}

/**
 * PATCH 请求处理
 * 启用/禁用规则
 */
export async function PATCH(request: NextRequest) {
    try {
        // 检查网关连接
        const gateway = await getGateway();
        if (!gateway) {
            return notConnected();
        }

        const body = await request.json().catch(() => null);
        if (!body || typeof body !== 'object') {
            return webJson({
                success: false,
                error: '请求体不是有效的 JSON 对象',
            }, {status: 400});
        }
        const {id, enable} = body;

        if (typeof id !== 'string' || !id) {
            return webJson({
                success: false,
                error: '缺少规则 ID',
            }, {status: 400});
        }

        if (typeof enable !== 'boolean') {
            return webJson({
                success: false,
                error: 'enable 参数必须为布尔值',
            }, {status: 400});
        }

        if (!validTimestamp(body.lastUpdateTime)) return invalidTimestamp();
        const result = gateway instanceof NativeGateway
            ? await gateway.editGraph(id, body.lastUpdateTime, enable)
            : await toggleGraph(gateway, id, enable);
        return webJson(result, {status: toggleResultStatus(result)});
    } catch (error) {
        console.error('修改规则状态错误:', error);

        return webJson({
            success: false,
            error: '修改规则状态失败',
            message: error instanceof Error ? error.message : '未知错误',
        }, {status: 500});
    }
}

/**
 * DELETE 请求处理
 * 删除规则
 */
export async function DELETE(request: NextRequest) {
    try {
        // 检查网关连接
        const gateway = await getGateway();
        if (!gateway) {
            return notConnected();
        }

        const {searchParams} = new URL(request.url);
        const id = searchParams.get('id');

        if (typeof id !== 'string' || !id) {
            return webJson({
                success: false,
                error: '缺少规则 ID',
            }, {status: 400});
        }

        const updated = searchParams.get('lastUpdateTime');
        const timestamp = updated === null ? undefined : Number(updated);
        if (!validTimestamp(timestamp) || (updated !== null && (!/^\d+$/.test(updated) || searchParams.getAll('lastUpdateTime').length !== 1))) {
            return invalidTimestamp();
        }
        const result = gateway instanceof NativeGateway
            ? await gateway.editGraph(id, timestamp)
            : await deleteGraph(gateway, id);
        if (!result.success) {
            return webJson(result, {status: 500});
        }

        return webJson({
            success: true,
            message: ('message' in result && result.message) || '规则已删除',
        });
    } catch (error) {
        console.error('删除规则错误:', error);

        return webJson({
            success: false,
            error: '删除规则失败',
            message: error instanceof Error ? error.message : '未知错误',
        }, {status: 500});
    }
}
