import React from 'react';
import type {Metadata, Viewport} from 'next';
import Providers from './providers';
import './globals.css';

export const metadata: Metadata = {
    title: 'Oh My Sage',
    description: '米家自动化极客版 AI Agent',
};

export const viewport: Viewport = {
    width: 'device-width',
    initialScale: 1,
    themeColor: '#0a0a14',
};

export default function RootLayout({
                                       children,
                                   }: {
    children: React.ReactNode;
}) {
    return (
        <html lang="zh-CN">
        <body>
        <Providers>{children}</Providers>
        </body>
        </html>
    );
}
