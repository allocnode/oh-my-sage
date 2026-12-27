import { createHash } from 'node:crypto';
import { closeSync, lstatSync, openSync, readFileSync, readSync } from 'node:fs';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

// Also used before TypeScript compilation. Keep in sync with src/i18n/system.ts.
function cliLanguage() {
    const { OH_MY_SAGE_LANG, LC_ALL, LC_MESSAGES, LANGUAGE, LANG } = process.env;
    const override = OH_MY_SAGE_LANG?.trim().split(/[-_.@]/)[0].toLowerCase();
    if (override === 'zh' || override === 'en') return override;
    try {
        const locale = LC_ALL || LC_MESSAGES || LANGUAGE?.split(':')[0] || LANG
            || (['win32', 'darwin'].includes(process.platform) ? Intl.DateTimeFormat().resolvedOptions().locale : 'zh');
        const code = locale.trim().split(/[-_.@]/)[0].toLowerCase();
        return code !== 'zh' && /^[a-z]{2,3}$/.test(code) ? 'en' : 'zh';
    } catch {
        return 'zh';
    }
}

export function cliText(zh, en, ...args) {
    const format = cliLanguage() === 'en' ? en : zh;
    return format.replace(/\{(\d+)\}/g, (_, index) => String(args[index]));
}

// 输入目录、产物文件名由打包器决定，不能让清单指定任意可执行路径。
export const targets = ['linux-x64', 'linux-arm64', 'win32-x64', 'darwin-x64', 'darwin-arm64'];
export const hostTarget = `${process.platform}-${process.arch}`;

export function binaryName(target) {
    if (!targets.includes(target)) throw new Error(cliText("该平台没有预编译服务，请设置 OH_MY_SAGE_NATIVE_BIN", "No prebuilt binary for this platform. Set OH_MY_SAGE_NATIVE_BIN."));
    return target === 'win32-x64' ? 'mijia-geek-mcp.exe' : 'mijia-geek-mcp';
}

export function checksum(file) {
    const stat = lstatSync(file);
    if (!stat.isFile() || stat.size === 0 || stat.size > 128 * 1024 * 1024) {
        throw new Error(cliText("原生程序必须是有效的普通文件", "Native executable must be a valid regular file"));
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
    if (!lstatSync(dir).isDirectory()) throw new Error(cliText("无效的原生程序目录", "Invalid native binary directory"));
    const manifest = join(dir, 'manifest.json');
    const info = lstatSync(manifest);
    if (!info.isFile() || info.size > 1024) throw new Error(cliText("无效的原生程序清单", "Invalid native binary manifest"));
    const meta = JSON.parse(readFileSync(manifest, 'utf8'));
    const file = join(dir, name);
    if (!meta || Object.keys(meta).length !== 3 || meta.version !== version ||
        meta.target !== target || meta.sha256 !== checksum(file)) {
        throw new Error(cliText("原生程序版本、平台或 SHA-256 校验失败", "Native binary version, platform or SHA-256 mismatch"));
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
    if (reported !== version) throw new Error(cliText("需要同版本原生程序 {0}", "A matching native binary (version {0}) is required", version));
}

// 两个平台的本机服务均直接运行包内已校验的程序，不依赖启动时的用户环境。
export function installedNative() {
    const root = fileURLToPath(new URL('../', import.meta.url));
    const { version } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
    const file = checkedArtifact(join(root, 'native'), hostTarget, version);
    checkVersion(file, version);
    return file;
}
