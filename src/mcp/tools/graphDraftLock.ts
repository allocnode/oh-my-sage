import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import { performance } from 'node:perf_hooks';
import { mcpText } from '../../i18n/mcp.js';

const LOCK_WAIT_MS = 1_000;
const pause = new Int32Array(new SharedArrayBuffer(4));

// 仅适用于本机的私有状态目录。无法判断进程状态时保守地视为存活。
export function ownerAlive(pid: number): boolean {
    if (!Number.isInteger(pid) || pid <= 0 || pid > 0x7fffffff) return true;
    try {
        process.kill(pid, 0);
        return true;
    } catch (error) {
        return (error as NodeJS.ErrnoException).code !== 'ESRCH';
    }
}

function removeEmpty(directory: string): void {
    try {
        fs.rmdirSync(directory);
    } catch (error) {
        // 两个进程同时回收时，另一个进程可能已经取得了一把新的非空锁。
        if (!['ENOENT', 'ENOTEMPTY', 'EEXIST'].includes((error as NodeJS.ErrnoException).code ?? '')) throw error;
    }
}

function reap(directory: string): void {
    try {
        if (!fs.lstatSync(directory).isDirectory()) return;
        const names = fs.readdirSync(directory);
        if (names.length === 1) {
            const match = /^(\d+)\.[0-9a-f-]{36}$/.exec(names[0]);
            if (!match || ownerAlive(Number(match[1]))) return;
            // 只删除刚才确认失效的唯一标记，绝不递归删除可能已更换所有者的锁。
            fs.unlinkSync(path.join(directory, names[0]));
        }
        if (names.length <= 1) removeEmpty(directory);
    } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    }
}

/** 将含有所有者标记的目录原子改名。非空目录不能被另一位写入者覆盖。
 * 只在同步读改写期间持锁，不跨越对中枢的异步调用。 */
export function withDraftLock<T>(file: string, run: () => T): T {
    fs.mkdirSync(path.dirname(file), { recursive: true, mode: 0o700 });
    const lock = `${file}.lock`;
    const stage = fs.mkdtempSync(`${lock}.`);
    const marker = `${process.pid}.${randomUUID()}`;
    let owned = stage;
    try {
        fs.writeFileSync(path.join(stage, marker), '', { flag: 'wx', mode: 0o600 });
        let deadline: number | undefined;
        let delay = 2;
        for (;;) {
            try {
                fs.renameSync(stage, lock);
                owned = lock;
                break;
            } catch (error) {
                const code = (error as NodeJS.ErrnoException).code ?? '';
                if (!['EEXIST', 'ENOTEMPTY', 'EPERM', 'EACCES'].includes(code)) throw error;
                // Windows 落盘偶尔超过 100 ms。仅发生争用才退避，按单调时钟限制同步等待。
                deadline ??= performance.now() + LOCK_WAIT_MS;
                reap(lock);
                const remaining = deadline - performance.now();
                if (remaining <= 0) throw new Error(mcpText("草稿库忙，请稍后重试"));
                Atomics.wait(pause, 0, 0, Math.min(delay, remaining));
                delay = Math.min(delay * 2, 20);
            }
        }
        return run();
    } finally {
        fs.rmSync(path.join(owned, marker), { force: true });
        removeEmpty(owned);
    }
}
