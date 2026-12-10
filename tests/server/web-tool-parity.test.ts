import assert from 'node:assert/strict';
import test from 'node:test';
import type { GatewayClient } from '../../src/core/gateway/client';
import { createCoreTools, shapeGraph, withDefaultCfg } from '../../src/server/ai/tools-adapter';

/**
 * 网页端工具与 MCP 对齐：validate_graph 补默认 cfg、validate_graph_capabilities 接受 id 和 variables、
 * get_graph 默认摘要、create_graph 接受紧凑文本
 */

const savedNodes = [
    { id: 'load', type: 'onLoad', cfg: { name: 'onLoad', version: 1, pos: { x: 0, y: 0 } }, props: {}, inputs: {}, outputs: { output: ['wait.input'] } },
    { id: 'wait', type: 'delay', cfg: { name: 'delay', version: 1, unit: 's', value: 1, pos: { x: 300, y: 0 } }, props: { timeout: 1000 }, inputs: { input: null }, outputs: { output: [] } },
];

function fakeGateway() {
    const calls: Array<{ method: string; params: any }> = [];
    const gateway = {
        async callApi(method: string, params: any): Promise<unknown> {
            calls.push({ method, params });
            if (method === 'getGraph') return { id: params.id, nodes: structuredClone(savedNodes) };
            if (method === 'getGraphList') return [{ id: '200', enable: true, userData: { name: '晚安', lastUpdateTime: 1, transform: { x: 0, y: 0, scale: 1, rotate: 0 } } }];
            if (method === 'getDevList') return { devList: {} };
            if (method === 'getVarScopeList') return [];
            if (method === 'getVarList') return [];
            if (method === 'setGraph') return undefined;
            throw new Error(`意外的方法 ${method}`);
        },
    } as unknown as GatewayClient;
    return { gateway, calls };
}

test('validate_graph：graph 不带 cfg 时补默认 cfg；也接受已保存规则 id；兼容旧的 nodes + cfg', async () => {
    const { gateway } = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    const fromGraph = await tools.validate_graph.execute({ graph: { id: 'draft', nodes: savedNodes } });
    assert.equal(fromGraph.valid, true, JSON.stringify(fromGraph));
    const fromId = await tools.validate_graph.execute({ id: '200' });
    assert.equal(fromId.valid, true, JSON.stringify(fromId));
    const legacy = await tools.validate_graph.execute({ nodes: savedNodes });
    assert.equal(legacy.valid, true, JSON.stringify(legacy));
    const missing = await tools.validate_graph.execute({});
    assert.equal(missing.success, false);

    const graph = withDefaultCfg({ id: 'x', nodes: [] });
    assert.deepEqual(graph.cfg, { id: 'x', enable: true, uiType: 'graph', userData: { name: 'x', lastUpdateTime: 0, transform: { x: 0, y: 0, scale: 1, rotate: 0 } } });
});

test('validate_graph_capabilities：接受已保存规则 id；graph 可省略 cfg', async () => {
    const { gateway, calls } = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    const byId = await tools.validate_graph_capabilities.execute({ id: '200' });
    assert.equal(byId.valid, true, JSON.stringify(byId));
    assert.ok(calls.some((call) => call.method === 'getGraph' && call.params.id === '200'));
    const byGraph = await tools.validate_graph_capabilities.execute({ graph: { id: 'draft', nodes: savedNodes }, variables: [{ id: 'x', type: 'number', value: 0 }] });
    assert.equal(byGraph.valid, true, JSON.stringify(byGraph));
    assert.equal((await tools.validate_graph_capabilities.execute({})).success, false);
});

test('get_graph：默认返回紧凑摘要；detail=full 返回完整规则；node_ids 只取指定节点', async () => {
    const { gateway } = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    const summary = await tools.get_graph.execute({ id: '200' });
    assert.equal(summary.success, true);
    assert.equal(summary.data.graph, undefined, '默认不返回完整规则');
    assert.equal(typeof summary.data.hash, 'string');
    assert.equal(typeof summary.data.layoutHash, 'string');

    const full = await tools.get_graph.execute({ id: '200', detail: 'full' });
    assert.equal(full.data.graph.nodes.length, 2);

    const picked = await tools.get_graph.execute({ id: '200', node_ids: ['wait', 'ghost'] });
    assert.deepEqual(picked.data.nodes.map((node: any) => node.id), ['wait']);
    assert.deepEqual(picked.data.missingIds, ['ghost']);

    const unchanged = await tools.get_graph.execute({ id: '200', ifNoneMatch: summary.data.hash });
    assert.equal(unchanged.data.unchanged, true);

    assert.deepEqual(Object.keys(shapeGraph({ id: 'g', nodes: [], cfg: {} as any }, 'full')).sort(), ['graph', 'hash', 'layoutHash']);
});

test('create_graph：接受紧凑文本；nodes 与 text 必须二选一', async () => {
    const { gateway, calls } = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    assert.equal((await tools.create_graph.execute({ name: 'x' })).success, false);
    assert.equal((await tools.create_graph.execute({ name: 'x', nodes: savedNodes, text: 'wait delay 1s' })).success, false);
    const result = await tools.create_graph.execute({ name: '文本规则', text: 'wait delay 1s' });
    assert.equal(result.success, true, JSON.stringify(result));
    const write = calls.find((call) => call.method === 'setGraph');
    assert.deepEqual(write?.params.nodes.map((node: any) => [node.id, node.type]), [['wait', 'delay']]);
});

test('patch_graph：baseHash 与 MCP 一致为可选参数，描述不再声称必传', () => {
    const tools = createCoreTools({} as GatewayClient) as any;
    assert.doesNotMatch(tools.patch_graph.description, /baseHash 必传/);
    assert.equal(tools.patch_graph.parameters.jsonSchema.required.includes('baseHash'), false);
    assert.equal(tools.put_graph_text.parameters.jsonSchema.required.includes('baseHash'), true);
});
