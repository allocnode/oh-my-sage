'use client';

import React from 'react';
import {ConfigProvider, App, theme as antdTheme} from 'antd';
import zhCN from 'antd/locale/zh_CN';
import enUS from 'antd/locale/en_US';
import type {Locale} from '@/i18n/locale';
import {UiLocale} from '@/i18n/ui';
import {AntdRegistry} from '@ant-design/nextjs-registry';

/**
 * 客户端 Provider：Ant Design 样式注册（服务端渲染时把首屏样式写进 HTML，避免无样式闪烁）、主题、App 上下文
 */
export default function Providers({children, locale}: {children: React.ReactNode; locale: Locale}) {
    return (
        <AntdRegistry hashPriority="high">
            <ConfigProvider
                locale={locale === 'en' ? enUS : zhCN}
                theme={{
                    algorithm: antdTheme.darkAlgorithm,
                    token: {
                        colorPrimary: '#6366f1',
                        colorInfo: '#6366f1',
                        colorSuccess: '#10b981',
                        colorWarning: '#f59e0b',
                        colorError: '#ef4444',
                        borderRadius: 8,
                        colorBgContainer: 'rgba(255,255,255,0.04)',
                        colorBgElevated: 'rgba(20,20,40,0.95)',
                        colorBgLayout: '#0a0a14',
                        colorText: '#e2e8f0',
                        colorTextSecondary: '#94a3b8',
                        colorBorder: 'rgba(255,255,255,0.08)',
                        colorBorderSecondary: 'rgba(255,255,255,0.04)',
                    },
                    components: {
                        Button: {
                            controlHeight: 38,
                            primaryShadow: '0 0 16px rgba(99,102,241,0.25)',
                        },
                        Input: {
                            controlHeight: 40,
                            activeBorderColor: '#6366f1',
                            hoverBorderColor: '#818cf8',
                        },
                        Card: {
                            colorBgContainer: 'rgba(255,255,255,0.04)',
                        },
                        Layout: {
                            bodyBg: '#0a0a14',
                            headerBg: 'rgba(15,15,30,0.85)',
                            siderBg: '#0f0f1e',
                        },
                        Collapse: {
                            contentBg: 'rgba(0,0,0,0.2)',
                        },
                        Tag: {
                            defaultBg: 'rgba(99,102,241,0.12)',
                            defaultColor: '#a5b4fc',
                        },
                    },
                }}
            >
                <UiLocale.Provider value={locale}>
                    <App>{children}</App>
                </UiLocale.Provider>
            </ConfigProvider>
        </AntdRegistry>
    );
}
