import {webJson} from '@/server/locale';
import {randomBytes} from 'node:crypto';
import {isAbsolute} from 'node:path';
import {NextRequest} from 'next/server';
import {Enrollment} from '@/server/account/qr';
import {nativeGateway} from '@/server/gateway/native';
import {AUTH_COOKIE_NAME, hasValidToken} from '@/server/security/requestGuard';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';
const globalState = globalThis as typeof globalThis & {__sageEnrollment?: Enrollment};
const pairing = globalState.__sageEnrollment ??= new Enrollment();
const cookie = 'sage-qr-owner';
const reply = (body: object, status = 200) => webJson(body, {
    status, headers: {'Cache-Control':'private, no-store', 'Referrer-Policy':'no-referrer'},
});

async function route(req: NextRequest) {
    const file = process.env.MIJIA_ACCOUNT_FILE;
    const auth = process.env.WEB_AUTH_TOKEN;
    if (!file || !isAbsolute(file) || process.env.MIJIA_AUTO_LOGIN !== '1' ||
        process.env.MIJIA_LIVE_GATEWAY !== '1' || !auth) {
        return reply({enabled:false,status:'disabled'});
    }
    if (!hasValidToken({
        authorization:req.headers.get('authorization'),
        cookieToken:req.cookies.get(AUTH_COOKIE_NAME)?.value ?? null,
    },auth)) return reply({error:'请先验证网页访问权限'},401);
    const current = req.cookies.get(cookie)?.value ?? '';
    if (req.method === 'DELETE') {
        pairing.cancel(current);
        const res = reply({enabled:true,status:'idle'});
        res.cookies.set(cookie,'',{httpOnly:true,path:'/api/account',maxAge:0});
        return res;
    }
    const service = nativeGateway();
    if (!service) return reply({enabled:false,status:'disabled'});
    const state = await service.status();
    if (!state.autoLogin) return reply({enabled:false,status:'disabled'});
    if (state.connected) {
        pairing.cancel(current);
        return reply({enabled:true,status:(await service.status(true)).connected ? 'connected' : 'failed'});
    }
    if (state.autoLogin === 'paused') return reply({enabled:true,status:'paused'});
    if (req.method === 'POST') {
        const owner = randomBytes(32).toString('hex');
        const next = await pairing.begin(owner,file);
        const res = reply({enabled:true,...next});
        res.cookies.set(cookie,owner,{httpOnly:true,secure:req.nextUrl.protocol==='https:',
            sameSite:'strict',path:'/api/account',maxAge:420});
        return res;
    }
    const next = pairing.view(current);
    if (next.status !== 'pending' && next.status !== 'expired') {
        if (state.retryAfterSeconds !== undefined) return reply({enabled:true,status:'retrying',retryAfterSeconds:state.retryAfterSeconds});
        if (state.autoLogin === 'stopped') return reply({enabled:true,status:'stopped'});
    }
    return reply({enabled:true,...next});
}

async function handle(req: NextRequest) {
    try { return await route(req); }
    catch { return reply({enabled:true,status:'failed',error:'暂时无法完成登录，请稍候再试或检查常驻服务配置。'},503); }
}
export {handle as POST,handle as DELETE,handle as GET};
