/**
 * API 路由共用的错误码与状态码
 */

/** 网关未连接：前端据此回到登录页 */
export const GATEWAY_NOT_CONNECTED = 'GATEWAY_NOT_CONNECTED';

/** 启用/禁用规则结果对应的 HTTP 状态：成功 200，规则不存在 404，其他失败（网关出错）500 */
export function toggleResultStatus(result: { success: boolean; error?: string }): number {
    if (result.success) return 200;
    return /不存在|does not exist|not found/i.test(result.error || '') ? 404 : 500;
}
