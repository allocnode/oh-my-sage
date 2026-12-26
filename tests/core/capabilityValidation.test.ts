import assert from 'node:assert/strict';
import test from 'node:test';
import type { GatewayClient } from '../../src/core/gateway/client';
import type { Graph, GraphNode } from '../../src/core/types/graph';
import { validateGraphCapabilities, validateGraphCapabilitiesWithGateway } from '../../src/core/tools/capabilityValidation';
import { clearMiotSpecCache } from '../../src/core/tools/device';

test('未声明 range 也要检查整数边界、between 两端、重复动作参数和未声明的类型', () => {
    const value = { siid: 2, piid: 1, desc: 'Level', dtype: 'uint8', access: ['read', 'write'] };
    const device = {
        urn: 'urn:test:limits', properties: [value, { ...value, piid: 2, dtype: 'unknown' }, { ...value, piid: 3, dtype: 'uint64' }], events: [],
        actions: [{ siid: 3, aiid: 4, desc: 'Set', in: [value] }],
    };
    const devices = new Map([['lamp', device]]);
    const check = (type: string, props: GraphNode['props']) => validateGraphCapabilities([{
        id: 'n', type, cfg: { urn: device.urn }, props: { did: 'lamp', siid: 2, ...props }, inputs: {}, outputs: {},
    }], devices).errors.map((e) => e.type);
    for (const target of [-1, 256, 1.5]) {
        assert.deepEqual(check('deviceOutput', { piid: 1, value: target }), ['action_input_type']);
        assert.deepEqual(check('deviceGet', { piid: 1, operator: 'include', v1: [target] }), ['value_type']);
    }
    assert.deepEqual(check('deviceGet', { piid: 1, operator: 'between', v1: 2 }), ['range_between']);
    assert.deepEqual(check('deviceGet', { piid: 1, operator: 'between', v1: 2, v2: 1 }), ['range_order']);
    assert.deepEqual(check('deviceGet', { piid: 1, operator: 'between', v1: 0, v2: 256 }), ['value_type']);
    assert.deepEqual(check('deviceGet', { piid: 1, operator: 'between', v1: 0, v2: 255 }), []);
    assert.deepEqual(check('deviceGet', { piid: 1, operator: 'foo', v1: 1 }), ['invalid_operator']);
    assert.deepEqual(check('deviceOutput', { piid: 2, value: 0 }), ['unknown_property_type']);
    assert.deepEqual(check('deviceOutput', { piid: 3, value: Number.MAX_SAFE_INTEGER }), []);
    for (const n of [-1, 2.5, Number.MAX_SAFE_INTEGER + 1]) {
        assert.deepEqual(check('deviceOutput', { piid: 3, value: n }), ['action_input_type']);
    }
    const param = { piid: 1, value: 5 };
    assert.deepEqual(check('deviceOutput', { siid: 3, aiid: 4, ins: [param, param] }), ['duplicate_action_input']);
});

test('无参数事件只能触发，有参数的事件也必须指定要捕获的值', () => {
    const urn = 'urn:test:press';
    const model = {
        urn, properties: [], actions: [],
        events: [
            { siid: 2, eiid: 1, desc: 'Click', arguments: [] },
            { siid: 2, eiid: 2, desc: 'Press', arguments: [{ siid: 2, piid: 1, dtype: 'uint8', desc: 'Button', access: [] }] },
        ],
    };
    for (const eiid of [1, 2]) {
        const device = new Map([['switch', model]]);
        const node = { id: 'n', cfg: { urn }, inputs: {}, outputs: {}, props: { did: 'switch', siid: 2, eiid, arguments: [] } };
        assert.equal(validateGraphCapabilities([{ ...node, type: 'deviceInput' }], device).valid, true);
        const result = validateGraphCapabilities([{ ...node, type: 'deviceInputSetVar' }], device);
        assert.equal(result.errors[0].type, 'missing_event_arguments');
    }
});

test('枚举字段比较必须用 include', () => {
    const device = {
        urn: 'urn:test:motion',
        properties: [{ siid: 2, piid: 2, desc: 'No Motion Duration', dtype: 'uint16', access: ['read', 'notify'], unit: 'minutes', list: [{ value: 2, description: '2 Minutes' }, { value: 5, description: '5 Minutes' }] }],
        events: [],
        actions: [],
    };
    const base = { id: 'n1', type: 'deviceGet', cfg: { urn: 'urn:test:motion' }, inputs: { input: null }, outputs: { output: [], output2: [] } };
    const invalid = validateGraphCapabilities([{ ...base, props: { did: 'sensor', siid: 2, piid: 2, dtype: 'int', operator: '>=', v1: 50 } }], new Map([['sensor', device]]));
    assert.equal(invalid.valid, false);
    assert.match(invalid.errors[0].message, /枚举字段/);
    const valid = validateGraphCapabilities([{ ...base, props: { did: 'sensor', siid: 2, piid: 2, dtype: 'int', operator: 'include', v1: [2] } }], new Map([['sensor', device]]));
    assert.equal(valid.valid, true);
});

test('动作输入按参数类型校验常量与变量', () => {
    const speaker = {
        urn: 'urn:test:speaker',
        properties: [],
        events: [],
        actions: [{ siid: 7, aiid: 3, desc: 'Play Text', in: [{ siid: 7, piid: 1, desc: 'Text Content', dtype: 'string', access: [] }] }],
    };
    const playText = { id: 'tts', type: 'deviceOutput', cfg: { urn: 'urn:test:speaker' }, props: { did: 'speaker', siid: 7, aiid: 3, ins: [{ piid: 1, value: 'Close the fridge door.' }] }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([playText], new Map([['speaker', speaker]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...playText, props: { ...playText.props, aiid: 99 } }], new Map([['speaker', speaker]])).valid, false);
    assert.equal(validateGraphCapabilities([{ ...playText, props: { ...playText.props, ins: [{ piid: 1, value: 123 }] } }], new Map([['speaker', speaker]])).valid, false);
    assert.equal(validateGraphCapabilities([{ ...playText, props: { ...playText.props, ins: [{ piid: 1, id: 'messageVar', scope: 'R1', dtype: 'string' }] } }], new Map([['speaker', speaker]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...playText, props: { ...playText.props, ins: [{ piid: 1, id: 'messageVar', scope: 'R1', dtype: 'number' }] } }], new Map([['speaker', speaker]])).valid, false);
});

// 动作输入包含枚举或范围参数时，单个标量值有效（不得要求 operator=include）
test('动作的枚举与范围参数接受单个标量值', () => {
    const lamp = {
        urn: 'urn:test:lamp',
        properties: [],
        events: [],
        actions: [{ siid: 3, aiid: 15, desc: 'Apply Scene', in: [{ siid: 3, piid: 9, desc: 'Scene', dtype: 'uint8', access: [], list: [{ value: 5, description: 'Reading' }, { value: 6, description: 'Working' }] }] }, { siid: 3, aiid: 2, desc: 'Delay Off', in: [{ siid: 3, piid: 2, desc: 'Minutes', dtype: 'uint8', access: [], range: { min: 1, max: 60, step: 1 } }] }],
    };
    const lampMap = new Map([['lamp', lamp]]);
    const scene = { id: 's', type: 'deviceOutput', cfg: { urn: 'urn:test:lamp' }, props: { did: 'lamp', siid: 3, aiid: 15, ins: [{ piid: 9, value: 5 }] }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([scene], lampMap).valid, true);
    assert.equal(validateGraphCapabilities([{ ...scene, props: { ...scene.props, ins: [{ piid: 9, value: 99 }] } }], lampMap).valid, false);
    const delay = { id: 'd', type: 'deviceOutput', cfg: { urn: 'urn:test:lamp' }, props: { did: 'lamp', siid: 3, aiid: 2, ins: [{ piid: 2, value: 10 }] }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([delay], lampMap).valid, true);
    assert.equal(validateGraphCapabilities([{ ...delay, props: { ...delay.props, ins: [{ piid: 2, value: 999 }] } }], lampMap).valid, false);
});

test('动态写属性校验变量范围与作用域', () => {
    const volumeDevice = {
        urn: 'urn:test:speaker',
        properties: [{ siid: 2, piid: 1, desc: 'Volume', dtype: 'uint8', access: ['read', 'write'], range: { min: 5, max: 100, step: 1 } }],
        events: [],
        actions: [],
    };
    const dynamicVolume = { id: 'volume', type: 'deviceOutput', cfg: { urn: 'urn:test:speaker' }, props: { did: 'speaker', siid: 2, piid: 1, id: 'volumeVar', scope: 'R1', dtype: 'number', min: 5, max: 100, step: 1 }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([dynamicVolume], new Map([['speaker', volumeDevice]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...dynamicVolume, props: { ...dynamicVolume.props, max: 200 } }], new Map([['speaker', volumeDevice]])).valid, false);
    assert.equal(validateGraphCapabilities([{ ...dynamicVolume, props: { ...dynamicVolume.props, scope: undefined } }], new Map([['speaker', volumeDevice]])).valid, false);
});

test('写属性常量按布尔与枚举类型校验', () => {
    const boolDevice = { urn: 'urn:test:switch', properties: [{ siid: 2, piid: 1, desc: 'Power', dtype: 'bool', access: ['write'] }], events: [], actions: [] };
    const boolOutput = { id: 'power', type: 'deviceOutput', cfg: { urn: 'urn:test:switch' }, props: { did: 'switch', siid: 2, piid: 1, value: true }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([boolOutput], new Map([['switch', boolDevice]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...boolOutput, props: { ...boolOutput.props, value: 'true' } }], new Map([['switch', boolDevice]])).valid, false);

    const enumDevice = { urn: 'urn:test:fan', properties: [{ siid: 2, piid: 2, desc: 'Mode', dtype: 'uint8', access: ['write'], list: [{ value: 1, description: 'Auto' }, { value: 2, description: 'Silent' }] }], events: [], actions: [] };
    const enumOutput = { id: 'mode', type: 'deviceOutput', cfg: { urn: 'urn:test:fan' }, props: { did: 'fan', siid: 2, piid: 2, value: 1 }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([enumOutput], new Map([['fan', enumDevice]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...enumOutput, props: { ...enumOutput.props, value: 9 } }], new Map([['fan', enumDevice]])).valid, false);
});

test('事件存变量校验参数 piid、类型与重复', () => {
    const lock = {
        urn: 'urn:test:lock',
        properties: [],
        events: [{ siid: 4, eiid: 1, desc: 'Unlocked', arguments: [{ siid: 4, piid: 1, desc: 'Method', dtype: 'uint8', access: [] }] }],
        actions: [],
    };
    const eventSetVar = { id: 'eventVar', type: 'deviceInputSetVar', cfg: { urn: 'urn:test:lock' }, props: { did: 'lock', siid: 4, eiid: 1, arguments: [{ piid: 1, dtype: 'number', scope: 'R1', id: 'method' }] }, inputs: {}, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([eventSetVar], new Map([['lock', lock]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...eventSetVar, props: { ...eventSetVar.props, arguments: [{ piid: 2, dtype: 'number', scope: 'R1', id: 'method' }] } }], new Map([['lock', lock]])).valid, false);
    assert.equal(validateGraphCapabilities([{ ...eventSetVar, props: { ...eventSetVar.props, arguments: [{ piid: 1, dtype: 'string', scope: 'R1', id: 'method' }] } }], new Map([['lock', lock]])).valid, false);
    assert.equal(validateGraphCapabilities([{ ...eventSetVar, props: { ...eventSetVar.props, arguments: [{ piid: 1, dtype: 'number', scope: 'R1', id: 'method' }, { piid: 1, dtype: 'number', scope: 'R1', id: 'method2' }] } }], new Map([['lock', lock]])).valid, false);
});

test('缺少 URN 或 Spec 读取失败的设备只在整图层面报一次，不再逐节点报找不到设备', async () => {
    clearMiotSpecCache();
    const original = globalThis.fetch;
    globalThis.fetch = (async () => new Response('down', { status: 503 })) as typeof fetch;
    try {
        const gateway = {
            async callApi(method: string): Promise<unknown> {
                if (method === 'getDevList') return { devList: { lamp: { name: '灯', urn: 'urn:test:broken', online: true } } };
                throw new Error(`意外的方法 ${method}`);
            },
        } as unknown as GatewayClient;
        const node = (id: string, did: string): GraphNode => ({ id, type: 'deviceOutput', cfg: { name: 'deviceOutput', version: 1, urn: 'urn:test:broken' }, props: { did, siid: 2, piid: 1, value: true }, inputs: { trigger: null }, outputs: { output: [] } });
        const report = await validateGraphCapabilitiesWithGateway(gateway, { id: '1', nodes: [node('a', 'lamp'), node('b', 'lamp'), node('c', 'ghost')], cfg: {} } as unknown as Graph);
        assert.equal(report.valid, false);
        assert.deepEqual(report.errors.map((item) => item.type).sort(), ['spec_unavailable', 'unknown_device']);
        assert.equal(report.errors.some((item) => /找不到设备/.test(item.message)), false);
    } finally {
        globalThis.fetch = original;
        clearMiotSpecCache();
    }
});
test('节点缺少 props 时判为无效且不抛错', async () => {
    const gateway = {
        async callApi(method: string): Promise<unknown> {
            if (method === 'getDevList') return { devList: {} };
            return {};
        },
    } as unknown as GatewayClient;
    const graph = { id: 'g', cfg: {}, nodes: [{ id: 'bad', type: 'deviceOutput', cfg: {}, inputs: {}, outputs: {} }] } as unknown as Graph;
    const report = await validateGraphCapabilitiesWithGateway(gateway, graph);
    assert.equal(report.valid, false);
    assert.equal(report.errors[0].type, 'missing_props');
    const local = validateGraphCapabilities([{ id: 'v', type: 'varSetNumber', cfg: {}, inputs: {}, outputs: {} } as unknown as GraphNode], new Map());
    assert.equal(local.valid, false);
    assert.equal(local.errors[0].type, 'missing_props');
});

test('范围 step 不是正数时只检查上下限', () => {
    const device = {
        urn: 'urn:test:fan',
        properties: [{ siid: 2, piid: 3, desc: 'Speed', dtype: 'uint8', access: ['read', 'write'], range: { min: 1, max: 10, step: 0 } }],
        events: [],
        actions: [],
    };
    const node = { id: 'set', type: 'deviceOutput', cfg: { urn: 'urn:test:fan' }, props: { did: 'fan', siid: 2, piid: 3, value: 7 }, inputs: { trigger: null }, outputs: { output: [] } };
    assert.equal(validateGraphCapabilities([node], new Map([['fan', device]])).valid, true);
    assert.equal(validateGraphCapabilities([{ ...node, props: { ...node.props, value: 11 } }], new Map([['fan', device]])).valid, false);
});

test('同型号设备仅 URN 版本号不同时降级为 warning 并继续校验能力', () => {
    const device = {
        urn: 'urn:miot-spec-v2:device:light:0000A001:xiaomi-ceil01:3:0000C802',
        properties: [
            { siid: 2, piid: 1, desc: 'Switch Status', dtype: 'bool', access: ['read', 'write', 'notify'] },
            { siid: 2, piid: 2, desc: 'Brightness', dtype: 'uint8', access: ['read', 'write', 'notify'], range: { min: 1, max: 100, step: 1 } },
        ],
        events: [],
        actions: [],
    };
    const devices = new Map([['lamp1', device]]);
    const baseNode = {
        id: 'turnOn',
        type: 'deviceOutput',
        cfg: { urn: 'urn:miot-spec-v2:device:light:0000A001:xiaomi-ceil01:2:0000C802' },
        inputs: { trigger: null },
        outputs: { output: [] },
    };

    // 属性与值在当前 Spec 下仍兼容：通过校验并给出 urn_mismatch warning
    const compat = validateGraphCapabilities([{ ...baseNode, props: { did: 'lamp1', siid: 2, piid: 1, value: true } }], devices);
    assert.equal(compat.valid, true);
    assert.equal(compat.errors.length, 0);
    assert.equal(compat.warnings.length, 1);
    assert.equal(compat.warnings[0].type, 'urn_mismatch');
    assert.equal(compat.warnings[0].level, 'warn');
    assert.match(compat.warnings[0].message, /xiaomi-ceil01:2:0000C802/);
    assert.match(compat.warnings[0].message, /xiaomi-ceil01:3:0000C802/);

    // 不带后缀的标准 7 段 URN 仅版本号不同同样降级为 warning
    const sevenPartDevice = { ...device, urn: 'urn:miot-spec-v2:device:light:0000A001:xiaomi-ceil01:3' };
    const sevenPartNode = { ...baseNode, cfg: { urn: 'urn:miot-spec-v2:device:light:0000A001:xiaomi-ceil01:2' }, props: { did: 'lamp1', siid: 2, piid: 1, value: true } };
    const sevenPartReport = validateGraphCapabilities([sevenPartNode], new Map([['lamp1', sevenPartDevice]]));
    assert.equal(sevenPartReport.valid, true);
    assert.equal(sevenPartReport.warnings.length, 1);
    assert.equal(sevenPartReport.warnings[0].type, 'urn_mismatch');

    // 版本号不同且后续属性值不兼容：不再跳过能力校验，应报出具体越界错误
    const outOfRange = validateGraphCapabilities([{ ...baseNode, props: { did: 'lamp1', siid: 2, piid: 2, value: 200 } }], devices);
    assert.equal(outOfRange.valid, false);
    assert.equal(outOfRange.warnings.length, 1);
    assert.equal(outOfRange.errors.some((item) => item.type === 'action_input_range'), true);

    // 不同设备型号或缺失 URN：仍作为 error 拦截
    const wrongModel = validateGraphCapabilities([{
        ...baseNode,
        cfg: { urn: 'urn:miot-spec-v2:device:light:0000A001:xiaomi-other01:3:0000C802' },
        props: { did: 'lamp1', siid: 2, piid: 1, value: true },
    }], devices);
    assert.equal(wrongModel.valid, false);
    assert.equal(wrongModel.errors[0].type, 'urn_mismatch');
    assert.equal(wrongModel.errors[0].level, 'error');
    assert.match(wrongModel.errors[0].message, /xiaomi-other01:3:0000C802/);

    const missingUrn = validateGraphCapabilities([{
        ...baseNode,
        cfg: {},
        props: { did: 'lamp1', siid: 2, piid: 1, value: true },
    }], devices);
    assert.equal(missingUrn.valid, false);
    assert.equal(missingUrn.errors[0].type, 'urn_mismatch');
    assert.equal(missingUrn.errors[0].level, 'error');
});
