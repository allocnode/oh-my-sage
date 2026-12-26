'use client';

import React, {useState, useCallback, useRef} from 'react';
import {App, Input, Button, Typography} from 'antd';
import {KeyOutlined, LockOutlined, ThunderboltFilled} from '@ant-design/icons';
import XiaomiLogin from './XiaomiLogin';
import {useUi} from '@/i18n/ui';

const {Text} = Typography;

interface LoginPageProps {
    /** 服务端设置了 WEB_AUTH_TOKEN 且当前浏览器还没有通过：先输入访问令牌 */
    needToken?: boolean;
    /** 需要父组件重新检查状态：令牌验证通过后（网关已连接时直接进入），或令牌失效时 */
    onRecheck?: () => void;
    onLoginSuccess: () => void;
}

export default function LoginPage({needToken = false, onRecheck, onLoginSuccess}: LoginPageProps) {
    const t = useUi();
    const {message} = App.useApp();
    const [passcode, setPasscode] = useState('');
    const [token, setToken] = useState('');
    const [loading, setLoading] = useState(false);
    const isLoggingRef = useRef(false);

    const submitToken = useCallback(async () => {
        if (!token.trim() || loading) return;
        setLoading(true);
        try {
            const response = await fetch('/api/web-auth', {
                method: 'POST',
                headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({token: token.trim()}),
            });
            const result = await response.json().catch(() => ({}));
            if (response.ok && result.success) {
                setToken('');
                onRecheck?.();
            } else {
                message.error(result.error || t.tokenInvalid);
            }
        } catch {
            message.error(t.tokenCheckFailed);
        } finally {
            setLoading(false);
        }
    }, [token, loading, message, onRecheck, t]);

    const doLogin = useCallback(async (code: string) => {
        if (code.length !== 6 || isLoggingRef.current) return;
        isLoggingRef.current = true;
        setLoading(true);
        try {
            const response = await fetch('/api/auth', {
                method: 'POST',
                headers: {'Content-Type': 'application/json'},
                body: JSON.stringify({passcode: code}),
            });
            const result = await response.json();
            if (result.success) {
                message.success(t.connected);
                onLoginSuccess();
            } else {
                if (response.status === 401 && result.authRequired) onRecheck?.();
                message.error(result.message || result.error || t.connectionFailed);
                isLoggingRef.current = false;
            }
        } catch {
            message.error(t.checkNetwork);
            isLoggingRef.current = false;
        } finally {
            setPasscode('');
            setLoading(false);
        }
    }, [onLoginSuccess, onRecheck, message, t]);

    const handlePasscodeChange = (e: React.ChangeEvent<HTMLInputElement>) => {
        const value = e.target.value.replace(/\D/g, '');
        setPasscode(value);
        if (value.length === 6) {
            void doLogin(value);
        }
    };

    return (
        <div style={{
            minHeight: '100dvh', padding: '20px 0', display: 'flex', justifyContent: 'center', alignItems: 'center',
            background: 'var(--bg-deep)',
            position: 'relative', overflow: 'hidden',
        }}>
            {/* 动态背景光效 */}
            <div style={{
                position: 'absolute', width: 600, height: 600,
                borderRadius: '50%', filter: 'blur(120px)', opacity: 0.15,
                background: 'var(--gradient-primary)',
                top: '50%', left: '50%', transform: 'translate(-50%, -50%)',
                animation: 'gradientShift 8s ease infinite',
                backgroundSize: '200% 200%',
            }}/>
            <div style={{
                position: 'absolute', width: 400, height: 400,
                borderRadius: '50%', filter: 'blur(100px)', opacity: 0.1,
                background: 'var(--gradient-accent)',
                top: '30%', left: '60%',
                animation: 'gradientShift 10s ease infinite reverse',
                backgroundSize: '200% 200%',
            }}/>

            {/* 登录卡片 */}
            <div
                className="glass-panel"
                style={{
                    width: 'min(404px, calc(100vw - 32px))', padding: 'clamp(24px, 7vw, 36px)',
                    borderRadius: 'var(--radius-xl)',
                    textAlign: 'center',
                    position: 'relative', zIndex: 1,
                    boxShadow: 'var(--shadow-lg)',
                    animation: 'fadeInUp 0.6s var(--ease-out)',
                }}
            >
                {/* Logo */}
                <div style={{
                    width: 64, height: 64, margin: '0 auto 24px',
                    borderRadius: 'var(--radius-lg)',
                    background: 'var(--gradient-primary)',
                    display: 'flex', alignItems: 'center', justifyContent: 'center',
                    boxShadow: '0 0 40px rgba(99,102,241,0.3)',
                }}>
                    <ThunderboltFilled style={{fontSize: 28, color: '#fff'}}/>
                </div>

                <h1 className="gradient-text" style={{
                    fontSize: 26, fontWeight: 800, margin: '0 0 6px',
                    letterSpacing: -0.5,
                }}>
                    Oh My Sage
                </h1>
                <Text style={{color: 'var(--text-secondary)', fontSize: 13, display: 'block', marginBottom: 24}}>
                    {t.product}
                </Text>

                {needToken ? (
                    <>
                        <div style={{marginBottom: 20}}>
                            <Input.Password
                                prefix={<KeyOutlined style={{color: 'var(--text-muted)'}}/>}
                                aria-label={t.tokenPlaceholder}
                                placeholder={t.tokenPlaceholder}
                                size="large"
                                value={token}
                                onChange={(e) => setToken(e.target.value)}
                                onPressEnter={submitToken}
                                disabled={loading}
                                autoFocus
                                style={{borderRadius: 'var(--radius-md)'}}
                            />
                            <Text style={{color: 'var(--text-secondary)', fontSize: 12, marginTop: 8, display: 'block'}}>
                                {t.remember}
                            </Text>
                        </div>
                        <Button
                            type="primary"
                            size="large"
                            block
                            onClick={submitToken}
                            loading={loading}
                            disabled={!token.trim()}
                            style={{borderRadius: 'var(--radius-md)', height: 44, fontSize: 15, fontWeight: 600}}
                        >
                            {t.verifyToken}
                        </Button>
                    </>
                ) : (
                    <XiaomiLogin disabled={loading} onRecheck={onRecheck}>
                        <div style={{marginBottom: 20}}>
                            <Input
                                prefix={<LockOutlined style={{color: 'var(--text-muted)'}}/>}
                                placeholder={t.codePlaceholder}
                                aria-label={t.hubCode}
                                autoComplete="off"
                                maxLength={6}
                                size="large"
                                value={passcode}
                                onChange={handlePasscodeChange}
                                disabled={loading}
                                inputMode="numeric"
                                style={{
                                    textAlign: 'center', letterSpacing: 2, fontSize: 16, fontWeight: 500,
                                    borderRadius: 'var(--radius-md)',
                                }}
                            />
                            <Text style={{color: 'var(--text-secondary)', fontSize: 12, marginTop: 8, display: 'block'}}>
                                {t.howToConnect}
                            </Text>
                        </div>

                        <Button
                            type="primary"
                            size="large"
                            block
                            onClick={() => doLogin(passcode)}
                            loading={loading}
                            disabled={passcode.length !== 6}
                            style={{
                                borderRadius: 'var(--radius-md)',
                                height: 44, fontSize: 15, fontWeight: 600,
                            }}
                        >
                            {loading ? t.connecting : t.connect}
                        </Button>
                    </XiaomiLogin>
                )}
            </div>
        </div>
    );
}
