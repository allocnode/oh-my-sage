import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { Agent, selectContextMessages, type AgentOutput } from '../../src/server/agent/agent';
import { getModelConfigFromEnv } from '../../src/server/ai/model';
import { SessionStore, type SessionMessage } from '../../src/server/session/store';
import type { GatewayClient } from '../../src/core/gateway/client';

const MODEL = { baseURL: 'http://127.0.0.1:1/v1', apiKey: 'x', model: 'x' };

function withDir<T>(run: (dir: string) => Promise<T>): Promise<T> {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-agent-'));
    return run(dir).finally(() => fs.rmSync(dir, { recursive: true, force: true }));
}

function agentFor(store: SessionStore, sessionId: string, summaries: string[], seen: string[]): Agent {
    const agent = new Agent({} as GatewayClient, MODEL);
    (agent as any).sessionStore = store;
    // 替换摘要调用，不访问真实 LLM
    (agent as any).summarize = async (text: string) => {
        seen.push(text);
        return summaries.shift() ?? '';
    };
    agent.setSession(sessionId);
    return agent;
}

async function appendTurns(store: SessionStore, sessionId: string, from: number, to: number): Promise<void> {
    for (let i = from; i <= to; i++) {
        await store.appendMessage(sessionId, { role: 'user', content: `问题${i}`, timestamp: '' });
        await store.appendMessage(sessionId, { role: 'assistant', content: `回答${i}`, timestamp: '' });
    }
}

test('压缩后上下文 = 摘要 + 截止点之后的消息，当前用户问题与最近几轮保留', () => withDir(async (dir) => {
    const store = new SessionStore(dir);
    const session = await store.createSession();
    await appendTurns(store, session.id, 1, 6);
    // 当前正在处理的问题已先落库，再触发压缩
    await store.appendMessage(session.id, { role: 'user', content: '当前问题', timestamp: '' });

    const seen: string[] = [];
    const agent = agentFor(store, session.id, ['摘要一', '摘要二'], seen);
    await (agent as any).compressHistory();

    const history = agent.getHistory() as Array<{ role: string; content: string }>;
    assert.match(history[0].content, /摘要一/);
    assert.equal(history.at(-1)!.content, '当前问题');
    const users = history.filter((m) => m.role === 'user').map((m) => m.content);
    assert.deepEqual(users.slice(1), ['问题4', '问题5', '问题6', '当前问题']);
    assert.doesNotMatch(seen[0], /问题4/);
    assert.match(seen[0], /问题3/);

    // 第二次压缩：上一次摘要放在待压缩文本最前面
    await store.appendMessage(session.id, { role: 'assistant', content: '当前回答', timestamp: '' });
    await appendTurns(store, session.id, 7, 9);
    await (agent as any).compressHistory();
    assert.match(seen[1], /^之前的对话摘要: 摘要一/);
    const after = agent.getHistory() as Array<{ role: string; content: string }>;
    assert.match(after[0].content, /摘要二/);
    assert.equal(after.filter((m) => /摘要/.test(m.content)).length, 1, '只注入最新一条摘要');
}));

test('selectContextMessages 兼容不带 keepFromSeq 的旧摘要', () => {
    const message = (seq: number, role: SessionMessage['role'], content: string, extra: Partial<SessionMessage> = {}): SessionMessage => ({ seq, role, content, timestamp: '', ...extra });
    const legacy = selectContextMessages([message(0, 'user', 'a'), message(1, 'compressed', 'S'), message(2, 'user', 'b')]);
    assert.equal(legacy.summary, 'S');
    assert.deepEqual(legacy.messages.map((m) => m.content), ['b']);
    const current = selectContextMessages([message(0, 'user', 'a'), message(1, 'user', 'b'), message(2, 'compressed', 'S', { keepFromSeq: 1 }), message(3, 'assistant', 'c')]);
    assert.deepEqual(current.messages.map((m) => m.content), ['b', 'c']);
    assert.deepEqual(selectContextMessages([message(0, 'user', 'a')]), { messages: [message(0, 'user', 'a')] });
});

test('LLM_TEMPERATURE 解析：0 有效，非数字回退 0.7', () => {
    const saved = process.env.LLM_TEMPERATURE;
    try {
        process.env.LLM_TEMPERATURE = '0';
        assert.equal(getModelConfigFromEnv().temperature, 0);
        process.env.LLM_TEMPERATURE = 'abc';
        assert.equal(getModelConfigFromEnv().temperature, 0.7);
        delete process.env.LLM_TEMPERATURE;
        assert.equal(getModelConfigFromEnv().temperature, 0.7);
    } finally {
        if (saved === undefined) delete process.env.LLM_TEMPERATURE;
        else process.env.LLM_TEMPERATURE = saved;
    }
});

/** 本地 mock LLM：第 1 步输出文字并调用工具，第 2 步输出结论；记录请求里的 temperature */
function startMock(temperatures: unknown[]): Promise<{ port: number; close: () => void }> {
    let step = 0;
    const server = http.createServer((req, res) => {
        let body = '';
        req.on('data', (chunk) => (body += chunk));
        req.on('end', () => {
            temperatures.push(JSON.parse(body).temperature);
            res.writeHead(200, { 'Content-Type': 'text/event-stream' });
            const send = (delta: unknown, finish: string | null = null) => res.write(`data: ${JSON.stringify({ choices: [{ index: 0, delta, finish_reason: finish }] })}\n\n`);
            if (step++ === 0) {
                send({ content: '先查一下' });
                send({ tool_calls: [{ index: 0, id: 'call_1', type: 'function', function: { name: 'get_graphs', arguments: '{}' } }] });
                send({}, 'tool_calls');
            } else {
                send({ content: '完成' }, 'stop');
            }
            res.write('data: [DONE]\n\n');
            res.end();
        });
    });
    return new Promise((resolve) => server.listen(0, '127.0.0.1', () => resolve({ port: (server.address() as any).port, close: () => server.close() })));
}

test('多步文本以空行分隔，不再重复保存为 thinking；工具事件带 toolCallId；temperature=0 生效', () => withDir(async (dir) => {
    const temperatures: unknown[] = [];
    const mock = await startMock(temperatures);
    try {
        const gateway = { async callApi(): Promise<unknown> { return []; } } as unknown as GatewayClient;
        const store = new SessionStore(dir);
        const session = await store.createSession();
        const agent = new Agent(gateway, { baseURL: `http://127.0.0.1:${mock.port}/v1`, apiKey: 'k', model: 'm', temperature: 0 });
        (agent as any).sessionStore = store;
        agent.setSession(session.id);

        const outputs: AgentOutput[] = [];
        for await (const output of agent.run('看看规则')) outputs.push(output);

        const streamed = outputs.filter((o): o is Extract<AgentOutput, { type: 'thinking' }> => o.type === 'thinking').map((o) => o.content).join('');
        assert.equal(streamed, '先查一下\n\n完成');
        assert.deepEqual(outputs.find((o) => o.type === 'complete'), { type: 'complete', message: '先查一下\n\n完成', userSeq: 0 });
        const start = outputs.find((o) => o.type === 'tool_start') as Extract<AgentOutput, { type: 'tool_start' }>;
        const result = outputs.find((o) => o.type === 'tool_result') as Extract<AgentOutput, { type: 'tool_result' }>;
        assert.equal(start.toolCallId, 'call_1');
        assert.equal(result.toolCallId, 'call_1');

        const saved = (await store.getMessages(session.id)).find((m) => m.role === 'assistant')!;
        assert.equal(saved.content, '先查一下\n\n完成');
        assert.equal(saved.thinking, undefined);
        assert.deepEqual(temperatures, [0, 0]);
    } finally {
        mock.close();
    }
}));
