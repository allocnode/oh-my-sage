// One explicit, native runner per OS/CPU. Keep desktop artifacts out of the npm CLI package.
import { createHash } from 'node:crypto';
import { closeSync, copyFileSync, lstatSync, mkdirSync, openSync, readdirSync, readFileSync, readSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const desktop = join(root, 'apps/desktop');
const tauri = join(desktop, 'src-tauri');

export const platforms = [
    { id: 'windows-x64', runner: 'windows-2025', target: 'x86_64-pc-windows-msvc', bundles: 'nsis,msi' },
    { id: 'windows-arm64', runner: 'windows-11-arm', target: 'aarch64-pc-windows-msvc', bundles: 'nsis,msi' },
    { id: 'macos-intel', runner: 'macos-15-intel', target: 'x86_64-apple-darwin', bundles: 'dmg' },
    { id: 'macos-arm64', runner: 'macos-26', target: 'aarch64-apple-darwin', bundles: 'dmg' },
    { id: 'linux-x64', runner: 'ubuntu-22.04', target: 'x86_64-unknown-linux-gnu', bundles: 'deb,rpm,appimage' },
    { id: 'linux-arm64', runner: 'ubuntu-22.04-arm', target: 'aarch64-unknown-linux-gnu', bundles: 'deb,rpm,appimage' },
];

const extensions = { nsis: '.exe', msi: '.msi', deb: '.deb', rpm: '.rpm', appimage: '.AppImage', dmg: '.dmg' };
const json = path => JSON.parse(readFileSync(path, 'utf8'));

export function matrix(scope) {
    const include = scope === 'all' ? platforms : platforms.filter(p => p.id === scope);
    if (!include.length) throw new Error('Unknown desktop build selection: ' + scope);
    return { include };
}

// WiX cannot use a semver prerelease suffix. Do not ship an MSI with a stale
// numeric version when the desktop app is bumped.
export function checkMsiVersion(version, configured) {
    const [base] = version.split('-');
    const msi = configured ?? version;
    const fields = msi.split('.');
    const limits = [255, 255, 65535, 65535];
    if (fields.slice(0, 3).join('.') !== base || fields.length > limits.length ||
        fields.some((field, i) => !/^\d+$/.test(field) || Number(field) > limits[i])) {
        throw new Error('Invalid or mismatched Windows MSI version: ' + msi);
    }
}

export function checkVersions() {
    const { version } = json(join(root, 'package.json'));
    const cfg = json(join(tauri, 'tauri.conf.json'));
    if (!/^\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$/.test(version) ||
        version !== cfg.version || version !== json(join(desktop, 'package.json')).version) {
        throw new Error('Desktop, Tauri and root application versions must match');
    }
    checkMsiVersion(version, cfg.bundle?.windows?.wix?.version);
    for (const dir of [root, desktop]) {
        const lock = json(join(dir, 'package-lock.json'));
        if (lock.version !== version || lock.packages?.['']?.version !== version) {
            throw new Error('npm lockfile version mismatch: ' + dir);
        }
    }
    for (const dir of [root, tauri]) {
        const manifest = readFileSync(join(dir, 'Cargo.toml'), 'utf8');
        if (/^version\s*=\s*"([^"]+)"/m.exec(manifest)?.[1] !== version) {
            throw new Error('Rust package version mismatch: ' + dir);
        }
    }
    if (process.env.GITHUB_REF_TYPE === 'tag' && process.env.GITHUB_REF_NAME !== 'v' + version) {
        throw new Error('Tag does not match the desktop package version');
    }
    return version;
}

function artifacts(p, version) {
    return p.bundles.split(',').map(bundle => ({
        bundle,
        suffix: extensions[bundle],
        name: 'Oh-My-Sage_' + version + '_' + p.id + extensions[bundle],
    }));
}

function requireFile(path) {
    const stat = lstatSync(path);
    if (!stat.isFile() || stat.size === 0) throw new Error('Invalid installer: ' + path);
}

export function collect(bundleRoot, out, platform, version) {
    mkdirSync(out, { recursive: true });
    for (const { bundle, suffix, name } of artifacts(platform, version)) {
        const folder = join(bundleRoot, bundle);
        const candidates = readdirSync(folder).filter(x => x.endsWith(suffix));
        if (candidates.length !== 1) throw new Error('Expected exactly one ' + suffix + ' in ' + folder);
        const file = join(folder, candidates[0]);
        requireFile(file);
        copyFileSync(file, join(out, name));
        console.log(name);
    }
}

function sha256(file) {
    const hash = createHash('sha256');
    const buf = Buffer.allocUnsafe(1024 * 1024);
    const fd = openSync(file, 'r');
    try {
        for (let n; (n = readSync(fd, buf)) > 0;) hash.update(buf.subarray(0, n));
    } finally {
        closeSync(fd);
    }
    return hash.digest('hex');
}

// Refuse missing, stale or additional files before creating or checking the manifest.
export function checksums(out, selection, version, verify = false) {
    const expected = selection.flatMap(p => artifacts(p, version).map(a => a.name)).sort();
    const files = readdirSync(out).filter(f => f !== 'SHA256SUMS').sort();
    if (!expected.length || expected.length !== files.length || expected.some((name, i) => files[i] !== name)) {
        throw new Error('Desktop installer set mismatch: ' + files.join(', '));
    }
    const body = expected.map(name => {
        const file = join(out, name);
        requireFile(file);
        return sha256(file) + '  ' + name + '\n';
    }).join('');
    const path = join(out, 'SHA256SUMS');
    if (verify) {
        requireFile(path);
        if (readFileSync(path, 'utf8') !== body) throw new Error('Desktop SHA256SUMS mismatch');
    } else {
        writeFileSync(path, body, {flag:'wx'});
    }
    console.log(expected.length + ' desktop packages verified');
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const [, , cmd, scope = 'all', out = 'dist/desktop'] = process.argv;
    const selection = matrix(scope);
    const version = checkVersions();
    if (cmd === 'matrix') {
        console.log(JSON.stringify(selection));
    } else if (cmd === 'collect' && selection.include.length === 1) {
        const p = selection.include[0];
        collect(join(tauri, 'target', p.target, 'release/bundle'), out, p, version);
    } else if (cmd === 'checksums' || cmd === 'verify') {
        checksums(out, selection.include, version, cmd === 'verify');
    } else {
        throw new Error('Expected matrix, collect, checksums or verify');
    }
}
