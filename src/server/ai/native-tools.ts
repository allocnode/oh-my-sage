import {tool} from 'ai';
import {jsonSchema} from '@ai-sdk/ui-utils';
import {READ_ONLY_GATEWAY_METHODS} from '@/core/tools/misc';
import type {NativeGateway} from '../gateway/native';
import contractData from '../../../tests/fixtures/mcp/catalog.json';

const {tools} = contractData;

// 只开放网页版原有工具。认证、断开连接和未审核的新工具不交给模型。
const allowed = new Set([
    'get_devices', 'get_device', 'call_api', 'get_graphs', 'get_graph', 'patch_graph',
    'put_graph_text', 'query_rules', 'get_log', 'check_layout', 'create_graph',
    'update_graph', 'delete_graph', 'toggle_graph', 'get_variables', 'set_variable',
    'create_variable', 'delete_variable', 'get_variable_value', 'get_variable_config',
    'validate_graph', 'validate_graph_capabilities',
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

export function nativeAgentTools(gateway: NativeGateway) {
    return Object.fromEntries(tools.flatMap(definition => {
        const name = definition.name.replace(/^mijia_/, '');
        if (!allowed.has(name)) return [];
        const webName = name === 'call_api' ? 'call_gateway_api' : name;
        // 与服务端共用参数定义，兼容网页旧校验格式和 get_device 的完整详情默认值。
        const schema = definition.inputSchema;
        const fields = schema.properties;
        const properties = {...fields} as Fields;
        if (name === 'validate_graph' && fields.graph?.properties) {
            const {nodes, cfg} = fields.graph.properties;
            Object.assign(properties, {nodes, cfg});
        }
        if (name === 'get_device') properties.detail = {...fields.detail, default: 'full'};
        return [[webName, tool({
            description: name === 'get_device' ? '获取设备详情及 MIOT Spec 能力，默认完整返回。' : definition.description,
            parameters: jsonSchema<Fields>({...schema, properties} as Parameters<typeof jsonSchema>[0]),
            execute: async (input) => {
                if (name === 'call_api' && !READ_ONLY_GATEWAY_METHODS.has(String(input.method))) {
                    return {success: false, error: '该方法不在已验证的只读 API 白名单中'};
                }
                try {
                    const args = nativeArgs(name, input);
                    return webResult(name, await gateway.call(definition.name, args));
                } catch (error) {
                    return {success: false, error: error instanceof Error ? error.message : '共享服务调用失败'};
                }
            },
        })]];
    }));
}
