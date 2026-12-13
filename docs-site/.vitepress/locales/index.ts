import en from './en'
import vi from './vi'
import zh from './zh'
import zhTW from './zh-TW'
import ja from './ja'
import ko from './ko'
import ru from './ru'
import fr from './fr'
import es from './es'
import de from './de'
import ar from './ar'
import type { DocsLangCode, DocsLocalePack, LocaleMeta, ThemeMessages } from './types'

export type { DocsLangCode, DocsLocaleKey, DocsLocalePack, LocaleMeta, ThemeMessages } from './types'

export const LOCALE_LIST: DocsLocalePack[] = [
  en,
  vi,
  zh,
  zhTW,
  ja,
  ko,
  ru,
  fr,
  es,
  de,
  ar,
]

export const LOCALE_METAS: LocaleMeta[] = LOCALE_LIST.map((pack) => pack.meta)

export const THEME_MESSAGES: Record<DocsLangCode, ThemeMessages> = {
  en: en.theme,
  vi: vi.theme,
  zh: zh.theme,
  'zh-TW': zhTW.theme,
  ja: ja.theme,
  ko: ko.theme,
  ru: ru.theme,
  fr: fr.theme,
  es: es.theme,
  de: de.theme,
  ar: ar.theme,
}
