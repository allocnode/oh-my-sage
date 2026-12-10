import assert from 'node:assert/strict';
import test from 'node:test';
import { ConfigError, getConfig, normalizeGatewayUrl } from '../../src/mcp/config';

// 无 gateway_url 参数、无环境变量时，getConfig 返回空字符串（不再回退到硬编码 IP）
test('getConfig 的网关地址：参数优先，其次环境变量，缺省为空', () => {
    const saved = process.env.GATEWAY_URL;
    try {
        delete process.env.GATEWAY_URL;
        assert.equal(getConfig().gatewayUrl, '', '缺省时不应返回硬编码默认地址');
        assert.equal(getConfig({ gatewayUrl: 'http://10.0.0.1' }).gatewayUrl, 'http://10.0.0.1', '应优先使用传入参数');
        process.env.GATEWAY_URL = 'http://10.0.0.2';
        assert.equal(getConfig().gatewayUrl, 'http://10.0.0.2', '应使用环境变量');
    } finally {
        if (saved === undefined) delete process.env.GATEWAY_URL; else process.env.GATEWAY_URL = saved;
    }
});

test('getConfig 的握手超时默认 10 秒，可由参数覆盖；不再有未使用的 apiTimeout', () => {
    const config = getConfig();
    assert.equal(config.connectTimeout, 10000);
    assert.equal(getConfig({ connectTimeout: 2500 }).connectTimeout, 2500);
    assert.deepEqual(Object.keys(config).sort(), ['connectTimeout', 'gatewayUrl']);
});

test('normalizeGatewayUrl：http/https 原样保留，纯 IPv4 自动补 http://，其他写法报错并指出变量名', () => {
    assert.equal(normalizeGatewayUrl(''), '');
    assert.equal(normalizeGatewayUrl('  '), '');
    assert.equal(normalizeGatewayUrl('http://10.0.0.1'), 'http://10.0.0.1');
    assert.equal(normalizeGatewayUrl('https://gw.example:8443/base'), 'https://gw.example:8443/base');
    assert.equal(normalizeGatewayUrl('10.0.0.1'), 'http://10.0.0.1');
    assert.equal(normalizeGatewayUrl('10.0.0.1:8080/'), 'http://10.0.0.1:8080');
    for (const bad of ['gateway.local:80', 'gateway.local', 'ws://10.0.0.1', 'http://', '300.0.0.1', '10.0.0.1:99999', 'http//10.0.0.1']) {
        assert.throws(() => normalizeGatewayUrl(bad), (error: unknown) => error instanceof ConfigError && /^GATEWAY_URL 无效/.test(error.message) && error.message.includes('http://<网关 IP>'), bad);
    }
});

test('getConfig 对格式错误的环境变量或参数抛出 ConfigError', () => {
    const saved = process.env.GATEWAY_URL;
    try {
        process.env.GATEWAY_URL = 'gateway.local:80';
        assert.throws(() => getConfig(), ConfigError);
        process.env.GATEWAY_URL = '10.0.0.3';
        assert.equal(getConfig().gatewayUrl, 'http://10.0.0.3');
        assert.throws(() => getConfig({ gatewayUrl: 'nope' }), /gatewayUrl 无效/);
    } finally {
        if (saved === undefined) delete process.env.GATEWAY_URL; else process.env.GATEWAY_URL = saved;
    }
});
