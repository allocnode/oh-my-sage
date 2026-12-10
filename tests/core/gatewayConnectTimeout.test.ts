import assert from 'node:assert/strict';
import net from 'node:net';
import test from 'node:test';
import { DEFAULT_CONNECT_TIMEOUT_MS, GatewayClient } from '../../src/core/gateway/client';
import { createGatewayManager } from '../../src/core/gateway/manager';

/** 本机回环上只接受 TCP 连接、从不回应 HTTP Upgrade 的替身，模拟卡住的网关 */
async function silentPeer(): Promise<{ url: string; close: () => Promise<void> }> {
    const sockets = new Set<net.Socket>();
    const server = net.createServer((socket) => {
        sockets.add(socket);
        socket.on('close', () => sockets.delete(socket));
        socket.on('error', () => undefined);
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const { port } = server.address() as net.AddressInfo;
    return {
        url: `http://127.0.0.1:${port}`,
        close: () => new Promise((resolve) => {
            for (const socket of sockets) socket.destroy();
            server.close(() => resolve());
        }),
    };
}

test('GatewayClient 默认握手超时为 10 秒，可通过构造参数修改', () => {
    assert.equal(DEFAULT_CONNECT_TIMEOUT_MS, 10000);
    assert.equal(new GatewayClient().getConnectTimeout(), 10000);
    assert.equal(new GatewayClient({ connectTimeout: 300 }).getConnectTimeout(), 300);
});

test('网关不回应握手时 connect 按超时失败，而不是无限等待', async () => {
    const peer = await silentPeer();
    try {
        const client = new GatewayClient({ connectTimeout: 200 });
        const started = Date.now();
        await assert.rejects(client.connect(peer.url), /handshake has timed out/i);
        assert.ok(Date.now() - started < 5000);
        await client.close();
    } finally {
        await peer.close();
    }
});

test('管理器把 connectTimeout 传给默认创建的客户端', async () => {
    const peer = await silentPeer();
    try {
        const manager = createGatewayManager({ connectTimeout: 200, warmUp: false });
        const started = Date.now();
        await assert.rejects(manager.connect('000000', peer.url), /handshake has timed out/i);
        assert.ok(Date.now() - started < 5000);
        assert.equal(manager.isConnected(), false);
    } finally {
        await peer.close();
    }
});
