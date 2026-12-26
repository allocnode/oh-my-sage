import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { mcpText, translate, withMcpLocale } from '../../src/i18n/mcp';
import { formatDeviceListMarkdown } from '../../src/mcp/utils';

test('English and Chinese requests share the process but keep messages and input values separate', async () => {
    const name = '卧室 {0} / 已断开 $&';
    const format = (locale: 'zh' | 'en') => withMcpLocale(locale, async () => {
        await new Promise<void>(resolve => setImmediate(resolve));
        return {
            markdown: formatDeviceListMarkdown([{ name, did: 'fixture', online: true }], 1),
            missing: mcpText('变量 {0}/{1} 不存在', 'global', name),
        };
    });
    const [zh, en] = await Promise.all([format('zh'), format('en')]);
    assert.match(zh.markdown, /\[在线\]/);
    assert.match(en.markdown, /\[online\]/);
    assert.ok(zh.markdown.includes(name) && en.markdown.includes(name));
    assert.equal(zh.missing, '变量 global/' + name + ' 不存在');
    assert.equal(en.missing, 'Variable global/' + name + ' does not exist');
    assert.equal(translate(name, 'en'), name);
    assert.equal(translate('__proto__', 'en'), '__proto__');
});

test('stdio follows the operating system or an explicit override without changing tool contracts', t => {
    const dir = mkdtempSync(join(tmpdir(), 'sage-language-'));
    t.after(() => rmSync(dir, {recursive: true, force: true}));
    const input = [
        {id: 1, method: 'initialize', params: {
            protocolVersion: '2025-06-18', capabilities: {}, clientInfo: {name: 'test', version: '1'},
        }},
        {method: 'notifications/initialized'},
        {id: 2, method: 'tools/list', params: {}},
        {id: 3, method: 'tools/call', params: {name: 'mijia_status', arguments: {verify: true}}},
    ].map(message => JSON.stringify({jsonrpc: '2.0', ...message})).join('\n') + '\n';
    function inspect(override: string) {
        const child = spawnSync(process.execPath, ['--require', 'tsx/cjs', 'src/mcp/cli.ts'], {
            env: {
                NODE_ENV: 'test', SystemRoot: process.env.SystemRoot, PATH: process.env.PATH, LANG: 'en_GB.UTF-8',
                OH_MY_SAGE_LANG: override, OH_MY_SAGE_STATE_DIR: dir, GATEWAY_URL: '',
            },
            input, windowsHide: true, encoding: 'utf8', timeout: 20000,
        });
        assert.equal(child.status, 0, child.stderr);
        const messages = child.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line));
        const tools = messages.find(m => m.id === 2)?.result.tools;
        const status = messages.find(m => m.id === 3)?.result.structuredContent;
        assert.equal(tools.length, 32);
        assert.equal(status.connected, false);
        return {tools, status, stdout: child.stdout};
    }
    const en = inspect('');
    const zh = inspect('zh');
    assert.doesNotMatch(en.stdout, /\p{Script=Han}/u);
    assert.equal(en.status.error, 'Gateway not connected');
    assert.equal(zh.status.error, '网关未连接');
    function contract(tools: unknown) {
        return JSON.stringify(tools, (key, value) => ['title', 'description'].includes(key) ? undefined : value);
    }
    assert.equal(contract(en.tools), contract(zh.tools));
});
