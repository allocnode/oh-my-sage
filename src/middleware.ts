/**
 * Next.js Middleware：/api/* 请求守卫
 * 判定逻辑在 server/security/requestGuard.ts（纯函数，Edge Runtime 兼容）
 */

import {NextRequest, NextResponse} from 'next/server';
import {AUTH_COOKIE_NAME, checkApiRequest, parseAllowedHosts} from '@/server/security/requestGuard';

export function middleware(request: NextRequest): NextResponse {
    const headers = request.headers;
    const contentLength = Number(headers.get('content-length') || '0');
    const decision = checkApiRequest({
        method: request.method,
        pathname: request.nextUrl.pathname,
        host: headers.get('host'),
        origin: headers.get('origin'),
        contentType: headers.get('content-type'),
        hasBody: contentLength > 0 || headers.has('transfer-encoding'),
        authorization: headers.get('authorization'),
        cookieToken: request.cookies.get(AUTH_COOKIE_NAME)?.value ?? null,
    }, {
        allowedHosts: parseAllowedHosts(process.env.WEB_ALLOWED_HOSTS),
        authToken: process.env.WEB_AUTH_TOKEN || undefined,
    });

    if (decision.ok) return NextResponse.next();
    return NextResponse.json(
        decision.authRequired ? {error: decision.error, authRequired: true} : {error: decision.error},
        {status: decision.status},
    );
}

export const config = {
    matcher: '/api/:path*',
};
