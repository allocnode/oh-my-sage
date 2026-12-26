/**
 * 认证 API
 * 只负责网关认证，不获取设备
 */

import {NextRequest, NextResponse} from 'next/server';
import {connectGateway} from '@/server/gateway/shared';

export const runtime = 'nodejs';

/**
 * POST /api/auth
 * 登录并建立网关连接
 */
export async function POST(request: NextRequest) {
    try {
        const {passcode} = await request.json();

        if (typeof passcode !== 'string' || !/^\d{6}$/.test(passcode)) {
            return NextResponse.json({
                success: false,
                error: '登录码格式错误',
                message: '请提供6位数字登录码',
            }, {status: 400});
        }

        await connectGateway(passcode);

        return NextResponse.json({
            success: true,
            message: '成功连接到网关',
        });
    } catch (error) {
        // 不记录网关异常原文，避免一次性登录码出现在日志或浏览器中。
        const message = error instanceof Error && /^(请在服务端设置|共享服务需要|无法连接共享服务)/.test(error.message)
            ? error.message : '认证失败，请检查网关配置或重新获取登录码';
        return NextResponse.json({
            success: false,
            error: '认证失败',
            message,
        }, {status: /认证|登录码/.test(message) ? 401 : 502});
    }
}
