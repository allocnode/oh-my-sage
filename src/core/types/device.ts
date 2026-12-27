/**
 * Core - 设备类型定义
 */

/** 设备信息 */
export interface Device {
    did: string;
    name: string;
    modelName: string;
    online?: boolean;
    roomName: string;
}

export interface MiotValueRange {
    min: number;
    max: number;
    step: number;
}

export interface MiotValueListItem {
    value: string | number | boolean;
    description: string;
}

export interface MiotPropertyCapability {
    siid: number;
    piid: number;
    desc: string;
    dtype: string;
    access: string[];
    unit?: string;
    range?: MiotValueRange;
    list?: MiotValueListItem[];
}

export interface MiotEventArgumentCapability extends MiotPropertyCapability {}

export interface MiotEventCapability {
    siid: number;
    eiid: number;
    desc: string;
    arguments: MiotEventArgumentCapability[];
}

export interface MiotActionCapability {
    siid: number;
    aiid: number;
    desc: string;
    in: MiotPropertyCapability[];
}

export type GeekAvailability = 'available' | 'unavailable' | 'unknown';
export type GeekReason = 'offline' | 'no_spec_access' | 'no_push' | 'online_unknown' | 'access_unknown' | 'push_unknown' | 'spec_unavailable';

/** 极客版编辑器中当前可选的卡片类型，不代表设备已实际执行。 */
export interface GeekCapabilities {
    trigger: GeekAvailability;
    query: GeekAvailability;
    set: GeekAvailability;
    action: GeekAvailability;
    capture: GeekAvailability;
    reasons: GeekReason[];
}

/** 声明、编辑器可选性和已保存引用分别记录，不能据此推断设备响应。 */
export interface DeviceEvidenceItem {
    siid: number;
    piid?: number;
    eiid?: number;
    aiid?: number;
    desc: string;
    spec: object;
    /** 型号规格在极客版的分组，与当前设备的联网状态和读写权限分开。 */
    visibility: 'standard' | 'nonstandard' | 'excluded' | 'unknown';
    editor: GeekAvailability;
    reasons: string[];
    cards: string[];
    unconfirmedCards?: string[];
    stored: Array<{ graphId: string; nodeId: string; type: string }>;
}

export interface DeviceEvidence {
    summary: { declared: number; eligible: number; unknown: number; unavailable: number; stored: number };
    items: DeviceEvidenceItem[];
}

export interface EvidenceScan {
    complete: boolean;
    scanned: number;
    skipped: string[];
}

/** 设备详情信息 */
export interface DeviceInfo {
    did: string;
    /** 该 did 是否存在于网关设备表。false 时其余字段均为占位空值，不代表设备离线 */
    found: boolean;
    name: string;
    model: string;
    modelName: string;
    online?: boolean;
    geek?: GeekCapabilities;
    evidence?: DeviceEvidence;
    roomName: string;
    urn: string;
    properties?: MiotPropertyCapability[];
    events?: MiotEventCapability[];
    triggers?: Array<{
        siid: number;
        piid?: number;
        eiid?: number;
        desc: string;
        dtype?: string;
        type: 'prop' | 'event';
        range?: unknown;
        list?: unknown;
        arguments?: Array<{
            piid: number;
            desc: string;
            dtype: string;
            range?: unknown;
            list?: unknown;
        }>;
    }>;
    actions?: Array<{
        siid: number;
        piid?: number;
        aiid?: number;
        desc: string;
        dtype?: string;
        type: 'prop' | 'action';
        range?: unknown;
        list?: unknown;
        in?: MiotPropertyCapability[];
    }>;
    readable?: Array<{
        siid: number;
        piid: number;
        desc: string;
        dtype?: string;
        unit?: string;
        range?: MiotValueRange;
        list?: MiotValueListItem[];
    }>;
    specError?: string;
}

/** 设备列表响应 */
export interface DeviceListResponse {
    devList: Record<string, {
        name: string;
        model: string;
        modelName: string;
        online?: boolean | 0 | 1;
        specV2Access?: boolean | 0 | 1;
        pushAvailable?: boolean | 0 | 1;
        roomName: string;
        urn: string;
    }>;
}
