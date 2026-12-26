#!/usr/bin/env node
// npm 安装无需 postinstall。只有显式选择原生模式才启动子进程。
import { readFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import { constants } from 'node:os';
import { cliText, checkedArtifact, checkVersion, checksum, hostTarget } from './native-artifact.mjs';

function launchNative(args, explicit) {
    const root = fileURLToPath(new URL('../', import.meta.url));
    const { version } = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
    let file;
    if (explicit) {
        if (!isAbsolute(explicit)) throw new Error(cliText("OH_MY_SAGE_NATIVE_BIN 必须是绝对路径", "OH_MY_SAGE_NATIVE_BIN must be an absolute path"));
        const digest = checksum(explicit);
        if (process.env.OH_MY_SAGE_NATIVE_SHA256 && process.env.OH_MY_SAGE_NATIVE_SHA256 !== digest) {
            throw new Error(cliText("OH_MY_SAGE_NATIVE_SHA256 校验失败", "OH_MY_SAGE_NATIVE_SHA256 checksum mismatch"));
        }
        checkVersion(explicit, version);
        file = explicit;
    } else {
        file = checkedArtifact(join(root, 'native'), hostTarget, version);
    }
    const child = spawn(file, args, { windowsHide: true, stdio: 'inherit' });
    child.once('error', () => {
        console.error(cliText("无法启动原生程序，请核对平台、架构和可执行权限", "Cannot start the native executable. Check the platform, architecture and execute permissions."));
        process.exitCode = 1;
    });
    for (const signal of ['SIGINT', 'SIGTERM']) {
        process.on(signal, () => child.kill(signal));
    }
    child.once('exit', (code, signal) => {
        process.exitCode = code ?? (128 + (constants.signals[signal] ?? 0));
    });
}

const args = process.argv.slice(2);
const explicit = process.env.OH_MY_SAGE_NATIVE_BIN;
const useFlag = args[0] === '--native';
const runtime = process.env.OH_MY_SAGE_RUNTIME || (explicit ? 'native' : 'typescript');
if (useFlag || runtime === 'native') {
    try {
        launchNative(useFlag ? args.slice(1) : args, explicit);
    } catch (error) {
        // 子进程或系统错误可能包含用户绝对路径，避免输出到客户端。
        const hint = error.code || error.status != null
            ? cliText("找不到可用的同版原生程序，请设置 OH_MY_SAGE_NATIVE_BIN", "No compatible native binary found. Set OH_MY_SAGE_NATIVE_BIN.")
            : error.message;
        console.error(cliText("无法启动原生服务：{0}", "Cannot start native service: {0}", hint));
        process.exitCode = 1;
    }
} else if (runtime === 'typescript') {
    if (args.includes('--help') || args.includes('-h')) {
        console.log(cliText("原生模式：oh-my-sage-mcp --native [--http]，可用 OH_MY_SAGE_NATIVE_BIN 指定同版程序的绝对路径。", "Native mode: oh-my-sage-mcp --native [--http]. Use OH_MY_SAGE_NATIVE_BIN for an absolute path to a matching binary."));
    }
    await import('../dist/mcp/mcp/cli.js');
} else {
    console.error(cliText("OH_MY_SAGE_RUNTIME 仅支持 typescript 和 native", "OH_MY_SAGE_RUNTIME must be typescript or native"));
    process.exitCode = 1;
}
