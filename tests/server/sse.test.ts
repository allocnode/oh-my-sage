import assert from 'node:assert/strict';
import test from 'node:test';
import { takeSseEvents } from '../../src/components/sse';

test('SSE 事件跨分块拼接，剩余部分留到下一块', () => {
    const first = takeSseEvents('data: {"a":1}\n\ndata: {"b"');
    assert.deepEqual(first.events, ['{"a":1}']);
    assert.equal(first.rest, 'data: {"b"');
    const second = takeSseEvents(`${first.rest}:2}\n\ndata: [DONE]\n\n`);
    assert.deepEqual(second.events, ['{"b":2}', '[DONE]']);
    assert.equal(second.rest, '');
});

test('SSE 解析兼容 CRLF 与多行 data', () => {
    assert.deepEqual(takeSseEvents('data: x\r\ndata: y\r\n\r\n: comment\n\n').events, ['x\ny']);
});
