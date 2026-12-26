/**
 * Web Gateway - 共享实例管理器
 * 使用 Core 的 GatewayManager
 */

import { nativeGateway, type NativeGateway } from './native';
import { GatewayClient } from '@/core/gateway/client';
import { createGatewayManager, type GatewayManager } from '@/core/gateway/manager';

const globalKey = '__oh_my_sage_gateway_manager__';

function getGlobalManager(): GatewayManager | null {
    return (globalThis as Record<string, unknown>)[globalKey] as GatewayManager | null;
}

function setGlobalManager(manager: GatewayManager): void {
    (globalThis as Record<string, unknown>)[globalKey] = manager;
}

export async function connectGateway(passcode: string): Promise<void> {
    const native = nativeGateway();
    if (native) return native.login(passcode);
    if (!process.env.GATEWAY_URL) throw new Error('请在服务端设置 GATEWAY_URL');

    let manager = getGlobalManager();
    if (!manager) {
        manager = createGatewayManager();
        setGlobalManager(manager);
    }

    await manager.connect(passcode);
}

export async function getGateway(): Promise<GatewayClient | NativeGateway | null> {
    const native = nativeGateway();
    if (native) return (await native.status()).connected ? native : null;
    const manager = getGlobalManager();
    return manager?.isConnected() ? manager.gateway : null;
}

export async function gatewayStatus() {
    const native = nativeGateway();
    if (native) return native.status(true);
    return {connected: getGlobalManager()?.isConnected() ?? false, native: false};
}
