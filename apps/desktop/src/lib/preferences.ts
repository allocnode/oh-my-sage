export const preference = 'sage.desktop.preferences.v1'
export type Page = 'chat' | 'rules' | 'preview' | 'devices' | 'service'
export type Preferences = {
  language: string
  theme: string
  remember: boolean
  quietMotion: boolean
  autoUpdate: boolean
  startPage: Page
}

export function preferences(): Preferences {
  let data: Partial<Preferences> = {}
  try {
    data = JSON.parse(localStorage.getItem(preference) ?? '{}') ?? {}
  } catch {
    /* Start with defaults for unreadable settings. */
  }
  return {
    language: ['zh', 'en'].includes(data.language ?? '') ? String(data.language) : 'auto',
    theme: ['dark', 'light'].includes(data.theme ?? '') ? String(data.theme) : 'auto',
    remember: data.remember === true,
    quietMotion: data.quietMotion === true,
    autoUpdate: data.autoUpdate === true,
    startPage:
      data.startPage && ['rules', 'devices', 'service', 'preview'].includes(data.startPage)
        ? data.startPage
        : 'chat',
  }
}

export function localeFor(language: string): 'zh' | 'en' {
  return language === 'auto'
    ? navigator.language.toLowerCase().startsWith('zh')
      ? 'zh'
      : 'en'
    : language === 'zh'
      ? 'zh'
      : 'en'
}
