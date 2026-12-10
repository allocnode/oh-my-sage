import assert from 'node:assert/strict';
import test from 'node:test';
import { formatDeviceDetailsMarkdown } from '../../src/mcp/utils';

test('Markdown 展示事件 ID 和参数取值', () => {
    const markdown = formatDeviceDetailsMarkdown([{
        name: '测试双键',
        did: 'dev1',
        triggers: [{
            desc: 'remote-control-click',
            type: 'event',
            siid: 3,
            eiid: 1012,
            arguments: [{
                piid: 1,
                desc: 'button-id',
                dtype: 'uint8',
                list: [{ value: 1, description: 'left' }],
            }],
        }],
    }]);

    assert.match(markdown, /siid=3, eiid=1012/);
    assert.match(markdown, /参数 piid=1: button-id, uint8/);
    assert.match(markdown, /left/);
});

test('Markdown 对不存在的设备ID给出明确提示，不伪装成离线设备', () => {
    const markdown = formatDeviceDetailsMarkdown([{
        name: '',
        did: 'missingDev',
        found: false,
        model: '',
        modelName: '',
        online: false,
        roomName: '',
    }]);

    assert.match(markdown, /不存在该设备ID/);
    assert.match(markdown, /这不是「设备离线」/);
    assert.doesNotMatch(markdown, /\[离线\]/, '不得渲染成普通离线设备');
    assert.doesNotMatch(markdown, /型号: 未知/, '不得渲染出会被误读为真实设备的占位型号');
});

test('Markdown 展示单位、取值列表、范围、动作参数与 URN', () => {
    const output = formatDeviceDetailsMarkdown([{
        did: 'sensor-1',
        name: 'Motion Sensor',
        urn: 'urn:miot-spec-v2:device:motion-sensor:0000A014:lumi-bmgl01:1',
        properties: [{
            siid: 2, piid: 2, desc: 'Motion Sensor-No Motion Duration', dtype: 'uint16',
            access: ['read', 'notify'], unit: 'minutes', list: [{ value: 2, description: '2 Minutes' }],
        }],
        events: [{ siid: 2, eiid: 1, desc: 'Motion Sensor-Motion Detected', arguments: [] }],
        actions: [{
            siid: 2, aiid: 1, desc: 'Light-Set Brightness', type: 'action',
            in: [{ siid: 2, piid: 3, desc: 'Light-Brightness', dtype: 'uint8', access: ['write'], range: { min: 1, max: 100, step: 1 } }],
        }],
    }]);

    assert.match(output, /unit=minutes/);
    assert.match(output, /values=\[{"value":2,"description":"2 Minutes"}\]/);
    assert.match(output, /range=\{"min":1,"max":100,"step":1\}/);
    assert.match(output, /参数 piid=3: Light-Brightness/);
    assert.match(output, /- URN: urn:miot-spec-v2:device:motion-sensor:0000A014:lumi-bmgl01:1/);

    const withoutUrn = formatDeviceDetailsMarkdown([{ did: 'plain-1', name: 'Plain Device' }]);
    assert.match(withoutUrn, /- URN: 未知/);
});