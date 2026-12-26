/** UI and protocol text only. Never translate device names, IDs or rule bodies. */
export type Locale = 'zh' | 'en';

export function language(tag: string): Locale | undefined {
    const code = tag.trim().split(/[-_.@]/)[0].toLowerCase();
    return code === 'zh' || code === 'en' ? code : undefined;
}

/** Prefer an explicitly supported language, even when it comes after another locale. */
export function resolveLocale(value?: string | null): Locale {
    let best: Locale | undefined;
    let score = -1;
    let other = false;
    for (const range of (value || '').split(',')) {
        const [tag, ...params] = range.trim().split(';');
        const quality = params.find(p => /^\s*q\s*=/i.test(p));
        const q = quality === undefined ? 1 : Number(quality.split('=')[1]);
        if (!(q > 0 && q <= 1)) continue;
        const lang = language(tag);
        if (lang && q > score) {
            best = lang;
            score = q;
        } else if (!lang && /^[a-z]{2,3}(?:[-_.@]|$)/i.test(tag) && !/^posix/i.test(tag)) {
            other = true;
        }
    }
    return best ?? (other ? 'en' : 'zh');
}
