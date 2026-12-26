'use client';

import React, {useState, useCallback, useEffect, useRef} from 'react';
import {App, Button, Drawer, Grid, Layout, Spin, Typography, Space, Tabs, Tooltip} from 'antd';
import {RobotOutlined, HomeOutlined, ApartmentOutlined, ApiOutlined, MenuFoldOutlined, MenuUnfoldOutlined, MessageOutlined, LoadingOutlined} from '@ant-design/icons';
import Chat from '@/components/Chat';
import DevicePanel from '@/components/DevicePanel';
import GraphPanel from '@/components/GraphPanel';
import SessionPanel from '@/components/SessionPanel';
import LoginPage from '@/components/LoginPage';
import {hasWriteToolCall} from '@/components/writeTools';
import {useUi} from '@/i18n/ui';

const {Header, Sider, Content} = Layout;
const {Text} = Typography;

interface SessionMeta {
    id: string;
    title: string;
    summary: string;
    createdAt: string;
    updatedAt: string;
    messageCount: number;
    isActive: boolean;
}

interface SessionMessage {
    seq: number;
    role: 'user' | 'assistant' | 'compressed';
    content: string;
    timestamp: string;
    thinking?: string;
    toolCalls?: Array<{ tool: string; args?: any; result?: any; success: boolean }>;
}

interface GraphSummary {
    id: string;
    name: string;
    enable: boolean;
    lastUpdateTime?: number;
}

/** 页面阶段：检查服务端状态 → 登录（令牌 / 登录码）→ 主界面 */
type Phase = 'checking' | 'login' | 'ready';

/** 读取 JSON 响应；不是 JSON 时返回空对象 */
async function readJson(response: Response): Promise<any> {
    return response.json().catch(() => ({}));
}

export default function HomePage() {
    const t = useUi();
    const {message} = App.useApp();
    const screens = Grid.useBreakpoint();
    // lg 以下（含首次渲染断点未知时）用抽屉显示侧栏和会话列表
    const isWide = screens.lg === true;

    const [phase, setPhase] = useState<Phase>('checking');
    const [needToken, setNeedToken] = useState(false);
    const [collapsed, setCollapsed] = useState(false);
    const [sidebarOpen, setSidebarOpen] = useState(false);
    const [sessionsOpen, setSessionsOpen] = useState(false);
    const [sidebarTab, setSidebarTab] = useState('devices');
    const [devicesLoading, setDevicesLoading] = useState(false);
    const [devices, setDevices] = useState<any[]>([]);
    const [stats, setStats] = useState({total: 0, online: 0, offline: 0, rooms: 0});

    const [sessions, setSessions] = useState<SessionMeta[]>([]);
    const [activeSessionId, setActiveSessionId] = useState<string | undefined>();
    const [currentMessages, setCurrentMessages] = useState<SessionMessage[]>([]);
    const [sessionsLoading, setSessionsLoading] = useState(false);
    // Chat 组件的 key：用户切换、新建或删除 Session 时变化，使 Chat 重建并清空状态。
    // Chat 自己新建 Session 时不变（否则正在显示的选项卡片等状态会丢失）
    const [chatKey, setChatKey] = useState('new');
    // 最近一次请求载入的 Session；较早发出的请求晚到时丢弃
    const latestSessionRequestRef = useRef(0);

    const [graphs, setGraphs] = useState<GraphSummary[]>([]);
    const [graphsLoading, setGraphsLoading] = useState(false);
    const graphsLoadedRef = useRef(false);

    /**
     * 接口失败的统一处理：访问令牌失效或网关断开时回到登录页。返回 true 表示已处理
     */
    const handleApiFailure = useCallback((status: number, body: any): boolean => {
        if (status === 401 && body?.authRequired) {
            setNeedToken(true);
            setPhase('login');
            message.warning(t.tokenRequired);
            return true;
        }
        if (body?.code === 'GATEWAY_NOT_CONNECTED') {
            setNeedToken(false);
            setPhase('login');
            message.warning(t.disconnected);
            return true;
        }
        return false;
    }, [message, t]);

    const loadDevices = useCallback(async (force = false) => {
        setDevicesLoading(true);
        try {
            const response = await fetch(force ? '/api/devices?refresh=true' : '/api/devices');
            const result = await readJson(response);
            if (result.success) {
                setDevices(result.devices || []);
                setStats(result.stats || {total: 0, online: 0, offline: 0, rooms: 0});
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.message || result.error || t.deviceLoadFailed);
            }
        } catch (error) {
            message.error(t.deviceLoadFailed + ' ' + String(error));
        } finally {
            setDevicesLoading(false);
        }
    }, [handleApiFailure, message, t]);

    const loadSessions = useCallback(async () => {
        setSessionsLoading(true);
        try {
            const response = await fetch('/api/sessions');
            const result = await readJson(response);
            if (result.success) {
                setSessions(result.sessions || []);
            } else {
                handleApiFailure(response.status, result);
            }
        } catch (error) {
            console.error(t.chatsLoadFailed, error);
        } finally {
            setSessionsLoading(false);
        }
    }, [handleApiFailure, t]);

    const loadGraphs = useCallback(async () => {
        setGraphsLoading(true);
        try {
            const response = await fetch('/api/graphs');
            const result = await readJson(response);
            if (result.success) {
                setGraphs(result.graphs || []);
                graphsLoadedRef.current = true;
            } else {
                handleApiFailure(response.status, result);
            }
        } catch (error) {
            console.error(t.rulesLoadFailed, error);
        } finally {
            setGraphsLoading(false);
        }
    }, [handleApiFailure, t]);

    const enterApp = useCallback(async () => {
        setPhase('ready');
        await Promise.all([loadDevices(), loadSessions()]);
    }, [loadDevices, loadSessions]);

    /**
     * 检查服务端状态：需要访问令牌时先输入令牌；服务端网关已连接时直接进入，不必重新输入登录码
     */
    const checkStatus = useCallback(async () => {
        try {
            const authResponse = await fetch('/api/web-auth');
            const auth = await readJson(authResponse);
            if (auth.authRequired && !auth.authenticated) {
                setNeedToken(true);
                setPhase('login');
                return;
            }
            setNeedToken(false);
            const response = await fetch('/api/chat', {cache: 'no-store'});
            const status = await readJson(response);
            if (response.ok && status.connected) {
                await enterApp();
                return;
            }
            if (response.status === 401 && status.authRequired) setNeedToken(true);
        } catch (error) {
            console.error(t.statusFailed, error);
        }
        setPhase('login');
    }, [enterApp, t]);

    useEffect(() => {
        void checkStatus();
        // 只在首次加载时检查
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    /** 切换到另一个 Session（或新对话）：重建 Chat，并作废进行中的载入请求 */
    const switchSession = (sessionId: string | undefined): number => {
        const request = ++latestSessionRequestRef.current;
        setActiveSessionId(sessionId);
        setCurrentMessages([]);
        setChatKey(sessionId ?? `new-${request}`);
        return request;
    };

    const handleSelectSession = async (sessionId: string) => {
        setSessionsOpen(false);
        const request = switchSession(sessionId);
        try {
            const response = await fetch(`/api/sessions/${sessionId}`);
            const result = await readJson(response);
            if (request !== latestSessionRequestRef.current) return;
            if (result.success) {
                setCurrentMessages(result.messages || []);
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.error || t.chatLoadFailed);
            }
        } catch (error) {
            if (request !== latestSessionRequestRef.current) return;
            message.error(t.chatLoadFailed);
        }
    };

    const handleDeleteSession = async (sessionId: string) => {
        try {
            const response = await fetch(`/api/sessions/${sessionId}`, {method: 'DELETE'});
            const result = await readJson(response);
            if (result.success) {
                setSessions(prev => prev.filter(s => s.id !== sessionId));
                if (activeSessionId === sessionId) switchSession(undefined);
                message.success(t.chatDeleted);
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.error || result.message || t.deleteChatFailed);
            }
        } catch (error) {
            message.error(t.deleteChatFailed);
        }
    };

    const handleNewSession = () => {
        setSessionsOpen(false);
        switchSession(undefined);
    };

    const handleSessionCreated = (sessionId: string, messages: SessionMessage[]) => {
        // 不改 chatKey：Chat 已经在显示这次对话
        latestSessionRequestRef.current++;
        setActiveSessionId(sessionId);
        setCurrentMessages(messages);
        loadSessions();
    };

    /** 一轮对话结束：刷新会话列表；调用过写工具时刷新规则和设备面板 */
    const handleTurnFinished = useCallback((toolCalls: Array<{ tool: string; args?: any; result?: any }>) => {
        void loadSessions();
        if (!hasWriteToolCall(toolCalls)) return;
        void loadDevices();
        if (graphsLoadedRef.current) void loadGraphs();
    }, [loadSessions, loadDevices, loadGraphs]);

    const handleResetSession = useCallback(async (sessionId: string, seq: number) => {
        const request = latestSessionRequestRef.current;
        try {
            const response = await fetch(`/api/sessions/${sessionId}`, {
                method: 'POST',
                headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({action: 'truncate', seq}),
            });
            const result = await readJson(response);
            if (request !== latestSessionRequestRef.current) return;
            if (result.success) {
                setCurrentMessages(result.messages || []);
                message.success(t.rolledBack);
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.error || t.rollbackFailed);
            }
        } catch (error) {
            message.error(t.rollbackFailed + ' ' + String(error));
        }
    }, [handleApiFailure, message, t]);

    const handleToggleGraph = async (id: string, enable: boolean) => {
        try {
            const response = await fetch('/api/graphs', {
                method: 'PATCH',
                headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({id, enable, lastUpdateTime: graphs.find(g => g.id === id)?.lastUpdateTime}),
            });
            const result = await readJson(response);
            if (result.success) {
                setGraphs(prev => prev.map(g => g.id === id ? {...g, enable} : g));
                void loadGraphs();
                message.success(enable ? t.ruleEnabled : t.ruleDisabled);
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.error || result.message || t.operationFailed);
            }
        } catch (error) {
            message.error(t.toggleFailed);
        }
    };

    const handleDeleteGraph = async (id: string) => {
        try {
            const query = new URLSearchParams({id});
            const updated = graphs.find(g => g.id === id)?.lastUpdateTime;
            if (updated !== undefined) query.set('lastUpdateTime', String(updated));
            const response = await fetch(`/api/graphs?${query}`, {method: 'DELETE'});
            const result = await readJson(response);
            if (result.success) {
                setGraphs(prev => prev.filter(g => g.id !== id));
                message.success(t.ruleDeleted);
            } else if (!handleApiFailure(response.status, result)) {
                message.error(result.error || result.message || t.deleteFailed);
            }
        } catch (error) {
            message.error(t.deleteRuleFailed);
        }
    };

    const handleTabChange = (key: string) => {
        setSidebarTab(key);
        if (key === 'graphs' && !graphsLoadedRef.current) {
            loadGraphs();
        }
    };

    /** 收起状态下点图标：展开侧栏并切到对应标签 */
    const openSidebarTab = (key: string) => {
        handleTabChange(key);
        if (isWide) setCollapsed(false);
        else setSidebarOpen(true);
    };

    if (phase === 'checking') {
        return (
            <div style={{height: '100vh', display: 'flex', alignItems: 'center', justifyContent: 'center', background: 'var(--bg-deep)'}}>
                <Spin indicator={<LoadingOutlined style={{fontSize: 28, color: '#818cf8'}} spin/>}/>
            </div>
        );
    }

    if (phase === 'login') {
        return <LoginPage needToken={needToken} onRecheck={checkStatus} onLoginSuccess={() => void enterApp()}/>;
    }

    const sidebarTabs = (
        <Tabs
            className="sidebar-tabs"
            activeKey={sidebarTab}
            onChange={handleTabChange}
            centered
            size="small"
            items={[
                {
                    key: 'devices',
                    label: <span><HomeOutlined style={{marginRight: 4}}/>{t.deviceTab}</span>,
                    children: (
                        <DevicePanel
                            devices={devices}
                            stats={stats}
                            loading={devicesLoading}
                            onRefresh={() => loadDevices(true)}
                        />
                    ),
                },
                {
                    key: 'graphs',
                    label: <span><ApartmentOutlined style={{marginRight: 4}}/>{t.ruleTab}</span>,
                    children: (
                        <GraphPanel
                            graphs={graphs}
                            loading={graphsLoading}
                            onRefresh={loadGraphs}
                            onToggle={handleToggleGraph}
                            onDelete={handleDeleteGraph}
                        />
                    ),
                },
            ]}
        />
    );

    const sessionPanel = (
        <SessionPanel
            sessions={sessions}
            activeSessionId={activeSessionId}
            loading={sessionsLoading}
            onSelectSession={handleSelectSession}
            onDeleteSession={handleDeleteSession}
            onNewSession={handleNewSession}
            onRefresh={loadSessions}
        />
    );

    const sidebarToggleOpen = isWide ? !collapsed : sidebarOpen;

    return (
        <Layout className="app-shell" style={{background: 'var(--bg-deep)'}}>
            {/* 顶栏 */}
            <Header style={{
                padding: isWide ? '0 24px' : '0 12px',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                position: 'sticky',
                top: 0,
                zIndex: 100,
            }}>
                <Space size={isWide ? 12 : 8}>
                    <Tooltip title={sidebarToggleOpen ? t.hidePanels : t.showPanels}>
                        <Button
                            type="text"
                            aria-label={sidebarToggleOpen ? t.hidePanels : t.showPanels}
                            icon={sidebarToggleOpen ? <MenuFoldOutlined/> : <MenuUnfoldOutlined/>}
                            onClick={() => (isWide ? setCollapsed(c => !c) : setSidebarOpen(o => !o))}
                            style={{color: 'var(--text-secondary)'}}
                        />
                    </Tooltip>
                    <div style={{
                        width: 32,
                        height: 32,
                        borderRadius: 'var(--radius-md)',
                        background: 'var(--gradient-primary)',
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'center',
                        boxShadow: 'var(--shadow-glow)',
                    }}>
                        <RobotOutlined style={{fontSize: 16, color: '#fff'}}/>
                    </div>
                    <span className="gradient-text" style={{fontSize: 17, fontWeight: 700, letterSpacing: -0.3}}>
            Oh My Sage
          </span>
                    {isWide && (
                        <Text style={{color: 'var(--text-muted)', fontSize: 12}}>
                            {t.description}
                        </Text>
                    )}
                </Space>
                <Space size={6}>
                    <div style={{
                        width: 7,
                        height: 7,
                        borderRadius: '50%',
                        background: '#10b981',
                        boxShadow: '0 0 8px rgba(16,185,129,0.5)',
                    }}/>
                    <Text style={{color: 'var(--text-secondary)', fontSize: 12}}>
                        {isWide ? t.onlineCount(stats.online, stats.total) : `${stats.online}/${stats.total}`}
                    </Text>
                    {!isWide && (
                        <Button
                            type="text"
                            aria-label={t.chatList}
                            icon={<MessageOutlined/>}
                            onClick={() => setSessionsOpen(true)}
                            style={{color: 'var(--text-secondary)'}}
                        />
                    )}
                </Space>
            </Header>

            <Layout className="app-body">
                {/* 左侧边栏：宽屏可收起，窄屏改用抽屉 */}
                {isWide && (
                    <Sider
                        className="app-sider"
                        width={300}
                        collapsedWidth={64}
                        collapsible
                        collapsed={collapsed}
                        onCollapse={setCollapsed}
                        trigger={null}
                        style={{
                            borderRight: '1px solid var(--border-subtle)',
                        }}
                    >
                        {!collapsed ? sidebarTabs : (
                            <div style={{padding: '16px 0', display: 'flex', flexDirection: 'column', alignItems: 'center', gap: 8}}>
                                <Tooltip title={t.deviceTab} placement="right">
                                    <Button type="text" aria-label={t.deviceTab} icon={<HomeOutlined/>} onClick={() => openSidebarTab('devices')} style={{color: 'var(--text-secondary)'}}/>
                                </Tooltip>
                                <Tooltip title={t.ruleTab} placement="right">
                                    <Button type="text" aria-label={t.ruleTab} icon={<ApartmentOutlined/>} onClick={() => openSidebarTab('graphs')} style={{color: 'var(--text-secondary)'}}/>
                                </Tooltip>
                                <ApiOutlined style={{fontSize: 18, color: 'var(--text-muted)', marginTop: 8}}/>
                            </div>
                        )}
                    </Sider>
                )}

                {/* 主内容区 */}
                <Content className="app-content" style={{padding: isWide ? 16 : 8, background: 'var(--bg-deep)'}}>
                    <div className="app-main-grid" style={{display: 'flex', gap: 12}}>
                        {/* 聊天区 */}
                        <div
                            className="glass-panel app-chat-panel"
                            style={{
                                flex: 1,
                                minWidth: 0,
                                borderRadius: 'var(--radius-lg)',
                                overflow: 'hidden',
                                display: 'flex',
                                flexDirection: 'column',
                            }}
                        >
                            <Chat
                                key={chatKey}
                                sessionId={activeSessionId}
                                initialMessages={currentMessages}
                                onSessionCreated={handleSessionCreated}
                                onResetSession={handleResetSession}
                                onApiFailure={handleApiFailure}
                                onTurnFinished={handleTurnFinished}
                            />
                        </div>

                        {/* Session 面板：宽屏常驻，窄屏改用抽屉 */}
                        {isWide && (
                            <div
                                className="glass-panel app-session-panel"
                                style={{
                                    width: 300,
                                    flexShrink: 0,
                                    borderRadius: 'var(--radius-lg)',
                                    overflow: 'hidden',
                                }}
                            >
                                {sessionPanel}
                            </div>
                        )}
                    </div>
                </Content>
            </Layout>

            {!isWide && (
                <>
                    <Drawer
                        placement="left"
                        open={sidebarOpen}
                        onClose={() => setSidebarOpen(false)}
                        width="min(320px, 85vw)"
                        title={t.panels}
                        styles={{body: {padding: 0, display: 'flex', flexDirection: 'column', minHeight: 0}}}
                    >
                        {sidebarTabs}
                    </Drawer>
                    <Drawer
                        placement="right"
                        open={sessionsOpen}
                        onClose={() => setSessionsOpen(false)}
                        width="min(320px, 85vw)"
                        title={t.chats}
                        styles={{body: {padding: 0, display: 'flex', flexDirection: 'column', minHeight: 0}}}
                    >
                        {sessionPanel}
                    </Drawer>
                </>
            )}
        </Layout>
    );
}
