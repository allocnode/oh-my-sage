import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import path from 'node:path';
import test from 'node:test';

const TSX = require.resolve('tsx/cli');

function run(args: string[], env: Record<string, string> = {}): Promise<{ code: number | null; stdout: string; stderr: string; timedOut: boolean }> {
    return new Promise((resolve) => {
        // stdin 保持打开：如果启动了 stdio 服务，进程不会自行退出
        const child = spawn(process.execPath, [TSX, ...args], { stdio: ['pipe', 'pipe', 'pipe'], env: { ...process.env, GATEWAY_URL: '', MCP_TRANSPORT: '', ...env } });
        let stdout = '';
        let stderr = '';
        let timedOut = false;
        child.stdout.on('data', (chunk) => { stdout += chunk; });
        child.stderr.on('data', (chunk) => { stderr += chunk; });
        const timer = setTimeout(() => { timedOut = true; child.kill(); }, 20000);
        child.on('exit', (code) => {
            clearTimeout(timer);
            resolve({ code, stdout, stderr, timedOut });
        });
    });
}

test('导入 src/mcp/index 只得到导出，不启动服务', async () => {
    const result = await run([path.join(__dirname, 'fixtures', 'import-index.ts')]);
    assert.equal(result.timedOut, false, `导入后进程没有退出，可能启动了服务：${result.stderr}`);
    assert.equal(result.code, 0, result.stderr);
    assert.match(result.stdout, /createServer/);
    assert.doesNotMatch(result.stderr, /running on/);
});

test('命令行入口 cli 支持 --version 与 --help 后立即退出', async () => {
    const cli = path.join(__dirname, '..', '..', 'src', 'mcp', 'cli.ts');
    const version = await run([cli, '--version']);
    assert.equal(version.code, 0, version.stderr);
    assert.match(version.stdout.trim(), /^\d+\.\d+\.\d+/);
    const help = await run([cli, '--help']);
    assert.equal(help.code, 0, help.stderr);
    assert.match(help.stdout, /oh-my-sage-mcp --http/);
});

test('GATEWAY_URL 格式错误时 stdio 与 HTTP 模式都在启动服务前以退出码 1 退出并说明原因', async () => {
    const cli = path.join(__dirname, '..', '..', 'src', 'mcp', 'cli.ts');
    for (const extra of [[], ['--http']]) {
        // HTTP 模式用端口 0，即使误启动也不会占用固定端口；正确行为是根本不监听
        const result = await run([cli, ...extra], { GATEWAY_URL: 'gateway.local:80', MCP_HTTP_PORT: '0' });
        assert.equal(result.timedOut, false, `进程没有退出，可能启动了服务：${result.stderr}`);
        assert.equal(result.code, 1, result.stderr);
        assert.match(result.stderr, /GATEWAY_URL 无效/);
        assert.match(result.stderr, /http:\/\/<网关 IP>/);
        assert.doesNotMatch(result.stderr, /running on/);
    }
});
