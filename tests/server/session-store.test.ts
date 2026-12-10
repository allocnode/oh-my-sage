import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { InvalidSessionIdError, isValidSessionId, SessionStore } from '../../src/server/session/store';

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
