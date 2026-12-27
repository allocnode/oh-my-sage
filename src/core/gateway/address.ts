/** 与 Rust 的 gateway_url 使用相同的 HTTP 地址边界。拒绝 URL 自动修正的歧义输入。 */
export function parseGatewayAddress(value: string): URL {
    const authority = /^https?:\/\/([^/?#]+)/i.exec(value)?.[1];
    if (!authority || authority.includes('@') || authority.endsWith(':') || /[\\?#\r\n\t]/.test(value)) {
        throw new Error('Invalid gateway URL');
    }
    const parsed = new URL(value);
    if (!parsed.hostname || parsed.port === '0' || parsed.username || parsed.password) {
        throw new Error('Invalid gateway URL');
    }
    return parsed;
}

export function gatewaySocketUrl(value: string): string {
    const url = parseGatewayAddress(value.trim());
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    url.pathname = url.pathname.replace(/\/+$/, '') + '/centrallinkws/';
    return url.toString();
}
