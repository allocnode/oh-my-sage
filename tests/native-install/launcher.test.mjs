import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { binaryName, checkedArtifact, checksum, hostTarget, targets } from '../../scripts/native-artifact.mjs';

function fixture(t) {
    const root = mkdtempSync(join(tmpdir(), 'sage npm '));
    t.after(() => rmSync(root, { force: true, recursive: true }));
    mkdirSync(join(root, 'scripts'));
    for (const script of ['launch-mcp.mjs', 'native-artifact.mjs', 'pack-native.mjs']) {
        cpSync(new URL('../../scripts/' + script, import.meta.url), join(root, 'scripts', script));
    }
    mkdirSync(join(root, 'dist/mcp/mcp'), { recursive: true });
    writeFileSync(join(root, 'dist/mcp/mcp/cli.js'), 'console.log("legacy");');
    writeFileSync(join(root, 'package.json'), JSON.stringify({ version: '0.3.0' }));
    const run = (args, env = {}, cmd = 'launch-mcp.mjs') => {
        // Windows runners hash a full Node executable before the nested
        // version check. Allow for cold disk reads without changing the
        // production binary's own version-check timeout.
        const result = spawnSync(process.execPath, [join(root, 'scripts', cmd), ...args], {
            cwd: root, windowsHide: true, encoding: 'utf8', timeout: 30000,
            env: { SystemRoot: process.env.SystemRoot, ...env },
        });
        assert.ifError(result.error);
        assert.equal(result.signal, null, cmd + ' terminated by signal ' + result.signal);
        return result;
    };
    return { root, run };
}

test('legacy by default and no silent downgrade on native startup failure', t => {
    const { run } = fixture(t);
    assert.equal(run([]).stdout.trim(), 'legacy');
    for (const [args, env] of [
        [['--native'], {}],
        [[], { OH_MY_SAGE_RUNTIME: 'native' }],
        [[], { OH_MY_SAGE_RUNTIME: 'typo' }],
        [[], { OH_MY_SAGE_NATIVE_BIN: '../untrusted' }],
        [[], { OH_MY_SAGE_NATIVE_BIN: process.execPath }],
        [[], { OH_MY_SAGE_NATIVE_BIN: process.execPath, OH_MY_SAGE_NATIVE_SHA256: 'wrong' }],
    ]) {
        const result = run(args, env);
        assert.equal(result.status, 1, result.stderr);
        assert.equal(result.stdout, '');
    }
});

test('the explicit binary must match the package version, arguments are not shell commands', t => {
    const { root, run } = fixture(t);
    // Some Linux Node binaries are larger than the native package size limit.
    const executable = process.platform === 'win32' ? process.execPath : join(root, 'stub');
    if (process.platform !== 'win32') {
        writeFileSync(executable, '#!/bin/sh\nif [ "$1" = "--version" ]; then echo ' + process.version
            + '; exit 0; fi\nprintf "%s\\n" "$3"\nexit 13\n', { mode: 0o700 });
    }
    writeFileSync(join(root, 'package.json'), JSON.stringify({ version: process.version }));
    const result = run(['--native', '-e', 'console.log(process.argv[1]);process.exit(13)', 'one & two'],
        { OH_MY_SAGE_NATIVE_BIN: executable, OH_MY_SAGE_NATIVE_SHA256: checksum(executable) });
    assert.equal(result.status, 13, result.stderr);
    assert.equal(result.stdout.trim(), 'one & two');
});

test('point releases and all five platform digests are checked before starting', t => {
    const { root } = fixture(t);
    const version = '0.3.0';
    assert.equal(targets.length, 5);
    assert.throws(() => binaryName('linux-armv7'));
    for (const target of targets) {
        const dir = join(root, target);
        mkdirSync(dir);
        const file = join(dir, binaryName(target));
        writeFileSync(file, 'fixture');
        const meta = { target, version, sha256: checksum(file) };
        const manifest = join(dir, 'manifest.json');
        writeFileSync(manifest, JSON.stringify(meta));
        assert.equal(checkedArtifact(root, target, version), file);
        assert.throws(() => checkedArtifact(root, target, '0.3.1'));
        writeFileSync(manifest, JSON.stringify({ ...meta, target: 'other' }));
        assert.throws(() => checkedArtifact(root, target, version));
        writeFileSync(manifest, JSON.stringify(meta));
        writeFileSync(file, 'modified');
        assert.throws(() => checkedArtifact(root, target, version));
    }
});

test('stage, start and reject a changed native bundle', { skip: process.platform === 'win32' }, t => {
    const { root, run } = fixture(t);
    const source = join(root, 'local test binary');
    writeFileSync(source, '#!/bin/sh\nif [ "$1" = "--version" ]; then echo 0.3.0; else echo "native:$1"; fi\n', { mode: 0o755 });
    const prepared = run([source, 'native'], {}, 'pack-native.mjs');
    assert.equal(prepared.status, 0, prepared.stderr);
    const result = run(['--native', '--http']);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout.trim(), 'native:--http');
    writeFileSync(join(root, 'native', hostTarget, binaryName(hostTarget)), 'changed');
    const changed = run([], { OH_MY_SAGE_RUNTIME: 'native' });
    assert.equal(changed.status, 1);
    assert.match(changed.stderr, /SHA-256/);
});

test('local installer escapes launchd/systemd settings and never starts a real service', { skip: process.platform === 'win32' }, t => {
    const {root, run} = fixture(t);
    const mocks = join(root, 'mocks');
    mkdirSync(mocks);
    mkdirSync(join(root, 'deploy'));
    cpSync(new URL('../../deploy/install-local.sh', import.meta.url), join(root, 'deploy/install-local.sh'));
    for (const [command, body] of Object.entries({
        uname: 'echo "$TEST_OS"', curl: 'exit 0', systemctl: 'exit 0',
        launchctl: '[ "$1" != print ]',
    })) writeFileSync(join(mocks, command), '#!/bin/sh\n' + body + '\n', {mode: 0o755});
    const install = (os, ...args) => spawnSync('bash', ['deploy/install-local.sh', ...args], {
        cwd: root, encoding: 'utf8', timeout: 8000,
        env: { HOME: root, PATH: mocks + ':' + process.env.PATH, USER: 'test', TEST_OS: os, OH_MY_SAGE_LANG: 'en' },
    });
    const token = 'a"&<b>\\%i$HOME#';
    for (const os of ['Linux', 'Darwin']) {
        for (const args of [['-p','0'],['-p','65536'],['-p','12\n'],['-t','a\nB=1'],['-n','../other','-u'],['-n','-other']]) {
            assert.equal(install(os, ...args).status, 1);
        }
        const file = join(root, os === 'Linux' ? '.config/systemd/user/oh-my-sage-mcp.service'
            : 'Library/LaunchAgents/com.oh-my-sage.oh-my-sage-mcp.plist');
        const installed = install(os, '-t', token);
        assert.equal(installed.status, 0, installed.stderr);
        assert.ok(installed.stdout.includes(JSON.stringify('Bearer ' + token)));
        const content = readFileSync(file,'utf8');
        assert.equal(statSync(file).mode & 0o777, 0o600);
        assert.ok(content.includes(os === 'Linux' ? 'a\\"&<b>\\\\%%i$HOME#' : 'a"&amp;&lt;b&gt;\\%i$HOME#'));
        assert.equal(install(os).status, 1);
        assert.equal(install(os, '--replace','--native').status, 1);
        assert.equal(readFileSync(file,'utf8'),content);
    }
    const source = join(root,'native stub');
    writeFileSync(source,'#!/bin/sh\n[ "$1" = --version ] || exit 2\necho 0.3.0\n',{mode:0o755});
    assert.equal(run([source,'native'],{},'pack-native.mjs').status,0);
    const native = install('Linux','--replace','--native');
    assert.equal(native.status,0,native.stderr);
    const unit = readFileSync(join(root,'.config/systemd/user/oh-my-sage-mcp.service'),'utf8');
    assert.ok(unit.includes(join(root,'native',hostTarget,binaryName(hostTarget))));
    assert.ok(!unit.includes('cli.js'));
});

test('Windows installer validates names and protects an existing task file', { skip: process.platform !== 'win32' }, t => {
    const {root} = fixture(t);
    mkdirSync(join(root,'deploy'));
    cpSync(new URL('../../deploy/install-local.ps1',import.meta.url),join(root,'deploy/install-local.ps1'));
    const install = args => spawnSync('pwsh', ['-NonInteractive','-NoProfile','-Command', `
        $ErrorActionPreference='Stop'
        function Get-ScheduledTask {}
        function New-ScheduledTaskAction { 'mock' }
        function New-ScheduledTaskTrigger { 'mock' }
        function New-ScheduledTaskPrincipal { 'mock' }
        function New-ScheduledTaskSettingsSet { 'mock' }
        function Register-ScheduledTask {}
        function Start-ScheduledTask {}
        function Stop-ScheduledTask { throw 'unexpected task' }
        function Unregister-ScheduledTask { throw 'unexpected uninstall' }
        function Invoke-RestMethod {}
        & ./deploy/install-local.ps1 ${args}
    `], {cwd:root,windowsHide:true,encoding:'utf8',timeout:15000,
        env:{...process.env,LOCALAPPDATA:root,GATEWAY_URL:'',OH_MY_SAGE_LANG:'en'}});
    for (const bad of ["-TaskName '../other' -Uninstall", '-Port 65536', '-Token "a`nB=1"', '-TaskName CON']) {
        assert.equal(install(bad).status,1);
    }
    const start = install(`-Token 'x"#test'`);
    assert.equal(start.status,0,start.stderr);
    assert.ok(start.stdout.includes('Bearer x\\"#test'));
    const file = join(root,'oh-my-sage','oh-my-sage-mcp.env');
    const content = readFileSync(file,'utf8');
    assert.ok(content.includes(`MCP_AUTH_TOKEN='x"#test'`));
    assert.equal(install('').status,1);
    assert.equal(install('-Replace -Native').status,1);
    assert.equal(readFileSync(file,'utf8'),content);
    const replace = install('-Replace -Port 3791');
    assert.equal(replace.status,0,replace.stderr);
    assert.match(readFileSync(file,'utf8'), /MCP_HTTP_PORT=3791/);
});
