import assert from 'node:assert/strict';
import test from 'node:test';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { Graph, GraphNode } from '../../src/core/types/graph';
import { clearMiotSpecCache, getDevice } from '../../src/core/tools/device';
import { validateGraphCapabilitiesWithGateway } from '../../src/core/tools/capabilityValidation';
import { withMcpLocale } from '../../src/i18n/mcp';
import { filterDeviceBySiids, formatDeviceDetailsMarkdown, formatDeviceSummaryMarkdown, summarizeDevice } from '../../src/mcp/utils';
import cases from '../fixtures/geek-editor.json';

function hub(devList: Record<string, object>): GatewayClient {
    return { async callApi(method: string) {
        assert.equal(method, 'getDevList');
        return { devList };
    } } as unknown as GatewayClient;
}

test('与 Rust 共用的编辑器筛选样本在设备详情和精简输出中一致', async (t) => {
    const original = globalThis.fetch;
    clearMiotSpecCache();
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    for (const row of cases) {
        globalThis.fetch = async () => Response.json(row.spec);
        const gateway = hub({ d: { urn: `urn:test:${row.name}`, name: 'Sample', ...row.flags } });
        const result = await getDevice(gateway, ['d']);
        assert.equal(result.success, true);
        const info = result.data?.[0];
        assert.ok(info, row.name);
        assert.deepEqual(info.geek, row.expected, row.name);
        assert.deepEqual(summarizeDevice(info).geek, row.expected, row.name);
        assert.equal(info.online, 'online' in row.flags ? Boolean(row.flags.online) : undefined, row.name);
    }
});

test('同规格设备共享只读定义，不共享编辑器状态。筛选服务时只显示该服务的能力', async (t) => {
    const original = globalThis.fetch;
    clearMiotSpecCache();
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    let requests = 0;
    globalThis.fetch = async () => {
        requests++;
        return Response.json({ services: [
            { iid: 2, description: 'Lamp', properties: [{ iid: 1, description: 'On', format: 'bool', access: ['notify', 'read', 'write'] }] },
            { iid: 3, description: 'Button', events: [{ iid: 1, description: 'Click', arguments: [] }] },
            { iid: 4, description: 'Voice', actions: [{ iid: 1, description: 'Stop', in: [] }] },
        ] });
    };
    const device = { name: 'Lamp', urn: 'urn:test:lamp', online: true, specV2Access: true, pushAvailable: true };
    const gateway = hub({ a: device, b: { ...device, pushAvailable: false }, c: { ...device, online: false }, d: { urn: device.urn } });
    const result = await getDevice(gateway, ['a', 'b', 'c', 'd']);
    assert.equal(result.success, true);
    assert.ok(result.data);
    const [a, b, c, d] = result.data;
    assert.equal(a.properties, b.properties);
    assert.ok(Object.isFrozen(a.properties?.[0].access));
    assert.equal(a.geek?.trigger, 'available');
    assert.equal(b.geek?.trigger, 'unavailable');
    assert.equal(b.geek?.set, 'available');
    assert.equal(c.geek?.query, 'unavailable');
    assert.equal(d.geek?.set, 'unknown');
    const click = filterDeviceBySiids(a, [3]);
    assert.deepEqual(click.geek, {
        trigger: 'available', query: 'unavailable', set: 'unavailable',
        action: 'unavailable', capture: 'unavailable', reasons: [],
    });
    assert.deepEqual(summarizeDevice(a, [3]).geek, click.geek);
    assert.equal(summarizeDevice(b, [3]).geek?.trigger, 'unavailable');
    assert.equal(summarizeDevice(a, [4]).geek?.action, 'available');
    assert.equal(summarizeDevice(a, [2]).geek?.action, 'unavailable');
    assert.equal(summarizeDevice(a, [999]).geek?.query, 'unavailable');
    assert.equal(a.geek?.capture, 'available');
    assert.match(withMcpLocale('en', () => formatDeviceSummaryMarkdown([summarizeDevice(b)])), /Geek Mode.*trigger unavailable.*disallows device reports/);
    assert.match(withMcpLocale('zh', () => formatDeviceDetailsMarkdown([b])), /极客版.*触发 不可选.*中枢未开放设备上报/);

    const node = (did: string, type: string): GraphNode => ({
        id: did + type, type, cfg: { urn: device.urn }, inputs: {}, outputs: {},
        props: { did, siid: 2, piid: 1, operator: '=', v1: true },
    });
    const nodes = [node('a', 'deviceInput'), node('b', 'deviceInput'), node('b', 'deviceGet'), node('c', 'deviceGet'), node('d', 'deviceInput')];
    const report = await validateGraphCapabilitiesWithGateway(gateway, { id: 'g', nodes, cfg: {} } as Graph);
    assert.equal(report.valid, true);
    assert.deepEqual(report.warnings.map(({ nodeId, type }) => [nodeId, type]), [
        ['bdeviceInput', 'geek_unavailable'], ['cdeviceGet', 'geek_unavailable'],
    ]);
    assert.equal(requests, 1);

    // 再次获取同一个 URN 的新规格时，旧索引不得泄漏到新校验中。
    clearMiotSpecCache();
    globalThis.fetch = async () => Response.json({ services: [{ iid: 2, description: 'New spec', properties: [] }] });
    const changed = await validateGraphCapabilitiesWithGateway(gateway, { id: 'g', nodes: [nodes[0]], cfg: {} } as Graph);
    assert.equal(changed.errors[0].type, 'unknown_property');
});

test('未读取到规格时保留未知状态，不把空列表当成不支持', async (t) => {
    const original = globalThis.fetch;
    clearMiotSpecCache();
    t.after(() => { globalThis.fetch = original; clearMiotSpecCache(); });
    globalThis.fetch = async () => new Response('down', { status: 503 });
    const flags = { online: true, specV2Access: true, pushAvailable: true };
    const gateway = hub({ missing: flags, failed: { ...flags, urn: 'urn:test:broken' } });
    const result = await getDevice(gateway, ['missing', 'failed']);
    assert.equal(result.success, true);
    assert.equal(result.data?.length, 2);
    for (const info of result.data!) {
        assert.deepEqual(summarizeDevice(info, [2]).geek, {
            trigger: 'unknown', query: 'unknown', set: 'unknown', action: 'unknown', capture: 'unknown', reasons: ['spec_unavailable'],
        });
    }
});
