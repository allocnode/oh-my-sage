import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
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
    const run = (args, env = {}, cmd = 'launch-mcp.mjs') => spawnSync(
        process.execPath, [join(root, 'scripts', cmd), ...args],
        { cwd: root, windowsHide: true, encoding: 'utf8', timeout: 8000,
          env: { SystemRoot: process.env.SystemRoot, ...env } },
    );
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
