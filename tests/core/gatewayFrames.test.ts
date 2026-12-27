import assert from 'node:assert/strict';
import test from 'node:test';
import {deflateRawSync} from 'node:zlib';
import {gatewaySocketUrl} from '../../src/core/gateway/address';
import { decompress, GatewayClient } from '../../src/core/gateway/client';
import {normalizeGatewayUrl} from '../../src/mcp/config';

// Exercise the in-memory handshake queue without a gateway or listening socket.
function handshake(client: GatewayClient) {
    return client as unknown as {
        recv(timeout?: number): Promise<Buffer>;
        handshakeFrames: Buffer[];
        handshakeWaiters: unknown[];
        handshakeError: Error | null;
        connected: boolean;
        secureEstablished: boolean;
    };
}

test('authentication consumes early frames in arrival order', async () => {
    const client = new GatewayClient();
    const state = handshake(client);
    state.handshakeFrames.push(Buffer.from([1]), Buffer.from([2]));
    assert.deepEqual(await state.recv(), Buffer.from([1]));
    assert.deepEqual(await state.recv(), Buffer.from([2]));
    assert.equal(state.handshakeWaiters.length, 0);
    await client.close();
});

test('authentication timeout removes its waiter without consuming a later frame', async () => {
    const client = new GatewayClient();
    const state = handshake(client);
    await assert.rejects(state.recv(1), /authentication timed out/);
    assert.equal(state.handshakeWaiters.length, 0);
    state.handshakeFrames.push(Buffer.from([3]));
    assert.deepEqual(await state.recv(), Buffer.from([3]));
    await client.close();
});

test('close rejects authentication waiters and clears secure connection state', async () => {
    const client = new GatewayClient();
    const state = handshake(client);
    state.connected = true;
    state.secureEstablished = true;
    const pending = assert.rejects(state.recv(), /connection closed/);
    await client.close();
    await pending;
    assert.equal(client.isConnected(), false);
    assert.equal(state.handshakeWaiters.length, 0);
    assert.equal(state.handshakeFrames.length, 0);
    await assert.rejects(state.recv(), /connection closed/);
});

test('connection errors take priority over buffered authentication frames', async () => {
    const client = new GatewayClient();
    const state = handshake(client);
    state.handshakeFrames.push(Buffer.from([1]));
    state.handshakeError = new Error('Disconnected');
    await assert.rejects(state.recv(), /Disconnected/);
    await client.close();
});

test('配置与实际连接使用相同的网关地址规则', () => {
    assert.equal(gatewaySocketUrl('HTTPS://[::1]:8443/gw/'), 'wss://[::1]:8443/gw/centrallinkws/');
    assert.equal(gatewaySocketUrl('http://demo.invalid///'), 'ws://demo.invalid/centrallinkws/');
    assert.equal(gatewaySocketUrl('https://demo.invalid/a%20b'), 'wss://demo.invalid/a%20b/centrallinkws/');
    for (const url of ['http:///x', 'http://demo.invalid:0', 'https://demo.invalid:/', 'http://demo.invalid?x=2',
        'http://demo.invalid/#', 'http://u:p@demo.invalid', 'http://demo.invalid\\x', 'http://demo.invalid\nx']) {
        assert.throws(() => gatewaySocketUrl(url));
        assert.throws(() => normalizeGatewayUrl(url));
    }
});

test('读取中枢响应需要长度吻合，拒绝截断、尾部数据及超限声明', () => {
    for (const text of ['', '状态', 'abcdefgh']) {
        const payload = Buffer.from(text);
        const frame = Buffer.concat([Buffer.alloc(4), deflateRawSync(payload)]);
        frame.writeUInt32LE(payload.length);
        assert.deepEqual(decompress(frame), payload);
        assert.throws(() => decompress(frame.subarray(0, -1)));
        assert.throws(() => decompress(Buffer.concat([frame, Buffer.from([0])])));
        for (const size of [payload.length + 1, 0xffffffff]) {
            frame.writeUInt32LE(size);
            assert.throws(() => decompress(frame));
        }
    }
});
