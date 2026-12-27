import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { once } from 'node:events';
import { promisify } from 'node:util';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { GatewayManager } from '../../src/core/gateway/manager';
import type { GraphNode } from '../../src/core/types/graph';
import { createServer } from '../../src/mcp/server';
import { defaultDraftStateDir, defaultDraftStorePath, GraphDraftStore } from '../../src/mcp/tools/graphDraft';

function node(id: string, type = 'onLoad'): GraphNode {
    return { id, type, cfg: {}, props: {}, inputs: {}, outputs: { output: [] } };
}

function withStore(run: (store: GraphDraftStore, file: string) => void): void {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-draft-'));
    const file = path.join(directory, 'drafts.json');
    try {
        run(new GraphDraftStore(file), file);
    } finally {
        fs.rmSync(directory, { recursive: true, force: true });
    }
}

test('复杂规则草稿分块追加并保留节点顺序', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test', enable: false });
    assert.deepEqual(drafts.append(id, [node('a'), node('b')]), { nodeCount: 2, appended: 2 });
    assert.deepEqual(drafts.append(id, [node('c')]), { nodeCount: 3, appended: 1 });
    assert.deepEqual(drafts.status(id).nodeIds, ['a', 'b', 'c']);
}));

test('并发进程共用草稿文件时不会互相覆盖', () => withStore((first, file) => {
    const second = new GraphDraftStore(file);
    const firstId = first.begin({ name: 'first' });
    const secondId = second.begin({ name: 'second' });
    first.append(firstId, [node('a')]);
    second.append(secondId, [node('b')]);

    const restored = new GraphDraftStore(file);
    assert.deepEqual(restored.status(firstId).nodeIds, ['a']);
    assert.deepEqual(restored.status(secondId).nodeIds, ['b']);
}));

test('相同节点重试幂等，内容变化时要求编辑', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('same')]);
    assert.deepEqual(drafts.append(id, [node('same')]), { nodeCount: 1, appended: 0 });
    assert.throws(() => drafts.append(id, [node('same', 'delay')]), /编辑工具/);
}));

test('复杂规则草稿支持替换、删除和新增节点', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a'), node('b')]);
    const result = drafts.edit(id, [node('a', 'delay'), node('c')], ['b']);
    assert.deepEqual(result.nodeIds, ['a', 'c']);
    const commit = drafts.beginCommit(id);
    assert.deepEqual(commit.input?.nodes.map((item) => item.type), ['delay', 'onLoad']);
}));

test('重复删除已不存在节点保持幂等', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    drafts.edit(id, [], ['a']);
    assert.doesNotThrow(() => drafts.edit(id, [], ['a']));
}));

test('其他实例可以查询提交状态但不能抢占正在提交的草稿', () => withStore((drafts, file) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    const first = drafts.beginCommit(id);
    const restored = new GraphDraftStore(file);
    assert.equal(restored.status(id).status, 'committing');
    assert.throws(() => restored.beginCommit(id), /正在提交/);
    assert.throws(() => restored.failCommit(id), /提交令牌不匹配/);
    assert.throws(() => restored.completeCommit(id, first.input!.graphId!, 'stale'), /提交令牌不匹配/);
    drafts.completeCommit(id, first.input!.graphId!, first.commitToken);
    assert.deepEqual(restored.beginCommit(id), { committedGraphId: first.input!.graphId });
}));

test('提交完成后重复提交返回同一规则 ID', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    const commit = drafts.beginCommit(id);
    drafts.completeCommit(id, '1234567890123', commit.commitToken);
    assert.deepEqual(drafts.beginCommit(id), { committedGraphId: '1234567890123' });
}));

test('提交失败后草稿恢复为可编辑', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    const commit = drafts.beginCommit(id);
    drafts.failCommit(id, commit.commitToken);
    assert.equal(drafts.status(id).status, 'building');
    assert.doesNotThrow(() => drafts.edit(id, [node('a', 'delay')]));
}));

test('并发提交被拒绝时不能解除已有提交锁', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    const first = drafts.beginCommit(id);
    assert.throws(() => drafts.beginCommit(id), /正在提交/);
    assert.throws(() => drafts.failCommit(id), /提交令牌不匹配/);
    assert.throws(() => drafts.beginCommit(id), /正在提交/);
    drafts.failCommit(id, first.commitToken);
    assert.equal(drafts.status(id).status, 'building');
}));

test('复杂规则草稿删除后不能继续读取', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    assert.equal(drafts.delete(id), true);
    assert.throws(() => drafts.status(id), /不存在或已过期/);
}));

test('复杂规则草稿拒绝过大的单批节点数据', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    const oversized = node('large');
    oversized.props = { value: 'x'.repeat(129 * 1024) };
    assert.throws(() => drafts.append(id, [oversized]), /128 KiB/);
}));

test('追加节点同样受草稿节点数上限约束，超限时草稿不变', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    const nodes = Array.from({ length: 500 }, (_, index) => node(`n${index}`));
    assert.deepEqual(drafts.append(id, nodes), { nodeCount: 500, appended: 500 });
    assert.throws(() => drafts.append(id, [node('extra')]), /最多允许 500 个节点/);
    assert.equal(drafts.status(id).nodeIds.length, 500);
}));

// ==================== 存放位置与文件格式 ====================

test('草稿目录：OH_MY_SAGE_STATE_DIR 优先，其次 Windows LOCALAPPDATA / XDG_STATE_HOME / ~/.local/state', () => {
    const home = os.homedir();
    assert.equal(defaultDraftStateDir({ OH_MY_SAGE_STATE_DIR: path.join(home, 'x') }, 'linux'), path.join(home, 'x'));
    assert.equal(defaultDraftStateDir({ LOCALAPPDATA: 'C:\\Users\\u\\AppData\\Local' }, 'win32'), path.join('C:\\Users\\u\\AppData\\Local', 'oh-my-sage'));
    assert.equal(defaultDraftStateDir({ XDG_STATE_HOME: '/xdg/state' }, 'linux'), path.join('/xdg/state', 'oh-my-sage'));
    // XDG 规范：相对路径无效，应忽略
    assert.equal(defaultDraftStateDir({ XDG_STATE_HOME: 'relative' }, 'linux'), path.join(home, '.local', 'state', 'oh-my-sage'));
    assert.equal(defaultDraftStateDir({}, 'darwin'), path.join(home, '.local', 'state', 'oh-my-sage'));
    assert.doesNotMatch(defaultDraftStorePath(), new RegExp(`^${os.tmpdir().replace(/[\\^$.*+?()[\]{}|]/g, '\\$&')}[\\\\/]oh-my-sage-graph-drafts`));
});

test('默认草稿库写到 OH_MY_SAGE_STATE_DIR，目录 0700、文件 0600，不留临时文件', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-state-'));
    const saved = process.env.OH_MY_SAGE_STATE_DIR;
    const stateDir = path.join(root, 'nested', 'state');
    process.env.OH_MY_SAGE_STATE_DIR = stateDir;
    try {
        const drafts = new GraphDraftStore();
        const id = drafts.begin({ name: 'test' });
        const file = path.join(stateDir, 'graph-drafts-ts.json');
        assert.ok(JSON.parse(fs.readFileSync(file, 'utf8'))[id]);
        assert.deepEqual(fs.readdirSync(stateDir), ['graph-drafts-ts.json']);
        if (process.platform !== 'win32') {
            assert.equal(fs.statSync(stateDir).mode & 0o777, 0o700);
            assert.equal(fs.statSync(file).mode & 0o777, 0o600);
        }
    } finally {
        if (saved === undefined) delete process.env.OH_MY_SAGE_STATE_DIR; else process.env.OH_MY_SAGE_STATE_DIR = saved;
        fs.rmSync(root, { recursive: true, force: true });
    }
});

test('读取时可以查看正常条目，损坏的草稿文件不能被静默覆盖', () => withStore((_drafts, file) => {
    const valid = { name: 'ok', nodes: [node('a')], status: 'building', updatedAt: Date.now() };
    fs.writeFileSync(file, JSON.stringify({ num: 1, nil: null, arr: [1], str: 'x', noNodes: { updatedAt: Date.now() }, good: valid }));
    const restored = new GraphDraftStore(file);
    assert.deepEqual(restored.status('good').nodeIds, ['a']);
    for (const id of ['num', 'nil', 'arr', 'str', 'noNodes']) assert.throws(() => restored.status(id), /不存在或已过期/);
    for (const source of [fs.readFileSync(file, 'utf8'), JSON.stringify([valid]), '{']) {
        fs.writeFileSync(file, source);
        assert.throws(() => restored.begin({ name: 'another' }), /读取草稿失败/);
        assert.equal(fs.readFileSync(file, 'utf8'), source);
    }
}));

test('跨实例编辑、删除和提交不能覆盖新版本或复活被丢弃的草稿', () => withStore((a, file) => {
    const id = a.begin({ name: 'test' });
    a.append(id, [node('a')]);
    const b = new GraphDraftStore(file);
    b.status(id);
    a.append(id, [node('b')]);
    assert.throws(() => b.edit(id, [], ['b']), /重新查询状态/);
    assert.throws(() => b.delete(id), /重新查询状态/);
    assert.throws(() => b.beginCommit(id), /重新查询状态/);
    assert.deepEqual(b.status(id).nodeIds, ['a', 'b']);
    a.edit(id, [], ['b']);
    assert.throws(() => b.append(id, [node('b')]), /重新查询状态/);
    assert.deepEqual(b.status(id).nodeIds, ['a']);
    b.delete(id);
    a.begin({ name: 'another' });
    assert.throws(() => a.append(id, [node('c')]), /不存在或已过期/);
    assert.throws(() => a.status(id), /不存在或已过期/);
}));

test('Rust 和旧版 TS 使用的文件保持原样，不能借 TS 修改或重放其提交', () => withStore((_, file) => {
    const oldFile = path.join(path.dirname(file), 'graph-drafts.json');
    const legacy = { name: 'old', status: 'building', updatedAt: Date.now(), nodes: [node('a')] };
    const saved = { ...legacy, graphId: '1234567890123', status: 'committed' };
    const raw = JSON.stringify({ building: legacy, pending: { ...saved, status: 'committing', confirmOnly: true }, saved });
    fs.writeFileSync(oldFile, raw);
    const store = new GraphDraftStore(oldFile);
    store.begin({ name: 'fresh' });
    assert.equal(store.status('saved').graphId, saved.graphId);
    assert.throws(() => store.status('building'), /旧版或 Rust/);
    assert.throws(() => store.beginCommit('pending'), /旧版或 Rust/);
    assert.throws(() => store.delete('building'), /旧版或 Rust/);
    assert.equal(fs.readFileSync(oldFile, 'utf8'), raw);
    assert.equal(fs.existsSync(oldFile + '.lock'), false);
}));

const child = (file: string, code: string) => promisify(execFile)(
    process.execPath,
    ['--import', 'tsx', '-e', `
        const { GraphDraftStore } = require('./src/mcp/tools/graphDraft.ts');
        const file = process.argv[1], drafts = new GraphDraftStore(file);
        ${code}
    `, file],
    { windowsHide: true, timeout: 30_000 },
);

test('另一个进程落盘时间超过 100 ms 时，等待释放后再追加', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-slow-lock-'));
    try {
        const file = path.join(dir, 'drafts.json');
        const drafts = new GraphDraftStore(file);
        const id = drafts.begin({ name: 'slow' });
        const holder = child(file, `
            const { withDraftLock } = require('./src/mcp/tools/graphDraftLock.ts');
            withDraftLock(file, () => {
                require('node:fs').writeSync(1, 'locked');
                Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 300);
            });
        `);
        try {
            await Promise.race([
                once(holder.child.stdout!, 'data'),
                holder.then(() => assert.fail('子进程未报告已取得草稿锁')),
            ]);
            drafts.append(id, [node('after')]);
        } finally {
            await holder;
        }
        assert.deepEqual(drafts.status(id).nodeIds, ['after']);
        assert.deepEqual(fs.readdirSync(dir), ['drafts.json']);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('多个独立进程同时追加时，每个节点都保留一次', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-parallel-'));
    try {
        const file = path.join(dir, 'drafts.json');
        const drafts = new GraphDraftStore(file);
        const id = drafts.begin({ name: 'parallel' });
        const prefixes = ['a', 'b', 'c'];
        const runs = await Promise.allSettled(prefixes.map(p => child(file, `
            for (let i = 0; i < 12; i++) drafts.append('${id}', [{ ...${JSON.stringify(node('n'))}, id: '${p}' + i }]);
        `)));
        for (const result of runs) if (result.status === 'rejected') throw result.reason;
        assert.deepEqual(drafts.status(id).nodeIds.sort(), prefixes.flatMap(p => Array.from({ length: 12 }, (_, i) => p + i)).sort());
        assert.deepEqual(fs.readdirSync(dir), ['drafts.json']);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

test('子进程中断后能回收文档锁和提交占用，并保持原规则 ID', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-interrupted-'));
    try {
        const file = path.join(dir, 'drafts.json');
        const drafts = new GraphDraftStore(file);
        const id = drafts.begin({ name: 'interrupted' });
        drafts.append(id, [node('a')]);
        await child(file, `
            drafts.beginCommit('${id}');
            const { withDraftLock } = require('./src/mcp/tools/graphDraftLock.ts');
            withDraftLock(file, () => process.exit(0));
        `);
        const pending = drafts.status(id);
        assert.equal(pending.status, 'committing');
        assert.ok(pending.graphId);
        const recovered = drafts.beginCommit(id);
        assert.equal(recovered.input!.graphId, pending.graphId);
        drafts.completeCommit(id, pending.graphId, recovered.commitToken);
        assert.equal(drafts.status(id).status, 'committed');
        assert.deepEqual(fs.readdirSync(dir), ['drafts.json']);
    } finally {
        fs.rmSync(dir, { recursive: true, force: true });
    }
});

// ==================== 提交期间草稿被删除 ====================

test('提交期间草稿被丢弃时 completeCommit 返回 null 而不是抛错', () => withStore((drafts) => {
    const id = drafts.begin({ name: 'test' });
    drafts.append(id, [node('a')]);
    const commit = drafts.beginCommit(id);
    drafts.delete(id);
    assert.equal(drafts.completeCommit(id, '1234567890123', commit.commitToken), null);
}));

test('mijia_graph_draft_commit：提交期间草稿被丢弃仍返回已创建的 graphId 和提示', async () => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'oh-my-sage-draft-'));
    const drafts = new GraphDraftStore(path.join(directory, 'drafts.json'));
    let draftId = '';
    const gateway = {
        async callApi(method: string): Promise<unknown> {
            if (method === 'getGraphList') return [];
            if (method === 'getVarScopeList') return [];
            if (method === 'getDevList') return { devList: {} };
            if (method === 'setGraph') {
                // 模拟另一个会话在网关写入期间丢弃了草稿
                drafts.delete(draftId);
                return undefined;
            }
            throw new Error(`意外的方法 ${method}`);
        },
    } as unknown as GatewayClient;
    const manager = {
        gateway,
        isConnected() { return true; },
        async connect() { /* 无操作 */ },
        async disconnect() { /* 无操作 */ },
        ensureConnected() { /* 已连接 */ },
    } as unknown as GatewayManager;
    const server = createServer({ gatewayUrl: 'http://gw.example' }, manager, drafts);
    const client = new Client({ name: 'draft-test', version: '0.0.0' });
    const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
    try {
        await Promise.all([server.connect(serverTransport), client.connect(clientTransport)]);
        await client.listTools();
        draftId = drafts.begin({ name: '草稿规则', enable: false });
        drafts.append(draftId, [node('start')]);
        const result = await client.callTool({ name: 'mijia_graph_draft_commit', arguments: { draftId } });
        assert.notEqual(result.isError, true, JSON.stringify(result));
        const text = (result.content as Array<{ text: string }>)[0].text;
        const data = JSON.parse(text);
        assert.deepEqual(result.structuredContent, data);
        assert.match(data.graphId, /^\d{13}$/);
        assert.equal(data.nodeCount, 1);
        assert.match(data.note, /已被丢弃或过期/);
    } finally {
        await client.close();
        await server.close();
        fs.rmSync(directory, { recursive: true, force: true });
    }
});
