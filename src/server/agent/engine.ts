/**
 * Shared web/desktop agent. IO, credential handling and tools belong to the host.
 */
import type {Locale} from '../../i18n/locale';
import {apiText} from '../../i18n/api';
import {experimental_wrapLanguageModel, streamText, generateText, type CoreMessage, type CoreTool, type LanguageModel} from 'ai';

// Stream prose immediately. The SDK executes tools as it receives them, so
// release a complete step only after we know it is not asking a question.
function checkedModel(model: LanguageModel) {
    return experimental_wrapLanguageModel({model, middleware: {
        async wrapStream({doStream}) {
            const response = await doStream();
            type Part = typeof response.stream extends ReadableStream<infer T> ? T : never;
            const calls: Extract<Part, {type: 'tool-call'}>[] = [];
            const check = new TransformStream<Part, Part>({
                transform(part, controller) {
                    if (part.type === 'tool-call') {
                        calls.push(part);
                        return;
                    }
                    if (part.type === 'finish') {
                        if (part.finishReason !== 'stop' && !(part.finishReason === 'tool-calls' && calls.length)) {
                            throw Error('incomplete_response');
                        }
                        const question = calls.find(call => call.toolName === 'ask_user');
                        for (const call of question ? [question] : calls) controller.enqueue(call);
                        calls.length = 0;
                    }
                    controller.enqueue(part);
                },
            });
            return {...response, stream: response.stream.pipeThrough(check)};
        },
    }});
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

export interface AgentStore {
    getMessages(sessionId: string): Promise<SessionMessage[]>;
    appendMessage(sessionId: string, message: Omit<SessionMessage, 'seq'>): Promise<SessionMessage>;
    insertCompressedSummary(sessionId: string, summary: string, keepFromSeq?: number): Promise<SessionMessage>;
}

interface AgentRuntime {
    model: () => LanguageModel;
    sessionStore: AgentStore;
    systemPrompt: string;
    tools: Record<string, CoreTool & Required<Pick<CoreTool, 'execute'>>>;
    locale: Locale;
    contextTokens?: number;
    temperature?: number;
    maxRetries?: number;
    streamSummary?: boolean;
    formatError?: (error: unknown) => string;
}

/**
 * Agent 输出类型
 * thinking：模型输出的文本增量，供前端流式显示；最终回复以 complete.message 为准
 */
export type AgentOutput =
    | { type: 'thinking'; content: string }
    | { type: 'tool_start'; toolCallId: string; tool: string; args: any }
    | { type: 'tool_result'; toolCallId: string; tool: string; result: any }
    | { type: 'waiting_input'; question?: string; options?: string[]; userSeq?: number }
    | { type: 'complete'; message?: string; userSeq?: number }
    | { type: 'error'; error: string };

/**
 * 选出进入对话上下文的 Session 消息
 *
 * 以最后一条 compressed 为准：
 * - 带 keepFromSeq（新格式）：摘要 + 所有 seq >= keepFromSeq 的非摘要消息，
 *   压缩时保留的最近几轮和当时正在处理的用户问题都在其中；
 * - 不带 keepFromSeq（旧格式）：摘要 + 其后的消息。
 */
export function selectContextMessages(all: SessionMessage[]): { summary?: string; messages: SessionMessage[] } {
    let compressedIndex = -1;
    for (let i = all.length - 1; i >= 0; i--) {
        if (all[i].role === 'compressed') {
            compressedIndex = i;
            break;
        }
    }
    if (compressedIndex < 0) return {messages: all};
    const compressed = all[compressedIndex];
    const keepFromSeq = compressed.keepFromSeq;
    if (typeof keepFromSeq !== 'number') {
        return {summary: compressed.content, messages: all.slice(compressedIndex + 1).filter(m => m.role !== 'compressed')};
    }
    return {summary: compressed.content, messages: all.filter(m => m.role !== 'compressed' && m.seq >= keepFromSeq)};
}

// ==================== 上下文预算 ====================

/** 默认上下文预算（token 估算值） */
export const DEFAULT_CONTEXT_TOKENS = 100000;

/** 最近几轮对话的工具结果原样保留，更早的大结果换成占位说明 */
export const FULL_TOOL_RESULT_TURNS = 3;

/** 不超过这个长度（JSON 字符数）的旧工具结果照样保留：小结果里常有规则/设备 ID，比占位说明更有用 */
export const TOOL_RESULT_KEEP_CHARS = 1000;

/** 较早的大工具结果在重放时使用的占位内容 */
export function omittedToolResult(tool: string, result: unknown): { success?: boolean; omitted: true; note: string } {
    const size = JSON.stringify(result ?? null).length;
    const success = (result as { success?: unknown } | null)?.success;
    return {
        ...(typeof success === 'boolean' ? {success} : {}),
        omitted: true,
        note: `较早的 ${tool} 结果已省略（约 ${size} 字符），需要时请重新调用`,
    };
}

/**
 * Session 消息转为模型上下文
 * fullToolTurns：从最后一条用户消息往前数，这么多轮之内的工具结果原样保留；更早的大结果换成占位
 */
export function buildContextMessages(summary: string | undefined, sessionMessages: SessionMessage[], fullToolTurns: number = FULL_TOOL_RESULT_TURNS): CoreMessage[] {
    const messages: CoreMessage[] = [];

    if (summary !== undefined) {
        // 压缩摘要：作为 user 消息注入，为后续对话提供上下文
        messages.push({
            role: 'user',
            content: `[以下是对之前对话的摘要]\n${summary}\n[摘要结束，请基于以上上下文继续对话]`,
        });
    }

    // 保留完整工具结果的起点：倒数第 fullToolTurns 条用户消息
    let fullFromSeq = -Infinity;
    let userCount = 0;
    for (let i = sessionMessages.length - 1; i >= 0; i--) {
        if (sessionMessages[i].role !== 'user') continue;
        userCount++;
        if (userCount >= fullToolTurns) {
            fullFromSeq = sessionMessages[i].seq;
            break;
        }
    }

    for (const msg of sessionMessages) {
        if (msg.role === 'user') {
            messages.push({role: 'user', content: msg.content});
        } else if (msg.role === 'assistant') {
            if (msg.toolCalls && msg.toolCalls.length > 0) {
                // 包含工具调用的消息需要分成 assistant + tool 两个消息
                const baseId = `call_${msg.seq}`;
                const keepFull = msg.seq >= fullFromSeq;

                messages.push({
                    role: 'assistant',
                    content: msg.toolCalls.map((tc, i) => ({
                        type: 'tool-call' as const,
                        toolCallId: tc.toolCallId || `${baseId}_${i}`,
                        toolName: tc.tool,
                        // args 缺失时兜底为空对象：部分服务端（如 DeepSeek）会严格校验
                        // tool_calls[].function.arguments 字段必须存在，否则直接 400/422
                        args: tc.args ?? {},
                    })),
                });

                messages.push({
                    role: 'tool',
                    content: msg.toolCalls.map((tc, i) => ({
                        type: 'tool-result' as const,
                        toolCallId: tc.toolCallId || `${baseId}_${i}`,
                        toolName: tc.tool,
                        result: keepFull || JSON.stringify(tc.result ?? null).length <= TOOL_RESULT_KEEP_CHARS
                            ? tc.result
                            : omittedToolResult(tc.tool, tc.result),
                    })),
                });

                // 如果有最终文本回复，也添加一个普通的 assistant 消息
                if (msg.content) {
                    messages.push({role: 'assistant', content: msg.content});
                }
            } else {
                messages.push({role: 'assistant', content: msg.content});
            }
        }
    }
    return messages;
}

/** 工具参数的简短文本：保留短字符串（ID、名称）和短数组，长文本截断，嵌套对象只写类型 */
export function briefToolArgs(args: unknown): string {
    if (!args || typeof args !== 'object') return '';
    const clip = (text: string, max: number): string => text.length > max ? `${text.slice(0, max)}…` : text;
    const parts: string[] = [];
    for (const [key, value] of Object.entries(args as Record<string, unknown>)) {
        if (value === undefined) continue;
        if (typeof value === 'string') parts.push(`${key}=${clip(value, 80)}`);
        else if (typeof value === 'number' || typeof value === 'boolean' || value === null) parts.push(`${key}=${String(value)}`);
        else if (Array.isArray(value)) {
            parts.push(value.every(item => typeof item !== 'object' || item === null)
                ? `${key}=[${clip(value.slice(0, 10).map(String).join(','), 120)}${value.length > 10 ? ',…' : ''}]`
                : `${key}=[${value.length} 项]`);
        } else parts.push(`${key}={…}`);
    }
    return parts.join(', ');
}

/** 压缩摘要的输入文本：对话 + 工具调用名称和简短参数（保留规则/设备 ID） */
export function formatHistoryForSummary(previousSummary: string | undefined, messages: SessionMessage[]): string {
    return [
        previousSummary ? `之前的对话摘要: ${previousSummary}` : null,
        ...messages.flatMap(m => {
            if (m.role === 'user') return [`用户: ${m.content}`];
            if (m.role !== 'assistant') return [];
            const lines = (m.toolCalls || []).map(tc => {
                const result = tc.result as { success?: boolean; error?: unknown; data?: { id?: unknown; graphId?: unknown } } | undefined;
                const outcome = result?.success === false
                    ? ` → 失败: ${String(result.error ?? '').slice(0, 80)}`
                    : (result?.data?.graphId ?? result?.data?.id) !== undefined ? ` → id=${String(result?.data?.graphId ?? result?.data?.id)}` : '';
                return `助手调用 ${tc.tool}(${briefToolArgs(tc.args)})${outcome}`;
            });
            if (m.content) lines.push(`助手: ${m.content}`);
            else if (lines.length === 0) lines.push('助手: (无文本回复)');
            return lines;
        }),
    ].filter(Boolean).join('\n');
}

/** 运行选项 */
export interface AgentRunOptions {
    /** 客户端断开或停止时中止模型请求 */
    abortSignal?: AbortSignal;
}

/**
 * Agent 类
 * 实现持续运行的思考-行动循环
 */
export class AgentEngine {
    /** 压缩时保留的最近消息轮数（这些消息不参与压缩，直接保留） */
    private static readonly KEEP_RECENT_TURNS = 3;

    private messages: CoreMessage[] = [];
    private sessionId: string | null = null;
    private sessionStore: AgentStore;
    private readonly locale: Locale;
    private readonly contextTokens: number;

    constructor(private readonly runtime: AgentRuntime) {
        this.sessionStore = runtime.sessionStore;
        this.locale = runtime.locale;
        this.contextTokens = runtime.contextTokens ?? DEFAULT_CONTEXT_TOKENS;
    }

    private formatError(error: unknown): string {
        return this.runtime.formatError?.(error) ?? apiText(String(error), this.locale);
    }

    /**
     * 设置当前 Session
     */
    setSession(sessionId: string): void {
        this.sessionId = sessionId;
    }

    /**
     * 从 sessionStore 重新加载消息到 messages
     * 确保 this.messages 与 sessionStore 一致
     *
     * 存在 compressed 消息时，以压缩摘要作为对话上下文的起点，
     * 再接上摘要未覆盖的消息（见 selectContextMessages）
     */
    private async reloadMessages(): Promise<void> {
        if (!this.sessionId) return;

        const {summary, messages: sessionMessages} = selectContextMessages(await this.sessionStore.getMessages(this.sessionId));
        this.messages = buildContextMessages(summary, sessionMessages);
    }

    /**
     * 估算当前 messages 的 token 数
     * 粗略按 1 token ≈ 3.5 字符（中文场景偏保守）
     */
    private estimateTokens(): number {
        let totalChars = 0;
        // system prompt
        totalChars += (this.runtime.systemPrompt || '').length;

        for (const msg of this.messages) {
            if (typeof msg.content === 'string') {
                totalChars += msg.content.length;
            } else if (Array.isArray(msg.content)) {
                for (const part of msg.content) {
                    if (part.type === 'text') {
                        totalChars += (part.text || '').length;
                    } else if (part.type === 'tool-call') {
                        totalChars += JSON.stringify(part.args ?? {}).length;
                    } else if (part.type === 'tool-result') {
                        totalChars += JSON.stringify(part.result ?? {}).length;
                    }
                }
            }
        }
        return Math.ceil(totalChars / 3.5);
    }

    /**
     * 获取当前 Session 从 sessionStore 加载的原始消息（不含 compressed 截断）
     * 用于压缩时获取完整历史
     */
    private async getAllSessionMessages() {
        if (!this.sessionId) return [];
        return this.sessionStore.getMessages(this.sessionId);
    }

    /**
     * 压缩对话历史
     * 1. 取当前上下文（上一次摘要 + 摘要未覆盖的消息）
     * 2. 保留最近 N 轮消息不动，压缩前面的部分（连同上一次摘要）
     * 3. 调用 LLM 生成摘要
     * 4. 将摘要连同截止点 keepFromSeq 写入 Session 作为新的 compressed 消息
     * 5. 重新加载 messages（摘要 + 截止点之后的消息，含当前用户问题）
     */
    private async compressHistory(abortSignal?: AbortSignal): Promise<void> {
        if (!this.sessionId) return;

        const {summary: previousSummary, messages: currentMessages} = selectContextMessages(await this.getAllSessionMessages());

        // 需要至少有足够多的消息才值得压缩
        const userMsgCount = currentMessages.filter(m => m.role === 'user').length;
        if (userMsgCount <= AgentEngine.KEEP_RECENT_TURNS + 2) return;

        // 找到压缩截止点：保留最近 KEEP_RECENT_TURNS 轮，压缩前面的
        let cutoffSeq = -1;
        let recentUserCount = 0;
        for (let i = currentMessages.length - 1; i >= 0; i--) {
            if (currentMessages[i].role === 'user') {
                recentUserCount++;
                if (recentUserCount > AgentEngine.KEEP_RECENT_TURNS) {
                    cutoffSeq = currentMessages[i].seq;
                    break;
                }
            }
        }

        if (cutoffSeq < 0) return;

        // 取截止点之前的消息用于压缩
        const toCompress = currentMessages.filter(m => m.seq < cutoffSeq);
        if (toCompress.length === 0) return;

        // 构造压缩请求的对话内容：上一次摘要放在最前面，否则它覆盖的信息会在这次压缩中丢失；
        // 工具调用写成名称 + 简短参数，保留规则/设备 ID
        const historyText = formatHistoryForSummary(previousSummary, toCompress);

        const summary = await this.summarize(historyText, abortSignal);
        if (!summary) return;

        // 将压缩摘要写入 Session
        await this.sessionStore.insertCompressedSummary(this.sessionId, summary, cutoffSeq);

        // 重新加载 messages（摘要 + 截止点之后的消息）
        await this.reloadMessages();
    }

    /** 调用 LLM 生成摘要（独立调用，不使用 tools） */
    private async summarize(historyText: string, abortSignal?: AbortSignal): Promise<string> {
        const model = this.runtime.model();
        const request = {
            model,
            messages: [
                {
                    role: 'user' as const,
                    content: this.locale === 'en'
                        ? `Summarize the conversation in English in at most 250 words. Preserve goals, confirmed and pending changes, state, and every device, rule, variable and node ID exactly.\n\n${historyText}`
                        : `请将以下对话历史压缩为一段简洁的摘要，保留所有关键信息（用户需求、已做的操作、设备/规则的状态、未完成的事项等）。规则 ID、设备 did、变量 ID 和节点 ID 必须原样保留。用中文输出，不要超过 500 字。\n\n对话历史：\n${historyText}`,
                },
            ],
            temperature: 0.3,
            maxRetries: this.runtime.maxRetries,
            abortSignal,
        };
        if (this.runtime.streamSummary) {
            const result = await streamText(request);
            let text = '';
            for await (const chunk of result.fullStream) {
                if (chunk.type === 'error') throw chunk.error;
                if (chunk.type === 'text-delta') text += chunk.textDelta;
            }
            abortSignal?.throwIfAborted();
            return text.trim();
        }
        return (await generateText(request)).text.trim();
    }

    /**
     * 保存用户消息到 Session
     */
    private async saveUserMessage(content: string): Promise<SessionMessage | undefined> {
        if (!this.sessionId) return;

        return this.sessionStore.appendMessage(this.sessionId, {
            role: 'user',
            content,
            timestamp: new Date().toISOString(),
        });
    }

    /**
     * 保存助手消息到 Session（模型没有单独的推理输出，thinking 不再保存）
     */
    private async saveAssistantMessage(
        content: string,
        toolCalls: ToolCall[]
    ): Promise<void> {
        if (!this.sessionId) return;

        await this.sessionStore.appendMessage(this.sessionId, {
            role: 'assistant',
            content,
            timestamp: new Date().toISOString(),
            toolCalls: toolCalls.length > 0 ? toolCalls : undefined,
        });
    }

    /**
     * Agent 主循环
     * 返回一个异步生成器，用于流式输出。
     *
     * 本轮的文本和已执行的工具调用在 finally 中只保存一次：正常结束、等待用户输入、模型返回 error 块、
     * 抛出异常、abortSignal 中止或调用方提前停止迭代（generator.return）都会走到这里。
     */
    async* run(userInput?: string, options: AgentRunOptions = {}): AsyncGenerator<AgentOutput> {
        const {abortSignal} = options;
        // fullText 是最终回复：各步的文本之间用空行分隔
        let fullText = '';
        const toolCalls: ToolCall[] = [];
        // 按 toolCallId 记录待返回的工具调用。
        // 不能用单个变量：模型并行发起多个工具调用时，后一个会覆盖前一个，
        // 导致 args 丢失或错配（落库后重放会触发服务端 missing field 'arguments'）。
        const pendingToolCalls = new Map<string, { tool: string; args: any }>();
        // 用户消息落库后才保存助手消息；saved 保证只保存一次
        let turnStarted = false;
        let saved = false;
        let storeFailed = false;
        let userSeq: number | undefined;
        const historyError = this.locale === 'zh'
            ? '对话未能保存。已执行的操作不会回滚，请先核对结果，勿重复提交。'
            : 'Could not save chat history. Check previous actions before retrying.';

        const saveTurn = async (): Promise<void> => {
            if (saved || !turnStarted) return;
            saved = true;
            // 已发起但没拿到结果的调用（中止或出错）：工具可能已经执行，记为结果未知，
            // 同时保证每个 tool-call 都有对应的 tool-result，重放时不会被服务端拒绝
            for (const [toolCallId, started] of pendingToolCalls) {
                toolCalls.push({
                    toolCallId,
                    tool: started.tool,
                    args: started.args ?? {},
                    result: {success: false, error: apiText('请求已中止或出错，工具可能已执行，结果未知', this.locale)},
                    success: false,
                });
            }
            pendingToolCalls.clear();
            if (!fullText && toolCalls.length === 0) return;
            try {
                await this.saveAssistantMessage(fullText, toolCalls);
                // 从 sessionStore 重新加载，确保 this.messages 与 sessionStore 一致
                await this.reloadMessages();
            } catch {
                storeFailed = true;
            }
        };

        try {
            // 确保 this.messages 与 sessionStore 一致
            await this.reloadMessages();

            // 添加用户输入到消息历史
            if (userInput) {
                this.messages.push({role: 'user', content: userInput});
                // 保存用户消息到 Session
                try {
                    userSeq = (await this.saveUserMessage(userInput))?.seq;
                } catch {
                    yield {type: 'error', error: historyError};
                    return;
                }
            }
            turnStarted = true;

            // 检查上下文大小，必要时自动压缩
            const estimatedTokens = this.estimateTokens();
            if (estimatedTokens > this.contextTokens && this.sessionId) {
                try {
                    await this.compressHistory(abortSignal);
                } catch {
                    // Continue with the original context if summarization fails.
                }
            }
            abortSignal?.throwIfAborted();

            // 创建模型实例
            const model = checkedModel(this.runtime.model());
            const messages = this.messages.slice();
            turn: for (let step = 0; step < 15; step++) {
                abortSignal?.throwIfAborted();
                const result = await streamText({
                    model,
                    system: this.runtime.systemPrompt,
                    messages,
                    tools: this.runtime.tools,
                    maxRetries: this.runtime.maxRetries,
                    maxSteps: 1,
                    temperature: this.runtime.temperature ?? 0.7,
                    abortSignal,
                });

                // 处理流式输出
                let stepHasText = false;
                let needsUserInput = false;
                let waitingQuestion: string | undefined;
                let waitingOptions: string[] | undefined;

                for await (const chunk of result.fullStream) {
                    switch (chunk.type) {
                        case 'text-delta': {
                            // 文本输出：新一步的第一段文本前补空行，流式内容与最终回复保持一致
                            const delta = !stepHasText && fullText ? `\n\n${chunk.textDelta}` : chunk.textDelta;
                            if (!chunk.textDelta) break;
                            stepHasText = true;
                            fullText += delta;
                            yield {type: 'thinking', content: delta};
                            break;
                        }

                        case 'tool-call':
                            // 工具调用开始：按 toolCallId 记录，支持并行调用
                            pendingToolCalls.set(chunk.toolCallId, {
                                tool: chunk.toolName,
                                args: chunk.args,
                            });
                            yield {
                                type: 'tool_start',
                                toolCallId: chunk.toolCallId,
                                tool: chunk.toolName,
                                args: chunk.args,
                            };
                            break;

                        case 'tool-result': {
                            // 工具执行结果：按 toolCallId 取回对应的调用信息
                            const started = pendingToolCalls.get(chunk.toolCallId);
                            pendingToolCalls.delete(chunk.toolCallId);
                            const toolCall: ToolCall = {
                                toolCallId: chunk.toolCallId,
                                tool: started?.tool || chunk.toolName,
                                // args 缺失时兜底为空对象，避免落库后重放出缺字段的请求
                                args: started?.args ?? {},
                                result: chunk.result,
                                success: chunk.result?.success !== false,
                            };
                            toolCalls.push(toolCall);

                            yield {
                                type: 'tool_result',
                                toolCallId: chunk.toolCallId,
                                tool: chunk.toolName,
                                result: chunk.result,
                            };

                            // 检查是否需要用户输入
                            if (chunk.result?.needsUserInput) {
                                needsUserInput = true;
                                waitingQuestion = chunk.result.question;
                                waitingOptions = chunk.result.options;
                            }
                            break;
                        }

                        case 'step-finish':
                            // 一步完成
                            stepHasText = false;
                            if (needsUserInput) {
                                // 需要用户输入，暂停循环
                                await saveTurn();
                                if (storeFailed) yield {type: 'error', error: historyError};
                                yield {
                                    type: 'waiting_input', userSeq,
                                    question: waitingQuestion,
                                    options: waitingOptions,
                                };
                                return;
                            }
                            break;

                        case 'finish':
                            // A subsequent model request must never start before we
                            // have inspected all tool results from this step.
                            if (chunk.finishReason === 'tool-calls') {
                                messages.push(...(await result.response).messages);
                                continue turn;
                            }
                            await saveTurn();
                            if (storeFailed) yield {type: 'error', error: historyError};
                            yield {type: 'complete', message: fullText, userSeq};
                            return;

                        case 'error':
                            // 已执行的工具调用和已输出的文本照样保存
                            await saveTurn();
                            if (!abortSignal?.aborted) yield {type: 'error', error: this.formatError(chunk.error)};
                            return;
                    }
                }
                break;
            }

            // A truncated stream or an exhausted step budget is never a completed answer.
            await saveTurn();
            if (!abortSignal?.aborted) yield {type: 'error', error: storeFailed ? historyError :
                (this.locale === 'zh' ? '本轮未完成，请先核对已执行的步骤。' : 'Turn incomplete. Check the steps already taken before retrying.')};

        } catch (error) {
            await saveTurn();
            if (abortSignal?.aborted) return;
            yield {type: 'error', error: this.formatError(error)};
        } finally {
            // 调用方提前停止迭代（客户端断开）时也会执行到这里
            await saveTurn();
        }
    }

    /**
     * 获取对话历史
     */
    getHistory(): CoreMessage[] {
        return [...this.messages];
    }
}
