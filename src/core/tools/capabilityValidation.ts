import { mcpText } from "../../i18n/mcp.js";
import { GatewayClient } from '../gateway/client';
import type { DeviceListResponse, GeekReason, MiotActionCapability, MiotEventCapability, MiotPropertyCapability } from '../types/device';
import type { Graph, GraphNode, ValidationError } from '../types/graph';
import type { Variable } from '../types';
import { mapLimit } from './base';
import { fetchMiotSpec, geekBlocks, geekReasonLabel } from './device';
import { getDeviceListFor, SCAN_CONCURRENCY } from './gatewayCache';

export interface DeviceCapabilities {
    urn: string;
    properties: MiotPropertyCapability[];
    events: MiotEventCapability[];
    actions: MiotActionCapability[];
}

export interface CapabilityValidationReport {
    valid: boolean;
    errors: ValidationError[];
    warnings: ValidationError[];
    inspectedDids: string[];
    inspectedUrns: string[];
}

interface VariableReference {
    node: GraphNode;
    id: string;
    scope: string;
    expectedType?: 'number' | 'string';
}

function error(node: GraphNode, type: string, message: string): ValidationError {
    return { nodeId: node.id, type, level: 'error', message };
}

function warning(node: GraphNode, type: string, message: string): ValidationError {
    return { nodeId: node.id, type, level: 'warn', message };
}

/**
 * 判断两个 MIOT 设备 URN 是否属于同一设备型号、仅 Spec 修订版本号不同。
 * 格式：urn:miot-spec-v2:device:<type>:<uuid>:<vendor-model>:<version>[:<suffix>...]
 */
function isSameDeviceUrnRevisionDiff(nodeUrn: unknown, deviceUrn: string): boolean {
    if (typeof nodeUrn !== 'string' || nodeUrn === deviceUrn) return false;
    const nodeParts = nodeUrn.split(':');
    const deviceParts = deviceUrn.split(':');
    if (nodeParts.length < 7 || nodeParts.length !== deviceParts.length) return false;
    if (nodeParts[0] !== 'urn' || nodeParts[1] !== 'miot-spec-v2' || nodeParts[2] !== 'device') return false;
    if (!/^\d+$/.test(nodeParts[6]) || !/^\d+$/.test(deviceParts[6]) || nodeParts[6] === deviceParts[6]) return false;
    return nodeParts.every((part, index) => index === 6 || part === deviceParts[index]);
}

const INTEGER_BOUNDS = new Map<string, [number, number]>([
    ['uint8', [0, 255]], ['uint16', [0, 65535]], ['uint32', [0, 4294967295]],
    ['int8', [-128, 127]], ['int16', [-32768, 32767]], ['int32', [-2147483648, 2147483647]],
    // 超出安全整数的值在 JS 中不能保证无损写回。
    ['int64', [Number.MIN_SAFE_INTEGER, Number.MAX_SAFE_INTEGER]],
]);

function knownFormat(dtype: string): boolean {
    return INTEGER_BOUNDS.has(dtype) || ['bool', 'float', 'string', 'hex'].includes(dtype);
}

function graphDtypeMatches(miot: string, graph: unknown, setVar: boolean): boolean {
    if (setVar && graph === 'number') return INTEGER_BOUNDS.has(miot) || miot === 'float';
    if (INTEGER_BOUNDS.has(miot)) return graph === 'int';
    if (miot === 'bool') return graph === 'boolean';
    if (miot === 'hex') return !setVar && (graph === 'string' || graph === 'hex');
    return graph === miot;
}

function validScalar(value: unknown, dtype: string): boolean {
    if (dtype === 'hex') return typeof value === 'string' && /^[0-9a-f]+$/i.test(value);
    if (dtype === 'string') return typeof value === 'string';
    if (dtype === 'bool') return typeof value === 'boolean';
    if (typeof value !== 'number' || !Number.isFinite(value)) return false;
    if (dtype === 'float') return true;
    const bounds = INTEGER_BOUNDS.get(dtype);
    return !!bounds && Number.isSafeInteger(value) && value >= bounds[0] && value <= bounds[1];
}

// 浮点步进取模带容差判断：JS 浮点精度下 (85 - 0) % 0.1 === 0.0999...，严格取模会把合法值误判为越界。
// step 不是正数（0、负数、缺失）时取模没有意义，只检查上下限
function inRange(value: number, range: { min: number; max: number; step: number }): boolean {
    if (value < range.min || value > range.max) return false;
    if (!(range.step > 0)) return true;
    const mod = (value - range.min) % range.step;
    return mod < 1e-6 || range.step - mod < 1e-6;
}

function validateValue(node: GraphNode, property: MiotPropertyCapability, operator: unknown, v1: unknown, v2?: unknown): ValidationError[] {
    const errors: ValidationError[] = [];
    if (property.list && (operator !== 'include' || !Array.isArray(v1))) {
        return [error(node, 'enum_filter', mcpText("{0} 是枚举字段，必须使用 operator=\"include\" 和数组 v1；允许值 {1}", property.desc, JSON.stringify(property.list.map((item) => item.value))))];
    }
    const integer = INTEGER_BOUNDS.has(property.dtype);
    const allowed = integer ? ['=', '!=', '>', '<', '>=', '<=', 'between', 'include'] : property.dtype === 'float' ? ['>', '<', 'between'] : ['='];
    if (typeof operator !== 'string' || !allowed.includes(operator) || (operator === 'include' && !Array.isArray(v1))) {
        return [error(node, 'invalid_operator', mcpText("{0} 不支持比较符 {1}", property.desc, String(operator)))];
    }
    if (operator === 'between' && v2 === undefined) return [error(node, 'range_between', mcpText("{0} 使用 between 时必须提供 v2", property.desc))];
    const values = operator === 'between' ? [v1, v2] : operator === 'include' && Array.isArray(v1) ? v1 : [v1];
    for (const value of values) {
        const valid = validScalar(value, property.dtype);
        if (property.list && (!valid || !property.list.some((item) => item.value === value))) {
            errors.push(error(node, 'enum_value', mcpText("{0} 不支持值 {1}；允许值 {2}", property.desc, JSON.stringify(value), JSON.stringify(property.list.map((item) => item.value)))));
        } else if (!valid) errors.push(error(node, 'value_type', mcpText("{0} 需要 {1} 类型值", property.desc, property.dtype)));
        else if (property.range && typeof value === 'number' && !inRange(value, property.range)) errors.push(error(node, 'range_value', mcpText("{0} 值 {1} 超出范围 {2}", property.desc, value, JSON.stringify(property.range))));
    }
    if (operator === 'between' && typeof v1 === 'number' && typeof v2 === 'number' && v1 > v2) errors.push(error(node, 'range_order', mcpText("{0} 的 v1 不能大于 v2", property.desc)));
    return errors;
}

function validateActionInputValue(node: GraphNode, property: MiotPropertyCapability, value: unknown): ValidationError[] {
    if (property.range && typeof value === 'number' && !inRange(value, property.range)) {
        return [error(node, 'action_input_range', mcpText("{0} 值 {1} 超出范围 {2}", property.desc, value, JSON.stringify(property.range)))];
    }
    if (!validScalar(value, property.dtype)) return [error(node, 'action_input_type', mcpText("{0} 需要 {1} 类型值", property.desc, property.dtype))];
    if (property.list && !property.list.some((item) => item.value === value)) {
        return [error(node, 'action_input_enum', mcpText("{0} 不支持值 {1}；允许值 {2}", property.desc, JSON.stringify(value), JSON.stringify(property.list.map((item) => item.value))))];
    }
    return [];
}

function validateAction(node: GraphNode, actions: Map<string, MiotActionCapability>): ValidationError[] {
    const siid = node.props.siid;
    const aiid = node.props.aiid;
    if (typeof siid !== 'number' || typeof aiid !== 'number') return [error(node, 'missing_action', mcpText("动作节点缺少 siid 或 aiid"))];
    const action = actions.get(`${siid}/${aiid}`);
    if (!action) return [error(node, 'unknown_action', mcpText("找不到动作 siid={0}, aiid={1}", siid, aiid))];
    const inputs = node.props.ins;
    if (!Array.isArray(inputs)) return action.in.length ? [error(node, 'missing_action_input', mcpText("{0} 需要输入参数", action.desc))] : [];

    const errors: ValidationError[] = [];
    const seen = new Set<number>();
    for (const input of inputs) {
        if (!input || typeof input !== 'object') { errors.push(error(node, 'invalid_action_input', mcpText("{0} 的输入参数格式错误", action.desc))); continue; }
        const entry = input as Record<string, unknown>;
        const property = typeof entry.piid === 'number' ? action.in.find((item) => item.piid === entry.piid) : undefined;
        if (!property) { errors.push(error(node, 'unknown_action_input', mcpText("{0} 不支持输入 piid={1}", action.desc, String(entry.piid)))); continue; }
        if (seen.has(property.piid)) { errors.push(error(node, 'duplicate_action_input', mcpText("{0} 的参数 piid={1} 重复赋值", action.desc, property.piid))); continue; }
        seen.add(property.piid);
        if (!knownFormat(property.dtype)) { errors.push(error(node, 'unknown_property_type', mcpText("{0} 未提供可用的数据格式", property.desc))); continue; }
        if (typeof entry.id === 'string' && typeof entry.scope === 'string') {
            if (!graphDtypeMatches(property.dtype, entry.dtype, true)) errors.push(error(node, 'action_input_type', mcpText("{0} 的 MIOT 类型为 {1}，变量类型不兼容", property.desc, property.dtype)));
            continue;
        }
        errors.push(...validateActionInputValue(node, property, entry.value));
    }
    for (const property of action.in) {
        if (!seen.has(property.piid)) {
            errors.push(error(node, 'missing_action_input', mcpText("{0} 缺少输入 {1}", action.desc, property.desc)));
        }
    }
    return errors;
}

function variableReferences(nodes: GraphNode[]): VariableReference[] {
    const references: VariableReference[] = [];
    const add = (node: GraphNode, value: unknown, expectedType?: 'number' | 'string'): void => {
        if (!value || typeof value !== 'object') return;
        const ref = value as Record<string, unknown>;
        if (typeof ref.id === 'string' && typeof ref.scope === 'string') references.push({ node, id: ref.id, scope: ref.scope, expectedType });
    };

    for (const node of nodes) {
        const props = node.props as Record<string, unknown> | undefined;
        if (!props || typeof props !== 'object') continue;
        const declaredType = props.varType === 'string' || props.dtype === 'string' ? 'string' : 'number';
        const resultType = node.type === 'varSetString' ? 'string' : ['varSetNumber', 'deviceInputSetVar', 'deviceGetSetVar', 'varChange', 'varGet'].includes(node.type) ? declaredType : undefined;
        if (resultType) add(node, props, resultType);
        if (node.type === 'deviceOutput' && typeof props.aiid !== 'number') {
            const dtype = props.dtype;
            add(node, props, dtype === 'string' ? 'string' : dtype === 'number' ? 'number' : undefined);
        }
        if (node.type === 'deviceOutput' && Array.isArray(props.ins)) for (const input of props.ins) {
            const dtype = input && typeof input === 'object' ? (input as Record<string, unknown>).dtype : undefined;
            add(node, input, dtype === 'string' ? 'string' : dtype === 'number' ? 'number' : undefined);
        }
        if (node.type === 'deviceInputSetVar' && Array.isArray(props.arguments)) for (const argument of props.arguments) {
            const dtype = argument && typeof argument === 'object' ? (argument as Record<string, unknown>).dtype : undefined;
            add(node, argument, dtype === 'string' ? 'string' : 'number');
        }
        if (Array.isArray(props.elements)) for (const element of props.elements) {
            if (element && typeof element === 'object' && (element as Record<string, unknown>).type === 'var') add(node, element, node.type === 'varSetNumber' ? 'number' : undefined);
        }
    }
    return references;
}

export function graphReferencesVariable(nodes: GraphNode[], id: string, scope: string): boolean {
    return variableReferences(nodes).some((reference) => reference.id === id && reference.scope === scope);
}

/** 变量校验选项 */
export interface VariableValidationOptions {
    /** 本规则变量声明（创建前尚未写入网关）；scope 为 "rule" 的引用只在这里解析 */
    ruleVariables?: Array<{ id: string; type: 'number' | 'string' }>;
    /**
     * 本次调用将要创建的变量（任意作用域，含 var 声明、variables 参数和宏生成的变量），预览时视为已存在。
     * 网关上已有同名变量时以网关为准；作用域读取失败而引用的变量在这里声明过时不报错（新规则作用域在创建第一个变量前不存在）
     */
    declaredVariables?: Array<{ scope: string; id: string; type: 'number' | 'string' }>;
}

export async function validateGraphVariablesWithGateway(gateway: GatewayClient, nodes: GraphNode[], options?: VariableValidationOptions): Promise<ValidationError[]> {
    const errors: ValidationError[] = [];
    const variablesByScope = new Map<string, Map<string, Variable>>();
    const ruleVariables = options?.ruleVariables ? new Map(options.ruleVariables.map((variable) => [variable.id, variable])) : undefined;
    const declared = new Map((options?.declaredVariables || []).map((variable) => [`${variable.scope}/${variable.id}`, variable]));
    const references = variableReferences(nodes);
    // 用到的作用域同时读取，而不是逐个排队
    const scopes = [...new Set(references.map((reference) => reference.scope).filter((scope) => scope !== 'rule'))];
    const scopeResults = await Promise.all(scopes.map(async (scope) => {
        try {
            const response = await gateway.callApi<Variable[] | Record<string, Variable>>('getVarList', { scope }, 10000);
            const entries = Array.isArray(response)
                ? response.flatMap((variable) => typeof variable.id === 'string' ? [[variable.id, variable] as const] : [])
                : Object.entries(response || {});
            return { scope, variables: new Map(entries) as Map<string, Variable> };
        } catch (cause) {
            return { scope, cause };
        }
    }));
    const failedScopes = new Map<string, unknown>();
    for (const result of scopeResults) {
        if ('variables' in result) variablesByScope.set(result.scope, result.variables!);
        else failedScopes.set(result.scope, result.cause);
    }
    for (const reference of references) {
        // 本规则变量：只对照声明，不访问网关
        if (reference.scope === 'rule') {
            const declared = ruleVariables?.get(reference.id);
            if (!ruleVariables || !declared) errors.push(error(reference.node, 'unknown_variable', mcpText("本规则变量 rule/{0} 未声明；请在 variables 中声明", reference.id)));
            else if (reference.expectedType && declared.type !== reference.expectedType) errors.push(error(reference.node, 'variable_type_mismatch', mcpText("变量 rule/{0} 类型为 {1}，需要 {2}", reference.id, declared.type, reference.expectedType)));
            continue;
        }
        const pending = declared.get(`${reference.scope}/${reference.id}`);
        if (failedScopes.has(reference.scope)) {
            if (pending) {
                if (reference.expectedType && pending.type !== reference.expectedType) errors.push(error(reference.node, 'variable_type_mismatch', mcpText("变量 {0}/{1} 类型为 {2}，需要 {3}", reference.scope, reference.id, pending.type, reference.expectedType)));
                continue;
            }
            errors.push(error(reference.node, 'variable_scope_unavailable', mcpText("无法读取变量作用域 {0}: {1}", reference.scope, String(failedScopes.get(reference.scope)))));
            failedScopes.delete(reference.scope);
            variablesByScope.set(reference.scope, new Map());
        }
        const variable = variablesByScope.get(reference.scope)!.get(reference.id) ?? pending;
        if (!variable) errors.push(error(reference.node, 'unknown_variable', mcpText("变量 {0}/{1} 不存在", reference.scope, reference.id)));
        else if (reference.expectedType && variable.type !== reference.expectedType) errors.push(error(reference.node, 'variable_type_mismatch', mcpText("变量 {0}/{1} 类型为 {2}，需要 {3}", reference.scope, reference.id, String(variable.type), reference.expectedType)));
    }
    return errors;
}

function indexModel(device: DeviceCapabilities) {
    return {
        properties: new Map(device.properties.map((p) => [`${p.siid}/${p.piid}`, p])),
        events: new Map(device.events.map((e) => [`${e.siid}/${e.eiid}`, e])),
        actions: new Map(device.actions.map((a) => [`${a.siid}/${a.aiid}`, a])),
    };
}

// 只复用 fetchMiotSpec 已冻结的型号规格。直接传给校验器的可变对象仅在本次校验内建索引。
type NormalizedModel = Awaited<ReturnType<typeof fetchMiotSpec>>;
const modelBySpec = new WeakMap<NormalizedModel, DeviceCapabilities>();
const indexByModel = new WeakMap<DeviceCapabilities, ReturnType<typeof indexModel>>();

function validationModel(urn: string, spec: NormalizedModel): DeviceCapabilities {
    const cached = modelBySpec.get(spec);
    if (cached) return cached;
    const model = {
        urn, properties: spec.properties || [], events: spec.events || [],
        actions: (spec.actions || []).flatMap((action) => action.type === 'action' && typeof action.aiid === 'number'
            ? [{ siid: action.siid, aiid: action.aiid, desc: action.desc, in: action.in || [] }] : []),
    };
    modelBySpec.set(spec, model);
    indexByModel.set(model, indexModel(model));
    return model;
}

/** 型号规格按对象建索引，网关的可选性按 did 查询，两台同型号设备的上报能力可以不同。 */
export function validateGraphCapabilities(
    nodes: GraphNode[], devices: Map<string, DeviceCapabilities>,
    options: { reportedDids?: Set<string>; blocked?: Map<string, GeekReason[]> } = {},
): CapabilityValidationReport {
    const errors: ValidationError[] = [];
    const warnings: ValidationError[] = [];
    const indexes = new Map<DeviceCapabilities, ReturnType<typeof indexModel>>();
    for (const node of nodes) {
        // 缺少 props 的节点无法检查，直接判为无效（不能抛错）
        if (!node.props || typeof node.props !== 'object') { errors.push(error(node, 'missing_props', mcpText("props 缺失（必须为 {}）"))); continue; }
        if (!['deviceInput', 'deviceGet', 'deviceOutput', 'deviceInputSetVar', 'deviceGetSetVar'].includes(node.type)) continue;
        const props = node.props;
        const did = props.did;
        // 缺少 URN 或 Spec 读取失败的设备已在整图层面报过一次，不再逐节点重复报「找不到设备」
        if (typeof did === 'string' && options.reportedDids?.has(did)) continue;
        if (typeof did !== 'string' || !devices.has(did)) { errors.push(error(node, 'unknown_device', mcpText("找不到设备 {0}", String(did)))); continue; }
        const device = devices.get(did)!;
        if (node.cfg?.urn !== device.urn) {
            if (isSameDeviceUrnRevisionDiff(node.cfg?.urn, device.urn)) {
                warnings.push(warning(node, 'urn_mismatch', mcpText("节点 URN ({0}) 与设备 {1} 当前 URN ({2}) 版本不同，按当前设备能力继续校验", String(node.cfg?.urn), did, device.urn)));
            } else {
                errors.push(error(node, 'urn_mismatch', mcpText("节点 URN ({0}) 与设备 {1} 的 URN ({2}) 不一致", String(node.cfg?.urn ?? mcpText("缺失")), did, device.urn)));
                continue;
            }
        }
        const siid = props.siid;
        if (typeof siid !== 'number') { errors.push(error(node, 'missing_siid', mcpText("缺少 siid"))); continue; }
        const blocked = options.blocked?.get(did);
        if (blocked) {
            const role = node.type === 'deviceInput' ? 'trigger' : node.type === 'deviceInputSetVar' ? 'capture'
                : node.type === 'deviceOutput' ? (typeof props.aiid === 'number' ? 'action' : 'set') : 'query';
            const reasons = role === 'trigger' || role === 'capture' ? blocked : blocked.filter((reason) => reason !== 'no_push');
            if (reasons.length) warnings.push(warning(node, 'geek_unavailable', mcpText("设备 {0} 在极客版中暂不可选作 {1}（{2}）", did, node.type, reasons.map(geekReasonLabel).join(mcpText("、")))));
        }
        let index = indexes.get(device);
        if (!index) {
            index = indexByModel.get(device) ?? indexModel(device);
            indexes.set(device, index);
        }
        if ((node.type === 'deviceInput' || node.type === 'deviceInputSetVar') && typeof props.eiid === 'number') {
            const event = index.events.get(`${siid}/${props.eiid}`);
            if (!event) { errors.push(error(node, 'unknown_event', mcpText("找不到事件 siid={0}, eiid={1}", siid, String(props.eiid)))); continue; }
            if (node.type === 'deviceInputSetVar') {
                if (!event.arguments.length || !Array.isArray(props.arguments) || !props.arguments.length) {
                    errors.push(error(node, 'missing_event_arguments', mcpText("{0} 缺少事件参数赋值", event.desc)));
                    continue;
                }
                const seenPiids = new Set<number>();
                for (const argument of props.arguments) {
                    if (!argument || typeof argument !== 'object') { errors.push(error(node, 'invalid_event_argument', mcpText("{0} 的事件参数格式错误", event.desc))); continue; }
                    const entry = argument as Record<string, unknown>;
                    const property = typeof entry.piid === 'number' ? event.arguments.find((item) => item.piid === entry.piid) : undefined;
                    if (!property) { errors.push(error(node, 'unknown_event_argument', mcpText("{0} 不支持参数 piid={1}", event.desc, String(entry.piid)))); continue; }
                    if (seenPiids.has(property.piid)) { errors.push(error(node, 'duplicate_event_argument', mcpText("{0} 的参数 piid={1} 重复赋值", event.desc, property.piid))); continue; }
                    seenPiids.add(property.piid);
                    if (!knownFormat(property.dtype)) { errors.push(error(node, 'unknown_property_type', mcpText("{0} 未提供可用的数据格式", property.desc))); continue; }
                    if (typeof entry.id !== 'string' || typeof entry.scope !== 'string') errors.push(error(node, 'missing_event_argument_variable', mcpText("{0} 缺少变量 id 或 scope", property.desc)));
                    if (!graphDtypeMatches(property.dtype, entry.dtype, true)) errors.push(error(node, 'event_argument_type', mcpText("{0} 的 MIOT 类型为 {1}，变量类型不兼容", property.desc, property.dtype)));
                }
            }
            continue;
        }
        if (node.type === 'deviceOutput' && typeof props.aiid === 'number') {
            errors.push(...validateAction(node, index.actions));
            continue;
        }
        const piid = props.piid;
        const property = typeof piid === 'number' ? index.properties.get(`${siid}/${piid}`) : undefined;
        if (!property) { errors.push(error(node, 'unknown_property', mcpText("找不到属性 siid={0}, piid={1}", siid, String(piid)))); continue; }
        if (!knownFormat(property.dtype)) { errors.push(error(node, 'unknown_property_type', mcpText("{0} 未提供可用的数据格式", property.desc))); continue; }
        const requiredAccess = node.type === 'deviceInput' || node.type === 'deviceInputSetVar' ? 'notify' : node.type === 'deviceGet' || node.type === 'deviceGetSetVar' ? 'read' : 'write';
        if (!property.access.includes(requiredAccess)) errors.push(error(node, 'access_denied', mcpText("{0} 不支持 {1}", property.desc, requiredAccess)));
        const setVar = node.type === 'deviceInputSetVar' || node.type === 'deviceGetSetVar';
        const hasDynamicReference = node.type === 'deviceOutput' && (props.id !== undefined || props.scope !== undefined || props.dtype !== undefined);
        const dynamicOutput = hasDynamicReference && typeof props.id === 'string' && typeof props.scope === 'string' && props.dtype !== undefined;
        const variableValue = setVar || dynamicOutput;
        if (props.dtype !== undefined && !graphDtypeMatches(property.dtype, props.dtype, variableValue)) errors.push(error(node, 'dtype_mismatch', mcpText("{0} 的 MIOT 类型为 {1}，节点类型应兼容 {2}", property.desc, property.dtype, variableValue ? 'number' : property.dtype)));
        if (node.type === 'deviceOutput') {
            if (hasDynamicReference && !dynamicOutput) {
                errors.push(error(node, 'incomplete_variable_reference', mcpText("{0} 的动态变量引用必须同时提供 id、scope 和 dtype", property.desc)));
                continue;
            }
            if (dynamicOutput) {
                if (property.range && (props.min !== property.range.min || props.max !== property.range.max || props.step !== property.range.step)) {
                    errors.push(error(node, 'range_mismatch', mcpText("{0} 的动态变量范围应为 {1}", property.desc, JSON.stringify(property.range))));
                }
            } else {
                errors.push(...validateActionInputValue(node, property, props.value));
            }
        }
        else if (!setVar) errors.push(...validateValue(node, property, props.operator, props.v1, props.v2));
    }
    return { valid: errors.length === 0, errors, warnings, inspectedDids: [...devices.keys()], inspectedUrns: [...new Set([...devices.values()].map((device) => device.urn))] };
}

/** 能力校验选项 */
export interface CapabilityValidationOptions extends VariableValidationOptions {
    /** 只校验设备能力，不读取变量表（新建规则时变量作用域尚未创建） */
    skipVariables?: boolean;
}

export async function validateGraphCapabilitiesWithGateway(gateway: GatewayClient, graph: Graph, options?: CapabilityValidationOptions): Promise<CapabilityValidationReport> {
    const dids = [...new Set(graph.nodes.map((node) => node.props?.did).filter((did): did is string => typeof did === 'string'))];
    // 变量校验只依赖网关变量表，与设备能力拉取互不依赖，同时开始
    const variableErrors = options?.skipVariables ? Promise.resolve([] as ValidationError[]) : validateGraphVariablesWithGateway(gateway, graph.nodes, options);
    variableErrors.catch(() => undefined);
    const response: Pick<DeviceListResponse, 'devList'> = { devList: dids.length > 0 ? await getDeviceListFor(gateway, dids) : {} };
    const specs = new Map<string, DeviceCapabilities>();
    const specErrors = new Map<string, unknown>();
    const errors: ValidationError[] = [];
    const reportedDids = new Set<string>();
    // 不同 URN 并行拉取（fetchMiotSpec 自带缓存与超时）
    const urns = [...new Set(dids.map((did) => response.devList?.[did]?.urn).filter((urn): urn is string => Boolean(urn)))];
    await mapLimit(urns, SCAN_CONCURRENCY, async (urn) => {
        try {
            specs.set(urn, validationModel(urn, await fetchMiotSpec(urn)));
        } catch (cause) {
            specErrors.set(urn, cause);
        }
    });
    const devices = new Map<string, DeviceCapabilities>();
    const blocked = new Map<string, GeekReason[]>();
    for (const did of dids) {
        const device = response.devList?.[did];
        if (!device?.urn) {
            errors.push({ nodeId: '(graph)', type: 'unknown_device', level: 'error', message: mcpText("设备 {0} 缺少本地 URN", did) });
            reportedDids.add(did);
            continue;
        }
        if (specErrors.has(device.urn)) {
            errors.push({ nodeId: '(graph)', type: 'spec_unavailable', level: 'error', message: mcpText("无法读取 {0} 的 MIOT Spec: {1}", device.urn, String(specErrors.get(device.urn))) });
            reportedDids.add(did);
        }
        const spec = specs.get(device.urn);
        if (spec) {
            devices.set(did, spec);
            const reasons = geekBlocks(device);
            if (reasons.length) blocked.set(did, reasons);
        }
    }
    const report = validateGraphCapabilities(graph.nodes, devices, { reportedDids, blocked: blocked.size ? blocked : undefined });
    report.errors.push(...await variableErrors);
    report.errors.unshift(...errors);
    report.valid = report.errors.length === 0;
    return report;
}
