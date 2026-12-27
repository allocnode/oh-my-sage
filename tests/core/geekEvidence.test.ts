import assert from 'node:assert/strict';
import test from 'node:test';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { GatewayManager } from '../../src/core/gateway/manager';
import { createServer } from '../../src/mcp/server';
import { clearMiotSpecCache, getDevice, normalizeMiotSpec } from '../../src/core/tools/device';
import { describeEvidence } from '../../src/core/tools/deviceCards';
import { getGraphLog } from '../../src/core/tools/graphText';
import { withMcpLocale } from '../../src/i18n/mcp';
import { filterDeviceBySiids, formatDeviceDetailsMarkdown, formatDeviceSummaryMarkdown, summarizeDevice } from '../../src/mcp/utils';
import sample from '../fixtures/geek-evidence.json';
import logs from '../fixtures/geek-log.json';

test('服务和条目的命名空间共同决定分组，即使设备离线也不改变分组', () => {
    for (const row of sample.visibilityCases) {
        const spec = {services: [{iid: 2, description: 'Light', type: row.service,
            properties: [{iid: 1, description: 'On', type: row.property, format: 'bool', access: ['read']}],
        }]};
        const result = describeEvidence(spec, normalizeMiotSpec(spec), 'urn:test:light', {
            trigger: 'unavailable', capture: 'unavailable', query: 'unavailable',
            set: 'unavailable', action: 'unavailable', reasons: ['offline'],
        });
        assert.equal(result.items[0].visibility, row.expected);
        assert.equal(result.items[0].editor, 'unavailable');
        assert.deepEqual(result.items[0].cards, []);
    }
});

test('与 Rust 对照原始规格、逐项可选性、已保存引用和未读到的规则', async (t) => {
    const original = globalThis.fetch;
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    clearMiotSpecCache();
    let requests = 0;
    globalThis.fetch = async () => {
        requests++;
        return Response.json(sample.spec);
    };
    const calls: string[] = [];
    const gateway = { async callApi(method: string, args: { id?: string }) {
        calls.push(method);
        if (method === 'getDevList') return { devList: {
            d: sample.device,
            d2: { ...sample.device, pushAvailable: false },
            d3: { ...sample.device, online: undefined },
            d4: { ...sample.device, pushAvailable: undefined },
            d5: { ...sample.device, specV2Access: undefined, pushAvailable: false },
            d6: { ...sample.device, online: false, specV2Access: undefined },
            d7: { ...sample.device, specV2Access: false, pushAvailable: undefined },
        } };
        if (method === 'getGraphList') return sample.graphs.map(({id}) => ({id}));
        if (method === 'getGraph') return sample.graphs.find((row) => row.id === args.id);
        throw Error(method);
    } } as unknown as GatewayClient;
    const ordinary = await getDevice(gateway, ['d']);
    assert.ok(ordinary.success && ordinary.data);
    assert.deepEqual(calls, ['getDevList']);
    assert.equal(ordinary.data[0].evidence, undefined);
    const result = await getDevice(gateway, ['d', 'd2', 'd3', 'd4', 'd5', 'd6', 'd7'], true);
    assert.ok(result.success && result.data);
    assert.deepEqual(calls, ['getDevList', 'getGraphList', 'getGraph', 'getGraph']);
    assert.equal(requests, 1);
    assert.deepEqual(result.evidenceScan, sample.evidenceScan);
    const [d, d2, d3, d4, d5, d6, d7] = result.data;
    assert.deepEqual(d.evidence, sample.expected);
    assert.deepEqual(summarizeDevice(d).evidence, sample.expected);
    const metadata = filterDeviceBySiids(d, [7]);
    assert.deepEqual(metadata.evidence?.summary, {declared: 1, eligible: 0, unavailable: 1, stored: 0, unknown: 0});
    assert.deepEqual(metadata.properties, []);
    assert.deepEqual(summarizeDevice(d, [7]).evidence, metadata.evidence);
    assert.equal(d2.evidence?.items[2].editor, 'available');
    assert.deepEqual(d2.evidence?.items[2].cards, ['deviceGet', 'deviceGetSetVar', 'deviceOutput']);
    assert.deepEqual(d2.evidence?.items[2].reasons, ['no_push']);
    assert.deepEqual(d2.evidence?.items[2].stored, [{graphId: 'g', nodeId: 'other', type: 'deviceGet'}]);
    assert.equal(d2.evidence?.items[5].editor, 'unavailable');
    assert.deepEqual(d3.evidence?.items[2].reasons, ['online_unknown']);
    assert.equal(d3.evidence?.summary.unknown, 5);
    assert.deepEqual(d3.evidence?.items[2].cards, []);
    assert.deepEqual(d3.evidence?.items[2].unconfirmedCards, sample.expected.items[2].cards);
    assert.equal(d3.evidence?.items[0].unconfirmedCards, undefined);
    assert.equal(d4.evidence?.items[2].editor, 'available');
    assert.deepEqual(d4.evidence?.items[2].cards, d2.evidence?.items[2].cards);
    assert.deepEqual(d4.evidence?.items[2].unconfirmedCards, ['deviceInput', 'deviceInputSetVar']);
    assert.deepEqual(d5.evidence?.items[2].unconfirmedCards, d2.evidence?.items[2].cards);
    assert.equal(d5.evidence?.items[5].unconfirmedCards, undefined);
    for (const blocked of [d2, d6, d7]) {
        assert.ok(blocked.evidence?.items.every((item) => !item.unconfirmedCards));
    }
    assert.match(withMcpLocale('en', () => formatDeviceDetailsMarkdown([d4])), /Unconfirmed deviceInput,deviceInputSetVar/);
    assert.match(withMcpLocale('zh', () => formatDeviceSummaryMarkdown([summarizeDevice(d4)])), /待验证 deviceInput,deviceInputSetVar/);
    assert.match(withMcpLocale('en', () => formatDeviceDetailsMarkdown([d])), /10 declared, 5 eligible/);
    assert.match(withMcpLocale('zh', () => formatDeviceSummaryMarkdown([summarizeDevice(d)])), /10\.2 Camera-Active .*g\/p/);
});

test('缺少设备规格时标注单台错误，保留同批的正常设备', async (t) => {
    const original = globalThis.fetch;
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    clearMiotSpecCache();
    let fetches = 0;
    globalThis.fetch = async () => { fetches++; return Response.json(sample.spec); };
    const gateway = {async callApi(method: string) {
        if (method === 'getDevList') return {devList: {
            d: sample.device, empty: {...sample.device, urn: '  '}, absent: {...sample.device, urn: undefined},
        }};
        return [];
    }} as unknown as GatewayClient;
    const result = await getDevice(gateway, ['absent', 'empty', 'd'], true);
    assert.ok(result.success && result.data);
    assert.equal(fetches, 1);
    assert.match(result.data[0].specError ?? '', /URN/);
    assert.match(result.data[1].specError ?? '', /URN/);
    assert.equal(result.data[2].specError, undefined);
    assert.ok(result.data[2].evidence?.items.length);
});

test('读取规则列表失败时不把未扫描误报为未引用，hex 属性不能作为变量值', async (t) => {
    const original = globalThis.fetch;
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    clearMiotSpecCache();
    globalThis.fetch = async () => Response.json({ services: [
        { iid: 2, description: 'Display', properties: [{iid: 1, description: 'Palette', format: 'hex', access: ['read', 'notify']}] },
    ] });
    const gateway = { async callApi(method: string) {
        if (method === 'getDevList') return {devList: { d: sample.device }};
        throw new Error('graph list unavailable');
    } } as unknown as GatewayClient;
    const result = await getDevice(gateway, ['d'], true);
    assert.ok(result.success && result.data);
    assert.deepEqual(result.evidenceScan, { complete: false, scanned: 0, skipped: [] });
    assert.deepEqual(result.data[0].evidence?.items[0].cards, ['deviceInput', 'deviceGet']);
    assert.equal(result.data[0].geek?.capture, 'unavailable');
});

test('与 Rust 共享日志计数。精确区分连线、取值、成功和失败标记', async (t) => {
    t.mock.method(Date, 'now', () => logs.now);
    const gateway = { async callApi(method: string) {
        assert.equal(method, 'getLog');
        return logs.lines.join('\r\n');
    } } as unknown as GatewayClient;
    const result = await getGraphLog(gateway, logs.query);
    assert.ok(result.success);
    assert.deepEqual(result.data, logs.expected);
    const detail = await getGraphLog(gateway, {...logs.query, summary: false});
    assert.ok(detail.success);
    assert.equal(detail.data?.total, 1);
    assert.equal(detail.data?.activity, undefined);
});

test('MCP accepts opt-in evidence, rejects local reads on TypeScript and preserves the summary schema', async (t) => {
    const original = globalThis.fetch;
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    clearMiotSpecCache();
    globalThis.fetch = async () => Response.json(sample.spec);
    const calls: string[] = [];
    const gateway = { async callApi(method: string) {
        calls.push(method);
        if (method === 'getDevList') return { devList: { d: sample.device } };
        if (method === 'getGraphList') return [];
        if (method === 'getLog') return '3|' + Date.now() + '|i|demo|output|success';
        throw Error(method);
    } };
    const server = createServer({}, { gateway, ensureConnected() {}, isConnected: () => true } as unknown as GatewayManager);
    const client = new Client({name: 'evidence-test', version: '0'});
    const [request, response] = InMemoryTransport.createLinkedPair();
    try {
        await Promise.all([server.connect(response), client.connect(request)]);
        const inspect = (local: boolean) => client.callTool({ name: 'mijia_get_device',
            arguments: { dids: ['d'], siids: [7], evidence: true, local } });
        const denied = await inspect(true);
        assert.equal(denied.isError, true);
        assert.match(JSON.stringify(denied.content), /Rust/);
        assert.deepEqual(calls, []);
        const evidence = await inspect(false);
        assert.notEqual(evidence.isError, true);
        assert.deepEqual((evidence.structuredContent as Record<string, unknown>).evidenceScan, {complete: true, scanned: 0, skipped: []});
        assert.match(JSON.stringify(evidence.content), /device_information/);
        const activity = await client.callTool({name: 'mijia_get_log', arguments: {summary: true}});
        assert.deepEqual(activity.structuredContent, {
            total: 0, counts: {},
            activity: {'demo/output': {incoming: 0, outgoing: 0, values: 0, success: 1, failure: 0}},
        });
        assert.deepEqual(calls, ['getDevList', 'getGraphList', 'getLog']);
    } finally {
        await client.close();
        await server.close();
    }
});
