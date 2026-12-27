/**
 * Session 存储实现
 * 使用 JSONL 格式保存对话历史
 */

import fs from 'fs';
import path from 'path';
import {getAppHome} from '../home';

/**
 * Session 元数据
 */
export interface SessionMeta {
    id: string;
    title: string;
    summary: string;
    createdAt: string;
    updatedAt: string;
    messageCount: number;
    isActive: boolean;
}

/**
 * Session 消息
 */
export interface SessionMessage {
    seq: number;
    role: 'user' | 'assistant' | 'compressed';
    content: string;
    timestamp: string;
    thinking?: string;
    toolCalls?: ToolCall[];
    /** 仅 compressed：摘要覆盖 seq 小于此值的消息，seq >= 此值的非摘要消息仍原样进入上下文 */
    keepFromSeq?: number;
}

/**
 * 工具调用记录
 */
export interface ToolCall {
    toolCallId?: string;  // Vercel AI SDK 的工具调用 ID
    tool: string;
    args: any;
    result: any;
    success: boolean;
}

/**
 * Session 索引
 */
interface SessionIndex {
    sessions: SessionMeta[];
}

/** Session ID 格式，与 generateId 生成的一致：session_<时间戳>_<小写字母数字> */
const SESSION_ID_PATTERN = /^session_\d+_[a-z0-9]+$/;

export function isValidSessionId(id: unknown): id is string {
    return typeof id === 'string' && SESSION_ID_PATTERN.test(id);
}

/** Session ID 格式不合法（可能是路径穿越尝试） */
export class InvalidSessionIdError extends Error {
    constructor(id: string) {
        super(`无效的 Session ID: ${id}`);
        this.name = 'InvalidSessionIdError';
    }
}

export const SESSION_TITLE_MAX_LENGTH = 100;

/**
 * 校验 PATCH /api/sessions/[id] 的请求体：title 为去掉首尾空白后 1-100 字的字符串，isActive 为布尔值；
 * 其他字段忽略
 */
export function parseSessionMetaUpdate(body: unknown): { updates: Partial<Pick<SessionMeta, 'title' | 'isActive'>> } | { error: string } {
    if (!body || typeof body !== 'object' || Array.isArray(body)) return {error: '请求体必须是 JSON 对象'};
    const {title, isActive} = body as Record<string, unknown>;
    const updates: Partial<Pick<SessionMeta, 'title' | 'isActive'>> = {};
    if (title !== undefined) {
        if (typeof title !== 'string') return {error: 'title 必须是字符串'};
        const trimmed = title.trim();
        if (!trimmed || trimmed.length > SESSION_TITLE_MAX_LENGTH) return {error: `title 去掉首尾空白后应为 1-${SESSION_TITLE_MAX_LENGTH} 个字符`};
        updates.title = trimmed;
    }
    if (isActive !== undefined) {
        if (typeof isActive !== 'boolean') return {error: 'isActive 必须是布尔值'};
        updates.isActive = isActive;
    }
    return {updates};
}

/**
 * Session Store 类
 */
export class SessionStore {
    private baseDir: string;
    /** 每个 Session 的写入队列：追加、截断、插入摘要按调用顺序串行，避免并发读改写得到重复的 seq */
    private writeQueues = new Map<string, Promise<unknown>>();

    constructor(baseDir: string = '.sessionstore') {
        // 相对路径以数据目录为根（默认 cwd，可用 OH_MY_SAGE_HOME 覆盖）
        this.baseDir = path.resolve(getAppHome(), baseDir);
        this.ensureDir();
    }

    /** 在该 Session 的写入队列里执行；前一个任务失败不影响后一个 */
    private withSessionLock<T>(sessionId: string, task: () => Promise<T>): Promise<T> {
        const previous = this.writeQueues.get(sessionId) ?? Promise.resolve();
        const run = previous.then(task);
        const tail = run.catch(() => undefined);
        this.writeQueues.set(sessionId, tail);
        // 队列空闲后移除，避免 Map 无限增长
        void tail.then(() => {
            if (this.writeQueues.get(sessionId) === tail) this.writeQueues.delete(sessionId);
        });
        return run;
    }

    /**
     * 确保存储目录存在
     */
    private ensureDir(): void {
        if (!fs.existsSync(this.baseDir)) {
            fs.mkdirSync(this.baseDir, {recursive: true});
        }
    }

    /**
     * 获取索引文件路径
     */
    private getIndexPath(): string {
        return path.join(this.baseDir, 'index.json');
    }

    /**
     * 获取 Session 文件路径（ID 不合法时抛错，防止路径穿越）
     */
    private getSessionPath(sessionId: string): string {
        if (!isValidSessionId(sessionId)) throw new InvalidSessionIdError(sessionId);
        return path.join(this.baseDir, `${sessionId}.jsonl`);
    }

    /**
     * 读取索引
     * 索引缺失或损坏时按 *.jsonl 重建并写回，不返回空列表（否则已有会话从界面上消失）
     */
    private readIndex(): SessionIndex {
        const indexPath = this.getIndexPath();
        if (fs.existsSync(indexPath)) {
            try {
                const parsed = JSON.parse(fs.readFileSync(indexPath, 'utf8')) as SessionIndex;
                if (parsed && Array.isArray(parsed.sessions)) return parsed;
                console.warn('[Session] 索引格式不正确，按会话文件重建');
            } catch (error) {
                console.warn('[Session] 索引无法解析，按会话文件重建:', error);
            }
        }
        const rebuilt = this.rebuildIndex();
        if (rebuilt.sessions.length > 0 || fs.existsSync(indexPath)) this.writeIndex(rebuilt);
        return rebuilt;
    }

    /**
     * 按目录中的 session_*.jsonl 重建索引
     * 标题取第一条用户消息，摘要取最后一条用户消息，时间取消息时间戳（缺失时用文件时间）
     */
    private rebuildIndex(): SessionIndex {
        let files: string[];
        try {
            files = fs.readdirSync(this.baseDir).filter(name => name.endsWith('.jsonl'));
        } catch {
            return {sessions: []};
        }
        const sessions: SessionMeta[] = [];
        for (const file of files) {
            const id = file.slice(0, -'.jsonl'.length);
            if (!isValidSessionId(id)) continue;
            const filePath = path.join(this.baseDir, file);
            const stat = fs.statSync(filePath);
            const messages = this.parseMessages(fs.readFileSync(filePath, 'utf8'));
            const users = messages.filter(m => m.role === 'user');
            const createdAt = messages[0]?.timestamp || stat.birthtime.toISOString();
            const updatedAt = messages[messages.length - 1]?.timestamp || stat.mtime.toISOString();
            sessions.push({
                id,
                title: users[0] ? this.generateTitle(users[0].content) : '新对话',
                summary: users[users.length - 1]?.content.substring(0, 100) || '',
                createdAt,
                updatedAt,
                messageCount: messages.length,
                isActive: true,
            });
        }
        sessions.sort((a, b) => new Date(b.updatedAt).getTime() - new Date(a.updatedAt).getTime());
        return {sessions};
    }

    /**
     * 写入索引：先写临时文件再改名，进程中途退出也不会留下写了一半的 index.json
     */
    private writeIndex(index: SessionIndex): void {
        const indexPath = this.getIndexPath();
        const tmpPath = `${indexPath}.${process.pid}.${Math.random().toString(36).slice(2)}.tmp`;
        try {
            fs.writeFileSync(tmpPath, JSON.stringify(index, null, 2));
            fs.renameSync(tmpPath, indexPath);
        } catch (error) {
            fs.rmSync(tmpPath, {force: true});
            throw error;
        }
    }

    // 全部会话共用索引。读改写必须在同一轮事件循环内完成，禁止在回调中 await。
    private changeIndex(change: (index: SessionIndex) => undefined): void {
        const index = this.readIndex();
        change(index);
        this.writeIndex(index);
    }

    private changeMeta(sessionId: string, change: (meta: SessionMeta) => undefined): void {
        this.changeIndex(index => {
            const meta = index.sessions.find(item => item.id === sessionId);
            if (!meta) throw new Error('Session no longer exists');
            change(meta);
            meta.updatedAt = new Date().toISOString();
        });
    }

    /**
     * 生成唯一 ID
     */
    private generateId(): string {
        return `session_${Date.now()}_${Math.random().toString(36).substr(2, 9)}`;
    }

    /**
     * 创建新 Session
     */
    async createSession(title?: string): Promise<SessionMeta> {
        const id = this.generateId();
        const now = new Date().toISOString();

        const meta: SessionMeta = {
            id,
            title: title || '新对话',
            summary: '',
            createdAt: now,
            updatedAt: now,
            messageCount: 0,
            isActive: true,
        };

        // 先读索引再建文件：索引缺失时会按会话文件重建，避免把新会话收录两次
        this.changeIndex(index => {
            fs.writeFileSync(this.getSessionPath(id), '', {flag: 'wx'});
            index.sessions.unshift(meta);
        });

        return meta;
    }

    /**
     * 获取 Session 列表
     */
    async listSessions(): Promise<SessionMeta[]> {
        const index = this.readIndex();
        return index.sessions.sort((a, b) =>
            new Date(b.updatedAt).getTime() - new Date(a.updatedAt).getTime()
        );
    }

    /**
     * 获取 Session 元数据
     */
    async getSessionMeta(sessionId: string): Promise<SessionMeta | null> {
        const index = this.readIndex();
        return index.sessions.find(s => s.id === sessionId) || null;
    }

    /**
     * 获取 Session 消息历史
     */
    async getMessages(sessionId: string): Promise<SessionMessage[]> {
        const sessionPath = this.getSessionPath(sessionId);
        if (!fs.existsSync(sessionPath)) {
            return [];
        }

        return this.parseMessages(fs.readFileSync(sessionPath, 'utf8'));
    }

    /** 解析 JSONL 内容；坏行跳过 */
    private parseMessages(content: string): SessionMessage[] {
        if (!content.trim()) {
            return [];
        }

        return content.trim().split('\n').map(line => {
            try {
                const message = JSON.parse(line) as SessionMessage | null;
                return message && typeof message.content === 'string' &&
                    Number.isSafeInteger(message.seq) && message.seq >= 0 &&
                    ['user', 'assistant', 'compressed'].includes(message.role) ? message : null;
            } catch {
                return null;
            }
        }).filter((msg): msg is SessionMessage => msg !== null);
    }

    /**
     * 追加消息（按 Session 串行）
     */
    async appendMessage(sessionId: string, message: Omit<SessionMessage, 'seq'>): Promise<SessionMessage> {
        // 先校验 ID，非法 ID 不进入队列
        this.getSessionPath(sessionId);
        return this.withSessionLock(sessionId, () => this.appendUnlocked(sessionId, message));
    }

    private async appendUnlocked(sessionId: string, message: Omit<SessionMessage, 'seq'>): Promise<SessionMessage> {
        if (typeof message.content !== 'string') throw new TypeError('Invalid message content');
        const messages = await this.getMessages(sessionId);
        // seq 取最后一条的 seq + 1：截断或坏行被跳过后，数组长度不再等于下一个序号
        const seq = messages.length > 0 ? messages[messages.length - 1].seq + 1 : 0;

        const fullMessage: SessionMessage = {
            ...message,
            seq,
        };

        // 迟到的回复不能重新创建已删除的会话。
        const sessionPath = this.getSessionPath(sessionId);
        if (!fs.existsSync(sessionPath)) throw new Error('Session no longer exists');
        this.changeMeta(sessionId, meta => {
            fs.appendFileSync(sessionPath, JSON.stringify(fullMessage) + '\n');
            meta.messageCount = messages.length + 1;
            if (message.role === 'user') {
                meta.summary = message.content.substring(0, 100);
                if (seq <= 1 && (meta.title === '新对话' || meta.title === 'New chat')) {
                    meta.title = this.generateTitle(message.content);
                }
            }
        });

        return fullMessage;
    }

    /**
     * 生成标题
     */
    private generateTitle(content: string): string {
        // 简单的标题生成逻辑
        let title = content.trim();

        // 移除常见的前缀
        const prefixes = ['帮我', '请', '我想', '我要', '能否', '可以'];
        for (const prefix of prefixes) {
            if (title.startsWith(prefix)) {
                title = title.substring(prefix.length);
            }
        }

        // 截断到合理长度
        if (title.length > 20) {
            title = title.substring(0, 20) + '...';
        }

        return title || '新对话';
    }

    /**
     * 插入压缩摘要消息
     * 原始消息保留在文件中，compressed 消息追加在末尾。
     * keepFromSeq 是压缩截止点：reloadMessages 以「摘要 + seq >= keepFromSeq 的非摘要消息」作为上下文
     */
    async insertCompressedSummary(sessionId: string, summary: string, keepFromSeq?: number): Promise<SessionMessage> {
        this.getSessionPath(sessionId);
        return this.withSessionLock(sessionId, () => this.appendUnlocked(sessionId, {
            role: 'compressed',
            content: summary,
            timestamp: new Date().toISOString(),
            ...(keepFromSeq !== undefined ? { keepFromSeq } : {}),
        }));
    }

    /**
     * 截断 Session 消息（按 Session 串行）
     * 保留 seq <= keepSeq 的消息，删除之后的所有消息
     * 用于"重做"功能：回到指定用户消息位置
     */
    async truncateSession(sessionId: string, keepSeq: number): Promise<void> {
        this.getSessionPath(sessionId);
        return this.withSessionLock(sessionId, () => this.truncateUnlocked(sessionId, keepSeq));
    }

    private async truncateUnlocked(sessionId: string, keepSeq: number): Promise<void> {
        const allMessages = await this.getMessages(sessionId);
        const keptMessages = allMessages.filter(m => m.seq <= keepSeq);

        // 重写 JSONL 文件
        const sessionPath = this.getSessionPath(sessionId);
        if (!fs.existsSync(sessionPath)) throw new Error('Session no longer exists');
        const content = keptMessages.map(m => JSON.stringify(m)).join('\n') + (keptMessages.length > 0 ? '\n' : '');
        this.changeMeta(sessionId, meta => {
            fs.writeFileSync(sessionPath, content);
            meta.messageCount = keptMessages.length;
            const lastUserMsg = [...keptMessages].reverse().find(m => m.role === 'user');
            meta.summary = lastUserMsg?.content.substring(0, 100) ?? '';
        });
    }

    /**
     * 更新 Session 元数据
     */
    async updateSessionMeta(sessionId: string, updates: Partial<SessionMeta>): Promise<void> {
        this.getSessionPath(sessionId);
        return this.withSessionLock(sessionId, async () => {
            this.changeMeta(sessionId, meta => {
                if (updates.title !== undefined) meta.title = updates.title;
                if (updates.isActive !== undefined) meta.isActive = updates.isActive;
            });
        });
    }

    /**
     * 删除 Session
     */
    async deleteSession(sessionId: string): Promise<void> {
        const sessionPath = this.getSessionPath(sessionId);
        return this.withSessionLock(sessionId, async () => {
            this.changeIndex(index => {
                if (fs.existsSync(sessionPath)) fs.unlinkSync(sessionPath);
                index.sessions = index.sessions.filter(s => s.id !== sessionId);
            });
        });
    }
}

// 全局单例
let storeInstance: SessionStore | null = null;

/**
 * 获取 Session Store 实例
 */
export function getSessionStore(): SessionStore {
    if (!storeInstance) {
        storeInstance = new SessionStore();
    }
    return storeInstance;
}
