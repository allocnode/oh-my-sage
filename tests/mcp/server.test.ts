import assert from 'node:assert/strict';
import test from 'node:test';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import type { GatewayConnectOptions, GatewayManager } from '../../src/core/gateway/manager';
import { createServer } from '../../src/mcp/server';

/** 只记录登录参数的替身管理器，不连接真实网关 */
function recordingManager(): GatewayManager & { calls: Array<{ url?: string; options?: GatewayConnectOptions }> } {
    return {
        calls: [],
        gateway: null,
        isConnected() { return false; },
        async connect(_passcode: string, url?: string, options?: GatewayConnectOptions) { this.calls.push({ url, options }); },
        async disconnect() { /* 无操作 */ },
        ensureConnected() { throw new Error('网关未连接'); },
    };
}

test('createServer 的 userConfig.gatewayUrl 传给 mijia_auth，且 reconnect 缺省时带 skipIfConnected', async () => {
    const saved = process.env.GATEWAY_URL;
    delete process.env.GATEWAY_URL;
    const manager = recordingManager();
    const server = createServer({ gatewayUrl: 'http://gw.example' }, manager);
    const client = new Client({ name: 'server-test', version: '0.0.0' });
    const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
    try {
        await Promise.all([server.connect(serverTransport), client.connect(clientTransport)]);
        const result = await client.callTool({ name: 'mijia_auth', arguments: { passcode: '123456' } });
        assert.notEqual(result.isError, true, JSON.stringify(result));
        assert.deepEqual(manager.calls, [{ url: 'http://gw.example', options: { skipIfConnected: true } }]);

        // mijia_call_api 的 timeout 上限 120000 毫秒
        const tooLong = await client.callTool({ name: 'mijia_call_api', arguments: { method: 'getDevList', timeout: 120001 } });
        assert.equal(tooLong.isError, true);
        assert.match(JSON.stringify(tooLong.content), /120000/);
    } finally {
        await client.close();
        await server.close();
        if (saved !== undefined) process.env.GATEWAY_URL = saved;
    }
});
