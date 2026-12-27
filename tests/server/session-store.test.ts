import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { InvalidSessionIdError, isValidSessionId, parseSessionMetaUpdate, SessionStore } from '../../src/server/session/store';
import { POST } from '../../src/app/api/sessions/route';
import { NextRequest } from 'next/server';

test('rejects invalid titles before creating a session', async () => {
    for (const body of ['{', 'null', '[]', ...[null, 5, ' ', 'x'.repeat(101)].map(title => JSON.stringify({title}))]) {
        const reply = await POST(new NextRequest('https://web.invalid/api/sessions', {method: 'POST', body}));
        assert.equal(reply.status, 400);
    }
});

test('Session ID 只接受 generateId 生成的格式，拒绝路径穿越', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const meta = await store.createSession();
        assert.equal(isValidSessionId(meta.id), true, meta.id);
        assert.deepEqual(await store.getMessages(meta.id), []);
        for (const bad of ['../index', '..\\index', 'session_1_ABC', 'session_x_abc', 'session_1_abc/../../x', '']) {
            assert.equal(isValidSessionId(bad), false, bad);
            await assert.rejects(store.getMessages(bad), InvalidSessionIdError);
        }
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('删除与追加共用队列，迟到的回复和截断不会重新生成会话', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const {id} = await store.createSession();
        const m = {role: 'assistant' as const, content: 'done', timestamp: new Date().toISOString()};
        await Promise.all([store.appendMessage(id, m), store.deleteSession(id)]);
        await assert.rejects(store.appendMessage(id, m), /no longer exists/);
        await assert.rejects(store.truncateSession(id, 0), /no longer exists/);
        await assert.rejects(store.insertCompressedSummary(id, 'late'), /no longer exists/);
        assert.equal(fs.readdirSync(dir).some(file => file.includes(id)), false);
        assert.equal(await store.getSessionMeta(id), null);
    } finally {
        fs.rmSync(dir, {recursive: true, force: true});
    }
});

test('追加期间重命名，其他会话的新建和删除不丢失索引', async t => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    t.after(() => fs.rmSync(dir, {recursive: true, force: true}));
    const store = new SessionStore(dir);
    const [first, second, gone] = await Promise.all([store.createSession(), store.createSession('已命名'), store.createSession()]);
    const message = {role: 'user' as const, content: '新消息', timestamp: new Date().toISOString()};
    const [created] = await Promise.all([
        store.createSession('新建'),
        store.appendMessage(first.id, message),
        store.updateSessionMeta(first.id, {title: '改名'}),
        store.appendMessage(second.id, message),
        store.deleteSession(gone.id),
    ]);
    const list = await store.listSessions();
    assert.deepEqual(new Map(list.map(m => [m.id, [m.title, m.messageCount]])), new Map([
        [first.id, ['改名', 1]], [second.id, ['已命名', 1]], [created.id, ['新建', 0]],
    ]));
});

test('并发追加按顺序串行，seq 为 0、1、2', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const meta = await store.createSession();
        const message = (content: string) => ({ role: 'user' as const, content, timestamp: new Date().toISOString() });
        const appended = await Promise.all([store.appendMessage(meta.id, message('a')), store.appendMessage(meta.id, message('b')), store.appendMessage(meta.id, message('c'))]);
        assert.deepEqual(appended.map((item) => item.seq), [0, 1, 2]);
        assert.deepEqual((await store.getMessages(meta.id)).map((item) => [item.seq, item.content]), [[0, 'a'], [1, 'b'], [2, 'c']]);
        assert.equal((await store.getSessionMeta(meta.id))?.messageCount, 3);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('截断后追加的 seq 接在最后一条之后；坏行不会导致 seq 重复', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const meta = await store.createSession();
        const message = (content: string) => ({ role: 'user' as const, content, timestamp: new Date().toISOString() });
        for (const content of ['a', 'b', 'c']) await store.appendMessage(meta.id, message(content));
        fs.appendFileSync(path.join(dir, `${meta.id}.jsonl`), '{坏行\n');
        const next = await store.appendMessage(meta.id, message('d'));
        assert.equal(next.seq, 3);
        await Promise.all([store.truncateSession(meta.id, 1), store.appendMessage(meta.id, message('e'))]);
        assert.deepEqual((await store.getMessages(meta.id)).map((item) => [item.seq, item.content]), [[0, 'a'], [1, 'b'], [2, 'e']]);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('PATCH 请求体校验：title 去空白且不超过 100 字，isActive 必须是布尔值', () => {
    assert.deepEqual(parseSessionMetaUpdate({ title: '  新标题 ', isActive: false, other: 1 }), { updates: { title: '新标题', isActive: false } });
    assert.deepEqual(parseSessionMetaUpdate({}), { updates: {} });
    for (const bad of [{ title: 1 }, { title: '   ' }, { title: 'x'.repeat(101) }, { isActive: 'yes' }, null, [], 'x']) {
        assert.ok('error' in parseSessionMetaUpdate(bad), JSON.stringify(bad));
    }
    assert.deepEqual(parseSessionMetaUpdate({ title: 'x'.repeat(100) }), { updates: { title: 'x'.repeat(100) } });
});

test('索引损坏时按 jsonl 重建并写回，已有会话不会消失', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const first = await store.createSession();
        const second = await store.createSession();
        const corrupt = {seq: 0, role: 'user', content: {bad: true}, timestamp: new Date().toISOString()};
        await assert.rejects(store.appendMessage(first.id, corrupt as never), /Invalid message content/);
        fs.appendFileSync(path.join(dir, first.id + '.jsonl'), JSON.stringify(corrupt) + '\nnull\n');
        const message = (role: 'user' | 'assistant', content: string, timestamp: string) => ({ role, content, timestamp });
        await store.appendMessage(first.id, message('user', '帮我看看客厅灯', '2026-01-01T00:00:00.000Z'));
        await store.appendMessage(first.id, message('assistant', '好的', '2026-01-01T00:00:01.000Z'));
        await store.appendMessage(second.id, message('user', '第二个会话', '2026-01-02T00:00:00.000Z'));

        fs.writeFileSync(path.join(dir, 'index.json'), '{"sessions": [');
        const sessions = await store.listSessions();
        assert.deepEqual(sessions.map((item) => [item.id, item.title, item.messageCount]), [
            [second.id, '第二个会话', 1],
            [first.id, '看看客厅灯', 2],
        ]);
        assert.equal(sessions[1].updatedAt, '2026-01-01T00:00:01.000Z');
        // 重建结果已写回，且是合法 JSON
        const written = JSON.parse(fs.readFileSync(path.join(dir, 'index.json'), 'utf8'));
        assert.equal(written.sessions.length, 2);
        assert.equal((await store.getSessionMeta(first.id))?.summary, '帮我看看客厅灯');
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('索引缺失时新建会话不会被重复收录；写入不留下临时文件', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-session-'));
    try {
        const store = new SessionStore(dir);
        const existing = await store.createSession();
        fs.rmSync(path.join(dir, 'index.json'));
        const created = await store.createSession();
        const ids = (await store.listSessions()).map((item) => item.id).sort();
        assert.deepEqual(ids, [existing.id, created.id].sort());
        assert.deepEqual(fs.readdirSync(dir).filter((name) => name.endsWith('.tmp')), []);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('OH_MY_SAGE_HOME 覆盖相对路径的根目录', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-home-'));
    const previous = process.env.OH_MY_SAGE_HOME;
    try {
        process.env.OH_MY_SAGE_HOME = dir;
        const store = new SessionStore('.sessionstore');
        const meta = await store.createSession();
        assert.equal(fs.existsSync(path.join(dir, '.sessionstore', `${meta.id}.jsonl`)), true);
    } finally {
        if (previous === undefined) delete process.env.OH_MY_SAGE_HOME;
        else process.env.OH_MY_SAGE_HOME = previous;
        fs.rmSync(dir, { recursive: true, force: true });
    }
});
