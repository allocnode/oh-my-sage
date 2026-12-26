import {apiText, localizeResponse} from '@/i18n/api';
import type {Locale} from '@/i18n/locale';
import {translate, withMcpLocale} from '@/i18n/mcp';
import catalog from '@/i18n/mcp-catalog.json';

const descriptions: Record<string,string> = {
    think: 'Record the next step for a complex automation. For simple lookups, use the relevant tool directly.',
    ask_user: 'Ask the user to choose or confirm a change. Wait for a response.',
    activate_skill: 'Load a skill by name.',
    read_skill_file: 'Read a reference document from a skill.',
    call_gateway_api: 'Use an allowlisted read-only method only for explicit diagnostics or when a dedicated tool cannot answer the request.',
    get_device: 'Look up devices and their MIOT capabilities by ID.',
    get_graph: 'Read a rule before editing. Use format=text for compact text, hash and layoutHash. For JSON, use detail=full or node_ids to inspect selected cards.',
    create_graph: 'Create a rule after confirmation. Supply exactly one of text or nodes. Validate structure and device capabilities first.',
};

const labels: Record<string,string> = {
    '"$livingOccupied"（全局）、"$R1234.x"（指定作用域）或 "x"（任意作用域）': '$livingOccupied (global), $R1234.x (scoped), or x (any scope)',
    'API 参数对象':'API parameters',
    'Skill 名称':'Skill name',
    'did 或设备名称':'Device ID or name',
    'get_graph 返回的 hash，用于拒绝过期修改':'Hash from get_graph to reject stale edits',
    'text=紧凑文本（推荐），json=沿用 detail/node_ids（默认）':'Use text for compact rules or json for detail/node_ids (default).',
    '下一步行动':'Next action',
    '兼容旧用法：节点列表，等同于 graph.nodes':'Alias for graph.nodes',
    '兼容旧用法：规则配置，可省略':'Alias for the optional graph.cfg',
    '变量 ID':'Variable ID',
    '变量作用域':'Variable scope',
    '只查这些规则':'Only include these rules',
    '只看这些节点':'Only include these nodes',
    '只返回各节点执行次数':'Only return execution counts per node',
    '只预览，不写入':'Preview without writing',
    '已验证的只读网关 API 方法名，例如 getApiList、getLog、getVarScopeList':'Allowlisted read-only method, e.g. getApiList, getLog, getVarScopeList',
    '思考内容':'Plan',
    '新节点列表':'Replacement nodes',
    '是否需要确认':'Require confirmation',
    '最多返回多少行（取最新），默认 200':'Most recent rows to return, default 200',
    '最近多少分钟，默认 60':'Lookback in minutes, default 60',
    '每类问题最多列出几条，默认 30':'Maximum results per issue type, default 30',
    '相对于 Skill 目录的文件路径':'Path relative to the skill directory',
    '节点文本包含的字符串':'Substring to match in node text',
    '节点类型，如 varChange':'Node type such as varChange',
    '读取文本时的 hash':'Original hash',
    '读取文本时的 layoutHash':'Original layoutHash',
    '超时时间（毫秒）':'Timeout in milliseconds',
    '选项列表':'Options',
    '问题内容':'Question',
};

// Clone schema metadata only. Zod validation and the executable stay intact.
function schemaInEnglish(schema: unknown): unknown {
    if (Array.isArray(schema)) return schema.map(schemaInEnglish);
    if (!schema || typeof schema !== 'object') return schema;
    return Object.fromEntries(Object.entries(schema).map(([key,value]) => [
        key, key === 'description' && typeof value === 'string'
            ? labels[value] ?? translate(value, 'en') : schemaInEnglish(value),
    ]));
}

function toolResult(value: unknown, locale: Locale) {
    const result = localizeResponse(value, locale);
    if (locale === 'en' && result && typeof result === 'object') {
        const data = result as Record<string,unknown>;
        for (const key of ['message','error']) {
            const text = data[key];
            if (typeof text !== 'string') continue;
            data[key] = translate(apiText(text, locale), locale)
                .replace(/^发现 (\d+) 个错误，必须修复后才能创建规则$/, 'Fix $1 errors before creating the rule.')
                .replace(/^校验通过（(\d+) 个警告）$/, 'Validation passed with $1 warnings.')
                .replace(/^已激活 Skill: /, 'Loaded skill: ')
                .replace(/^无法读取文件: /, 'Could not read file: ')
                .replace(/^Skill "(.*)" 不存在。可用的 Skills: /, 'Skill "$1" not found. Available skills: ');
        }
    }
    return result;
}

type AgentTool = {
    description?: string;
    parameters: {jsonSchema: unknown};
    execute?: (...args: unknown[]) => Promise<unknown>;
};

export function localizedTools<T extends object>(tools: T, locale: Locale): T {
    // Each Agent receives its own tool instances. Never mutate shared schemas.
    for (const [name, definition] of Object.entries(tools as Record<string, AgentTool>)) {
        if (locale === 'en') {
            const key = ('mijia_' + name) as keyof typeof catalog.tools;
            definition.description = descriptions[name] ?? catalog.tools[key]?.description ?? definition.description;
            definition.parameters = {...definition.parameters, jsonSchema: schemaInEnglish(definition.parameters.jsonSchema)};
        }
        const execute = definition.execute;
        if (execute) {
            definition.execute = (...args: unknown[]) => withMcpLocale(locale, async () =>
                toolResult(await execute(...args), locale));
        }
    }
    return tools;
}
