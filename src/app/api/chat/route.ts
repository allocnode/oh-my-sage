import {requestLocale} from '@/server/locale';
import {localizeResponse, apiText} from '@/i18n/api';
/**
 * Chat API
 * 使用已建立的 WebSocket 连接进行对话
 */

import {NextRequest} from 'next/server';
import {getGateway, gatewayStatus} from '@/server/gateway/shared';
import {Agent} from '@/server/agent/agent';
import {getModelConfigFromEnv} from '@/server/ai/model';
import {getSessionStore, InvalidSessionIdError, isValidSessionId} from '@/server/session/store';
import {GATEWAY_NOT_CONNECTED} from '@/server/apiErrors';

export const runtime = 'nodejs';
export const dynamic = 'force-dynamic';

function jsonResponse(body: unknown, status: number): Response {
    return new Response(JSON.stringify(localizeResponse(body, requestLocale())), {status, headers: {'Content-Type': 'application/json', 'Vary': 'Accept-Language', 'Content-Language': requestLocale()}});
}

/**
 * POST /api/chat
 */
export async function POST(request: NextRequest) {
    try {
        const body = await request.json().catch(() => null);
        if (!body || typeof body !== 'object' || Array.isArray(body)) {
            return jsonResponse({error: '请求体必须是 JSON 对象'}, 400);
        }
        const {message, sessionId} = body;
        const locale = requestLocale();

        if (typeof message !== 'string' || !message.trim()) {
            return jsonResponse({error: '缺少消息内容'}, 400);
        }
        if (sessionId != null && !isValidSessionId(sessionId)) {
            return jsonResponse({error: '无效的 Session ID'}, 400);
        }

        // 检查网关连接
        const gateway = await getGateway();
        if (!gateway) {
            return jsonResponse({error: '请先登录连接网关', code: GATEWAY_NOT_CONNECTED}, 400);
        }

        const store = getSessionStore();
        let boundSessionId: string;
        if (sessionId) {
            // 不存在的 Session 不再隐式创建（否则会留下索引里没有的孤立文件）
            if (!await store.getSessionMeta(sessionId)) {
                return jsonResponse({error: 'Session 不存在'}, 404);
            }
            boundSessionId = sessionId;
        } else {
            // 如果没有 sessionId，创建一个新的
            boundSessionId = (await store.createSession(apiText('新对话',locale))).id;
        }

        // 使用已建立的连接
        const config = getModelConfigFromEnv();
        const agent = new Agent(gateway, config, locale);
        // 历史由 agent.run 开始时读取一次
        agent.setSession(boundSessionId);

        // 客户端断开（request.signal）或流被取消（cancel）时中止模型请求；
        // agent.run 的 finally 负责保存已产生的文本和工具调用
        const abortController = new AbortController();
        const abort = (): void => abortController.abort();
        if (request.signal.aborted) abort();
        else request.signal.addEventListener('abort', abort, {once: true});

        const encoder = new TextEncoder();
        let closed = false;
        const stream = new ReadableStream({
            async start(controller) {
                const send = (text: string): void => {
                    if (closed) return;
                    try {
                        controller.enqueue(encoder.encode(text));
                    } catch {
                        closed = true;
                    }
                };
                try {
                    for await (const output of agent.run(message, {abortSignal: abortController.signal})) {
                        send(`data: ${JSON.stringify(output)}\n\n`);
                    }
                    send('data: [DONE]\n\n');
                } catch (error) {
                    send(`data: ${JSON.stringify({type: 'error', error: String(error)})}\n\n`);
                } finally {
                    request.signal.removeEventListener('abort', abort);
                    if (!closed) {
                        closed = true;
                        try {
                            controller.close();
                        } catch {
                            // 流已被取消
                        }
                    }
                }
            },
            cancel() {
                // 不在这里结束生成器：start 中的循环会在中止后自然跑完，由 finally 落库
                closed = true;
                abort();
            },
        });

        return new Response(stream, {
            headers: {
                'Content-Type': 'text/event-stream',
                'Cache-Control': 'no-cache',
                'Connection': 'keep-alive',
                // Session ID 也放在响应头里，前端新建对话时不必再猜是哪一个
                'X-Session-Id': boundSessionId,
            },
        });

    } catch (error) {
        if (error instanceof InvalidSessionIdError) {
            return jsonResponse({error: error.message}, 400);
        }
        console.error('Chat API error:', error);
        return jsonResponse({error: String(error)}, 500);
    }
}

/**
 * GET /api/chat
 * 状态查询：页面加载时据此判断是否需要输入登录码
 */
export async function GET() {
    try {
        return jsonResponse({status: 'ok', ...await gatewayStatus()}, 200);
    } catch {
        return jsonResponse({connected: false, error: '无法连接共享服务，请检查配置和服务状态'}, 502);
    }
}
