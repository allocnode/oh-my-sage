import assert from 'node:assert/strict';
import test from 'node:test';
import type {GatewayClient} from '../../src/core/gateway/client';
import {createCoreTools} from '../../src/server/ai/tools-adapter';

function fakeGateway() {
    const calls: Array<{method: string; params: any}> = [];
    let nodes: any[] = [
        {id: 'load', type: 'onLoad', cfg: {name: 'onLoad', version: 1, pos: {x: 0, y: 0}}, props: {}, inputs: {}, outputs: {output: []}},
    ];
    const gateway = {
        async callApi(method: string, params: any): Promise<unknown> {
            calls.push({method, params});
            if (method === 'getGraph') return {id: '200', nodes: structuredClone(nodes)};
            if (method === 'getGraphList') return [{id: '200', enable: true, userData: {name: '旧名', lastUpdateTime: 1, transform: {x: 0, y: 0, scale: 1, rotate: 0}}}];
            if (method === 'getDevList') return {devList: {}};
            if (method === 'setGraph') {
                nodes = structuredClone(params.nodes);
                return undefined;
            }
            throw new Error(`意外的方法 ${method}`);
        },
    } as unknown as GatewayClient;
    return {gateway, calls};
}

test('网页端 patch_graph 节点改动带 name/enable 时只调用一次 setGraph', async () => {
    const {gateway, calls} = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    const result = await tools.patch_graph.execute({id: '200', add: 'wait delay 1s', merge: [{id: 'load', outputs: {output: ['wait.input']}}], name: '新名', enable: false});
    assert.equal(result.success, true, JSON.stringify(result));
    const writes = calls.filter(call => call.method === 'setGraph');
    assert.equal(writes.length, 1);
    assert.equal(writes[0].params.cfg.userData.name, '新名');
    assert.equal(writes[0].params.cfg.enable, false);
    assert.deepEqual(writes[0].params.nodes.map((node: any) => node.id), ['load', 'wait']);
});

test('网页端 patch_graph 只改启用状态也只调用一次 setGraph，节点原样保留', async () => {
    const {gateway, calls} = fakeGateway();
    const tools = createCoreTools(gateway) as any;
    const result = await tools.patch_graph.execute({id: '200', enable: false});
    assert.equal(result.success, true, JSON.stringify(result));
    const writes = calls.filter(call => call.method === 'setGraph');
    assert.equal(writes.length, 1);
    assert.equal(writes[0].params.cfg.enable, false);
    assert.equal(writes[0].params.cfg.userData.name, '旧名');
    assert.deepEqual(writes[0].params.nodes.map((node: any) => node.id), ['load']);
});
