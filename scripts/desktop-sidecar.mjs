// Run from any directory before tauri dev/build. Tauri strips the triple when bundling.
import { execFileSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { checkVersion } from './native-artifact.mjs';
import { platforms } from './desktop-packages.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const { values } = parseArgs({ options: { target: { type: 'string' }, debug: { type: 'boolean' } } });
const rustc = execFileSync('rustc', ['-vV'], { encoding: 'utf8', cwd: root });
const host = /^host: (\S+)/m.exec(rustc)?.[1];
const target = values.target ?? host;
const platform = platforms.find(p => p.target === target);
if (!platform) throw new Error('Unsupported desktop target: ' + target);

const args = ['build', '--locked', '--bin', 'mijia-geek-mcp'];
const output = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
if (values.target) args.push('--target', target);
if (!values.debug) args.push('--release');
execFileSync('cargo', args, { cwd: root, stdio: 'inherit' });

const ext = target.endsWith('-windows-msvc') ? '.exe' : '';
const source = join(output, values.target ?? '', values.debug ? 'debug' : 'release', 'mijia-geek-mcp' + ext);
const dir = join(root, 'apps/desktop/src-tauri/binaries');
const file = join(dir, 'mijia-geek-mcp-' + target + ext);
const { version } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
if (target === host || process.env.CI) checkVersion(source, version);
mkdirSync(dir, { recursive: true });
copyFileSync(source, file);
if (!ext) chmodSync(file, 0o755);
console.log('Staged desktop sidecar', target, version);
