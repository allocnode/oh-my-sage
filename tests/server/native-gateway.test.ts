import assert from 'node:assert/strict';
import test from 'node:test';
import {GET as accountStatus} from '../../src/app/api/account/route';
import {NextRequest} from 'next/server';
import type {GatewayClient} from '../../src/core';
import {createCoreTools} from '../../src/server/ai/tools-adapter';
import {NativeGateway, nativeGateway} from '../../src/server/gateway/native';
import {GET as chatStatus, POST as chat} from '../../src/app/api/chat/route';
import {POST as login} from '../../src/app/api/auth/route';
import {GET as deviceList} from '../../src/app/api/devices/route';
import {GET as graphList, PATCH as toggle, DELETE as remove} from '../../src/app/api/graphs/route';

const endpoint = new URL('https://native.invalid/mcp');
const token = 'synthetic-owner';
const hash = '0123456789abcdef';
const layoutHash = 'fedcba9876543210';

test('无效聊天输入在联系共享服务之前拒绝', () => isolated(async () => {
    let contacted = false;
    globalThis.fetch = async () => { contacted = true; throw new Error('unexpected'); };
    for (const body of ['{', 'null', '[]', '{"message":"ok","sessionId":42}', ...['  ', null, 1, {}, []].map(message => JSON.stringify({message}))]) {
        assert.equal((await chat(new NextRequest('https://web.invalid/api/chat', {method: 'POST', body}))).status, 400);
    }
    assert.equal(contacted, false);
}));

async function isolated(run: () => Promise<void>) {
    const env = process.env;
    const original = globalThis.fetch;
    try {
        process.env = {...env, OH_MY_SAGE_URL: endpoint.href, OH_MY_SAGE_TOKEN: token, WEB_AUTH_TOKEN: 'synthetic-browser'};
        await run();
    } finally {
        globalThis.fetch = original;
        process.env = env;
    }
}

test('共享模式配置错误不回退，不向浏览器暴露或复用 MCP 令牌', () => isolated(async () => {
    delete process.env.OH_MY_SAGE_URL;
    assert.throws(nativeGateway, /共享服务/);
    delete process.env.OH_MY_SAGE_TOKEN;
    assert.equal(nativeGateway(), undefined);
    process.env.OH_MY_SAGE_TOKEN = token;
    for (const url of ['file:///tmp/mcp', 'http://user@host.invalid/mcp', 'https://host.invalid/mcp?key=hidden']) {
        process.env.OH_MY_SAGE_URL = url;
        assert.throws(nativeGateway, /共享服务/);
    }
    process.env.OH_MY_SAGE_URL = endpoint.href;
    process.env.WEB_AUTH_TOKEN = token;
    assert.throws(nativeGateway, /独立/);
    const reply = await chatStatus();
    assert.equal(reply.status, 502);
    assert.doesNotMatch(await reply.text(), /synthetic/);
}));

test('Web 面板与 Agent 共享会话，传递版本，断线仅重试只读查询', () => isolated(async () => {
    let connected = false;
    let backoff: 'retry' | 'refused' | undefined;
    let initializations = 0;
    let expired = false;
    const calls: Array<{name: string; arguments: Record<string, unknown>}> = [];
    globalThis.fetch = async (input, init) => {
        assert.equal(String(input), endpoint.href);
        assert.equal(init?.redirect, 'error');
        assert.equal(init?.cache, 'no-store');
        const headers = new Headers(init?.headers);
        assert.equal(headers.get('authorization'), 'Bearer ' + token);
        if (init?.method === 'GET') return new Response(null, {status: 405});
        const {id, method, params} = JSON.parse(String(init?.body));
        const response = (result: unknown) => Response.json({jsonrpc: '2.0', id, result}, {
            headers: {'mcp-session-id': 'test-' + initializations},
        });
        if (method === 'initialize') {
            initializations++;
            return response({protocolVersion: '2025-06-18', capabilities: {tools: {}}, serverInfo: {name: 'test', version: '1'}});
        }
        assert.equal(headers.get('mcp-session-id'), 'test-' + initializations);
        if (method === 'notifications/initialized') return new Response(null, {status: 202});
        assert.equal(method, 'tools/call');
        calls.push(params);
        if (expired) {
            expired = false;
            return new Response(null, {status: 404});
        }
        const ok = (data: unknown) => response({content: [], structuredContent: data});
        const args = params.arguments;
        switch (params.name) {
            case 'mijia_status':
                if (backoff === 'retry') return ok({connected:false, autoLogin:'pending', retryAfterSeconds:300});
                if (backoff === 'refused') return ok({connected:false, autoLogin:'stopped'});
                return ok({connected, responsive: connected, autoLogin: 'active'});
            case 'mijia_auth':
                assert.deepEqual(Object.keys(args), ['passcode']);
                connected = true;
                return ok({connected, success: true});
            case 'mijia_call_api':
                if (args.method === 'getDevList') return ok({method: args.method, params: {}, result: {devList: {
                    lamp: {name: '灯', roomName: '客厅', roomId: 'r', online: 1, secret: 'omit'},
                    other: {name: '台灯', roomName: '书房', roomId: 'other', online: 0},
                }}});
                assert.equal(args.method, 'getGraphList');
                return ok({method: args.method, params: {}, result: [{id: 'g', userData: {name: '阅读', lastUpdateTime: 22}}]});
            case 'mijia_get_graph':
                return ok({hash, layoutHash, graph: {id: args.id, nodes: [], cfg: {userData: {lastUpdateTime: 22}}}});
            case 'mijia_toggle_graph':
                return ok({id: args.id, success: true, enable: args.enable});
            case 'mijia_delete_graph':
                return ok({id: args.id, success: true});
            case 'mijia_validate_graph':
                if (args.graph) return ok({valid: true, errors: [], warnings: [], errorCount: 0, warningCount: 0});
                return ok({valid: false, errors: [{nodeId: 'lamp', type: 'missing', message: '设备缺失'}], warnings: [], errorCount: 1, warningCount: 0});
            case 'mijia_validate_graph_capabilities':
                return ok({valid: false, errorCount: 1, warningCount: 0, errors: [{type: 'missing', nodeId: 'n', message: '缺少设备'}],
                    warnings: [], inspectedDeviceCount: 1, inspectedUrnCount: 0});
            case 'mijia_get_devices':
                return ok({count: 1, devices: [{did: 'lamp', name: '灯', online: true}]});
            case 'mijia_get_device':
                return ok({count: 1, notFound: [], devices: [{did: 'lamp', found: true, properties: []}]});
            case 'mijia_get_graphs':
                return ok({count: 1, graphs: [{id: 'g', name: '阅读', enable: true}]});
            case 'mijia_query_rules':
                return ok({scanned: 2, hits: [{graphId: 'g', name: '阅读', enable: true, lines: 'a onLoad'}], unreadableGraphs: ['missing']});
            case 'mijia_get_log':
                return ok(args.summary ? {total: 1, counts: {a: 1}} : {total: 1, lines: 'a'});
            case 'mijia_patch_graph':
                return ok({message: '预览', graphId: 'g', added: ['a'], hash, layoutHash});
            case 'mijia_get_variables':
                return ok({scope: 'global', count: 1, variables: [{id: 'a', value: 1}]});
            case 'mijia_create_graph':
                if (args.text) return ok({graphId: 'new', message: '已创建'});
                if (args.name === 'incomplete') return ok({message: 'missing graph ID'});
                return new Response('simulated lost receipt ' + token, {status: 404});
            default: assert.fail(params.name);
        }
    };
    const request = (path: string, body?: object) => new NextRequest('https://web.invalid/api/' + path,
        body ? {method: 'POST', body: JSON.stringify(body)} : undefined);
    const auth = () => login(request('auth', {passcode: '0'.repeat(6)}));
    process.env.MIJIA_ACCOUNT_FILE = process.cwd() + '/not-read-by-get';
    process.env.MIJIA_AUTO_LOGIN = '1';
    process.env.MIJIA_LIVE_GATEWAY = '1';
    const account = () => accountStatus(new NextRequest('https://web.invalid/api/account', {
        headers: {authorization: 'Bearer synthetic-browser'},
    }));
    backoff = 'retry';
    assert.deepEqual(await (await account()).json(), {enabled:true,status:'retrying',retryAfterSeconds:300});
    backoff = 'refused';
    assert.deepEqual(await (await account()).json(), {enabled:true,status:'stopped'});
    backoff = undefined;
    assert.equal((await (await chatStatus()).json()).connected, false);
    assert.equal((await auth()).status, 200);
    assert.equal((await auth()).status, 200);
    assert.equal(calls.filter(c => c.name === 'mijia_auth').length, 1);
    const [devices, graphs, status] = await Promise.all([deviceList(request('devices?room=r')), graphList(), chatStatus()]);
    assert.deepEqual((await devices.json()).devices, [{did: 'lamp', name: '灯', roomName: '客厅', roomId: 'r', online: true}]);
    assert.deepEqual((await graphs.json()).graphs, [{id: 'g', name: '阅读', enable: false, lastUpdateTime: 22}]);
    assert.deepEqual(await status.json(), {status: 'ok', native: true, connected: true, autoLogin: 'active'});
    assert.equal(initializations, 1);

    for (const bad of ['', 'NaN', '1.2', '-2', '0x10', '1&lastUpdateTime=2', '99999999999999999999']) {
        assert.equal((await remove(request('graphs?id=g&lastUpdateTime=' + bad))).status, 400);
    }
    const stale = await remove(request('graphs?id=g&lastUpdateTime=21'));
    for (const lastUpdateTime of [null, '', '22', false, -1, 1.5, 1e18]) {
        assert.equal((await toggle(request('graphs', {id: 'g', enable: true, lastUpdateTime}))).status, 400);
    }
    assert.ok(!calls.some(c => c.name === 'mijia_toggle_graph'));
    assert.equal((await stale.json()).success, false);
    assert.ok(!calls.some(c => c.name === 'mijia_delete_graph'));
    assert.equal((await toggle(request('graphs', {id: 'g', enable: true, lastUpdateTime: 22}))).status, 200);
    assert.deepEqual(calls.at(-1)?.arguments, {id: 'g', enable: true, baseHash: hash, baseLayoutHash: layoutHash});
    assert.equal((await remove(request('graphs?id=g&lastUpdateTime=22'))).status, 200);
    assert.deepEqual(calls.at(-1)?.arguments, {id: 'g', baseHash: hash, baseLayoutHash: layoutHash});

    const tools = createCoreTools(nativeGateway()!) as any;
    assert.deepEqual(Object.keys(tools).sort(), Object.keys(createCoreTools({} as GatewayClient)).sort());
    assert.ok(tools.patch_graph.parameters.jsonSchema.required.includes('baseHash'));
    const invalid = await tools.validate_graph.execute({id: 'g'});
    assert.equal(invalid.success, true);
    assert.equal(invalid.valid, false);
    assert.equal(invalid.errors[0].node, 'lamp');
    const legacy = await tools.validate_graph.execute({nodes: [], cfg: {id: 'draft'}});
    assert.deepEqual(legacy, {success: true, valid: true, message: '规则校验通过'});
    assert.deepEqual(calls.at(-1)?.arguments, {graph: {id: 'draft', nodes: [], cfg: {id: 'draft'}}});
    const report = await tools.validate_graph_capabilities.execute({id: 'g'});
    assert.equal(report.success, true);
    assert.equal(report.valid, false);
    assert.equal(report.errors[0].nodeId, 'n');
    assert.equal((await tools.get_devices.execute({})).data[0].did, 'lamp');
    assert.equal((await tools.get_device.execute({dids: ['lamp']})).data[0].found, true);
    assert.equal(calls.at(-1)?.arguments.detail, 'full');
    assert.equal(tools.get_device.parameters.jsonSchema.properties.detail.default, 'full');
    assert.equal((await tools.get_graphs.execute({})).data[0].name, '阅读');
    const query = await tools.query_rules.execute({device: 'lamp'});
    assert.deepEqual(query.data.unreadableGraphs, ['missing']);
    assert.equal(query.data.hits[0].graphId, 'g');
    assert.equal((await tools.get_log.execute({summary: true})).data.counts.a, 1);
    assert.equal((await tools.get_log.execute({})).data.lines, 'a');
    const draft = await tools.create_graph.execute({name: '阅读', text: 'a onLoad'});
    assert.equal(draft.data.graphId, 'new');
    assert.equal(draft.message, '已创建');
    const patch = {id: 'g', baseHash: hash, add: 'a onLoad', dryRun: true};
    assert.deepEqual((await tools.patch_graph.execute(patch)).data.added, ['a']);
    assert.deepEqual(calls.at(-1)?.arguments, patch);
    assert.equal((await tools.toggle_graph.execute({id: 'g', baseHash: hash, enable: false})).success, true);
    assert.equal((await tools.delete_graph.execute({id: 'g', baseHash: hash})).success, true);
    const incomplete = await tools.create_graph.execute({name: 'incomplete', nodes: []});
    assert.equal(incomplete.success, false);
    assert.match(incomplete.error, /不要重复提交/);
    const variables = await tools.get_variables.execute({scope: 'global'});
    assert.deepEqual(variables, {success: true, data: [{id: 'a', value: 1}]});
    assert.equal((await tools.call_gateway_api.execute({method: 'setGraph'})).success, false);
    assert.equal(calls.at(-1)?.name, 'mijia_get_variables');

    expired = true;
    assert.equal((await (await chatStatus()).json()).connected, true);
    assert.equal(initializations, 2);
    expired = true;
    assert.equal((await nativeGateway()!.devices()).lamp.online, true);
    assert.equal(initializations, 3);
    expired = true;
    assert.equal((await tools.get_devices.execute({})).data[0].did, 'lamp');
    assert.equal(initializations, 4);
    const missing = await tools.create_graph.execute({name: 'g', nodes: []});
    assert.equal(missing.success, false);
    assert.match(missing.error, /不要重复提交/);
    assert.doesNotMatch(missing.error, /synthetic/);
    assert.equal(calls.filter(c => c.name === 'mijia_create_graph' && c.arguments.name === 'g').length, 1);
    expired = true;
    await assert.rejects(nativeGateway()!.call('mijia_delete_graph', {id: 'no-retry'}));
    assert.equal(calls.filter(c => c.arguments.id === 'no-retry').length, 1);
}));

test('共享服务拒绝不完整回执，隐藏认证工具原始错误', async () => {
    const gateway = new NativeGateway(endpoint, token);
    const original = globalThis.fetch;
    try {
        globalThis.fetch = async (_input, init) => {
            if (init?.method === 'GET') return new Response(null, {status: 405});
            const {method, params, id} = JSON.parse(String(init?.body));
            if (method === 'notifications/initialized') return new Response(null, {status: 202});
            const result = method === 'initialize'
                ? {protocolVersion: '2025-06-18', capabilities: {tools: {}}, serverInfo: {name: 'test', version: '1'}}
                : {content: [{type: 'text', text: token}], isError: params.name === 'mijia_auth'};
            return Response.json({jsonrpc: '2.0', id, result});
        };
        await assert.rejects(gateway.call('mijia_auth', {}), /^Error: 认证失败，请检查共享服务的网关配置或重新获取登录码$/);
        await assert.rejects(gateway.call('mijia_create_graph'), /未确认操作结果/);
    } finally {
        globalThis.fetch = original;
    }
});
