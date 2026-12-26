import {language, resolveLocale, type Locale} from './locale.js';

let fallback: Locale | undefined;

export function systemLocale(): Locale {
    const override = language(process.env.OH_MY_SAGE_LANG || '');
    if (override) return override;
    const value = process.env.LC_ALL || process.env.LC_MESSAGES || process.env.LANGUAGE?.split(':')[0] || process.env.LANG;
    if (value) return resolveLocale(value);
    if (!['win32', 'darwin'].includes(process.platform)) return 'zh';
    try {
        return fallback ??= resolveLocale(Intl.DateTimeFormat().resolvedOptions().locale);
    } catch {
        return 'zh';
    }
}
