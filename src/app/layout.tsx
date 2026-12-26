import React from 'react';
import type {Metadata, Viewport} from 'next';
import {headers} from 'next/headers';
import {resolveLocale, type Locale} from '@/i18n/locale';
import {uiMessages} from '@/i18n/ui-messages';
import Providers from './providers';
import './globals.css';

function requestLocale(): Locale {
    return resolveLocale(headers().get('accept-language'));
}

export function generateMetadata(): Metadata {
    return {
        title: 'Oh My Sage',
        description: uiMessages[requestLocale()].description,
    };
}

export const viewport: Viewport = {
    width: 'device-width',
    initialScale: 1,
    themeColor: '#0a0a14',
};

export default function RootLayout({children}: {children: React.ReactNode}) {
    const locale = requestLocale();
    return (
        <html lang={uiMessages[locale].lang}>
        <body>
        <Providers locale={locale}>{children}</Providers>
        </body>
        </html>
    );
}
