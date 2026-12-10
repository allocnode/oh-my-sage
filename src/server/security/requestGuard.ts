/**
 * Web API 请求守卫（纯函数，供 src/middleware.ts 在 Edge Runtime 中调用）
 *
 * 只依赖标准 JS，不引入 Node 模块，便于在 Edge Runtime 运行和单元测试。
 * - Host 校验：只接受 localhost / 127.0.0.1 / [::1]，或 WEB_ALLOWED_HOSTS 列出的主机名（防 DNS rebinding）
 * - Origin 校验：带 Origin 时其 host 必须与请求 Host 一致（防跨站请求）
 * - Content-Type：POST/PUT/PATCH 必须是 application/json；DELETE 不带请求体时可省略
 * - 可选访问令牌：设置 WEB_AUTH_TOKEN 后，除登录接口外的 /api/* 都要带 Authorization: Bearer 或 Cookie
 */

// ==================== 常量 ====================

/** 存放访问令牌的 Cookie 名称（httpOnly + SameSite=Strict） */
export const AUTH_COOKIE_NAME = 'oms_web_token';

/** 输入访问令牌的接口：不要求已登录，但仍做 Host / Origin / Content-Type 校验 */
export const WEB_AUTH_PATH = '/api/web-auth';

const LOOPBACK_HOSTNAMES = new Set(['localhost', '127.0.0.1', '[::1]', '::1']);

const SAFE_METHODS = new Set(['GET', 'HEAD', 'OPTIONS']);

// ==================== 类型 ====================

export interface GuardRequest {
    method: string;
    pathname: string;
    /** Host 请求头（可含端口） */
    host: string | null;
    origin: string | null;
    contentType: string | null;
    /** 请求是否带请求体（content-length > 0 或 transfer-encoding） */
    hasBody: boolean;
    authorization: string | null;
    cookieToken: string | null;
}

export interface GuardConfig {
    /** 额外允许的主机名（小写，可带端口） */
    allowedHosts: string[];
    /** 访问令牌；空表示不启用 */
    authToken?: string;
}

export type GuardDecision =
    | { ok: true }
    | { ok: false; status: 401 | 403; error: string; authRequired?: boolean };

// ==================== 工具函数 ====================

/** 解析 WEB_ALLOWED_HOSTS（逗号分隔），统一小写并去掉空项 */
export function parseAllowedHosts(raw: string | undefined): string[] {
    return (raw || '').split(',').map(item => item.trim().toLowerCase()).filter(Boolean);
}

/** 从 Host 头取主机名（去掉端口；IPv6 保留方括号） */
export function hostnameOf(host: string): string {
    const value = host.trim().toLowerCase();
    if (value.startsWith('[')) {
        const end = value.indexOf(']');
        return end >= 0 ? value.slice(0, end + 1) : value;
    }
    const colon = value.indexOf(':');
    return colon >= 0 ? value.slice(0, colon) : value;
}

/** Host 是否允许：回环地址，或主机名 / 主机名:端口出现在允许列表中 */
export function isHostAllowed(host: string | null, allowedHosts: string[]): boolean {
    if (!host) return false;
    const full = host.trim().toLowerCase();
    const name = hostnameOf(full);
    if (LOOPBACK_HOSTNAMES.has(name)) return true;
    return allowedHosts.includes(name) || allowedHosts.includes(full);
}

/** Origin 的 host 部分（含端口）；无法解析时返回 null */
function originHost(origin: string): string | null {
    try {
        const url = new URL(origin);
        return url.host.toLowerCase();
    } catch {
        return null;
    }
}

/** 常数时间比较，避免按字节提前返回泄露令牌长度以外的信息 */
export function safeEqual(a: string, b: string): boolean {
    let diff = a.length ^ b.length;
    const length = Math.max(a.length, b.length);
    for (let i = 0; i < length; i++) {
        diff |= (a.charCodeAt(i) || 0) ^ (b.charCodeAt(i) || 0);
    }
    return diff === 0;
}

/** 请求是否带有正确的访问令牌（Bearer 头或 Cookie） */
export function hasValidToken(request: Pick<GuardRequest, 'authorization' | 'cookieToken'>, token: string): boolean {
    const bearer = /^Bearer\s+(.+)$/i.exec(request.authorization?.trim() || '')?.[1]?.trim();
    if (bearer && safeEqual(bearer, token)) return true;
    return Boolean(request.cookieToken && safeEqual(request.cookieToken, token));
}

function isJsonContentType(contentType: string | null): boolean {
    const mediaType = (contentType || '').split(';')[0].trim().toLowerCase();
    return mediaType === 'application/json';
}

// ==================== 判定 ====================

/**
 * 判定一个 /api/* 请求是否放行
 */
export function checkApiRequest(request: GuardRequest, config: GuardConfig): GuardDecision {
    if (!isHostAllowed(request.host, config.allowedHosts)) {
        return {ok: false, status: 403, error: '拒绝访问：请求的主机名不在允许列表中（可在 WEB_ALLOWED_HOSTS 中添加）'};
    }

    if (request.origin !== null) {
        const fromOrigin = originHost(request.origin);
        if (!fromOrigin || fromOrigin !== (request.host || '').trim().toLowerCase()) {
            return {ok: false, status: 403, error: '拒绝访问：不允许跨站请求'};
        }
    }

    const method = request.method.toUpperCase();
    if (!SAFE_METHODS.has(method)) {
        // DELETE 只用查询参数，不带请求体时允许省略 Content-Type
        const bodyless = method === 'DELETE' && !request.hasBody;
        if (!bodyless && !isJsonContentType(request.contentType)) {
            return {ok: false, status: 403, error: '拒绝访问：请求体必须是 application/json'};
        }
    }

    if (config.authToken && request.pathname !== WEB_AUTH_PATH && !hasValidToken(request, config.authToken)) {
        return {ok: false, status: 401, error: '需要访问令牌', authRequired: true};
    }

    return {ok: true};
}
