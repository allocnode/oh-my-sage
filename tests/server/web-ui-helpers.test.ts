import assert from 'node:assert/strict';
import test from 'node:test';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import Markdown from '../../src/components/Markdown';
import { hasWriteToolCall } from '../../src/components/writeTools';

test('Markdown 不渲染 <img>：远程图片改成链接，不会自动请求外部地址', () => {
    const html = renderToStaticMarkup(React.createElement(Markdown, { content: '看图 ![截图](https://evil.example/x.png?q=secret) 结束' }));
    assert.doesNotMatch(html, /<img/);
    assert.match(html, /<a href="https:\/\/evil.example\/x.png\?q=secret" target="_blank" rel="noopener noreferrer nofollow">\[图片\] 截图<\/a>/);
    // 原始 HTML 也不渲染
    const raw = renderToStaticMarkup(React.createElement(Markdown, { content: '<img src="https://evil.example/y.png">' }));
    assert.doesNotMatch(raw, /<img/);
    // javascript: 链接被清除
    const script = renderToStaticMarkup(React.createElement(Markdown, { content: '![x](javascript:alert(1))' }));
    assert.doesNotMatch(script, /javascript:/);
});

test('hasWriteToolCall：写工具才算，dryRun 预览和明确失败的调用不算', () => {
    assert.equal(hasWriteToolCall([{ tool: 'get_graph', args: { id: '1' } }]), false);
    assert.equal(hasWriteToolCall([{ tool: 'patch_graph', args: { id: '1', dryRun: true }, result: { success: true } }]), false);
    assert.equal(hasWriteToolCall([{ tool: 'patch_graph', args: { id: '1' }, result: { success: false } }]), false);
    assert.equal(hasWriteToolCall([{ tool: 'patch_graph', args: { id: '1' }, result: { success: true } }]), true);
    // 中止时结果未知，按已写入处理
    assert.equal(hasWriteToolCall([{ tool: 'toggle_graph', args: { id: '1', enable: false } }]), true);
});
