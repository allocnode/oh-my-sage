import type {Locale} from './locale';

// Only translate known application messages. Names, session data and rule text
// may happen to match a translation key and must retain the user's spelling.
const en: Record<string, string> = {
    '未连接到网关': 'Hub disconnected',
    '请先登录连接网关': 'Sign in to connect to the hub first.',
    '成功连接到网关': 'Connected to the hub.',
    '访问令牌错误': 'Invalid access token.',
    '需要访问令牌': 'Access token required.',
    '请先验证网页访问权限': 'Enter the web access token first.',
    '暂时无法完成登录，请稍候再试或检查常驻服务配置。': 'Could not sign in. Try again or check the service configuration.',
    '登录码格式错误': 'Invalid hub code.',
    '请提供6位数字登录码': 'Enter the six-digit hub code.',
    '认证失败': 'Sign-in failed.',
    '认证失败，请检查网关配置或重新获取登录码': 'Check the hub settings or request a new sign-in code.',
    '认证失败，请检查共享服务的网关配置或重新获取登录码': 'Check the shared hub settings or request a new sign-in code.',
    '认证失败，请重新获取登录码': 'Sign-in failed. Request a new code.',
    '请在服务端设置 GATEWAY_URL': 'Set GATEWAY_URL on the server.',
    '无法连接共享服务，请检查配置和服务状态': 'Cannot reach the shared service. Check its settings and status.',
    '共享服务未确认操作结果，请先回读核对，不要重复提交': 'The shared service did not confirm the change. Read the current state before retrying.',
    '共享服务需要有效的 OH_MY_SAGE_URL、OH_MY_SAGE_TOKEN 和独立的 WEB_AUTH_TOKEN': 'Set OH_MY_SAGE_URL, OH_MY_SAGE_TOKEN and a separate WEB_AUTH_TOKEN.',
    '共享服务返回的数据不完整': 'Incomplete response from the shared service.',
    '规则已变化或无法确认版本，请刷新列表再操作': 'The rule changed or its version could not be verified. Refresh the list first.',
    '缺少 API Base URL 配置': 'Set LLM_BASE_URL.',
    '缺少 API Key 配置': 'Set LLM_API_KEY.',
    '缺少模型名称配置': 'Set LLM_MODEL.',
    '拒绝访问：请求的主机名不在允许列表中（可在 WEB_ALLOWED_HOSTS 中添加）': 'Host denied. Check WEB_ALLOWED_HOSTS.',
    '拒绝访问：不允许跨站请求': 'Cross-origin requests are not allowed.',
    '拒绝访问：请求体必须是 application/json': 'The request body must use application/json.',
    '未知错误': 'Unknown error.',
    '缺少消息内容': 'Enter a message.',
    '未知的 action': 'Unknown action',
    '操作失败': 'Operation failed.',
    '新对话': 'New chat',
    '获取 Session 列表失败': 'Could not load chats.',
    '创建 Session 失败': 'Could not create the chat.',
    '删除 Session 失败': 'Could not delete the chat.',
    '无效的 Session ID': 'Invalid chat ID.',
    'Session 不存在': 'Chat not found.',
    '获取 Session 详情失败': 'Could not load the chat.',
    '更新 Session 失败': 'Could not update the chat.',
    'Session 已更新': 'Chat updated.',
    'Session 已删除': 'Chat deleted.',
    '缺少 Session ID': 'Missing chat ID.',
    '缺少有效的 seq 参数': 'A valid seq value is required.',
    '请求体不是有效的 JSON': 'Invalid JSON body.',
    '请求体为空': 'The request body is empty.',
    '无效的 JSON': 'Invalid JSON.',
    '请求体必须是 JSON 对象': 'Expected a JSON object.',
    '请求体不是有效的 JSON 对象': 'Expected a JSON object.',
    'title 必须是字符串': 'The title must be a string.',
    'title 去掉首尾空白后应为 1-100 个字符': 'A trimmed title must contain 1 to 100 characters.',
    'isActive 必须是布尔值': 'isActive must be a boolean.',
    '未分组': 'Ungrouped',
    '获取设备列表失败': 'Could not list devices.',
    '获取规则列表失败': 'Could not list rules.',
    '缺少规则 ID': 'Missing rule ID.',
    '规则更新时间无效': 'Invalid rule timestamp.',
    'enable 参数必须为布尔值': 'enable must be a boolean.',
    '修改规则状态失败': 'Could not change the rule status.',
    '规则已删除': 'Rule deleted.',
    '删除规则失败': 'Could not delete the rule.',
    '该方法不在已验证的只读 API 白名单中': 'This method is not on the read-only API allowlist.',
    '规则校验通过': 'Rule validation passed.',
    '规则已启用': 'Rule enabled.',
    '规则已禁用': 'Rule disabled.',
    '请求已中止或出错，工具可能已执行，结果未知': 'The operation was interrupted. Check the current state before retrying.',
};

export function apiText(text: string, locale: Locale): string {
    if (locale === 'zh') return text;
    const prefix = text.startsWith('Error: ') ? 'Error: ' : '';
    const key = text.slice(prefix.length);
    return Object.hasOwn(en, key) ? prefix + en[key] : text;
}

export function localizeResponse(body: unknown, locale: Locale) {
    if (locale === 'zh' || !body || typeof body !== 'object' || Array.isArray(body)) return body;
    const result = {...body} as Record<string, unknown>;
    for (const key of ['message', 'error']) {
        if (typeof result[key] === 'string') result[key] = apiText(result[key], locale);
    }
    return result;
}
