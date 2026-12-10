import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { InvalidSessionIdError, isValidSessionId, parseSessionMetaUpdate, SessionStore } from '../../src/server/session/store';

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
