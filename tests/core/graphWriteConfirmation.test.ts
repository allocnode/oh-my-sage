import assert from 'node:assert/strict';
import test from 'node:test';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { Graph, GraphNode } from '../../src/core/types/graph';
import { createGraph, updateGraph } from '../../src/core/tools/graph';
import { clearMiotSpecCache } from '../../src/core/tools/device';
import { focusIds, parseGatewayLog, patchGraphV2 } from '../../src/core/tools/graphText';

const start = (): GraphNode => ({
    id: 'start', type: 'onLoad', cfg: { name: 'onLoad', version: 1 },
    props: {}, inputs: {}, outputs: { output: [] },
});

/** 模拟保存成功、传输失败。和网关一样，图内容和元数据分两个请求返回。 */
function fixture(options: { existing?: boolean; loseShell?: boolean; corrupt?: 'id' | 'position' | 'name' | 'enable' | 'variable' | 'missing' } = {}) {
    let saved: Graph | undefined = options.existing ? {
        id: '123', nodes: [start()],
        cfg: { id: '123', enable: true, uiType: 'graph', userData: { name: 'Before', lastUpdateTime: 1, transform: { x: 0, y: 0, scale: 1, rotate: 0 } } },
    } : undefined;
    const vars: Record<string, { type: string }> = {};
    const calls: string[] = [];
    const gateway = {
        async callApi(method: string, input: Graph & { type: string }): Promise<unknown> {
            calls.push(method);
            switch (method) {
                case 'getDevList': return { devList: {} };
                case 'getVarScopeList': return Object.keys(vars).length ? ['R123'] : [];
                case 'getVarList': return options.corrupt === 'variable' ? {} : vars;
                case 'createVar': vars[input.id] = { type: input.type }; return;
                case 'getGraphList': {
                    if (!saved || options.corrupt === 'missing') return [];
                    const cfg = structuredClone(saved.cfg);
                    if (options.corrupt === 'enable') cfg.enable = !cfg.enable;
                    if (options.corrupt === 'name') cfg.userData.name += 'x';
                    return [cfg];
                }
                case 'getGraph': {
                    const { id, nodes } = structuredClone(saved!);
                    if (options.corrupt === 'position') nodes[0].cfg.pos = { x: 2000, y: 2000 };
                    return { id: options.corrupt === 'id' ? '321' : id, nodes };
                }
                case 'setGraph':
                    saved = JSON.parse(JSON.stringify(input));
                    if (!options.loseShell && input.nodes[0].id === 'setup') return;
                    throw new Error('API call timeout: setGraph');
                default: throw new Error(method);
            }
        },
    } as unknown as GatewayClient;
    return { gateway, calls };
}

const declaration = { id: 'local', type: 'number' as const, value: 0 };
const input = () => ({ graphId: '123', name: 'After', nodes: [start()] });

test('新建和覆盖写入超时，只读回一次，核对已保存的卡片与配置', async () => {
    for (const existing of [false, true]) {
        const { gateway, calls } = fixture({ existing });
        const result = existing ? await updateGraph(gateway, '123', { name: 'After' }) : await createGraph(gateway, input());
        assert.equal(result.success, true, JSON.stringify(result));
        assert.equal(calls.filter((method) => method === 'setGraph').length, 1);
        assert.deepEqual(calls.slice(-2), ['getGraph', 'getGraphList']);
    }
});

test('占位图和最终图都丢失回执时逐步核对，草稿再次提交不重写', async () => {
    const { gateway, calls } = fixture({ loseShell: true });
    const draft = { ...input(), variables: [declaration] };
    for (let i = 0; i < 2; i++) {
        const result = await createGraph(gateway, draft);
        assert.equal(result.success, true, JSON.stringify(result));
        assert.equal(calls.filter((method) => method === 'setGraph').length, 2);
        assert.equal(calls.filter((method) => method === 'createVar').length, 1);
        assert.equal(calls.some((method) => method.startsWith('delete')), false);
    }
});

test('ID、布局、配置、已声明变量不匹配或缺少元数据均不能报成功，也不能回滚', async () => {
    for (const corrupt of ['id', 'position', 'name', 'enable', 'variable', 'missing'] as const) {
        const { gateway, calls } = fixture({ corrupt });
        const result = await createGraph(gateway, { ...input(), variables: [declaration] });
        assert.equal(result.success, false, corrupt);
        assert.match('error' in result ? result.error : '', /123.*未确认/);
        assert.equal(calls.filter((method) => method === 'setGraph').length, 2);
        assert.equal(calls.some((method) => method.startsWith('delete')), false);
    }
});

test('文本补丁写入异常时，只有规则和变量均可核对才报成功，从不删除新建变量', async () => {
    for (const corrupt of [undefined, 'variable'] as const) {
        const { gateway, calls } = fixture({ existing: true, corrupt });
        const result = await patchGraphV2(gateway, '123', { add: 'var $R.local number 0\nx onLoad' });
        assert.equal(result.success, !corrupt, JSON.stringify(result));
        assert.equal(calls.filter((method) => method === 'setGraph').length, 1);
        assert.equal(calls.includes('deleteVar'), false);
    }
});

test('读取错图时，整图覆盖和文本补丁均不得开始写入', async () => {
    const { gateway, calls } = fixture({ existing: true, corrupt: 'id' });
    assert.equal((await updateGraph(gateway, '123', { name: 'After' })).success, false);
    assert.equal((await patchGraphV2(gateway, '123', { add: 'var $R.local number 0\nx onLoad' })).success, false);
    assert.equal(calls.some((method) => method === 'setGraph' || method === 'createVar'), false);
});

test('设备规格允许但极客版当前不可选时，创建、预览和正式修改均保留提示', async () => {
    const { gateway } = fixture({ existing: true });
    const original = globalThis.fetch;
    const spec = { services: [{ iid: 2, description: 'Light', properties: [{ iid: 1, description: 'Power', format: 'bool', access: ['write'] }] }] };
    const urn = 'urn:miot-spec-v2:device:light:0000A001:fixture:1';
    const hub = {
        async callApi(method: string, params: Record<string, unknown>): Promise<unknown> {
            if (method === 'getDevList') return { devList: { lamp: { name: 'Lamp', urn, online: false, specV2Access: true, pushAvailable: true } } };
            if (method === 'setGraph') return;
            return gateway.callApi(method, params);
        },
    } as unknown as GatewayClient;
    clearMiotSpecCache();
    globalThis.fetch = async () => new Response(JSON.stringify(spec));
    try {
        const created = await createGraph(hub, {
            name: 'Light',
            nodes: [{ ...start(), id: 'on', type: 'deviceOutput', cfg: { urn }, props: { did: 'lamp', siid: 2, piid: 1, value: true }, inputs: { trigger: null } }],
        });
        assert.equal(created.success, true, JSON.stringify(created));
        assert.match(created.data?.warnings?.join(' ') ?? '', /中枢报告离线/);
        for (const dryRun of [true, false]) {
            const patched = await patchGraphV2(hub, '123', { add: 'on set lamp 2/1 = true', dryRun });
            assert.equal(patched.success, true, JSON.stringify(patched));
            assert.match(patched.data?.warnings?.join(' ') ?? '', /中枢报告离线/);
        }
    } finally {
        globalThis.fetch = original;
        clearMiotSpecCache();
    }
});

test('焦点展开和日志过滤按最后的端口分隔符提取完整节点 ID', () => {
    const from = 'door.v1', to = 'target.v1.channel';
    const nodes = [{ ...start(), id: from, outputs: { output: [to + '.input'] } }, { ...start(), id: to }];
    assert.deepEqual(focusIds(nodes, [from], 1), new Set([from, to]));
    assert.deepEqual(focusIds(nodes, [to], 1), new Set([to, from]));
    const raw = '3|1000|l|123|door.v1.output|target.v1.channel.input\n3|1001|i|123|target.v1.channel|success';
    for (const [id, count] of [[from, 1], [to, 2], ['door', 0], ['target', 0]] as const) {
        assert.equal(parseGatewayLog(raw, { nodes: [id] }, 2000).entries.length, count);
    }
});
