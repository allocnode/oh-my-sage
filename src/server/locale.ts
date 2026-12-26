import {headers} from 'next/headers';
import {NextResponse} from 'next/server';
import {apiText, localizeResponse} from '@/i18n/api';
import {resolveLocale, type Locale} from '@/i18n/locale';

export function requestLocale(): Locale {
    // Standalone route tests have no Next request context.
    try { return resolveLocale(headers().get('accept-language')); }
    catch { return 'zh'; }
}

export function webText(text: string) {
    return apiText(text, requestLocale());
}

export function webJson(body: unknown, init?: ResponseInit) {
    const locale = requestLocale();
    const response = NextResponse.json(localizeResponse(body, locale), init);
    response.headers.set('Content-Language', locale);
    response.headers.append('Vary', 'Accept-Language');
    return response;
}
