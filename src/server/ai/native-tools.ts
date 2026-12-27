import {tool} from 'ai';
import {jsonSchema} from '@ai-sdk/ui-utils';
import {READ_ONLY_GATEWAY_METHODS} from '../../core/tools/read-only';
import contractData from '../../../tests/fixtures/mcp/catalog.json';
import nativeCatalog from '../../../tests/fixtures/mcp/native-catalog.json';

const {tools} = contractData;

// Desktop additionally enforces this allowlist on the Rust side.
const reads = new Set([
    'get_devices', 'get_device', 'get_graphs', 'get_graph', 'query_rules', 'get_log',
    'check_layout', 'get_variables', 'get_variable_value', 'get_variable_config',
    'validate_graph', 'validate_graph_capabilities',
]);
const web = new Set([
    ...reads, 'call_api', 'patch_graph', 'put_graph_text', 'create_graph', 'update_graph',
    'delete_graph', 'toggle_graph', 'set_variable', 'create_variable', 'delete_variable',
]);
// The desktop's opt-in home queries never include local preferences, camera
// sessions, VRF or control methods. Keep the existing Web tool surface intact.
const desktopReads = new Set([
    ...reads, 'get_rooms', 'health_check', 'get_data_sources', 'get_properties',
    'get_history', 'trace', 'snapshot', 'compare_snapshot', 'control_capabilities',
]);

type Fields = Record<string, unknown>;

// 旧网页还会直接传 {nodes, cfg}，Rust 按 {graph: {id, nodes, cfg}} 校验。
function nativeArgs(name: string, input: Fields): Fields {
    if (name === 'get_device') return {detail: 'full', ...input};
    if (name === 'validate_graph' && input.nodes !== undefined && input.graph === undefined) {
        const {id, cfg, nodes, ...rest} = input;
        const graphId = cfg && typeof cfg === 'object' && 'id' in cfg ? cfg.id : id;
        return {...rest, graph: {id: graphId || 'draft', nodes, ...(cfg === undefined ? {} : {cfg})}};
    }
    return input;
}

function webResult(name: string, data: Fields) {
    switch (name) {
        case 'validate_graph': {
            const items = (list: unknown) => (list as Fields[]).map(({nodeId, ...issue}) => ({node: nodeId, ...issue}));
            const errors = items(data.errors);
            const warnings = items(data.warnings);
            if (!errors.length && !warnings.length) return {success: true, valid: data.valid, message: '规则校验通过'};
            const message = errors.length ? `发现 ${errors.length} 个错误，必须修复后才能创建规则` : `校验通过（${warnings.length} 个警告）`;
            return {success: true, valid: data.valid, errors, warnings, message};
        }
        case 'validate_graph_capabilities': return {...data, success: true};
        case 'get_device': return {success: true, data: data.devices, ...(data.evidenceScan ? {evidenceScan: data.evidenceScan} : {})};
        case 'get_devices': return {success: true, data: data.devices};
        case 'get_graphs': return {success: true, data: data.graphs};
        case 'get_variables': return {success: true, data: data.variables};
        case 'call_api': return {success: true, data: data.result};
        default: return {success: true, data, ...(typeof data.message === 'string' ? {message: data.message} : {})};
    }
}

export function nativeAgentTools(
    gateway: {call(name: string, args: Fields): Promise<Fields>},
    mode: 'web' | 'read-only' = 'web',
) {
    const readOnly = mode === 'read-only';
    const definitions = readOnly ? [...tools, ...nativeCatalog.tools] : tools;
    return Object.fromEntries(definitions.flatMap(definition => {
        const name = definition.name.replace(/^mijia_/, '');
        if (readOnly ? !desktopReads.has(name) || definition.annotations?.readOnlyHint !== true : !web.has(name)) return [];
        const webName = name === 'call_api' ? 'call_gateway_api' : name;
        // 与服务端共用参数定义，兼容网页旧校验格式和 get_device 的完整详情默认值。
        const schema = definition.inputSchema;
        const fields = schema.properties;
        const properties = {...fields} as Fields;
        if (readOnly) {
            delete properties.local;
            delete properties.allowHa;
        }
        if (name === 'validate_graph' && 'graph' in fields && fields.graph?.properties) {
            const {nodes, cfg} = fields.graph.properties;
            Object.assign(properties, {nodes, cfg});
        }
        if (name === 'get_device' && 'detail' in fields) properties.detail = {...fields.detail, default: 'full'};
        return [[webName, tool({
            description: name === 'get_device' ? '获取设备详情及 MIOT Spec 能力，默认完整返回。' : definition.description,
            parameters: jsonSchema<Fields>({...schema, properties} as Parameters<typeof jsonSchema>[0]),
            execute: async (input) => {
                if (readOnly && (!input || typeof input !== 'object' || 'local' in input || 'allowHa' in input || 'execute' in input)) {
                    return {success: false, error: 'invalid_request'};
                }
                if (name === 'call_api' && !READ_ONLY_GATEWAY_METHODS.has(String(input.method))) {
                    return {success: false, error: '该方法不在已验证的只读 API 白名单中'};
                }
                try {
                    const args = nativeArgs(name, input);
                    return webResult(name, await gateway.call(definition.name, args));
                } catch (error) {
                    if (readOnly) return {success: false, error: 'read_failed'};
                    return {success: false, error: error instanceof Error ? error.message : '共享服务调用失败'};
                }
            },
        })]];
    }));
}
