/**
 * Session 存储实现
 * 使用 JSONL 格式保存对话历史
 */

import fs from 'fs';
import path from 'path';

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
        this.baseDir = path.resolve(process.cwd(), baseDir);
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
     */
    private readIndex(): SessionIndex {
        const indexPath = this.getIndexPath();
        if (!fs.existsSync(indexPath)) {
            return {sessions: []};
        }
        try {
            return JSON.parse(fs.readFileSync(indexPath, 'utf8'));
        } catch {
            return {sessions: []};
        }
    }

    /**
     * 写入索引
     */
    private writeIndex(index: SessionIndex): void {
        fs.writeFileSync(this.getIndexPath(), JSON.stringify(index, null, 2));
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

        // 创建空的 Session 文件
        fs.writeFileSync(this.getSessionPath(id), '');

        // 更新索引
        const index = this.readIndex();
        index.sessions.unshift(meta);
        this.writeIndex(index);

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

        const content = fs.readFileSync(sessionPath, 'utf8');
        if (!content.trim()) {
            return [];
        }

        return content.trim().split('\n').map(line => {
            try {
                return JSON.parse(line) as SessionMessage;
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
        const messages = await this.getMessages(sessionId);
        // seq 取最后一条的 seq + 1：截断或坏行被跳过后，数组长度不再等于下一个序号
        const seq = messages.length > 0 ? messages[messages.length - 1].seq + 1 : 0;

        const fullMessage: SessionMessage = {
            ...message,
            seq,
        };

        // 追加到 JSONL 文件
        const sessionPath = this.getSessionPath(sessionId);
        fs.appendFileSync(sessionPath, JSON.stringify(fullMessage) + '\n');

        // 更新索引
        const index = this.readIndex();
        const sessionIndex = index.sessions.findIndex(s => s.id === sessionId);
        if (sessionIndex >= 0) {
            index.sessions[sessionIndex].messageCount = messages.length + 1;
            index.sessions[sessionIndex].updatedAt = new Date().toISOString();

            // 更新摘要（最后一条用户消息）
            if (message.role === 'user') {
                index.sessions[sessionIndex].summary = message.content.substring(0, 100);
            }

            // 自动生成标题（基于前两条消息）
            if (seq <= 1 && message.role === 'user') {
                index.sessions[sessionIndex].title = this.generateTitle(message.content);
            }

            this.writeIndex(index);
        }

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
        const content = keptMessages.map(m => JSON.stringify(m)).join('\n') + (keptMessages.length > 0 ? '\n' : '');
        fs.writeFileSync(sessionPath, content);

        // 更新索引
        const index = this.readIndex();
        const sessionIndex = index.sessions.findIndex(s => s.id === sessionId);
        if (sessionIndex >= 0) {
            index.sessions[sessionIndex].messageCount = keptMessages.length;
            index.sessions[sessionIndex].updatedAt = new Date().toISOString();
            // 更新摘要为最后一条用户消息
            const lastUserMsg = [...keptMessages].reverse().find(m => m.role === 'user');
            if (lastUserMsg) {
                index.sessions[sessionIndex].summary = lastUserMsg.content.substring(0, 100);
            }
            this.writeIndex(index);
        }
    }

    /**
     * 更新 Session 元数据
     */
    async updateSessionMeta(sessionId: string, updates: Partial<SessionMeta>): Promise<void> {
        const index = this.readIndex();
        const sessionIndex = index.sessions.findIndex(s => s.id === sessionId);

        if (sessionIndex >= 0) {
            index.sessions[sessionIndex] = {
                ...index.sessions[sessionIndex],
                ...updates,
                updatedAt: new Date().toISOString(),
            };
            this.writeIndex(index);
        }
    }

    /**
     * 删除 Session
     */
    async deleteSession(sessionId: string): Promise<void> {
        // 删除 Session 文件
        const sessionPath = this.getSessionPath(sessionId);
        if (fs.existsSync(sessionPath)) {
            fs.unlinkSync(sessionPath);
        }

        // 从索引中移除
        const index = this.readIndex();
        index.sessions = index.sessions.filter(s => s.id !== sessionId);
        this.writeIndex(index);
    }

    /**
     * 清空所有 Session
     */
    async clearAll(): Promise<void> {
        const index = this.readIndex();

        // 删除所有 Session 文件（跳过 ID 不合法的旧索引项）
        for (const session of index.sessions) {
            if (!isValidSessionId(session.id)) continue;
            const sessionPath = this.getSessionPath(session.id);
            if (fs.existsSync(sessionPath)) {
                fs.unlinkSync(sessionPath);
            }
        }

        // 清空索引
        this.writeIndex({sessions: []});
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
