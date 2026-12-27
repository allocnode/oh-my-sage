import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { checkMsiVersion, checkVersions, checksums, collect, matrix, platforms } from '../../scripts/desktop-packages.mjs';

const version = '0.8.0-preview.1';

function fixture(t) {
    const base = mkdtempSync(join(tmpdir(), 'desktop checks '));
    t.after(() => rmSync(base, { recursive: true, force: true }));
    const out = join(base, 'installers');
    function stage(platform) {
        const bundle = join(base, platform.id);
        for (const name of platform.bundles.split(',')) {
            const suffix = { nsis: 'exe', appimage: 'AppImage' }[name] ?? name;
            const folder = join(bundle, name);
            mkdirSync(folder, { recursive: true });
            writeFileSync(join(folder, 'Oh My Sage.' + suffix), platform.target + name);
        }
        collect(bundle, out, platform, version);
    }
    return { base, out, stage };
}

test('version agreement and the complete desktop matrix', () => {
    assert.match(checkVersions(), /^\d+\.\d+\.\d+/);
    assert.equal(matrix('all').include.length, 6);
    assert.equal(new Set(platforms.map(p => p.target)).size, 6);
    assert.deepEqual(matrix('windows-x64').include.map(p => p.target), ['x86_64-pc-windows-msvc']);
    assert.throws(() => matrix('windows-x86'), /Unknown/);
});

test('WiX receives a matching numeric version for previews and releases', () => {
    checkMsiVersion(version, '0.8.0.1');
    checkMsiVersion('0.8.0');
    checkMsiVersion('255.255.65535', '255.255.65535.65535');
    for (const value of [undefined, '0.7.0.1', '0.8.0.preview', '0.8.0.65536', '0.8.0.1.1']) {
        assert.throws(() => checkMsiVersion(version, value), /MSI version/);
    }
    assert.throws(() => checkMsiVersion('0.256.0'), /MSI version/);
});

test('twelve uniquely named installers, one manifest, rechecked after download', t => {
    const { out, stage } = fixture(t);
    platforms.forEach(stage);
    checksums(out, platforms, version);
    const lines = readFileSync(join(out, 'SHA256SUMS'), 'utf8').trimEnd().split('\n');
    assert.equal(lines.length, 12);
    for (const line of lines) {
        const [hash, name] = line.split('  ');
        assert.equal(hash, createHash('sha256').update(readFileSync(join(out, name))).digest('hex'));
    }
    checksums(out, platforms, version, true);
    writeFileSync(join(out, lines[0].split('  ')[1]), 'modified');
    assert.throws(() => checksums(out, platforms, version, true), /SHA256SUMS mismatch/);
});

test('partial trial downloads cannot be published as a complete set', t => {
    const { base, out, stage } = fixture(t);
    const { include } = matrix('windows-x64');
    const [target] = include;
    stage(target);
    checksums(out, include, version);
    const manifest = readFileSync(join(out, 'SHA256SUMS'), 'utf8');
    assert.match(manifest, /windows-x64\.exe\n/);
    assert.match(manifest, /windows-x64\.msi\n/);
    assert.throws(() => checksums(out, platforms, version, true), /set mismatch/);
    assert.throws(() => checksums(out, include, '0.9.0', true), /set mismatch/);
    writeFileSync(join(out, 'unlisted.exe'), 'unexpected');
    assert.throws(() => checksums(out, include, version, true), /set mismatch/);
    const path = join(base, target.id, 'nsis', 'Oh My Sage.exe');
    writeFileSync(path, '');
    assert.throws(() => collect(join(base, target.id), out, target, version), /Invalid installer/);
    writeFileSync(join(base, target.id, 'nsis', 'old.exe'), 'old');
    assert.throws(() => collect(join(base, target.id), out, target, version), /Expected exactly one/);
});
