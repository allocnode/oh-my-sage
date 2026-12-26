/**
 * Core - 设备工具
 */

import { mcpText } from "../../i18n/mcp.js";
import { GatewayClient } from '../gateway/client';
import { mapLimit } from './base';
import { getDeviceList, getDeviceListFor, SCAN_CONCURRENCY } from './gatewayCache';
import type {
    Device,
    DeviceInfo,
    DeviceListResponse,
    GeekAvailability,
    GeekCapabilities,
    GeekReason,
    MiotActionCapability,
    MiotEventCapability,
    MiotPropertyCapability,
    MiotValueListItem,
    MiotValueRange,
} from '../types/device';
import type { ToolResponse } from '../types';

export const INTEGER_BOUNDS: ReadonlyMap<string, readonly [number, number]> = new Map<string, [number, number]>([
    ['uint8', [0, 255]], ['uint16', [0, 65535]], ['uint32', [0, 4294967295]],
    ['int8', [-128, 127]], ['int16', [-32768, 32767]], ['int32', [-2147483648, 2147483647]],
    // 超出安全整数的值在 JS 中不能保证无损写回。
    ['uint64', [0, Number.MAX_SAFE_INTEGER]],
    ['int64', [Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER]],
]);

export function knownFormat(dtype: string): boolean {
    return INTEGER_BOUNDS.has(dtype) || ['bool', 'float', 'string', 'hex'].includes(dtype);
}

interface MiotSpecProperty {
    iid: number;
    description: string;
    format: string;
    unit?: string;
    access?: string[];
    'value-range'?: unknown;
    'value-list'?: unknown;
}

interface MiotSpecService {
    type?: string;
    iid: number;
    description: string;
    properties?: MiotSpecProperty[];
    events?: Array<{ iid: number; description: string; arguments?: number[] }>;
    actions?: Array<{ iid: number; description: string; in?: number[] }>;
}

interface MiotSpec {
    services?: MiotSpecService[];
}

function normalizeRange(value: unknown): MiotValueRange | undefined {
    if (!Array.isArray(value) || value.length !== 3 || !value.every((item) => typeof item === 'number' && Number.isFinite(item))) {
        return undefined;
    }
    return { min: value[0], max: value[1], step: value[2] };
}

function normalizeList(value: unknown): MiotValueListItem[] | undefined {
    if (!Array.isArray(value) || !value.every((item) => {
        if (!item || typeof item !== 'object') return false;
        const entry = item as Record<string, unknown>;
        return (typeof entry.value === 'string' || typeof entry.value === 'number' || typeof entry.value === 'boolean') && typeof entry.description === 'string';
    })) {
        return undefined;
    }
    return value.map((item) => {
        const entry = item as { value: string | number | boolean; description: string };
        return { value: entry.value, description: entry.description };
    });
}

function propertyCapability(siid: number, serviceDescription: string, property: MiotSpecProperty): MiotPropertyCapability {
    const range = normalizeRange(property['value-range']);
    const list = normalizeList(property['value-list']);
    return {
        siid,
        piid: property.iid,
        desc: `${serviceDescription}-${property.description}`,
        dtype: property.format || 'unknown',
        access: Array.isArray(property.access) ? property.access : [],
        ...(property.unit ? { unit: property.unit } : {}),
        ...(range ? { range } : {}),
        ...(list ? { list } : {}),
    };
}

export function normalizeMiotSpec(spec: MiotSpec): Pick<DeviceInfo, 'properties' | 'events' | 'triggers' | 'actions' | 'readable'> {
    if (!Array.isArray(spec.services) || spec.services.length === 0) {
        throw new Error('MIOT Spec does not contain services');
    }

    const properties: MiotPropertyCapability[] = [];
    const events: MiotEventCapability[] = [];
    const triggers: NonNullable<DeviceInfo['triggers']> = [];
    const actions: NonNullable<DeviceInfo['actions']> = [];
    const readable: NonNullable<DeviceInfo['readable']> = [];

    for (const service of spec.services) {
        // 原生编辑器按服务类型排除固件版本等元数据。服务编号因型号而异。
        if (service.type?.split(':')[3] === 'device-information') continue;
        const serviceProperties = (service.properties || []).map((property) => propertyCapability(service.iid, service.description, property));
        const byPiid = new Map(serviceProperties.map((property) => [property.piid, property]));
        properties.push(...serviceProperties);

        for (const property of serviceProperties) {
            if (!knownFormat(property.dtype)) continue;
            const legacy = {
                siid: property.siid,
                piid: property.piid,
                desc: property.desc,
                dtype: property.dtype,
                range: property.range,
                list: property.list,
            };
            if (property.access.includes('notify')) triggers.push({ ...legacy, type: 'prop' });
            if (property.access.includes('write')) actions.push({ ...legacy, type: 'prop' });
            if (property.access.includes('read')) readable.push({ ...legacy, unit: property.unit });
        }

        for (const event of service.events || []) {
            const argumentsList = (event.arguments || []).map((piid) => {
                const property = byPiid.get(piid);
                return property || {
                    siid: service.iid,
                    piid,
                    desc: `Property ${piid}`,
                    dtype: 'unknown',
                    access: [],
                };
            });
            const capability: MiotEventCapability = {
                siid: service.iid,
                eiid: event.iid,
                desc: `${service.description}-${event.description}`,
                arguments: argumentsList,
            };
            events.push(capability);
            triggers.push({
                siid: capability.siid,
                eiid: capability.eiid,
                desc: capability.desc,
                type: 'event',
                ...(capability.arguments.length > 0 ? { arguments: capability.arguments } : {}),
            });
        }

        for (const action of service.actions || []) {
            const ids = action.in || [];
            if (ids.some((piid) => !byPiid.has(piid))) continue;
            const inputs = ids.map((piid) => byPiid.get(piid)!);
            const capability: MiotActionCapability = {
                siid: service.iid,
                aiid: action.iid,
                desc: `${service.description}-${action.description}`,
                in: inputs,
            };
            actions.push({
                siid: capability.siid,
                aiid: capability.aiid,
                desc: capability.desc,
                type: 'action',
                in: capability.in,
            });
        }
    }

    return { properties, events, triggers, actions, readable };
}

// ==================== 极客版卡片筛选 ====================

type HubDevice = DeviceListResponse['devList'][string];
type Model = ReturnType<typeof normalizeMiotSpec>;

const reasonLabels = {
    offline: '中枢报告离线',
    no_spec_access: '中枢未开放规格访问',
    no_push: '中枢未开放设备上报',
    online_unknown: '在线状态未知',
    access_unknown: '规格访问状态未知',
    push_unknown: '上报状态未知',
    spec_unavailable: '缺少设备规格',
} as const;

/** 根据请求语言解释机器可读的原因码，缓存中不保留语言。 */
export function geekReasonLabel(reason: GeekReason): string {
    return mcpText(reasonLabels[reason]);
}

function flag(value: unknown): boolean | undefined {
    if (value === true || value === 1) return true;
    if (value === false || value === 0) return false;
    return undefined;
}

/** 只有网关明确返回 false / 0 才作为阻断。旧固件缺字段不推断为不可用。 */
export function geekBlocks(device: HubDevice): GeekReason[] {
    const reasons: GeekReason[] = [];
    if (flag(device.online) === false) reasons.push('offline');
    if (flag(device.specV2Access) === false) reasons.push('no_spec_access');
    if (flag(device.pushAvailable) === false) reasons.push('no_push');
    return reasons;
}

/** 先检查设备是否出现在编辑器的各类选择列表，再按当前型号和选定的服务收窄范围。 */
function geekCapabilities(device: HubDevice, model?: Model): GeekCapabilities {
    const online = flag(device.online);
    const access = flag(device.specV2Access);
    const push = flag(device.pushAvailable);
    const reasons = geekBlocks(device);
    if (online === undefined) reasons.push('online_unknown');
    if (access === undefined) reasons.push('access_unknown');
    if (push === undefined) reasons.push('push_unknown');
    if (!model) reasons.push('spec_unavailable');
    const base: GeekAvailability = online === false || access === false ? 'unavailable'
        : online && access && model ? 'available' : 'unknown';
    const trigger = push === false || base === 'unavailable' ? 'unavailable' : push ? base : 'unknown';
    const geek = { trigger, query: base, set: base, action: base, capture: trigger, reasons } satisfies GeekCapabilities;
    return model ? restrictGeekCapabilities(geek, model) : geek;
}

type ModelRoles = Record<Exclude<keyof GeekCapabilities, 'reasons'>, boolean>;
const rolesByModel = new WeakMap<Model, ModelRoles>();

/** 与 getGivenData 对齐。无参数事件可以触发规则，不能作为触发赋值卡片。 */
function modelRoles(model: Model): ModelRoles {
    const cached = rolesByModel.get(model);
    if (cached) return cached;
    const has = (access: string) => model.properties?.some((p) => knownFormat(p.dtype) && p.access.includes(access));
    const notify = has('notify');
    const roles = {
        trigger: !!(notify || model.events?.length),
        query: !!has('read'),
        set: !!has('write'),
        action: !!model.actions?.some((a) => a.type === 'action' && (a.in ?? []).every((p) => knownFormat(p.dtype))),
        capture: !!(notify || model.events?.some((e) => e.arguments.some((p) => knownFormat(p.dtype)))),
    };
    if (Object.isFrozen(model)) rolesByModel.set(model, roles);
    return roles;
}

export function restrictGeekCapabilities(geek: GeekCapabilities, model: Model): GeekCapabilities {
    if (geek.reasons.includes('spec_unavailable')) return geek;
    const roles = modelRoles(model);
    return {
        trigger: roles.trigger ? geek.trigger : 'unavailable',
        query: roles.query ? geek.query : 'unavailable',
        set: roles.set ? geek.set : 'unavailable',
        action: roles.action ? geek.action : 'unavailable',
        capture: roles.capture ? geek.capture : 'unavailable',
        reasons: geek.reasons,
    };
}

// ==================== MIOT Spec 缓存 ====================

/** 同型号设备只共享不可变规格。设备状态和卡片可选性始终按 did 计算。 */
function freezeSpec<T>(value: T): T {
    if (value && typeof value === 'object' && !Object.isFrozen(value)) {
        for (const child of Object.values(value)) freezeSpec(child);
        Object.freeze(value);
    }
    return value;
}

const MIOT_SPEC_TIMEOUT_MS = 10000;

/** 进程内缓存：按 URN 保存进行中的 Promise，并发调用共享同一次请求 */
const miotSpecCache = new Map<string, Promise<ReturnType<typeof normalizeMiotSpec>>>();

/**
 * 拉取并规范化 MIOT Spec。成功结果按 URN 缓存，失败会移除缓存以便重试。
 * 失败时抛出异常（调用方负责转换为工具错误）。
 */
export async function fetchMiotSpec(urn: string): Promise<ReturnType<typeof normalizeMiotSpec>> {
    const cached = miotSpecCache.get(urn);
    if (cached) return cached;
    const pending = (async () => {
        const response = await fetch(`https://miot-spec.org/miot-spec-v2/instance?type=${encodeURIComponent(urn)}`, {
            signal: AbortSignal.timeout(MIOT_SPEC_TIMEOUT_MS),
        });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        return freezeSpec(normalizeMiotSpec(await response.json() as MiotSpec));
    })();
    miotSpecCache.set(urn, pending);
    pending.catch(() => {
        if (miotSpecCache.get(urn) === pending) miotSpecCache.delete(urn);
    });
    return pending;
}

/** 清空 MIOT Spec 缓存（测试用） */
export function clearMiotSpecCache(): void {
    miotSpecCache.clear();
}

export async function getDevices(gateway: GatewayClient): Promise<ToolResponse<Device[]>> {
    try {
        const devList = await getDeviceList(gateway);
        const devices: Device[] = Object.entries(devList).map(([did, device]) => ({
            did,
            name: device.name,
            modelName: device.modelName,
            online: flag(device.online),
            roomName: device.roomName,
        }));
        return { success: true, data: devices };
    } catch (error) {
        return { success: false, error: mcpText("获取设备列表失败: {0}", error) };
    }
}

export async function getDevice(gateway: GatewayClient, dids: string[]): Promise<ToolResponse<DeviceInfo[]>> {
    try {
        // 走设备表缓存；有 did 未命中时自动强制刷新一次
        const devList = await getDeviceListFor(gateway, dids);

        // 不同 URN 并行拉取，相同 URN 只请求一次
        const urns = [...new Set(dids.map((did) => devList[did]?.urn).filter((urn): urn is string => Boolean(urn)))];
        type SpecResult = { spec: ReturnType<typeof normalizeMiotSpec> } | { error: string };
        const specResults = new Map<string, SpecResult>(await mapLimit(urns, SCAN_CONCURRENCY, async (urn): Promise<[string, SpecResult]> => {
            try {
                return [urn, { spec: await fetchMiotSpec(urn) }];
            } catch (e) {
                return [urn, { error: e instanceof Error && e.message.startsWith('HTTP ') ? e.message : String(e) }];
            }
        }));

        const results: DeviceInfo[] = [];
        for (const did of dids) {
            const device = Object.hasOwn(devList, did) ? devList[did] : undefined;
            if (!device) {
                results.push({ did, found: false, name: '', model: '', modelName: '', online: false, roomName: '', urn: '' });
                continue;
            }

            const info: DeviceInfo = {
                did,
                found: true,
                name: device.name,
                model: device.model,
                modelName: device.modelName,
                online: flag(device.online),
                roomName: device.roomName,
                urn: device.urn,
            };

            const result = specResults.get(device.urn);
            const model = result && 'spec' in result ? result.spec : undefined;
            if (model) Object.assign(info, model);
            if (result && 'error' in result) info.specError = result.error;
            info.geek = geekCapabilities(device, model);

            results.push(info);
        }

        return { success: true, data: results };
    } catch (error) {
        return { success: false, error: mcpText("获取设备信息失败: {0}", error) };
    }
}
