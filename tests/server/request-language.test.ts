import {test} from 'node:test';
import assert from 'node:assert/strict';
import {resolveLocale} from '../../src/i18n/locale';
import {localizeResponse} from '../../src/i18n/api';
import {createCoreTools} from '../../src/server/ai/tools-adapter';
import type {GatewayClient} from '../../src/core';

test('HTTP language priorities and diagnostics leave user content untouched', () => {
    for (const [input, expected] of [
        ['en-GB;q=0.7,zh-Hant-TW;q=1', 'zh'], ['en;q=0, zh-CN', 'zh'],
        ['es-ES, en;q=0.5', 'en'], ['zh;q=0, en-US', 'en'], ['*', 'zh'],
        ['C.UTF-8', 'zh'], ['POSIX', 'zh'], ['en_US.UTF-8','en'],
    ]) assert.equal(resolveLocale(input), expected);
    const devices = [{name: '规则已删除'}];
    const body = {error: '未连接到网关', devices, title: '未连接到网关'};
    assert.deepEqual(localizeResponse(body,'en'), {...body, error: 'Hub disconnected'});
    assert.equal(localizeResponse(body,'zh'), body);
});

test('English web tools have readable descriptions and preserve parameter contracts', () => {
    type WebTool = {description?: string; parameters: {jsonSchema: object}};
    const tools = (locale: 'zh' | 'en') => createCoreTools({} as GatewayClient, locale) as unknown as Record<string, WebTool>;
    const zh = tools('zh');
    const en = tools('en');
    const structure = (tool: WebTool) => JSON.stringify(tool.parameters.jsonSchema,
        (key, value) => key === 'description' ? undefined : value);
    for (const [name, tool] of Object.entries(en)) {
        const original = zh[name];
        assert.equal(structure(tool), structure(original), name);
        assert.doesNotMatch(tool.description ?? '', /\p{Script=Han}/u, name);
        assert.doesNotMatch(JSON.stringify(tool.parameters.jsonSchema), /"description":"[^"]*\p{Script=Han}/u, name);
    }
});
