import { THEME_MESSAGES, type DocsLangCode, type ThemeMessages } from '../locales'

export type { DocsLangCode, DocsLocaleKey, ThemeMessages } from '../locales'

export function resolveLangCode(localeIndex: string, lang = ''): DocsLangCode {
  if (localeIndex && localeIndex !== 'root' && localeIndex in THEME_MESSAGES) {
    return localeIndex as DocsLangCode
  }
  const normalized = lang.trim()
  if (!normalized || normalized.startsWith('en')) return 'en'
  if (
    normalized === 'zh-TW' ||
    normalized === 'zh-HK' ||
    normalized === 'zh-MO' ||
    normalized.includes('Hant')
  ) {
    return 'zh-TW'
  }
  if (normalized.startsWith('zh')) return 'zh'
  const short = normalized.split(/[-_]/)[0]
  if (short in THEME_MESSAGES) {
    return short as DocsLangCode
  }
  return 'en'
}

export function getLocalePrefix(localeIndex: string, lang = ''): string {
  const code = resolveLangCode(localeIndex, lang)
  return code === 'en' ? '' : `/${code}`
}

export function getThemeMessages(localeIndex: string, lang = ''): ThemeMessages {
  const code = resolveLangCode(localeIndex, lang)
  return THEME_MESSAGES[code]
}
