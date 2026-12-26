#!/usr/bin/env node
// 在目标操作系统上运行 node scripts/pack-native.mjs [程序路径] [产物目录]。
// 各平台的子目录可直接汇总为 OH_MY_SAGE_NATIVE_DIR，不打包调试符号和用户配置。
import { chmodSync, copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { binaryName, checksum, checkVersion, hostTarget } from './native-artifact.mjs';

const { version } = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'));
const name = binaryName(hostTarget);
const source = resolve(process.argv[2] || join('target', 'release', name));
const dir = resolve(process.argv[3] || 'dist/native', hostTarget);
const sha256 = checksum(source);
checkVersion(source, version);
mkdirSync(dir, { recursive: true });
const file = join(dir, name);
copyFileSync(source, file);
chmodSync(file, 0o755);
writeFileSync(join(dir, 'manifest.json'), JSON.stringify({ version, target: hostTarget, sha256 }) + '\n');
console.log(`${hostTarget} v${version} SHA-256 ${sha256}`);
