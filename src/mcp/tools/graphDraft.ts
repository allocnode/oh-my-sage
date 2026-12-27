import { mcpText } from "../../i18n/mcp.js";
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash, randomInt, randomUUID } from 'node:crypto';
import { ownerAlive, withDraftLock } from './graphDraftLock.js';
import type { CreateGraphInput, GraphNode } from '../../core/types/graph.js';

type DraftStatus = 'building' | 'committing' | 'committed';

interface GraphDraft extends Omit<CreateGraphInput, 'nodes'> {
    nodes: GraphNode[];
    status: DraftStatus;
    graphId?: string;
    updatedAt: number;
    owner?: { pid: number; token: string };
}

export interface GraphDraftSummary {
    draftId: string;
    name: string;
    status: DraftStatus;
    nodeCount: number;
    nodeIds: string[];
    graphId?: string;
    updatedAt: number;
    expiresAt: number;
}

const DRAFT_TTL_MS = 30 * 60 * 1000;
const MAX_DRAFTS = 20;
const MAX_DRAFT_NODES = 500;
const MAX_APPEND_BYTES = 128 * 1024;
const MAX_DRAFT_BYTES = 2 * 1024 * 1024;
// Rust 对 graph-drafts.json 使用系统文件锁，Node 20 无法跨平台参与该锁。
const LEGACY_FILE = 'graph-drafts.json';
const DRAFT_FILE_NAME = 'graph-drafts-ts.json';

/**
 * 草稿所在的用户状态目录：OH_MY_SAGE_STATE_DIR > Windows 的 %LOCALAPPDATA%\oh-my-sage >
 * $XDG_STATE_HOME/oh-my-sage > ~/.local/state/oh-my-sage。
 * 不再用系统临时目录：那里是多用户共享的，文件可能被别人读到或预先占用。
 * 旧版本留在临时目录的 oh-my-sage-graph-drafts.json 不导入（草稿 30 分钟就过期，导入共享目录里的文件也不安全）。
 */
export function defaultDraftStateDir(env: Record<string, string | undefined> = process.env, platform: NodeJS.Platform = process.platform): string {
    if (env.OH_MY_SAGE_STATE_DIR) return path.resolve(env.OH_MY_SAGE_STATE_DIR);
    if (platform === 'win32') return path.join(env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local'), 'oh-my-sage');
    if (env.XDG_STATE_HOME && path.isAbsolute(env.XDG_STATE_HOME)) return path.join(env.XDG_STATE_HOME, 'oh-my-sage');
    return path.join(os.homedir(), '.local', 'state', 'oh-my-sage');
}

export function defaultDraftStorePath(): string {
    return path.join(defaultDraftStateDir(), DRAFT_FILE_NAME);
}

function isDraft(value: unknown): value is GraphDraft {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return false;
    const draft = value as Partial<GraphDraft>;
    return Number.isSafeInteger(draft.updatedAt) && typeof draft.name === 'string' && Array.isArray(draft.nodes)
        && draft.nodes.every(node => node && typeof node.id === 'string')
        && (draft.status === 'building' || ((draft.status === 'committing' || draft.status === 'committed')
            && typeof draft.graphId === 'string' && /^\d{13}$/.test(draft.graphId)));
}

function clone<T>(value: T): T {
    return structuredClone(value);
}

function revision(draft: GraphDraft): string {
    return createHash('sha256').update(JSON.stringify(draft)).digest('hex');
}

function snapshot(draft: GraphDraft) {
    return { hash: revision(draft), nodeCount: draft.nodes.length, updatedAt: draft.updatedAt };
}

export class GraphDraftStore {
    // 只记住本实例见过的版本，不在进程内保存可写副本。
    private readonly seen = new Map<string, ReturnType<typeof snapshot>>();
    private readonly storePath: string;
    private readonly legacyPath?: string;

    constructor(file = defaultDraftStorePath()) {
        this.storePath = path.basename(file).toLowerCase() === LEGACY_FILE ? path.join(path.dirname(file), DRAFT_FILE_NAME) : file;
        if (path.basename(this.storePath) === DRAFT_FILE_NAME) this.legacyPath = path.join(path.dirname(file), LEGACY_FILE);
        setInterval(() => {
            if (!fs.existsSync(this.storePath)) return;
            try {
                this.change(undefined, () => undefined);
            } catch (error) {
                console.error(mcpText("[GraphDraft] 读取草稿失败"), error);
            }
        }, 60_000).unref();
    }

    begin(input: Omit<CreateGraphInput, 'nodes'>): string {
        const id = randomUUID();
        return this.change(id, drafts => {
            if (drafts.size >= MAX_DRAFTS) throw new Error(mcpText("最多保留 {0} 个规则草稿", MAX_DRAFTS));
            drafts.set(id, { ...clone(input), nodes: [], status: 'building', updatedAt: Date.now() });
            return id;
        }, true);
    }

    append(id: string, nodes: GraphNode[]): { nodeCount: number; appended: number } {
        return this.change(id, drafts => {
            const draft = this.requireBuilding(drafts, id);
            this.checkRevision(id, draft, true);
            if (Buffer.byteLength(JSON.stringify(nodes)) > MAX_APPEND_BYTES) throw new Error(mcpText("单批节点数据不能超过 128 KiB"));
            const existing = new Map(draft.nodes.map((node) => [node.id, node]));
            const candidate = [...draft.nodes];
            let appended = 0;
            for (const node of nodes) {
                const previous = existing.get(node.id);
                if (previous) {
                    if (JSON.stringify(previous) === JSON.stringify(node)) continue;
                    throw new Error(mcpText("节点 ID {0} 已存在且内容不同，请使用草稿编辑工具", node.id));
                }
                const copy = clone(node);
                candidate.push(copy);
                existing.set(copy.id, copy);
                appended++;
            }
            if (candidate.length > MAX_DRAFT_NODES) throw new Error(mcpText("草稿最多允许 {0} 个节点", MAX_DRAFT_NODES));
            if (Buffer.byteLength(JSON.stringify(candidate)) > MAX_DRAFT_BYTES) throw new Error(mcpText("规则草稿不能超过 2 MiB"));
            draft.nodes = candidate;
            draft.updatedAt = Date.now();
            return { nodeCount: draft.nodes.length, appended };
        });
    }

    edit(id: string, upsert: GraphNode[] = [], removeIds: string[] = []): GraphDraftSummary {
        return this.change(id, drafts => {
            const draft = this.requireBuilding(drafts, id);
            this.checkRevision(id, draft);
            const remove = new Set(removeIds);
            const upserts = new Map(upsert.map((node) => [node.id, clone(node)]));
            const knownIds = new Set(draft.nodes.map((node) => node.id));
            const candidate = draft.nodes
                .filter((node) => !remove.has(node.id))
                .map((node) => upserts.get(node.id) || node);
            for (const [nodeId, node] of upserts) {
                if (!knownIds.has(nodeId) || remove.has(nodeId)) candidate.push(node);
            }
            if (candidate.length > MAX_DRAFT_NODES) throw new Error(mcpText("草稿最多允许 {0} 个节点", MAX_DRAFT_NODES));
            if (Buffer.byteLength(JSON.stringify(candidate)) > MAX_DRAFT_BYTES) throw new Error(mcpText("规则草稿不能超过 2 MiB"));
            draft.nodes = candidate;
            draft.updatedAt = Date.now();
            return this.summary(id, draft);
        });
    }

    status(id: string): GraphDraftSummary {
        const draft = this.readStore(this.storePath).get(id);
        if (!draft) {
            const old = this.legacy(id);
            if (old?.status === 'committed') return this.summary(id, old);
            if (old) throw new Error(mcpText("旧版或 Rust 草稿只读，请使用原运行时继续"));
        }
        if (!draft) throw new Error(mcpText("规则草稿不存在或已过期"));
        this.seen.set(id, snapshot(draft));
        return this.summary(id, draft);
    }

    beginCommit(id: string): { input?: CreateGraphInput; committedGraphId?: string; commitToken?: string } {
        return this.change(id, drafts => {
            const draft = this.require(drafts, id);
            if (draft.status === 'committed') return { committedGraphId: draft.graphId };
            if (draft.status === 'committing' && (!draft.owner || ownerAlive(draft.owner.pid))) {
                throw new Error(mcpText("规则草稿正在提交，请稍后查询状态"));
            }
            this.checkRevision(id, draft);
            if (draft.nodes.length === 0) throw new Error(mcpText("规则草稿没有节点"));
            if (draft.status === 'building') {
                draft.status = 'committing';
                draft.graphId = String(randomInt(1_000_000_000_000, 10_000_000_000_000));
            }
            const commitToken = randomUUID();
            draft.owner = { pid: process.pid, token: commitToken };
            draft.updatedAt = Date.now();
            return {
                commitToken,
                input: {
                    graphId: draft.graphId,
                    name: draft.name,
                    nodes: clone(draft.nodes),
                    variables: clone(draft.variables),
                    enable: draft.enable,
                },
            };
        });
    }

    /** 已被丢弃的草稿不能因异步回执而复活。 */
    completeCommit(id: string, graphId: string, commitToken?: string): GraphDraftSummary | null {
        return this.change(id, drafts => {
            const draft = drafts.get(id);
            if (!draft) return null;
            this.releaseCommit(draft, commitToken);
            draft.status = 'committed';
            draft.graphId = graphId;
            draft.updatedAt = Date.now();
            return this.summary(id, draft);
        });
    }

    failCommit(id: string, commitToken?: string): void {
        this.change(id, drafts => {
            const draft = drafts.get(id);
            if (!draft || draft.status === 'committed') return;
            this.releaseCommit(draft, commitToken);
            draft.status = 'building';
            draft.updatedAt = Date.now();
        });
    }

    private releaseCommit(draft: GraphDraft, token?: string): void {
        if (draft.status !== 'committing' || !token || draft.owner?.pid !== process.pid || draft.owner.token !== token) {
            throw new Error(mcpText("提交令牌不匹配，不能修改草稿状态"));
        }
        delete draft.owner;
    }

    delete(id: string): boolean {
        return this.change(id, drafts => {
            const draft = drafts.get(id);
            if (draft) this.checkRevision(id, draft);
            return drafts.delete(id);
        });
    }

    private checkRevision(id: string, draft: GraphDraft, append = false): void {
        const seen = this.seen.get(id);
        if (!seen) return;
        // 允许并发纯追加。若曾见过的节点变动或被删除，旧批次重试不能把它补回去。
        const base = append ? { ...draft, updatedAt: seen.updatedAt, nodes: draft.nodes.slice(0, seen.nodeCount) } : draft;
        if (seen.hash !== revision(base)) {
            throw new Error(mcpText("草稿已被其他进程修改，请重新查询状态"));
        }
    }

    private requireBuilding(drafts: Map<string, GraphDraft>, id: string): GraphDraft {
        const draft = this.require(drafts, id);
        if (draft.status !== 'building') throw new Error(mcpText("规则草稿当前状态为 {0}，不能修改", draft.status));
        return draft;
    }

    private require(drafts: Map<string, GraphDraft>, id: string): GraphDraft {
        const draft = drafts.get(id);
        if (!draft) throw new Error(mcpText("规则草稿不存在或已过期"));
        return draft;
    }

    private summary(id: string, draft: GraphDraft): GraphDraftSummary {
        return {
            draftId: id,
            name: draft.name,
            status: draft.status,
            nodeCount: draft.nodes.length,
            nodeIds: draft.nodes.map((node) => node.id),
            graphId: draft.graphId,
            updatedAt: draft.updatedAt,
            expiresAt: draft.updatedAt + DRAFT_TTL_MS,
        };
    }

    private legacy(id: string): GraphDraft | undefined {
        return this.legacyPath ? this.readStore(this.legacyPath).get(id) : undefined;
    }

    private readStore(file: string, writing = false): Map<string, GraphDraft> {
        let parsed: unknown;
        try {
            parsed = JSON.parse(fs.readFileSync(file, 'utf8').replace(/^\uFEFF/, ''));
        } catch (error) {
            if ((error as NodeJS.ErrnoException).code === 'ENOENT') return new Map();
            throw new Error(mcpText("[GraphDraft] 读取草稿失败"));
        }
        if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error(mcpText("[GraphDraft] 读取草稿失败"));
        const entries = Object.entries(parsed);
        const drafts = new Map(entries.filter((entry): entry is [string, GraphDraft] => isDraft(entry[1])));
        if (writing && drafts.size !== entries.length) throw new Error(mcpText("[GraphDraft] 读取草稿失败"));
        if (!writing) this.prune(drafts);
        return drafts;
    }

    private prune(drafts: Map<string, GraphDraft>): void {
        const cutoff = Date.now() - DRAFT_TTL_MS;
        for (const [id, draft] of drafts) if (draft.updatedAt < cutoff) drafts.delete(id);
    }

    private change<T>(id: string | undefined, edit: (drafts: Map<string, GraphDraft>) => T, creating = false): T {
        return withDraftLock(this.storePath, () => {
            const drafts = this.readStore(this.storePath, true);
            const before = drafts.size;
            this.prune(drafts);
            if (id && !creating && !drafts.has(id) && this.legacy(id)) {
                throw new Error(mcpText("旧版或 Rust 草稿只读，请使用原运行时继续"));
            }
            const result = edit(drafts);
            if (drafts.size !== before || (id && drafts.has(id))) this.persist(drafts);
            for (const key of this.seen.keys()) if (!drafts.has(key)) this.seen.delete(key);
            if (id && drafts.has(id)) this.seen.set(id, snapshot(drafts.get(id)!));
            return result;
        });
    }

    private persist(drafts: Map<string, GraphDraft>): void {
        const temporary = `${this.storePath}.${randomUUID()}.tmp`;
        const fd = fs.openSync(temporary, 'wx', 0o600);
        try {
            try {
                fs.writeFileSync(fd, JSON.stringify(Object.fromEntries(drafts)));
                fs.fsyncSync(fd);
            } finally {
                fs.closeSync(fd);
            }
            fs.renameSync(temporary, this.storePath);
        } catch (error) {
            fs.rmSync(temporary, { force: true });
            throw error;
        }
    }
}
