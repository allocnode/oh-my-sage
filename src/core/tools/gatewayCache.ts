/**
 * Core - 网关读缓存
 *
 * 一次修改流程里设备表和规则会被反复读取，而网关基本按顺序处理请求，
 * 每多一次排队往返就多 25-60 ms。这里提供两类缓存（按网关连接隔离）：
 *
 * - 设备表：短时缓存（默认 30 秒）。查找某个 did 或设备名称未命中时，调用方应 force 刷新一次，
 *   这样新加入的设备不会因缓存而认不出来。
 * - 规则：以 getGraphList 中的 lastUpdateTime 为版本号，只重新读取有变化的规则。
 *   本进程写入、删除规则后会主动失效；另设 5 分钟上限，防止外部修改未更新时间戳时长期读到旧内容。
 */

import { GatewayClient } from '../gateway/client';
import type { DeviceListResponse } from '../types/device';
import type { GraphNode } from '../types/graph';

export const DEVICE_LIST_TTL_MS = 30_000;
export const GRAPH_CACHE_MAX_AGE_MS = 5 * 60_000;
export const SCAN_CONCURRENCY = 12;

export interface GraphListEntry {
    id: string;
    enable?: boolean;
    uiType?: string;
    userData?: { name?: string; lastUpdateTime?: number; transform?: { x: number; y: number; scale: number; rotate: number } };
    createTime?: number;
}

interface GatewayCache {
    devList?: { at: number; ready: boolean; promise: Promise<DeviceListResponse['devList']> };
    /** 最近一次强制刷新设备表的时间；成功前失败会清除 */
    forcedAt?: number;
    graphs: Map<string, { version: number; at: number; nodes: GraphNode[] }>;
}

const caches = new WeakMap<object, GatewayCache>();

function cacheOf(gateway: GatewayClient): GatewayCache {
    let cache = caches.get(gateway);
    if (!cache) {
        cache = { graphs: new Map() };
        caches.set(gateway, cache);
    }
    return cache;
}

/** 读取设备表（带短时缓存）；并发调用共享同一次请求，失败不缓存 */
export async function getDeviceList(gateway: GatewayClient, options: { force?: boolean } = {}): Promise<DeviceListResponse['devList']> {
    const cache = cacheOf(gateway);
    const now = Date.now();
    if (!options.force && cache.devList && now - cache.devList.at < DEVICE_LIST_TTL_MS) return cache.devList.promise;
    const promise = gateway.callApi<DeviceListResponse>('getDevList', {}, 10000).then((response) => response?.devList || {});
    cache.devList = { at: now, promise, ready: false };
    if (options.force) cache.forcedAt = now;
    promise.then(() => {
        if (cache.devList?.promise === promise) cache.devList.ready = true;
    }, () => {
        if (cache.devList?.promise === promise) {
            cache.devList = undefined;
            cache.forcedAt = undefined;
        }
    });
    return promise;
}

/**
 * 冷读或正在读取的请求直接复用新表。只有命中旧缓存却找不到设备时，才强制刷新一次。
 * 有效期内已经强制刷新过就不再刷新：规则引用了已删除的设备时，否则每次调用都会重拉设备表。
 * list 为调用方已经读到的设备表（可省去一次缓存查找）。
 */
export async function getDeviceListFor(gateway: GatewayClient, tokens: string[], list?: DeviceListResponse['devList']): Promise<DeviceListResponse['devList']> {
    const cache = cacheOf(gateway);
    if (!list && (!cache.devList?.ready || Date.now() - cache.devList.at >= DEVICE_LIST_TTL_MS)) return getDeviceList(gateway);
    const current = list ?? await getDeviceList(gateway);
    if (tokens.every((token) => Object.hasOwn(current, token))) return current;
    const names = new Set(Object.values(current).map((device) => device.name?.trim()));
    const missing = tokens.some((token) => !Object.hasOwn(current, token) && !names.has(token.trim()));
    if (!missing) return current;
    const forcedAt = cache.forcedAt;
    if (forcedAt !== undefined && Date.now() - forcedAt < DEVICE_LIST_TTL_MS) return getDeviceList(gateway);
    return getDeviceList(gateway, { force: true });
}

/** 规则内容变化后（写入、删除）调用 */
export function invalidateGraph(gateway: GatewayClient, id: string): void {
    cacheOf(gateway).graphs.delete(id);
}

/** 有界并发 map，结果按输入顺序返回；单项失败返回 null 而不是整体失败 */
async function settleLimit<T, R>(items: T[], limit: number, fn: (item: T) => Promise<R>): Promise<Array<R | null>> {
    const results = new Array<R | null>(items.length).fill(null);
    let next = 0;
    const worker = async (): Promise<void> => {
        while (next < items.length) {
            const index = next++;
            try {
                results[index] = await fn(items[index]);
            } catch {
                results[index] = null;
            }
        }
    };
    await Promise.all(Array.from({ length: Math.max(1, Math.min(limit, items.length)) }, worker));
    return results;
}

export interface ScannedGraph {
    summary: GraphListEntry;
    /** 读取失败时为 null */
    nodes: GraphNode[] | null;
}

/**
 * 读取全部规则（或指定规则）。只重新拉取 lastUpdateTime 变化或缓存过期的规则。
 * fresh=true 时忽略缓存全部重读（删除变量前的引用检查等安全相关场景使用）。
 */
export async function scanGraphs(gateway: GatewayClient, options: { ids?: string[]; fresh?: boolean } = {}): Promise<ScannedGraph[]> {
    const cache = cacheOf(gateway);
    const list = await gateway.callApi<GraphListEntry[]>('getGraphList', {}, 10000);
    if (!Array.isArray(list) || list.some((item) => !item?.id || typeof item.id !== 'string')) throw new Error('Invalid hub graph list');
    const summaries = list.filter((item) => !options.ids || options.ids.includes(item.id));
    const live = new Set(list.map((item) => item.id));
    for (const id of cache.graphs.keys()) if (!live.has(id)) cache.graphs.delete(id);
    const now = Date.now();
    const nodes = await settleLimit(summaries, SCAN_CONCURRENCY, async (summary) => {
        const version = summary.userData?.lastUpdateTime ?? -1;
        const hit = cache.graphs.get(summary.id);
        if (!options.fresh && hit && hit.version === version && version !== -1 && now - hit.at < GRAPH_CACHE_MAX_AGE_MS) return hit.nodes;
        const graph = await gateway.callApi<{ nodes?: GraphNode[] }>('getGraph', { id: summary.id }, 10000);
        if (!Array.isArray(graph?.nodes)) throw new Error('Invalid hub graph');
        const result = graph.nodes;
        cache.graphs.set(summary.id, { version, at: Date.now(), nodes: result });
        return result;
    });
    return summaries.map((summary, index) => ({ summary, nodes: nodes[index] }));
}
