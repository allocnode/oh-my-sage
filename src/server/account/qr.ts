/**
 * Server-side, single-user Xiaomi Home QR enrollment. Only the QR URL is
 * displayable. No account, grant, or long-poll response is an MCP argument.
 * Reference: https://github.com/handsomejustin/mijia-control (MIT).
 */
import {get} from 'node:https';
import {randomBytes} from 'node:crypto';
import {dirname, isAbsolute} from 'node:path';
import {lstat, mkdir, open, rename, unlink} from 'node:fs/promises';

type RecordValue = Record<string, unknown>;
export type Read = (url: URL, signal: AbortSignal, timeout: number) => Promise<RecordValue>;
type Grant = {account: string; pass_token: string};
type Challenge = {display: string; poll: URL; timeout: number};
export type Stage = 'pending' | 'connecting' | 'expired' | 'failed';
export const lifetime = 300_000;
const upstream = 'https://account.xiaomi.com';
const invalid = () => new Error('小米账号授权服务未返回有效结果');

function trusted(value: unknown): URL {
    if (typeof value !== 'string' || value.length > 4096) throw invalid();
    const u = new URL(value);
    if (u.protocol !== 'https:' || u.port || u.username || u.password || u.hash ||
        !(u.hostname === 'account.xiaomi.com' || u.hostname.endsWith('.account.xiaomi.com'))) throw invalid();
    return u;
}

// Do not let a caching layer, redirect handler, or error log retain a poll URL.
export const readXiaomi: Read = (url, signal, timeout) => new Promise((resolve, reject) => {
    const timeoutSignal = AbortSignal.timeout(timeout);
    const request = get(trusted(url.href), {
        signal: AbortSignal.any([signal, timeoutSignal]),
        headers: {'User-Agent': 'Mozilla/5.0 OhMySage/0.3', 'Accept-Encoding': 'identity'},
    }, response => {
        if (response.statusCode !== 200) {
            response.resume();
            reject(invalid());
            return;
        }
        let bytes = 0;
        const chunks: Buffer[] = [];
        response.on('data', (chunk: Buffer) => {
            bytes += chunk.length;
            if (bytes > 128 * 1024) {
                response.destroy();
                reject(invalid());
            } else chunks.push(chunk);
        });
        response.on('error', () => reject(invalid()));
        response.on('end', () => {
            try {
                const text = Buffer.concat(chunks).toString('utf8').replace(/^&&&START&&&/, '');
                const value = JSON.parse(text);
                if (value && typeof value === 'object' && !Array.isArray(value)) resolve(value);
                else reject(invalid());
            } catch { reject(invalid()); }
        });
    });
    request.on('error', () => reject(invalid()));
});

export async function challenge(signal: AbortSignal, read: Read = readXiaomi): Promise<Challenge> {
    const start = new URL('/pass/serviceLogin?_json=true&sid=mijia&_locale=zh_CN', upstream);
    const location = await read(start, signal, 10000);
    if (location.code === 0 || typeof location.qs !== 'string' || typeof location._sign !== 'string') throw invalid();
    const url = new URL('/longPolling/loginUrl', upstream);
    for (const key of ['qs', '_sign', 'callback', 'sid', 'serviceParam', 'userId', 'type']) {
        const val = location[key];
        if (typeof val === 'string' || typeof val === 'number') url.searchParams.set(key,String(val));
    }
    url.searchParams.set('sid','mijia');
    for (const [key,val] of Object.entries({theme:'',bizDeviceType:'',_hasLogo:'false',_qrsize:'240',_dc:String(Date.now())})) {
        url.searchParams.set(key,val);
    }
    const data = await read(url,signal,10000);
    const display = trusted(data.loginUrl);
    const poll = trusted(data.lp);
    if (data.code !== 0 || display.href === poll.href || display.pathname !== '/longPolling/login' || !display.searchParams.has('ticket')) throw invalid();
    const ttl = Number(data.timeout);
    const timeout = Number.isFinite(ttl) && ttl > 0 ? Math.min(lifetime, ttl * 1000) : 120_000;
    return {display:display.href, poll, timeout};
}

export async function waitForConsent(target: Challenge, signal: AbortSignal, read: Read = readXiaomi): Promise<Grant> {
    const result = await read(target.poll,signal,target.timeout);
    signal.throwIfAborted();
    const account = String(result.userId ?? '');
    const grant = result.passToken;
    if (result.code !== 0 || !/^\d{1,24}$/.test(account) || typeof grant !== 'string' ||
        !/^[!-~]{1,4096}$/.test(grant) || /[;,"\\]/.test(grant)) throw invalid();
    return {account,pass_token:grant};
}

export async function stageGrant(file: string, data: Grant, signal: AbortSignal): Promise<void> {
    if (!isAbsolute(file)) throw invalid();
    const dir = dirname(file);
    await mkdir(dir, {mode:0o700,recursive:true});
    const st = await lstat(dir);
    if (!st.isDirectory() || (process.platform !== 'win32' && ((st.mode & 0o077) || st.uid !== process.getuid?.()))) {
        throw new Error('请配置仅服务账户可读写的授权目录');
    }
    const tmp = file + '.' + randomBytes(12).toString('hex');
    const handle = await open(tmp,'wx',0o600);
    try {
        try {
            await handle.writeFile(JSON.stringify(data));
            await handle.sync();
        } finally { await handle.close(); }
        signal.throwIfAborted();
        // Only the Rust connector promotes this candidate after checking the pinned hub.
        await rename(tmp,file + '.pending');
    } finally {
        await unlink(tmp).catch(() => undefined);
    }
}

interface Attempt {
    owner: string;
    controller: AbortController;
    stage: Stage;
    display?: string;
    expires: number;
}

export class Enrollment {
    private current?: Attempt;
    private last = -Infinity;
    constructor(private readonly read: Read = readXiaomi, private readonly save = stageGrant,
        private readonly clock: () => number = Date.now) {}

    private expire() {
        const item = this.current;
        if (item && (item.stage === 'pending' || item.stage === 'connecting') && this.clock() >= item.expires) {
            item.controller.abort();
            item.stage = item.stage === 'connecting' ? 'failed' : 'expired';
            item.display = undefined;
        }
    }

    cancel(owner: string) {
        const item = this.current;
        if (item?.owner === owner && item.stage === 'pending') {
            item.controller.abort();
            this.current = undefined;
        }
    }

    view(owner: string) {
        this.expire();
        const item = this.current;
        if (!item || item.owner !== owner) return {status:'idle' as const};
        return {status:item.stage,...(item.stage === 'pending' && item.display ? {qr:item.display} : {})};
    }

    async begin(owner: string,file: string) {
        this.expire();
        if (this.current?.stage === 'pending' || this.current?.stage === 'connecting' || this.clock()-this.last < 5000) throw invalid();
        this.last = this.clock();
        const controller = new AbortController();
        const item: Attempt = {owner, controller, stage:'pending', expires:this.clock()+lifetime};
        this.current = item;
        const signal = controller.signal;
        try {
            const login = await challenge(signal,this.read);
            signal.throwIfAborted();
            item.display = login.display;
            item.expires = this.clock()+login.timeout;
            void waitForConsent(login,signal,this.read).then(async data => {
                this.expire();
                if (this.current !== item || signal.aborted) return;
                item.display = undefined;
                await this.save(file,data,signal);
                item.stage = 'connecting';
                item.expires = this.clock()+60_000;
            }).catch(() => {
                item.stage = this.clock() >= item.expires ? 'expired' : 'failed';
                item.display = undefined;
            });
            return this.view(owner);
        } catch {
            if (this.current === item) this.current = undefined;
            controller.abort();
            throw invalid();
        }
    }
}
