'use client';

import React, {useCallback, useEffect, useRef, useState} from 'react';
import {Button, Divider, QRCode, Spin, Typography} from 'antd';
import {MobileOutlined, QrcodeOutlined, ReloadOutlined} from '@ant-design/icons';
import {useUi, type UiMessages} from '@/i18n/ui';

interface AccountState {
    enabled: boolean;
    status: 'disabled' | 'idle' | 'pending' | 'connecting' | 'connected' | 'expired' | 'failed' | 'paused' | 'retrying' | 'stopped';
    retryAfterSeconds?: number;
    qr?: string;
}

interface LoginOptions {
    children: React.ReactNode;
    onRecheck?: () => void;
    disabled: boolean;
}

export function xiaomiURL(value: unknown): string | undefined {
    // 只允许扫码展示页。拒绝 URL 解析时会被折叠的路径、空白、反斜线和编码主机名。
    if (typeof value !== 'string' || value.length > 2048 || !/^[!-~]+$/.test(value)
        || value.includes('\\') || value.includes('#')) return;
    try {
        const url = new URL(value);
        if (url.protocol === 'https:' && !url.port && !url.username && !url.password
            && url.pathname === '/longPolling/login' && url.href === value
            && /^(?:[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?\.)*account\.xiaomi\.com$/.test(url.hostname)) {
            return url.href;
        }
    } catch {
        // 无效地址不生成二维码，也不用于跳转。
    }
}

type Method = 'scan' | 'phone';

// 在用户点击时同步打开空白页，等待服务器生成登录链接。新标签不持有原页的引用。
function preparePhoneTab(t: UiMessages): Window | null {
    let tab: Window | null = null;
    try {
        tab = window.open('about:blank', '_blank');
        if (!tab) return null;
        tab.opener = null;
        const meta = tab.document.createElement('meta');
        meta.name = 'referrer';
        meta.content = 'no-referrer';
        tab.document.head.appendChild(meta);
        tab.document.title = t.openSignIn;
        tab.document.body.textContent = t.openingSignIn;
        return tab;
    } catch {
        tab?.close();
        return null;
    }
}

function openPhoneLogin(tab: Window | null, url: string): boolean {
    try {
        if (!tab || tab.closed || tab.location.href !== 'about:blank') return false;
        tab.location.replace(url);
        return true;
    } catch {
        return false;
    }
}

function closeBlankTab(tab: Window | null) {
    try {
        if (tab && !tab.closed && tab.location.href === 'about:blank') tab.close();
    } catch {
        // 用户可能已经自行导航到其他页面。
    }
}

const note = {display: 'block', color: 'var(--text-secondary)', fontSize: 13, lineHeight: 1.65, marginTop: 10};
const post = {method: 'POST', headers: {'Content-Type': 'application/json'}, body: '{}'};

async function cancelScan(): Promise<void> {
    const reply = await fetch('/api/account', {method: 'DELETE', keepalive: true});
    if (!reply.ok) throw new Error();
}

export default function XiaomiLogin({children, onRecheck, disabled}: LoginOptions) {
    const t = useUi();
    const [account, setAccount] = useState<AccountState>();
    const [method, setMethod] = useState<Method>('scan');
    const [tabBlocked, setTabBlocked] = useState(false);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState('');
    const [refreshLocked, setRefreshLocked] = useState(false);
    const scan = useRef(false);
    const generation = useRef(0);
    const recheck = useRef(onRecheck);
    recheck.current = onRecheck;

    const apply = useCallback((next: AccountState) => {
        scan.current = next.status === 'pending' && (scan.current || Boolean(next.qr));
        setAccount(next);
        setError(next.status === 'pending' && next.qr && !xiaomiURL(next.qr) ? t.invalidSignIn : '');
        if (next.status === 'connected') recheck.current?.();
    }, [t]);

    useEffect(() => {
        const n = generation.current;
        const controller = new AbortController();
        const options = {signal: controller.signal, cache: 'no-store'} as const;
        fetch('/api/account', options).then(async response => {
            const state = await response.json();
            if (n !== generation.current) return;
            if (response.status === 401) return recheck.current?.();
            if (state.enabled || response.ok) apply(state);
        }).catch(() => undefined);

        const leave = () => {
            generation.current++;
            if (scan.current) {
                scan.current = false;
                void cancelScan().catch(() => undefined);
            }
        };
        window.addEventListener('pagehide', leave);
        return () => {
            controller.abort();
            window.removeEventListener('pagehide', leave);
            leave();
        };
    }, [apply]);

    const check = useCallback(async (n: number, start?: Method) => {
        const tab = start === 'phone' ? preparePhoneTab(t) : null;
        let opened = false;
        try {
            if (start && scan.current) await cancelScan();
            if (n !== generation.current) return;
            if (start) {
                scan.current = true;
                // 旧二维码已取消。等待新码时不要再显示已失效的旧码。
                setAccount({enabled: true, status: 'idle'});
                setRefreshLocked(true);
            }
            const response = await fetch('/api/account', start ? post : {cache: 'no-store'});
            const state = await response.json();
            if (n !== generation.current) return;
            if (response.status === 401) return recheck.current?.();
            if (!response.ok || !state.enabled) throw new Error();
            if (start === 'phone' && state.status === 'pending') {
                const url = xiaomiURL(state.qr);
                if (url) opened = openPhoneLogin(tab, url);
                setTabBlocked(!opened);
            }
            apply(state);
        } catch {
            if (n === generation.current) setError(t.checkSignInFailed);
        } finally {
            if (!opened) closeBlankTab(tab);
            if (n === generation.current) setBusy(false);
        }
    }, [apply, t]);

    const pending = account?.status === 'pending';
    const connecting = account?.status === 'connecting';
    useEffect(() => {
        const waiting = account?.enabled && (['idle', 'failed', 'retrying', 'stopped'].includes(account.status));
        if (busy || (!waiting && (error || (!pending && !connecting)))) return;
        const n = generation.current;
        const timer = window.setTimeout(() => void check(n), waiting ? 10_000 : 2000);
        return () => window.clearTimeout(timer);
    }, [account, busy, check, connecting, error, pending]);

    // 与服务端再次创建扫码请求的最短间隔一致。
    useEffect(() => {
        if (!refreshLocked) return;
        const timer = window.setTimeout(() => setRefreshLocked(false), 5000);
        return () => window.clearTimeout(timer);
    }, [refreshLocked]);

    async function manual() {
        const n = ++generation.current;
        setBusy(true);
        try {
            if (scan.current) await cancelScan();
            if (n !== generation.current) return;
            scan.current = false;
            apply({enabled: true, status: 'idle'});
        } catch {
            if (n === generation.current) setError(t.cancelFailed);
        } finally {
            if (n === generation.current) setBusy(false);
        }
    }

    if (!account?.enabled) return <>{children}</>;
    const qr = pending ? xiaomiURL(account?.qr) : undefined;
    const active = pending || connecting || account?.status === 'connected';
    const paused = account?.status === 'paused';
    const expired = account?.status === 'expired';
    const failed = account?.status === 'failed';
    const start = (next: Method) => {
        setMethod(next);
        setTabBlocked(false);
        setError('');
        setBusy(true);
        void check(++generation.current, next);
    };

    return (
        <>
            <div aria-live="polite">
                {account?.status === 'retrying' && <Typography.Text style={note}>
                    {t.retryAutomatic.replace('{seconds}', String(account.retryAfterSeconds ?? 0))}
                </Typography.Text>}
                {account?.status === 'stopped' && <Typography.Text style={note}>{t.stoppedAutomatic}</Typography.Text>}
                {paused && <Typography.Text style={note}>{t.paused}</Typography.Text>}
                {!paused && (active ? (
                    <>
                        {qr && method === 'phone' ? (
                            <>
                                <MobileOutlined style={{fontSize: 32, color: 'var(--text-secondary)'}}/>
                                <Typography.Text style={note}>
                                    {tabBlocked ? t.popupBlocked : t.enterSms}
                                    <br/>{t.keepPage}
                                </Typography.Text>
                                <Button block type="primary" size="large" style={{marginTop: 14}} href={qr}
                                    target="_blank" rel="noopener noreferrer">{t.openXiaomi}</Button>
                            </>
                        ) : qr ? (
                            <>
                                <QRCode value={qr} size={196} color="#111827" bgColor="#fff"
                                    style={{margin: '0 auto', padding: 16, maxWidth: '100%'}}/>
                                <Typography.Text style={note}>{t.scanHint}</Typography.Text>
                            </>
                        ) : (
                            <>
                                {!error && <Spin/>}
                                <Typography.Text style={note}>{pending ? t.awaitConfirmation : t.connectingHub}</Typography.Text>
                            </>
                        )}
                        {pending && <Button type="link" disabled={busy || refreshLocked} icon={<ReloadOutlined/>}
                            onClick={() => start(method)}>{method === 'phone' ? t.requestAgain : t.refreshQr}</Button>}
                        {(pending || connecting) && error && <Button type="link" onClick={() => void check(generation.current)}>{t.retry}</Button>}
                        {account.status === 'connected' && <Button type="link" onClick={onRecheck}>{t.checkAgain}</Button>}
                        <Button type="link" disabled={busy} onClick={manual}>{t.manualLogin}</Button>
                    </>
                ) : (
                    <>
                        <Button size="large" block type="primary" loading={busy && method === 'scan'}
                            disabled={busy || disabled || refreshLocked}
                            icon={<QrcodeOutlined/>} onClick={() => start('scan')}>{t.scanLogin}</Button>
                        <Button size="large" block style={{marginTop: 12}} loading={busy && method === 'phone'}
                            disabled={busy || disabled || refreshLocked}
                            icon={<MobileOutlined/>} onClick={() => start('phone')}>{t.smsLogin}</Button>
                        <Typography.Text style={note}>{t.onlyOnXiaomi}</Typography.Text>
                        {expired && <Typography.Text style={note}>{t.signInExpired}</Typography.Text>}
                        {failed && <Typography.Text style={note}>{t.hubUnavailable}</Typography.Text>}
                    </>
                ))}
                {error && <Typography.Text role="alert" style={{...note, color: '#fda4af'}}>{error}</Typography.Text>}
            </div>
            {!active && <>
                <Divider plain style={{color: 'var(--text-secondary)', margin: '22px 0'}}>{t.orManual}</Divider>
                {children}
            </>}
        </>
    );
}
