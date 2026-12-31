import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { Agent, briefToolArgs, buildContextMessages, DEFAULT_CONTEXT_TOKENS, formatHistoryForSummary, getContextTokenBudget, type AgentOutput } from '../../src/server/agent/agent';
import { SessionStore, type SessionMessage } from '../../src/server/session/store';
import type { GatewayClient } from '../../src/core/gateway/client';

/**
 * 中止 / 出错时的落库一致性：本轮已执行的工具调用和已输出的文本只保存一次
 */

type Step = (res: http.ServerResponse) => void;

/** 本地 mock LLM：按请求顺序执行 steps，超出部分重复最后一步 */
function startMock(steps: Step[]): Promise<{ port: number; close: () => void }> {
    let index = 0;
    const server = http.createServer((req, res) => {
        // 不复用连接：前一个测试的 mock 关闭后端口可能被复用，残留的 keep-alive 连接会让请求失败并重试
        res.setHeader('Connection', 'close');
        req.resume();
        req.on('end', () => steps[Math.min(index++, steps.length - 1)](res));
    });
    return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve({
        port: (server.address() as any).port,
        close: () => {
            server.closeAllConnections();
            server.close();
        },
    })));
}

const sse = (res: http.ServerResponse, delta: unknown, finish: string | null = null): void => {
    res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`);
};

const toolCallStep: Step = (res) => {
    res.writeHead(200, { 'Content-Type': 'text/event-stream' });
    sse(res, { content: '先查规则' });
    sse(res, { tool_calls: [{ index: 0, id: 'call_1', type: 'function', function: { name: 'get_graphs', arguments: '{}' } }] });
    sse(res, {}, 'tool_calls');
    res.write('data: [DONE]\n\n');
    res.end();
};

async function setup(dir: string, port: number): Promise<{ agent: Agent; store: SessionStore; sessionId: string }> {
    const gateway = { async callApi(): Promise<unknown> { return [{ id: 'g1', name: '晚安' }]; } } as unknown as GatewayClient;
    const store = new SessionStore(dir);
    const session = await store.createSession();
    const agent = new Agent(gateway, { baseURL: `http://127.0.0.1:${port}/v1`, apiKey: 'k', model: 'm', temperature: 0 });
    (agent as any).sessionStore = store;
    agent.setSession(session.id);
    return { agent, store, sessionId: session.id };
}

async function withDir(run: (dir: string) => Promise<void>): Promise<void> {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-abort-'));
    try {
        await run(dir);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
}

test('第二步模型报错：已执行的工具调用和文本保存一次，并输出 error', () => withDir(async (dir) => {
    const mock = await startMock([
        toolCallStep,
        (res) => {
            res.writeHead(400, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ error: { message: 'bad request', type: 'invalid_request_error' } }));
        },
    ]);
    try {
        const { agent, store, sessionId } = await setup(dir, mock.port);
        const outputs: AgentOutput[] = [];
        for await (const output of agent.run('看看规则')) outputs.push(output);

        assert.ok(outputs.some((o) => o.type === 'error'), JSON.stringify(outputs));
        const assistants = (await store.getMessages(sessionId)).filter((m) => m.role === 'assistant');
        assert.equal(assistants.length, 1);
        assert.equal(assistants[0].content, '先查规则');
        assert.deepEqual(assistants[0].toolCalls?.map((tc) => [tc.toolCallId, tc.tool, tc.success]), [['call_1', 'get_graphs', true]]);
    } finally {
        mock.close();
    }
}));

test('abortSignal 中止：已输出的文本保存一次，不再输出 error', () => withDir(async (dir) => {
    const mock = await startMock([
        (res) => {
            res.writeHead(200, { 'Content-Type': 'text/event-stream' });
            sse(res, { content: '部分回复' });
            // 不结束响应，模拟模型仍在输出
        },
    ]);
    try {
        const { agent, store, sessionId } = await setup(dir, mock.port);
        const controller = new AbortController();
        const outputs: AgentOutput[] = [];
        for await (const output of agent.run('看看规则', { abortSignal: controller.signal })) {
            outputs.push(output);
            if (output.type === 'thinking') controller.abort();
        }

        assert.equal(outputs.some((o) => o.type === 'error'), false, JSON.stringify(outputs));
        const messages = await store.getMessages(sessionId);
        assert.deepEqual(messages.map((m) => [m.role, m.content]), [['user', '看看规则'], ['assistant', '部分回复']]);
    } finally {
        mock.close();
    }
}));

test('调用方提前停止迭代：finally 中保存本轮，且只保存一次', () => withDir(async (dir) => {
    const mock = await startMock([
        (res) => {
            res.writeHead(200, { 'Content-Type': 'text/event-stream' });
            sse(res, { content: '说到一半' });
        },
    ]);
    try {
        const { agent, store, sessionId } = await setup(dir, mock.port);
        for await (const output of agent.run('你好')) {
            if (output.type === 'thinking') break;
        }
        const assistants = (await store.getMessages(sessionId)).filter((m) => m.role === 'assistant');
        assert.deepEqual(assistants.map((m) => m.content), ['说到一半']);
    } finally {
        mock.close();
    }
}));

test('工具调用已发出但没有结果时记为结果未知，保证重放时每个调用都有结果', () => withDir(async (dir) => {
    const mock = await startMock([toolCallStep]);
    try {
        const { agent, store, sessionId } = await setup(dir, mock.port);
        for await (const output of agent.run('看看规则')) {
            // tool_start 之后、tool_result 之前停止
            if (output.type === 'tool_start') break;
        }
        const assistant = (await store.getMessages(sessionId)).find((m) => m.role === 'assistant');
        assert.equal(assistant?.toolCalls?.length, 1, JSON.stringify(await store.getMessages(sessionId)));
        assert.equal(assistant?.toolCalls?.[0].success, false);
        assert.match(String((assistant?.toolCalls?.[0].result as any)?.error), /结果未知/);
    } finally {
        mock.close();
    }
}));

// ==================== 上下文预算 ====================

const msg = (seq: number, role: SessionMessage['role'], content: string, extra: Partial<SessionMessage> = {}): SessionMessage => ({ seq, role, content, timestamp: '', ...extra });

test('重放历史：最近几轮工具结果原样保留，更早的大结果换成占位，小结果保留', () => {
    const big = { success: true, data: 'x'.repeat(5000) };
    const small = { success: true, data: { id: 'g1' } };
    const tool = (id: string, result: unknown) => ({ toolCallId: id, tool: 'get_graph', args: { id: 'g1' }, result, success: true });
    const history: SessionMessage[] = [
        msg(0, 'user', 'q1'),
        msg(1, 'assistant', 'a1', { toolCalls: [tool('c1', big), tool('c2', small)] }),
        msg(2, 'user', 'q2'),
        msg(3, 'assistant', 'a2', { toolCalls: [tool('c3', big)] }),
        msg(4, 'user', 'q3'),
        msg(5, 'assistant', 'a3', { toolCalls: [tool('c4', big)] }),
    ];
    const results = (messages: ReturnType<typeof buildContextMessages>) => messages
        .filter((m) => m.role === 'tool')
        .flatMap((m) => (m.content as Array<{ toolCallId: string; result: any }>).map((part): [string, any] => [part.toolCallId, part.result]));

    const full = new Map(results(buildContextMessages(undefined, history, 3)));
    assert.deepEqual(full.get('c1'), big, '只有 3 轮时全部保留');

    const trimmed = new Map(results(buildContextMessages(undefined, history, 2)));
    assert.equal(trimmed.get('c1').omitted, true);
    assert.equal(trimmed.get('c1').success, true);
    assert.match(trimmed.get('c1').note, /get_graph.*约 \d+ 字符/);
    assert.deepEqual(trimmed.get('c2'), small, '小结果保留');
    assert.deepEqual(trimmed.get('c3'), big);
    assert.deepEqual(trimmed.get('c4'), big);

    // 工具调用 ID 在 assistant 与 tool 消息之间一致；缺 ID 时用 seq 生成稳定 ID
    const noId = buildContextMessages('摘要', [msg(0, 'user', 'q'), msg(1, 'assistant', '', { toolCalls: [{ tool: 't', args: undefined, result: 1, success: true }] })]);
    assert.match(String(noId[0].content), /摘要/);
    const call = (noId[2].content as any[])[0];
    const result = (noId[3].content as any[])[0];
    assert.equal(call.toolCallId, result.toolCallId);
    assert.deepEqual(call.args, {});
});

test('摘要输入包含工具名和简短参数，保留 ID', () => {
    const text = formatHistoryForSummary('旧摘要', [
        msg(0, 'user', '把客厅灯规则延时改成 10 分钟'),
        msg(1, 'assistant', '', {
            toolCalls: [
                { tool: 'get_graph', args: { id: 'g123', format: 'text' }, result: { success: true }, success: true },
                { tool: 'patch_graph', args: { id: 'g123', baseHash: 'h1', replace: 'd1 delay 10min -> off'.repeat(10), removeIds: ['n1', 'n2'], merge: [{ id: 'n3' }] }, result: { success: false, error: '规则已被修改' }, success: false },
                { tool: 'create_graph', args: { name: '人来灯亮', nodes: [{}, {}] }, result: { success: true, data: { id: 'g999' } }, success: true },
            ],
        }),
        msg(2, 'assistant', '改好了'),
    ]);
    assert.match(text, /^之前的对话摘要: 旧摘要/);
    assert.match(text, /助手调用 get_graph\(id=g123, format=text\)/);
    assert.match(text, /patch_graph\(id=g123, baseHash=h1, replace=.{80}…, removeIds=\[n1,n2\], merge=\[1 项\]\) → 失败: 规则已被修改/);
    assert.match(text, /create_graph\(name=人来灯亮, nodes=\[2 项\]\) → id=g999/);
    assert.match(text, /助手: 改好了/);
    assert.equal(briefToolArgs(undefined), '');
});

test('LLM_CONTEXT_TOKENS 解析：缺省或非法时用默认值', () => {
    const saved = process.env.LLM_CONTEXT_TOKENS;
    try {
        delete process.env.LLM_CONTEXT_TOKENS;
        assert.equal(getContextTokenBudget(), DEFAULT_CONTEXT_TOKENS);
        process.env.LLM_CONTEXT_TOKENS = '32000';
        assert.equal(getContextTokenBudget(), 32000);
        for (const bad of ['abc', '0', '-5', '']) {
            process.env.LLM_CONTEXT_TOKENS = bad;
            assert.equal(getContextTokenBudget(), DEFAULT_CONTEXT_TOKENS, bad);
        }
    } finally {
        if (saved === undefined) delete process.env.LLM_CONTEXT_TOKENS;
        else process.env.LLM_CONTEXT_TOKENS = saved;
    }
});

for (const parallel of [false, true]) {
    test('a question stops the turn before ' + (parallel ? 'sibling tools' : 'the next step'), () => withDir(async dir => {
        let requests = 0;
        let reads = 0;
        const ask = {question: 'Continue?', options: ['Yes', 'No'], needConfirm: true};
        const mock = await startMock([res => {
            requests++;
            res.writeHead(200, {'Content-Type': 'text/event-stream'});
            if (parallel) sse(res, {tool_calls: [{index: 0, id: 'read', type: 'function',
                function: {name: 'get_graphs', arguments: '{}'}}]});
            sse(res, {tool_calls: [{index: parallel ? 1 : 0, id: 'question', type: 'function',
                function: {name: 'ask_user', arguments: JSON.stringify(ask)}}]});
            sse(res, {}, 'tool_calls');
            res.end('data: [DONE]\n\n');
        }, res => {
            requests++;
            res.writeHead(200, {'Content-Type': 'text/event-stream'});
            sse(res, {content: 'unexpected'}, 'stop');
            res.end('data: [DONE]\n\n');
        }]);
        try {
            const {agent, store, sessionId} = await setup(dir, mock.port);
            const tools = (agent as any).runtime.tools;
            tools.get_graphs.execute = async () => { reads++; return {success: true}; };
            const out: AgentOutput[] = [];
            for await (const event of agent.run('test')) out.push(event);
            assert.equal(out.at(-1)?.type, 'waiting_input', JSON.stringify(out));
            assert.equal(requests, 1);
            assert.equal(reads, 0);
            assert.deepEqual((await store.getMessages(sessionId)).at(-1)?.toolCalls?.map(call => call.tool), ['ask_user']);
        } finally { mock.close(); }
    }));
}
