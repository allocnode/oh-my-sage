/**
 * 判断 Agent 本轮是否改动了网关数据（用于对话结束后刷新规则 / 设备面板）
 */

/** 会写入网关的工具 */
export const WRITE_TOOL_NAMES: ReadonlySet<string> = new Set([
    'create_graph',
    'update_graph',
    'delete_graph',
    'toggle_graph',
    'patch_graph',
    'put_graph_text',
    'set_variable',
    'create_variable',
    'delete_variable',
]);

/** 本轮调用过写工具（dryRun 预览、明确失败的调用不算） */
export function hasWriteToolCall(toolCalls: Array<{ tool: string; args?: any; result?: any }>): boolean {
    return toolCalls.some(call => WRITE_TOOL_NAMES.has(call.tool)
        && call.args?.dryRun !== true
        && call.result?.success !== false);
}
