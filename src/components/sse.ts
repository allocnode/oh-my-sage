/**
 * 前端 SSE 解析
 */

/**
 * 解析 SSE 文本：按空行切分事件，返回完整事件的 data 与未完成的剩余部分。
 * 网络分块可能把一个事件切成两半，剩余部分要留到下一块拼接
 */
export function takeSseEvents(buffer: string): { events: string[]; rest: string } {
    const parts = buffer.replace(/\r\n/g, '\n').split('\n\n');
    const rest = parts.pop() ?? '';
    const events = parts.flatMap(part => {
        const data = part.split('\n').filter(line => line.startsWith('data:')).map(line => line.slice(5).replace(/^ /, '')).join('\n');
        return data ? [data] : [];
    });
    return {events, rest};
}
