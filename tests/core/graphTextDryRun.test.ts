import assert from 'node:assert/strict';
import test from 'node:test';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { GraphNode } from '../../src/core/types/graph';
import { clearMiotSpecCache } from '../../src/core/tools/device';
import { patchGraphV2, putGraphText } from '../../src/core/tools/graphText';

// ==================== 替身网关 ====================

const LAMP_URN = 'urn:miot-spec-v2:device:light:0000A001:test:1';
const WRITE_METHODS = new Set(['setGraph', 'createVar', 'deleteVar', 'setVar', 'setVarValue', 'changeGraphConfig', 'deleteGraph']);

interface FakeOptions {
    /** 读取这些作用域的变量表时抛错 */
    failScopes?: string[];
    /** 已存在的变量（按作用域） */
    vars?: Record<string, Record<string, { type: string }>>;
    /** 为 true 时任何写方法都抛错（预览不允许写网关） */
    readOnly?: boolean;
}

function fakeGateway(nodes: GraphNode[], options: FakeOptions = {}) {
    const calls: Array<{ method: string; params: any }> = [];
    const vars = options.vars || {};
    const devList = { lamp1: { name: '客厅灯', model: 'm', modelName: 'M', online: true, roomName: 'R', urn: LAMP_URN } };
    const gateway = {
        async callApi(method: string, params: any): Promise<unknown> {
            calls.push({ method, params });
            if (options.readOnly && WRITE_METHODS.has(method)) throw new Error(`预览不应写网关：${method}`);
            if (method === 'getGraph') return { id: '100', nodes: structuredClone(nodes), cfg: { id: '100', enable: true, uiType: 'graph', userData: { name: 'R', lastUpdateTime: 0, transform: { x: 0, y: 0, scale: 1, rotate: 0 } } } };
            if (method === 'getGraphList') return [{ id: '100', enable: true, userData: { name: 'R' } }];
            if (method === 'getDevList') return { devList };
            if (method === 'getVarList') {
                if (options.failScopes?.includes(params.scope)) throw new Error('API call timeout: getVarList');
                return vars[params.scope] || {};
            }
            if (method === 'createVar') {
                vars[params.scope] = vars[params.scope] || {};
                vars[params.scope][params.id] = { type: params.type };
                return undefined;
            }
            if (method === 'deleteVar' || method === 'setGraph') return undefined;
            throw new Error(`意外的方法 ${method}`);
        },
    } as unknown as GatewayClient;
    return { gateway, calls };
}

const specOk = { services: [{ iid: 2, description: 'Light', properties: [{ iid: 1, description: 'Switch Status', format: 'bool', access: ['read', 'write', 'notify'] }, { iid: 2, description: 'Brightness', format: 'uint8', access: ['read', 'write', 'notify'], 'value-range': [1, 100, 1] }] }] };

async function withSpec<T>(fn: () => Promise<T>): Promise<T> {
    clearMiotSpecCache();
    const original = globalThis.fetch;
    globalThis.fetch = (async () => new Response(JSON.stringify(specOk), { status: 200 })) as typeof fetch;
    try {
        return await fn();
    } finally {
        globalThis.fetch = original;
        clearMiotSpecCache();
    }
}

const base = (): GraphNode[] => [
    { id: 'start', type: 'onLoad', cfg: { name: 'onLoad', version: 1, pos: { x: 0, y: 0 } }, props: {}, inputs: {}, outputs: { output: ['on.trigger'] } },
    { id: 'on', type: 'deviceOutput', cfg: { name: 'deviceOutput', version: 1, urn: LAMP_URN, pos: { x: 400, y: 0 } }, props: { did: 'lamp1', siid: 2, piid: 1, value: true }, inputs: { trigger: null }, outputs: { output: [] } },
];

const errorOf = (result: { success: boolean; error?: string }): string => ('error' in result && result.error) || '';

// ==================== 设备能力 ====================

test('dryRun 与真实写入一样做设备能力校验，错误信息格式一致且不写网关', async () => {
    await withSpec(async () => {
        const { gateway, calls } = fakeGateway(base(), { readOnly: true });
        const preview = await patchGraphV2(gateway, '100', { add: 'dim set 客厅灯 2/2 = 500', dryRun: true });
        assert.equal(preview.success, false);
        assert.match(errorOf(preview), /^规则能力校验失败: .*超出范围/);
        assert.equal(calls.some((call) => WRITE_METHODS.has(call.method)), false);

        const real = await patchGraphV2(fakeGateway(base()).gateway, '100', { add: 'dim set 客厅灯 2/2 = 500' });
        assert.equal(real.success, false);
        assert.equal(errorOf(real), errorOf(preview));
    });
});

test('putGraphText dryRun 同样做设备能力校验', async () => {
    await withSpec(async () => {
        const { gateway, calls } = fakeGateway(base(), { readOnly: true });
        const preview = await putGraphText(gateway, '100', { text: 'start onLoad -> on\non set lamp1 2/2 = 0', dryRun: true });
        assert.equal(preview.success, false);
        assert.match(errorOf(preview), /^规则能力校验失败: /);
        assert.equal(calls.some((call) => WRITE_METHODS.has(call.method)), false);
    });
});

test('dryRun 能力校验通过时返回改动且不写网关', async () => {
    await withSpec(async () => {
        const { gateway, calls } = fakeGateway(base(), { readOnly: true });
        const preview = await patchGraphV2(gateway, '100', { add: 'dim set 客厅灯 2/2 = 50', dryRun: true });
        assert.equal(preview.success, true, JSON.stringify(preview));
        assert.deepEqual(preview.success && preview.data!.added, ['dim']);
        assert.match(preview.success ? preview.data!.message : '', /预览，未写入/);
        assert.equal(calls.some((call) => WRITE_METHODS.has(call.method)), false);
    });
});

// ==================== 变量 ====================

test('dryRun 把本次声明的变量视为已存在（var 行、variables 参数、任意作用域），本规则作用域尚不存在也通过', async () => {
    await withSpec(async () => {
        const { gateway, calls } = fakeGateway(base(), { readOnly: true, failScopes: ['R100'] });
        const preview = await patchGraphV2(gateway, '100', {
            add: 'var $R.s string ""\nvar $g number 0\ns1 sset $R.s = "hi"\ng1 vget $g = 1\nn1 sset $R.n = "x"',
            variables: [{ id: 'n', scope: 'rule', type: 'string', value: '' }],
            dryRun: true,
        });
        assert.equal(preview.success, true, JSON.stringify(preview));
        assert.deepEqual(preview.success && preview.data!.createdVariables, []);
        assert.equal(calls.some((call) => WRITE_METHODS.has(call.method)), false);
    });
});

test('同一次 patch 里 replace 的已有节点可以连到 add 的新节点，反过来也可以', async () => {
    await withSpec(async () => {
        const { gateway } = fakeGateway(base(), { readOnly: true });
        const preview = await patchGraphV2(gateway, '100', {
            add: 'gap delay 10ms -> on',
            replace: 'start onLoad -> gap',
            dryRun: true,
        });
        assert.equal(preview.success, true, JSON.stringify(preview));
        assert.deepEqual(preview.success && preview.data!.added, ['gap']);
        assert.deepEqual(preview.success && preview.data!.changed, ['start']);
        const clash = await patchGraphV2(gateway, '100', { add: 'start onLoad', replace: 'start onLoad', dryRun: true });
        assert.match(errorOf(clash), /同时出现在 add 和 replace 中/);
    });
});

test('dryRun 引用未声明也不存在的变量时报错，与真实写入一致', async () => {
    await withSpec(async () => {
        const { gateway } = fakeGateway(base(), { readOnly: true });
        const preview = await patchGraphV2(gateway, '100', { add: 'g1 vget $missing = 1', dryRun: true });
        assert.equal(preview.success, false);
        assert.match(errorOf(preview), /^规则能力校验失败: 变量 global\/missing 不存在/);
        const real = await patchGraphV2(fakeGateway(base()).gateway, '100', { add: 'g1 vget $missing = 1' });
        assert.equal(errorOf(real), errorOf(preview));
    });
});

test('dryRun 声明的变量与网关上已有变量类型冲突时报错，与真实写入一致', async () => {
    await withSpec(async () => {
        const vars = { global: { g: { type: 'string' } } };
        const preview = await patchGraphV2(fakeGateway(base(), { readOnly: true, vars }).gateway, '100', { add: 'var $g number 0\ng1 vget $g = 1', dryRun: true });
        assert.equal(preview.success, false);
        assert.match(errorOf(preview), /变量 global\/g 已存在且类型为 string，与声明的 number 不一致/);
        const real = await patchGraphV2(fakeGateway(base(), { vars: { global: { g: { type: 'string' } } } }).gateway, '100', { add: 'var $g number 0\ng1 vget $g = 1' });
        assert.equal(errorOf(real), errorOf(preview));
    });
});

test('dryRun 读不到其他作用域变量表时报错，与真实写入一致', async () => {
    await withSpec(async () => {
        const preview = await patchGraphV2(fakeGateway(base(), { readOnly: true, failScopes: ['global'] }).gateway, '100', { add: 'var $g number 0\ng1 vget $g = 1', dryRun: true });
        assert.equal(preview.success, false);
        assert.match(errorOf(preview), /读取变量作用域 global 失败/);
    });
});
