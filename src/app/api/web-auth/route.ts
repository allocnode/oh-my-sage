/**
 * 访问令牌 API
 * 只在服务端设置了 WEB_AUTH_TOKEN 时起作用：校验令牌后写入 httpOnly Cookie，之后的 /api/* 请求凭 Cookie 放行
 * Middleware 对本路径不要求令牌，但仍校验 Host / Origin / Content-Type
 */

import {NextRequest, NextResponse} from 'next/server';
import {AUTH_COOKIE_NAME, hasValidToken, safeEqual} from '@/server/security/requestGuard';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';

/** Cookie 有效期：30 天 */
const COOKIE_MAX_AGE = 30 * 24 * 60 * 60;

function configuredToken(): string | undefined {
    return process.env.WEB_AUTH_TOKEN || undefined;
}

/**
 * GET /api/web-auth
 * 返回是否需要令牌、当前请求是否已通过
 */
export async function GET(request: NextRequest) {
    const token = configuredToken();
    const authenticated = !token || hasValidToken({
        authorization: request.headers.get('authorization'),
        cookieToken: request.cookies.get(AUTH_COOKIE_NAME)?.value ?? null,
    }, token);
    return NextResponse.json({success: true, authRequired: Boolean(token), authenticated});
}

/**
 * POST /api/web-auth
 * 校验令牌并写入 Cookie
 */
export async function POST(request: NextRequest) {
    const token = configuredToken();
    if (!token) return NextResponse.json({success: true, authRequired: false});

    const body = await request.json().catch(() => null) as { token?: unknown } | null;
    const supplied = typeof body?.token === 'string' ? body.token.trim() : '';
    if (!supplied || !safeEqual(supplied, token)) {
        return NextResponse.json({success: false, error: '访问令牌错误', authRequired: true}, {status: 401});
    }

    const response = NextResponse.json({success: true, authRequired: true});
    response.cookies.set(AUTH_COOKIE_NAME, token, {
        httpOnly: true,
        sameSite: 'strict',
        secure: request.nextUrl.protocol === 'https:',
        path: '/',
        maxAge: COOKIE_MAX_AGE,
    });
    return response;
}

/**
 * DELETE /api/web-auth
 * 清除 Cookie
 */
export async function DELETE() {
    const response = NextResponse.json({success: true});
    response.cookies.set(AUTH_COOKIE_NAME, '', {httpOnly: true, sameSite: 'strict', path: '/', maxAge: 0});
    return response;
}
