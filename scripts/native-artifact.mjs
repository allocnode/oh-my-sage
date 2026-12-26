import { createHash } from 'node:crypto';
import { closeSync, lstatSync, openSync, readFileSync, readSync } from 'node:fs';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';

// 输入目录、产物文件名由打包器决定，不能让清单指定任意可执行路径。
export const targets = ['linux-x64', 'linux-arm64', 'win32-x64', 'darwin-x64', 'darwin-arm64'];
export const hostTarget = `${process.platform}-${process.arch}`;

export function binaryName(target) {
    if (!targets.includes(target)) throw new Error('该平台没有预编译服务，请设置 OH_MY_SAGE_NATIVE_BIN');
    return target === 'win32-x64' ? 'mijia-geek-mcp.exe' : 'mijia-geek-mcp';
}

export function checksum(file) {
    const stat = lstatSync(file);
    if (!stat.isFile() || stat.size === 0 || stat.size > 128 * 1024 * 1024) {
        throw new Error('原生程序必须是有效的普通文件');
    }
    const digest = createHash('sha256');
    const buffer = Buffer.allocUnsafe(64 * 1024);
    const fd = openSync(file, 'r');
    try {
        for (let read; (read = readSync(fd, buffer)) > 0;) digest.update(buffer.subarray(0, read));
        return digest.digest('hex');
    } finally {
        closeSync(fd);
    }
}

export function checkedArtifact(root, target, version) {
    const name = binaryName(target);
    const dir = join(root, target);
    if (!lstatSync(dir).isDirectory()) throw new Error('无效的原生程序目录');
    const manifest = join(dir, 'manifest.json');
    const info = lstatSync(manifest);
    if (!info.isFile() || info.size > 1024) throw new Error('无效的原生程序清单');
    const meta = JSON.parse(readFileSync(manifest, 'utf8'));
    const file = join(dir, name);
    if (!meta || Object.keys(meta).length !== 3 || meta.version !== version ||
        meta.target !== target || meta.sha256 !== checksum(file)) {
        throw new Error('原生程序版本、平台或 SHA-256 校验失败');
    }
    return file;
}

export function checkVersion(file, version) {
    // 核对版本无需读取用户的网关、账号或令牌配置。
    const env = process.platform === 'win32' ? { SystemRoot: process.env.SystemRoot } : {};
    const reported = execFileSync(file, ['--version'], {
        env, windowsHide: true, timeout: 5000, maxBuffer: 1024,
        encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    if (reported !== version) throw new Error(`需要同版本原生程序 ${version}`);
}
