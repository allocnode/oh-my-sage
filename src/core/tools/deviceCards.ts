import type { GatewayClient } from '../gateway/client';
import type {
    DeviceEvidence, DeviceEvidenceItem, DeviceInfo, DeviceListResponse, EvidenceScan, GeekCapabilities,
    MiotActionCapability, MiotEventCapability, MiotPropertyCapability,
} from '../types/device';
import type { MiotSpec } from './device';
import { scanGraphs } from './gatewayCache';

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

function variableFormat(dtype: string): boolean {
    return dtype !== 'hex' && knownFormat(dtype);
}

export function isDeviceInformation(service: { type?: string }): boolean {
    return typeof service.type === 'string' && service.type.split(':')[3] === 'device-information';
}

function urnNamespace(urn: unknown, kind: string): string | undefined {
    if (typeof urn !== 'string' || /[\s\p{Cc}]/u.test(urn)) return;
    const fields = urn.split(':');
    if (fields.length < 5 || fields[0] !== 'urn' || fields[2] !== kind || fields.includes('')) return;
    return fields[1];
}

// 规则校验、引用查询和设备目录共用同一组原生设备卡片。
const cards = {
    deviceInput: { role: 'trigger', access: 'notify', variable: false, selection: 'trigger' },
    deviceInputSetVar: { role: 'trigger', access: 'notify', variable: true, selection: 'capture' },
    deviceGet: { role: 'read', access: 'read', variable: false, selection: 'query' },
    deviceGetSetVar: { role: 'read', access: 'read', variable: true, selection: 'query' },
    deviceOutput: { role: 'write', access: 'write', variable: false, selection: 'set' },
} as const;
type Card = keyof typeof cards;
type Address = 'piid' | 'eiid' | 'aiid';
const kinds = { piid: 'property', eiid: 'event', aiid: 'action' } as const;
const names = Object.keys(cards) as Card[];

export function deviceCard(name: string): typeof cards[Card] | undefined {
    return Object.hasOwn(cards, name) ? cards[name as Card] : undefined;
}

type References = Map<string, DeviceEvidenceItem['stored']>;
interface Scan {
    status: EvidenceScan;
    byDevice: Map<string, References>;
}

function key(siid: number, field: Address, id: number): string {
    return [siid, field, id].join('/');
}

/** 设备全量查询只扫一次已有规则。引用只证明保存过，不代表执行成功。 */
export async function scanEvidence(gateway: GatewayClient, dids: string[], devices: DeviceListResponse['devList']): Promise<Scan> {
    const byDevice = new Map(dids.map((did) => [did, new Map() as References]));
    const graphs = await scanGraphs(gateway).catch(() => null);
    const status = { complete: graphs !== null, scanned: graphs?.length ?? 0, skipped: [] as string[] };
    for (const { summary, nodes } of graphs ?? []) {
        if (!nodes) {
            status.complete = false;
            status.skipped.push(summary.id);
            continue;
        }
        for (const node of nodes) {
            const card = deviceCard(node?.type);
            const { did, siid, piid, eiid, aiid } = node?.props ?? {};
            if (!card || typeof did !== 'string' || typeof siid !== 'number' || typeof node.id !== 'string') continue;
            const refs = byDevice.get(did);
            if (!refs || (node.cfg?.urn !== undefined && node.cfg.urn !== devices[did]?.urn)) continue;
            const address = card.role === 'trigger' && typeof eiid === 'number' ? key(siid, 'eiid', eiid)
                : card.role === 'write' && typeof aiid === 'number' ? key(siid, 'aiid', aiid)
                : typeof eiid !== 'number' && typeof aiid !== 'number' && typeof piid === 'number' ? key(siid, 'piid', piid) : undefined;
            if (!address) continue;
            const entries = refs.get(address) ?? [];
            entries.push({ graphId: summary.id, nodeId: node.id, type: node.type });
            refs.set(address, entries);
        }
    }
    return { status, byDevice };
}

export interface DeviceCapabilities {
    urn: string;
    properties: MiotPropertyCapability[];
    events: MiotEventCapability[];
    actions: MiotActionCapability[];
}

function indexModel(device: DeviceCapabilities) {
    return {
        properties: new Map(device.properties.map((p) => [`${p.siid}/${p.piid}`, p])),
        events: new Map(device.events.map((e) => [`${e.siid}/${e.eiid}`, e])),
        actions: new Map(device.actions.map((a) => [`${a.siid}/${a.aiid}`, a])),
    };
}

// 只复用 fetchMiotSpec 已冻结的型号规格。直接传给校验器的可变对象仅在本次校验内建索引。
type NormalizedModel = Pick<DeviceInfo, 'properties' | 'events' | 'actions'>;
const modelBySpec = new WeakMap<NormalizedModel, DeviceCapabilities>();
const indexByModel = new WeakMap<DeviceCapabilities, ReturnType<typeof indexModel>>();

export function validationModel(urn: string, spec: NormalizedModel): DeviceCapabilities {
    const cached = modelBySpec.get(spec);
    if (cached) return cached;
    const model = {
        urn, properties: spec.properties || [], events: spec.events || [],
        actions: (spec.actions || []).flatMap((action) => action.type === 'action' && typeof action.aiid === 'number'
            ? [{ siid: action.siid, aiid: action.aiid, desc: action.desc, in: action.in || [] }] : []),
    };
    if (Object.isFrozen(spec)) {
        modelBySpec.set(spec, model);
        indexByModel.set(model, indexModel(model));
    }
    return model;
}


export function modelIndex(model: DeviceCapabilities): ReturnType<typeof indexModel> {
    return indexByModel.get(model) ?? indexModel(model);
}

// 单项与整机判断共用卡片和格式规则。无参数事件可以触发，但不能赋值。
function propertyCards(p: MiotPropertyCapability): Card[] {
    if (!knownFormat(p.dtype)) return [];
    return names.filter((name) => p.access.includes(cards[name].access)
        && (!cards[name].variable || variableFormat(p.dtype)));
}

function eventCards(e: MiotEventCapability): Card[] {
    return e.arguments.some((arg) => variableFormat(arg.dtype)) ? ['deviceInput', 'deviceInputSetVar'] : ['deviceInput'];
}

function actionSupported(inputs: MiotPropertyCapability[] = []): boolean {
    return inputs.every((p) => knownFormat(p.dtype));
}

type ModelRoles = Record<Exclude<keyof GeekCapabilities, 'reasons'>, boolean>;
const rolesByModel = new WeakMap<NormalizedModel, ModelRoles>();

export function modelRoles(model: NormalizedModel): ModelRoles {
    const cached = rolesByModel.get(model);
    if (cached) return cached;
    const roles: ModelRoles = {
        trigger: false, query: false, set: false, capture: false,
        action: !!model.actions?.some((a) => a.type === 'action' && actionSupported(a.in)),
    };
    const include = (name: Card) => { roles[cards[name].selection] = true; };
    for (const p of model.properties ?? []) propertyCards(p).forEach(include);
    for (const e of model.events ?? []) eventCards(e).forEach(include);
    if (Object.isFrozen(model)) rolesByModel.set(model, roles);
    return roles;
}

interface Declaration {
    siid: number;
    field: Address;
    visibility: DeviceEvidenceItem['visibility'];
    spec: { iid: number };
    desc: string;
    candidates: Card[];
    excluded?: string;
}

// 复用校验器已建的型号索引，原始条目只保留用于对照，不能绕过写入校验。
const declarations = new WeakMap<MiotSpec, Declaration[]>();
function inspect(spec: MiotSpec, model: NormalizedModel, urn: string): Declaration[] {
    const hit = declarations.get(spec);
    if (hit) return hit;
    const index = modelIndex(validationModel(urn, model));
    const items: Declaration[] = [];
    for (const service of spec.services ?? []) {
        const metadata = isDeviceInformation(service);
        const serviceNamespace = urnNamespace(service.type, 'service');
        const id = (item: {iid: number}) => service.iid + '/' + item.iid;
        const add = (field: Address, entry: { iid: number; type?: string; description: string }, candidates: Card[], reason?: string) => {
            const excluded = metadata ? 'device_information' : reason;
            const itemNamespace = urnNamespace(entry.type, kinds[field]);
            // 任一合法 URN 指向厂商命名空间，原生编辑器就将条目折叠到“显示非标准功能”。
            const visibility = excluded ? 'excluded' : !serviceNamespace || !itemNamespace ? 'unknown'
                : serviceNamespace === 'miot-spec-v2' && itemNamespace === 'miot-spec-v2' ? 'standard' : 'nonstandard';
            items.push({ siid: service.iid, field, spec: entry, desc: `${service.description}-${entry.description}`,
                candidates, excluded, visibility });
        };
        for (const p of service.properties ?? []) {
            const normalized = index.properties.get(id(p));
            const options = normalized ? propertyCards(normalized) : [];
            add('piid', p, options, !normalized || !knownFormat(normalized.dtype) ? 'unsupported_format' : !options.length ? 'no_access' : undefined);
        }
        for (const e of service.events ?? []) {
            const event = index.events.get(id(e));
            add('eiid', e, event ? eventCards(event) : []);
        }
        for (const a of service.actions ?? []) {
            const action = index.actions.get(id(a));
            add('aiid', a, ['deviceOutput'], !action ? 'missing_argument' : !actionSupported(action.in) ? 'unsupported_format' : undefined);
        }
    }
    declarations.set(spec, items);
    return items;
}

export function summarizeEvidence(items: DeviceEvidenceItem[]): DeviceEvidence {
    const summary = { declared: items.length, eligible: 0, unknown: 0, unavailable: 0, stored: 0 };
    for (const item of items) {
        summary[item.editor === 'available' ? 'eligible' : item.editor]++;
        if (item.stored.length) summary.stored++;
    }
    return { items, summary };
}

export function describeEvidence(
    spec: MiotSpec | undefined, model: NormalizedModel | undefined, urn: string, geek: GeekCapabilities, refs?: References,
): DeviceEvidence {
    const items = spec && model ? inspect(spec, model, urn) : [];
    return summarizeEvidence(items.map(({ siid, field, spec, desc, candidates, excluded, visibility }) => {
        const state = (name: Card) => geek[field === 'aiid' ? 'action' : cards[name].selection];
        const available: Card[] = [];
        const unconfirmedCards: Card[] = [];
        if (!excluded) {
            for (const name of candidates) {
                const status = state(name);
                if (status === 'available') available.push(name);
                else if (status === 'unknown') unconfirmedCards.push(name);
            }
        }
        const input = candidates.some((name) => cards[name].role === 'trigger');
        return {
            siid, [field]: spec.iid, desc, spec, visibility,
            cards: available,
            ...(unconfirmedCards.length ? { unconfirmedCards } : {}),
            editor: available.length ? 'available' : unconfirmedCards.length ? 'unknown' : 'unavailable',
            reasons: excluded ? [excluded] : geek.reasons.filter((r) => input || (r !== 'no_push' && r !== 'push_unknown')),
            stored: refs?.get(key(siid, field, spec.iid)) ?? [],
        };
    }));
}
