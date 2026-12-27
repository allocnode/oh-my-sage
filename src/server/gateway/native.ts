/**
 * 可选的 Rust 常驻服务。浏览器不持有 MCP 令牌，MCP 会话和中枢登录各自独立。
 */
import {Client} from '@modelcontextprotocol/sdk/client/index.js';
import {StreamableHTTPClientTransport, StreamableHTTPError} from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import {CallToolResultSchema} from '@modelcontextprotocol/sdk/types.js';
import {AjvJsonSchemaValidator} from '@modelcontextprotocol/sdk/validation/ajv';
import type {JsonSchemaType} from '@modelcontextprotocol/sdk/validation/types.js';
import {z} from 'zod';
import {READ_ONLY_GATEWAY_METHODS} from '@/core/tools/misc';
import contractData from '../../../tests/fixtures/mcp/catalog.json';

const {tools} = contractData;

// SDK 只在请求过 tools/list 后才会按返回的 schema 校验。使用本地已审核的合约，首次调用时才编译。
const validator = new AjvJsonSchemaValidator();
const BAD_CONFIG = '共享服务需要有效的 OH_MY_SAGE_URL、OH_MY_SAGE_TOKEN 和独立的 WEB_AUTH_TOKEN';
const UNAVAILABLE = '无法连接共享服务，请检查配置和服务状态';
const UNKNOWN = '共享服务未确认操作结果，请先回读核对，不要重复提交';
const revision = z.string().regex(/^[0-9a-f]{16}$/);

export class NativeGateway {
    private session?: Promise<Client>;

    readonly #token: string;
    readonly #endpoint: URL;

    constructor(endpoint: URL, token: string) {
        this.#endpoint = endpoint;
        this.#token = token;
    }

    matches(endpoint: URL, token: string): boolean {
        return this.#endpoint.href === endpoint.href && this.#token === token;
    }

    private async connect(): Promise<Client> {
        const transport = new StreamableHTTPClientTransport(this.#endpoint, {
            // SDK 还会单独发起 SSE GET。所有请求都禁止重定向，避免跨端点转交凭据。
            fetch: (url, options) => fetch(url, {...options, redirect: 'error', cache: 'no-store'}),
            requestInit: {
                headers: {Authorization: `Bearer ${this.#token}`},
            },
        });
        const client = new Client({name: 'oh-my-sage-web', version: '1.0.0'});
        try {
            await client.connect(transport, {timeout: 15_000});
            return client;
        } catch {
            await client.close().catch(() => undefined);
            throw new Error(UNAVAILABLE);
        }
    }

    // 并发读共用握手。会话过期时只重试本地合约确认的读取，绝不重放写入。
    async call(name: string, args: Record<string, unknown> = {}, retryRead = true): Promise<Record<string, unknown>> {
        const contract = tools.find(item => item.name === name);
        const session = this.session ??= this.connect();
        let client: Client | undefined;
        let result;
        try {
            client = await session;
            result = CallToolResultSchema.parse(await client.callTool({name, arguments: args}, undefined, {timeout: 125_000}));
        } catch (error) {
            if (session === this.session) {
                this.session = undefined;
                await client?.close().catch(() => undefined);
            }
            const safeRead = contract?.annotations.readOnlyHint === true &&
                (name !== 'mijia_call_api' || (typeof args.method === 'string' && READ_ONLY_GATEWAY_METHODS.has(args.method)));
            if (retryRead && safeRead && error instanceof StreamableHTTPError && error.code === 404) {
                return this.call(name, args, false);
            }
            throw new Error(client ? UNKNOWN : UNAVAILABLE);
        }
        if (result.isError || !result.structuredContent || result.structuredContent.truncated) {
            if (name === 'mijia_auth') throw new Error('认证失败，请检查共享服务的网关配置或重新获取登录码');
            const detail = result.content.find(item => item.type === 'text')?.text;
            throw new Error(result.isError && typeof detail === 'string'
                ? detail.replaceAll(this.#token, '[已隐藏]').slice(0, 1024) : UNKNOWN);
        }
        if (!contract || !validator.getValidator(contract.outputSchema as unknown as JsonSchemaType)(result.structuredContent).valid) {
            throw new Error(contract?.annotations.readOnlyHint ? '共享服务返回的数据不完整' : UNKNOWN);
        }
        return result.structuredContent;
    }

    async status(verify = false): Promise<{connected: boolean; native: boolean; autoLogin?: string; retryAfterSeconds?: number}> {
        const result = await this.call('mijia_status', {verify});
        const connected = result.connected === true && (!verify || result.responsive === true);
        const autoLogin = typeof result.autoLogin === 'string' ? result.autoLogin : undefined;
        const retry = result.retryAfterSeconds;
        return {native: true, connected, autoLogin,
            ...(autoLogin === 'pending' && !connected && typeof retry === 'number' ? {retryAfterSeconds: retry} : {})};
    }

    async login(passcode: string): Promise<void> {
        if ((await this.status()).connected) return;
        const result = await this.call('mijia_auth', {passcode});
        if (!result.success || !result.connected) throw new Error('认证失败，请重新获取登录码');
    }

    // 面板需要 roomId、icon 以及规则元数据，使用只读原始接口，仅返回页面需要的字段。
    private async readList(method: 'getDevList' | 'getGraphList'): Promise<unknown> {
        const data = await this.call('mijia_call_api', {method, params: {}, timeout: 10_000});
        return data.result;
    }

    async devices() {
        const device = z.object({
            name: z.string().optional(), model: z.string().optional(), modelName: z.string().optional(),
            online: z.union([z.boolean(), z.literal(0), z.literal(1)]).transform(Boolean).optional(),
            roomId: z.string().optional(), roomName: z.string().optional(),
            icon: z.string().optional(),
        });
        return z.object({devList: z.record(device)}).parse(await this.readList('getDevList')).devList;
    }

    async graphs() {
        const graph = z.object({
            id: z.string(), enable: z.boolean().optional(),
            userData: z.object({name: z.string().optional(), lastUpdateTime: z.number().optional()}).optional(),
        });
        return z.array(graph).parse(await this.readList('getGraphList')).map(item => ({
            id: item.id, name: item.userData?.name || item.id, enable: item.enable ?? false,
            updateTime: item.userData?.lastUpdateTime,
        }));
    }

    async editGraph(id: string, lastUpdateTime?: number, enable?: boolean) {
        const base = await this.call('mijia_get_graph', {id, detail: 'full'});
        const saved = z.object({
            hash: revision, layoutHash: revision,
            graph: z.object({id: z.literal(id), cfg: z.object({
                userData: z.object({lastUpdateTime: z.number().optional()}).optional(),
            })}),
        }).safeParse(base);
        if (!saved.success || (lastUpdateTime !== undefined && lastUpdateTime !== saved.data.graph.cfg.userData?.lastUpdateTime)) {
            return {success: false, error: '规则已变化或无法确认版本，请刷新列表再操作'};
        }
        const args = {id, baseHash: saved.data.hash, baseLayoutHash: saved.data.layoutHash};
        const result = enable === undefined
            ? await this.call('mijia_delete_graph', args)
            : await this.call('mijia_toggle_graph', {...args, enable});
        if (result.success !== true || (result.id !== undefined && result.id !== id) || result.enable !== enable) {
            throw new Error(UNKNOWN);
        }
        return {success: true};
    }
}

let shared: NativeGateway | undefined;

/** 只在未配置共享部署时启用旧 Web 连接，配置错误或连接失败禁止回退。 */
export function nativeGateway(): NativeGateway | undefined {
    const url = process.env.OH_MY_SAGE_URL?.trim();
    const token = process.env.OH_MY_SAGE_TOKEN?.trim();
    const webToken = process.env.WEB_AUTH_TOKEN?.trim();
    if (!url && !token) return;
    if (!url || !token || !webToken || token === webToken || !URL.canParse(url)) throw new Error(BAD_CONFIG);
    const endpoint = new URL(url);
    if (!['http:', 'https:'].includes(endpoint.protocol) || endpoint.username || endpoint.password ||
        endpoint.search || endpoint.hash || !endpoint.pathname.endsWith('/mcp')) throw new Error(BAD_CONFIG);
    if (!shared?.matches(endpoint, token)) shared = new NativeGateway(endpoint, token);
    return shared;
}
