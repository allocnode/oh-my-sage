'use client';

import React, {useState, useRef, useEffect, useCallback} from 'react';
import {App, Grid, Input, Button, Space, Typography, Spin, Tag, Collapse} from 'antd';
import {SendOutlined, LoadingOutlined, ToolOutlined, RobotOutlined, QuestionCircleOutlined, StopOutlined, RollbackOutlined, ThunderboltOutlined} from '@ant-design/icons';
import Markdown from './Markdown';
import {takeSseEvents} from './sse';
import {useUi} from '@/i18n/ui';

const {Text} = Typography;
const {TextArea} = Input;

interface AgentOutput {
    type: 'thinking' | 'tool_start' | 'tool_result' | 'complete' | 'waiting_input' | 'error';
    content?: string;
    toolCallId?: string;
    tool?: string;
    args?: any;
    result?: any;
    question?: string;
    options?: string[];
    error?: string;
    message?: string;
}

interface StreamToolCall {
    toolCallId?: string;
    tool: string;
    args?: any;
    result?: any;
    success: boolean;
}

interface ChatMessage {
    id: string;
    role: 'user' | 'assistant';
    content: string;
    seq?: number;
    process?: {
        toolCalls: StreamToolCall[];
        /** 旧版本保存的 thinking，仅用于展示历史消息 */
        thinking: string;
    };
}

interface SessionMessage {
    seq: number;
    role: 'user' | 'assistant' | 'compressed';
    content: string;
    timestamp: string;
    thinking?: string;
    toolCalls?: StreamToolCall[];
}

interface ChatProps {
    sessionId?: string;
    initialMessages?: SessionMessage[];
    onSessionCreated?: (sessionId: string, messages: SessionMessage[]) => void;
    onResetSession?: (sessionId: string, seq: number) => Promise<void>;
    /** 接口返回失败时先交给父组件（令牌失效、网关断开时回到登录页）；返回 true 表示已处理 */
    onApiFailure?: (status: number, body: any) => boolean;
    /** 一轮对话结束（含中止、出错），带上本轮的工具调用 */
    onTurnFinished?: (toolCalls: StreamToolCall[]) => void;
}

let messageIdCounter = 0;

function generateMessageId(): string {
    return `msg_${Date.now()}_${++messageIdCounter}`;
}

/** Session 消息转为界面消息（compressed 摘要不展示） */
function toChatMessages(initialMessages: SessionMessage[] | undefined): ChatMessage[] {
    return (initialMessages || [])
        .filter((m): m is SessionMessage & { role: 'user' | 'assistant' } => m.role !== 'compressed')
        .map(msg => ({
            id: generateMessageId(),
            role: msg.role,
            content: msg.content || '',
            seq: msg.seq,
            process: (msg.toolCalls && msg.toolCalls.length > 0) || msg.thinking ? {
                toolCalls: (msg.toolCalls || []).map(tc => ({
                    toolCallId: tc.toolCallId,
                    tool: tc.tool || '',
                    args: tc.args,
                    result: tc.result,
                    success: tc.success !== false,
                })),
                thinking: msg.thinking || '',
            } : undefined,
        }));
}

export default function Chat({
                                 sessionId,
                                 initialMessages,
                                 onSessionCreated,
                                 onResetSession,
                                 onApiFailure,
                                 onTurnFinished,
                             }: ChatProps = {}) {
    const t = useUi();
    const compactInput = Grid.useBreakpoint().xs === true;
    const {message} = App.useApp();
    // 切换 Session 时父组件以 key 重建本组件，这里只需按初始消息初始化
    const [messages, setMessages] = useState<ChatMessage[]>(() => toChatMessages(initialMessages));
    const [input, setInput] = useState('');
    const [isLoading, setIsLoading] = useState(false);
    const [waitingInput, setWaitingInput] = useState<{ question: string; options: string[] } | null>(null);
    const [currentSessionId, setCurrentSessionId] = useState<string | undefined>(sessionId);

    const [streamToolCalls, setStreamToolCalls] = useState<StreamToolCall[]>([]);
    const [streamFinalContent, setStreamFinalContent] = useState('');

    const messagesContainerRef = useRef<HTMLDivElement>(null);
    const abortControllerRef = useRef<AbortController | null>(null);

    // 父组件异步载入或回退（截断）后更新消息
    useEffect(() => {
        if (initialMessages) setMessages(toChatMessages(initialMessages));
    }, [initialMessages]);

    // 卸载（切换 Session）时中止进行中的请求
    const mountedRef = useRef(true);
    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
            abortControllerRef.current?.abort();
        };
    }, []);

    useEffect(() => {
        if (messagesContainerRef.current) {
            messagesContainerRef.current.scrollTop = messagesContainerRef.current.scrollHeight;
        }
    }, [messages, streamToolCalls, streamFinalContent, waitingInput]);

    const sendMessage = useCallback(async (messageText: string) => {
        if (!messageText.trim() || isLoading) return;

        const userMessage: ChatMessage = {
            id: generateMessageId(),
            role: 'user',
            content: messageText,
        };
        setMessages(prev => [...prev, userMessage]);
        setInput('');
        setIsLoading(true);
        setWaitingInput(null);

        let streamedText = '';
        const currentToolCalls: StreamToolCall[] = [];
        let finalContent = '';
        setStreamToolCalls([]);
        setStreamFinalContent('');

        const abortController = new AbortController();
        abortControllerRef.current = abortController;

        const handleOutput = (output: AgentOutput): void => {
            switch (output.type) {
                case 'thinking':
                    // 模型文本增量：流式显示为回复内容
                    streamedText += output.content || '';
                    setStreamFinalContent(streamedText);
                    break;
                case 'tool_start':
                    currentToolCalls.push({toolCallId: output.toolCallId, tool: output.tool || '', args: output.args, success: false});
                    setStreamToolCalls([...currentToolCalls]);
                    break;
                case 'tool_result': {
                    // 按 toolCallId 对应；并行调用的结果可能乱序返回
                    let index = output.toolCallId ? currentToolCalls.findIndex(tc => tc.toolCallId === output.toolCallId) : -1;
                    if (index < 0) index = currentToolCalls.findIndex(tc => tc.result === undefined);
                    if (index >= 0) {
                        currentToolCalls[index] = {...currentToolCalls[index], success: output.result?.success !== false, result: output.result};
                        setStreamToolCalls([...currentToolCalls]);
                    }
                    break;
                }
                case 'complete':
                    finalContent = output.message || output.content || streamedText;
                    setStreamFinalContent(finalContent);
                    break;
                case 'waiting_input': {
                    const opts = Array.isArray(output.options) ? output.options : [];
                    if (opts.length > 0) setWaitingInput({question: output.question || t.choose, options: opts});
                    break;
                }
                case 'error':
                    message.error(output.error || t.error);
                    break;
            }
        };

        const handleEvent = (data: string): void => {
            if (data === '[DONE]') return;
            try {
                handleOutput(JSON.parse(data) as AgentOutput);
            } catch (parseError) {
                console.warn(t.streamParseFailed, data, parseError);
            }
        };

        let newSessionId: string | undefined;
        // 服务端已开始处理本轮（之后结束时需要通知父组件刷新）
        let streamStarted = false;
        try {
            const response = await fetch('/api/chat', {
                method: 'POST',
                headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({message: messageText, sessionId: currentSessionId}),
                signal: abortController.signal,
            });

            if (!response.ok) {
                // 服务端以 JSON 返回错误原因
                const body = await response.json().catch(() => null) as { error?: string; message?: string } | null;
                if (onApiFailure?.(response.status, body)) {
                    setInput(messageText);
                    setMessages(prev => prev.filter(m => m.id !== userMessage.id));
                    return;
                }
                throw new Error(body?.error || body?.message || `HTTP ${response.status}`);
            }

            // 新对话由服务端创建，ID 在响应头里；先记下，中途停止也不会丢
            streamStarted = true;
            if (!currentSessionId) {
                newSessionId = response.headers.get('X-Session-Id') || undefined;
                if (newSessionId) setCurrentSessionId(newSessionId);
            }

            const reader = response.body?.getReader();
            if (!reader) throw new Error(t.streamFailed);

            const decoder = new TextDecoder();
            let buffer = '';

            while (true) {
                if (abortController.signal.aborted) {
                    reader.cancel();
                    break;
                }
                const {done, value} = await reader.read();
                if (done) break;

                buffer += decoder.decode(value, {stream: true});
                const {events, rest} = takeSseEvents(buffer);
                buffer = rest;
                events.forEach(handleEvent);
            }
            // 流结束：冲刷解码器与最后一个没有以空行结尾的事件
            buffer += decoder.decode();
            if (!abortController.signal.aborted && buffer.trim()) takeSseEvents(`${buffer}\n\n`).events.forEach(handleEvent);

            if (abortController.signal.aborted) return;
            if (!finalContent) finalContent = streamedText;

            if (newSessionId) {
                const assistantSessionMessage: SessionMessage = {
                    seq: 1, role: 'assistant', content: finalContent,
                    timestamp: new Date().toISOString(),
                    toolCalls: currentToolCalls.length > 0 ? currentToolCalls : undefined,
                };
                const userSessionMessage: SessionMessage = {
                    seq: 0, role: 'user', content: messageText, timestamp: new Date().toISOString(),
                };
                onSessionCreated?.(newSessionId, [userSessionMessage, assistantSessionMessage]);
                newSessionId = undefined;
            }

            const assistantMessage: ChatMessage = {
                id: generateMessageId(),
                role: 'assistant',
                content: finalContent,
                process: currentToolCalls.length > 0 ? {
                    toolCalls: currentToolCalls, thinking: '',
                } : undefined,
            };
            setMessages(prev => [...prev, assistantMessage]);
            setStreamToolCalls([]);
            setStreamFinalContent('');

        } catch (error: any) {
            if (error.name === 'AbortError') return;
            setInput(messageText);
            setMessages(prev => prev.filter(m => m.id !== userMessage.id));
            message.error(t.sendFailed + ' ' + error.message);
        } finally {
            abortControllerRef.current = null;
            setIsLoading(false);
            // 中途停止的新对话：服务端已保存，通知父组件把它加进列表（组件已卸载说明用户切走了，不再切回来）
            if (newSessionId && mountedRef.current) {
                onSessionCreated?.(newSessionId, [{seq: 0, role: 'user', content: messageText, timestamp: new Date().toISOString()}]);
            }
            if (streamStarted) onTurnFinished?.(currentToolCalls);
        }
    }, [isLoading, currentSessionId, onSessionCreated, onApiFailure, onTurnFinished, message, t]);

    const handleSubmit = (e: React.FormEvent) => {
        e.preventDefault();
        if (!input.trim()) return;
        if (waitingInput) setWaitingInput(null);
        sendMessage(input);
    };

    const handleKeyDown = (e: React.KeyboardEvent) => {
        // 输入法组字中按 Enter 是确认候选词，不能发送
        if (e.nativeEvent.isComposing || e.keyCode === 229) return;
        if (e.key === 'Enter' && !e.shiftKey) {
            e.preventDefault();
            if (input.trim() && !isLoading) handleSubmit(e as any);
        }
    };

    const handleStop = () => {
        if (abortControllerRef.current) {
            abortControllerRef.current.abort();
            abortControllerRef.current = null;
        }
        setIsLoading(false);
        setStreamToolCalls([]);
        setStreamFinalContent('');
        setWaitingInput(null);
    };

    const handleReset = useCallback(async (targetSeq: number, messageContent: string) => {
        if (!currentSessionId || !onResetSession) return;
        handleStop();
        try {
            // targetSeq - 1：删除选中的那条消息及其后续所有消息；截断后的消息由父组件经 initialMessages 传回
            await onResetSession(currentSessionId, targetSeq - 1);
            setInput(messageContent);
        } catch (error) {
        }
    }, [currentSessionId, onResetSession]);

    const renderMarkdown = (content: string) => <Markdown content={content}/>;

    // ─── 助手消息 ───
    const renderAssistantMessage = (msg: ChatMessage) => {
        const toolCalls = msg.process?.toolCalls || [];
        const hasProcess = msg.process && (toolCalls.length > 0 || msg.process.thinking);

        return (
            <div key={msg.id} className="msg-enter" style={{marginBottom: 20, display: 'flex', gap: 10, alignItems: 'flex-start'}}>
                {/* 头像 */}
                <div style={{
                    width: 32, height: 32, borderRadius: 'var(--radius-md)',
                    background: 'var(--gradient-primary)', flexShrink: 0,
                    display: 'flex', alignItems: 'center', justifyContent: 'center',
                    boxShadow: 'var(--shadow-glow)',
                    marginTop: 2,
                }}>
                    <ThunderboltOutlined style={{color: '#fff', fontSize: 14}}/>
                </div>

                <div style={{flex: 1, maxWidth: '82%'}}>
                    {hasProcess && (
                        <Collapse
                            size="small"
                            style={{marginBottom: 8}}
                            items={[{
                                key: '1',
                                label: (
                                    <div style={{display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 6}}>
                                        <span style={{fontSize: 12, color: 'var(--text-muted)'}}>{t.steps}</span>
                                        {toolCalls.map((tc, i) => (
                                            <Tag key={`${msg.id}-tc-${i}`} color={tc.success ? 'success' : 'error'}>{tc.tool}</Tag>
                                        ))}
                                    </div>
                                ),
                                children: (
                                    <div style={{fontSize: 12}}>
                                        {msg.process!.thinking && (
                                            <div style={{marginBottom: 8}}>
                                                <div style={{color: 'var(--text-muted)', marginBottom: 4, fontSize: 11, textTransform: 'uppercase', letterSpacing: 1}}>{t.reasoning}</div>
                                                <div style={{
                                                    padding: 10, borderRadius: 'var(--radius-sm)',
                                                    background: 'rgba(245,158,11,0.08)', border: '1px solid rgba(245,158,11,0.15)',
                                                    whiteSpace: 'pre-wrap', color: '#fbbf24', lineHeight: 1.6,
                                                }}>
                                                    {msg.process!.thinking}
                                                </div>
                                            </div>
                                        )}
                                        {toolCalls.map((tc, i) => (
                                            <div key={`${msg.id}-tool-${i}`} style={{
                                                marginBottom: 6, padding: 10, borderRadius: 'var(--radius-sm)',
                                                background: 'rgba(99,102,241,0.06)', border: '1px solid rgba(99,102,241,0.1)',
                                            }}>
                                                <Space style={{marginBottom: 4}}>
                                                    <ToolOutlined style={{color: '#818cf8'}}/>
                                                    <Text strong style={{fontSize: 12, color: 'var(--text-bright)'}}>{tc.tool}</Text>
                                                    <Tag color={tc.success ? 'success' : 'error'} style={{fontSize: 10}}>
                                                        {tc.success ? '✓' : '✗'}
                                                    </Tag>
                                                </Space>
                                                {tc.args && Object.keys(tc.args).length > 0 && (
                                                    <div style={{marginTop: 4, color: 'var(--text-muted)'}}>
                                                        <Text style={{fontSize: 11, fontFamily: 'monospace'}}>{JSON.stringify(tc.args)}</Text>
                                                    </div>
                                                )}
                                                {tc.result && (
                                                    <div style={{marginTop: 6, maxHeight: 160, overflow: 'auto'}}>
                                                        <Text style={{fontSize: 11, whiteSpace: 'pre-wrap', wordBreak: 'break-all', color: 'var(--text-secondary)'}}>
                                                            {typeof tc.result === 'object' ? JSON.stringify(tc.result, null, 2) : String(tc.result)}
                                                        </Text>
                                                    </div>
                                                )}
                                            </div>
                                        ))}
                                    </div>
                                ),
                            }]}
                        />
                    )}

                    {msg.content && (
                        <div style={{
                            padding: '14px 18px',
                            background: 'var(--bg-surface)',
                            border: '1px solid var(--border-subtle)',
                            borderRadius: '4px var(--radius-lg) var(--radius-lg) var(--radius-lg)',
                            animation: 'fadeInUp 0.3s var(--ease-out)',
                        }}>
                            <div className="markdown-content">{renderMarkdown(msg.content)}</div>
                        </div>
                    )}
                </div>
            </div>
        );
    };

    // ─── 流式输出 ───
    const renderStreaming = () => {
        if (!isLoading) return null;
        const toolCalls = streamToolCalls || [];
        const hasContent = toolCalls.length > 0 || streamFinalContent;
        if (!hasContent) {
            return (
                <div className="msg-enter" style={{marginBottom: 20, display: 'flex', gap: 10, alignItems: 'flex-start'}}>
                    <div style={{
                        width: 32, height: 32, borderRadius: 'var(--radius-md)',
                        background: 'var(--gradient-primary)', flexShrink: 0,
                        display: 'flex', alignItems: 'center', justifyContent: 'center',
                    }}>
                        <ThunderboltOutlined style={{color: '#fff', fontSize: 14}}/>
                    </div>
                    <div style={{
                        padding: '14px 18px', background: 'var(--bg-surface)',
                        border: '1px solid var(--border-subtle)',
                        borderRadius: '4px var(--radius-lg) var(--radius-lg) var(--radius-lg)',
                    }}>
                        <div className="typing-indicator">
                            <span/><span/><span/>
                        </div>
                    </div>
                </div>
            );
        }

        return (
            <div className="msg-enter" style={{marginBottom: 20, display: 'flex', gap: 10, alignItems: 'flex-start'}}>
                <div style={{
                    width: 32, height: 32, borderRadius: 'var(--radius-md)',
                    background: 'var(--gradient-primary)', flexShrink: 0,
                    display: 'flex', alignItems: 'center', justifyContent: 'center',
                    animation: 'pulseGlow 2s infinite',
                }}>
                    <ThunderboltOutlined style={{color: '#fff', fontSize: 14}}/>
                </div>

                <div style={{flex: 1, maxWidth: '82%'}}>
                    {toolCalls.length > 0 && (
                        <Collapse
                            size="small"
                            defaultActiveKey={['1']}
                            style={{marginBottom: 8}}
                            items={[{
                                key: '1',
                                label: (
                                    <div style={{display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 6}}>
                                        <Spin indicator={<LoadingOutlined style={{fontSize: 12, color: '#818cf8'}} spin/>}/>
                                        <span style={{fontSize: 12, color: 'var(--text-muted)'}}>{t.running}</span>
                                        {toolCalls.map((tc, i) => (
                                            <Tag key={i} color={tc.success ? 'success' : 'processing'}>{tc.tool}</Tag>
                                        ))}
                                    </div>
                                ),
                                children: (
                                    <div style={{fontSize: 12}}>
                                        {toolCalls.map((tc, i) => (
                                            <div key={i} style={{
                                                marginBottom: 6, padding: 10, borderRadius: 'var(--radius-sm)',
                                                background: 'rgba(99,102,241,0.06)', border: '1px solid rgba(99,102,241,0.1)',
                                            }}>
                                                <Space style={{marginBottom: 4}}>
                                                    <ToolOutlined style={{color: '#818cf8'}}/>
                                                    <Text strong style={{fontSize: 12, color: 'var(--text-bright)'}}>{tc.tool}</Text>
                                                    <Tag color={tc.success ? 'success' : tc.result ? 'error' : 'processing'}>
                                                        {tc.success ? '✓' : tc.result ? '✗' : '…'}
                                                    </Tag>
                                                </Space>
                                                {tc.args && Object.keys(tc.args).length > 0 && (
                                                    <div style={{marginTop: 4, color: 'var(--text-muted)'}}>
                                                        <Text style={{fontSize: 11, fontFamily: 'monospace'}}>{JSON.stringify(tc.args)}</Text>
                                                    </div>
                                                )}
                                                {tc.result && (
                                                    <div style={{marginTop: 6, maxHeight: 160, overflow: 'auto'}}>
                                                        <Text style={{fontSize: 11, whiteSpace: 'pre-wrap', wordBreak: 'break-all', color: 'var(--text-secondary)'}}>
                                                            {typeof tc.result === 'object' ? JSON.stringify(tc.result, null, 2) : String(tc.result)}
                                                        </Text>
                                                    </div>
                                                )}
                                            </div>
                                        ))}
                                    </div>
                                ),
                            }]}
                        />
                    )}

                    {streamFinalContent && (
                        <div style={{
                            padding: '14px 18px', background: 'var(--bg-surface)',
                            border: '1px solid var(--border-subtle)',
                            borderRadius: '4px var(--radius-lg) var(--radius-lg) var(--radius-lg)',
                        }}>
                            <div className="markdown-content">{renderMarkdown(streamFinalContent)}</div>
                        </div>
                    )}
                </div>
            </div>
        );
    };

    return (
        <div style={{height: '100%', minHeight: 0, display: 'flex', flexDirection: 'column'}}>
            {/* 顶栏 */}
            <div style={{
                padding: '14px 20px',
                borderBottom: '1px solid var(--border-subtle)',
                display: 'flex', justifyContent: 'space-between', alignItems: 'center',
            }}>
                <Space size={10}>
                    <div style={{
                        width: 28, height: 28, borderRadius: 'var(--radius-sm)',
                        background: 'var(--gradient-primary)', display: 'flex',
                        alignItems: 'center', justifyContent: 'center',
                    }}>
                        <RobotOutlined style={{fontSize: 14, color: '#fff'}}/>
                    </div>
                    <Text strong style={{color: 'var(--text-bright)', fontSize: 14}}>{t.assistant}</Text>
                    {isLoading && (
                        <div style={{display: 'flex', alignItems: 'center', gap: 6}}>
                            <Spin indicator={<LoadingOutlined style={{fontSize: 13, color: '#818cf8'}} spin/>}/>
                            <Text style={{fontSize: 12, color: 'var(--text-muted)'}}>{t.thinking}</Text>
                        </div>
                    )}
                </Space>
            </div>

            {/* 消息区 */}
            <div ref={messagesContainerRef} style={{flex: 1, minHeight: 0, overflow: 'auto', padding: '20px 24px'}}>
                {messages.length === 0 && !isLoading && (
                    <div style={{
                        textAlign: 'center', padding: '60px 20px',
                        animation: 'fadeIn 0.6s var(--ease-out)',
                    }}>
                        <div style={{
                            width: 72, height: 72, margin: '0 auto 20px',
                            borderRadius: 'var(--radius-xl)',
                            background: 'var(--gradient-primary)',
                            display: 'flex', alignItems: 'center', justifyContent: 'center',
                            boxShadow: '0 0 40px rgba(99,102,241,0.25)',
                        }}>
                            <RobotOutlined style={{fontSize: 32, color: '#fff'}}/>
                        </div>
                        <div className="gradient-text" style={{fontSize: 22, fontWeight: 700, marginBottom: 8}}>
                            {t.welcome}
                        </div>
                        <Text style={{color: 'var(--text-muted)', fontSize: 14, display: 'block', marginBottom: 28}}>
                            {t.assistantIntro}
                        </Text>
                        <Space direction="vertical" size={10}>
                            <Button
                                onClick={() => sendMessage(t.checkPrompt)}
                                style={{
                                    background: 'var(--bg-surface)',
                                    border: '1px solid var(--border-default)',
                                    color: 'var(--text-primary)',
                                    borderRadius: 'var(--radius-full)',
                                    padding: '6px 20px',
                                    height: 'auto',
                                }}
                            >
                                {t.checkDevices}
                            </Button>
                            <Button
                                onClick={() => sendMessage(t.createPrompt)}
                                style={{
                                    background: 'var(--bg-surface)',
                                    border: '1px solid var(--border-default)',
                                    color: 'var(--text-primary)',
                                    borderRadius: 'var(--radius-full)',
                                    padding: '6px 20px',
                                    height: 'auto',
                                }}
                            >
                                {t.createRule}
                            </Button>
                        </Space>
                    </div>
                )}

                {messages.map((msg, index) => (
                    msg.role === 'user' ? (
                        <div key={msg.id} className="msg-enter" style={{marginBottom: 20, display: 'flex', justifyContent: 'flex-end'}}>
                            <div style={{maxWidth: '82%'}}>
                                <div style={{
                                    padding: '14px 18px',
                                    borderRadius: 'var(--radius-lg) var(--radius-lg) 4px var(--radius-lg)',
                                    background: 'var(--gradient-primary)',
                                    color: '#fff',
                                    boxShadow: 'var(--shadow-glow)',
                                }}>
                                    <div style={{whiteSpace: 'pre-wrap', lineHeight: 1.6}}>{msg.content}</div>
                                </div>
                                {currentSessionId && onResetSession && !isLoading && msg.seq !== undefined && (
                                    <div style={{textAlign: 'right', marginTop: 4}}>
                                        <Button
                                            type="text" size="small"
                                            icon={<RollbackOutlined/>}
                                            onClick={() => handleReset(msg.seq!, msg.content)}
                                            style={{fontSize: 11, color: 'var(--text-muted)', padding: '0 6px'}}
                                        >
                                            {t.redo}
                                        </Button>
                                    </div>
                                )}
                            </div>
                        </div>
                    ) : (
                        renderAssistantMessage(msg)
                    )
                ))}

                {renderStreaming()}

                {/* 选项卡片 */}
                {waitingInput && Array.isArray(waitingInput.options) && waitingInput.options.length > 0 && (
                    <div className="msg-enter" style={{
                        padding: 18,
                        background: 'rgba(99,102,241,0.06)',
                        border: '1px solid rgba(99,102,241,0.15)',
                        borderRadius: 'var(--radius-lg)',
                        marginBottom: 16,
                    }}>
                        {waitingInput.question && (
                            <div style={{marginBottom: 14}}>
                                <Space style={{marginBottom: 8}}>
                                    <QuestionCircleOutlined style={{color: '#818cf8'}}/>
                                    <Text strong style={{fontSize: 14, color: 'var(--text-bright)'}}>{t.choiceNeeded}</Text>
                                </Space>
                                <div className="markdown-content">{renderMarkdown(waitingInput.question)}</div>
                            </div>
                        )}
                        <div style={{display: 'flex', flexDirection: 'column', gap: 8}}>
                            {waitingInput.options.map((opt, i) => (
                                <Button
                                    key={`option-${i}`}
                                    onClick={() => {
                                        setWaitingInput(null);
                                        sendMessage(opt);
                                    }}
                                    style={{
                                        textAlign: 'left', height: 'auto', whiteSpace: 'normal', padding: '10px 14px',
                                        background: 'var(--bg-surface)',
                                        border: '1px solid var(--border-default)',
                                        color: 'var(--text-primary)',
                                        borderRadius: 'var(--radius-md)',
                                    }}
                                >
                                    {opt}
                                </Button>
                            ))}
                        </div>
                        <Text style={{fontSize: 12, color: 'var(--text-muted)', display: 'block', marginTop: 10}}>
                            {t.customReply}
                        </Text>
                    </div>
                )}
            </div>

            {/* 输入区 */}
            <div style={{
                padding: '14px 20px',
                borderTop: '1px solid var(--border-subtle)',
            }}>
                <form onSubmit={handleSubmit}>
                    <Space.Compact style={{width: '100%'}}>
                        <TextArea
                            value={input}
                            onChange={(e) => setInput(e.target.value)}
                            onKeyDown={handleKeyDown}
                            aria-label={waitingInput ? t.replyPlaceholder : t.messagePlaceholder}
                            placeholder={waitingInput ? t.replyPlaceholder : compactInput ? t.shortPlaceholder : t.messagePlaceholder}
                            autoSize={{minRows: 1, maxRows: 4}}
                            disabled={isLoading && !waitingInput}
                            style={{
                                borderRadius: 'var(--radius-lg) 0 0 var(--radius-lg)',
                                background: 'var(--bg-surface)',
                                borderColor: 'var(--border-default)',
                                color: 'var(--text-primary)',
                                resize: 'none',
                            }}
                        />
                        {isLoading ? (
                            <Button
                                danger
                                icon={<StopOutlined/>}
                                onClick={handleStop}
                                style={{
                                    borderRadius: '0 var(--radius-lg) var(--radius-lg) 0',
                                    height: 40,
                                    background: 'rgba(239,68,68,0.1)',
                                    borderColor: 'rgba(239,68,68,0.3)',
                                    color: '#ef4444',
                                }}
                            >
                                {t.stop}
                            </Button>
                        ) : (
                            <Button
                                type="primary"
                                icon={<SendOutlined/>}
                                htmlType="submit"
                                disabled={!input.trim()}
                                style={{
                                    borderRadius: '0 var(--radius-lg) var(--radius-lg) 0',
                                    height: 40,
                                }}
                            >
                                {t.send}
                            </Button>
                        )}
                    </Space.Compact>
                </form>
            </div>
        </div>
    );
}
