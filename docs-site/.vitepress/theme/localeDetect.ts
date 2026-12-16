export const DOCS_SUPPORTED_PREFIXES = [
  'vi',
  'zh-TW',
  'zh',
  'ja',
  'ko',
  'ru',
  'fr',
  'es',
  'de',
  'ar',
] as const

export type DetectedDocsLocale = 'en' | (typeof DOCS_SUPPORTED_PREFIXES)[number]

export const MANUAL_LOCALE_STORAGE_KEY = 'jeikcode_docs_manual_locale'
export const LEGACY_LOCALE_STORAGE_KEY = 'jeikcode_docs_locale'

/**
 * 按浏览器首选语言列表优先级解析文档站点语种。
 * 区分繁体中文（zh-TW / zh-HK / zh-MO / Hant）与简体中文（zh / zh-CN / zh-SG / Hans）。
 */
export function detectPreferredDocsLocale(
  languages?: readonly (string | null | undefined)[],
): DetectedDocsLocale {
  let candidates: readonly (string | null | undefined)[]
  if (languages !== undefined) {
    candidates = languages
  } else if (typeof navigator !== 'undefined') {
    const nav = navigator as Navigator & { userLanguage?: string }
    const list: (string | undefined)[] = []
    if (Array.isArray(nav.languages)) {
      list.push(...nav.languages)
    }
    if (nav.language) list.push(nav.language)
    if (nav.userLanguage) list.push(nav.userLanguage)
    candidates = list
  } else {
    candidates = []
  }

  for (const item of candidates) {
    const lang = String(item || '').trim().toLowerCase().replace(/_/g, '-')
    if (!lang) continue
    if (lang === 'en' || lang.startsWith('en-')) return 'en'
    if (
      lang === 'zh-tw' ||
      lang === 'zh-hk' ||
      lang === 'zh-mo' ||
      lang.includes('hant')
    ) {
      return 'zh-TW'
    }
    if (lang === 'zh' || lang.startsWith('zh-')) return 'zh'
    const short = lang.split('-')[0]
    if ((DOCS_SUPPORTED_PREFIXES as readonly string[]).includes(short)) {
      return short as DetectedDocsLocale
    }
  }

  return 'en'
}

/** 从路由地址提取当前文档语种前缀。 */
export function extractLocaleFromHref(
  href: string,
  base = '/',
  origin = 'http://localhost',
): DetectedDocsLocale {
  try {
    const basePath = base.replace(/\/+$/, '')
    const pathname = new URL(href, origin).pathname
    const path =
      basePath && (pathname === basePath || pathname.startsWith(`${basePath}/`))
        ? pathname.slice(basePath.length) || '/'
        : pathname
    const matched = DOCS_SUPPORTED_PREFIXES.find(
      (loc) =>
        path === `/${loc}` ||
        path.startsWith(`/${loc}/`) ||
        path === `/${loc}.html`,
    )
    return matched || 'en'
  } catch {
    return 'en'
  }
}

/** 生成注入 <head> 的首屏语言检测与跳转脚本（与 detectPreferredDocsLocale 规则一致）。 */
export function buildDetectLangInlineScript(base: string): string {
  return `
      (function() {
        try {
          var basePath = ${JSON.stringify(base)}.replace(/\\/+$/, '');
          var p = window.location.pathname;
          if (basePath && (p === basePath || p.indexOf(basePath + '/') === 0)) {
            p = p.slice(basePath.length) || '/';
          }
          if (p === '/' || p === '/index.html') {
            var supported = ${JSON.stringify(DOCS_SUPPORTED_PREFIXES)};
            var manual = null;
            try {
              manual = localStorage.getItem(${JSON.stringify(MANUAL_LOCALE_STORAGE_KEY)});
            } catch (e) {}
            var target = '';
            if (manual === 'en') return;
            if (manual && supported.indexOf(manual) !== -1) {
              target = manual;
            } else {
              var langs = [];
              if (navigator.languages && navigator.languages.length) {
                for (var i = 0; i < navigator.languages.length; i++) {
                  langs.push(navigator.languages[i]);
                }
              }
              if (navigator.language) langs.push(navigator.language);
              if (navigator.userLanguage) langs.push(navigator.userLanguage);
              for (var j = 0; j < langs.length; j++) {
                var lang = String(langs[j] || '').replace(/^\\s+|\\s+$/g, '').toLowerCase().replace(/_/g, '-');
                if (!lang) continue;
                if (lang === 'en' || lang.indexOf('en-') === 0) {
                  target = '';
                  break;
                }
                if (lang === 'zh-tw' || lang === 'zh-hk' || lang === 'zh-mo' || lang.indexOf('hant') !== -1) {
                  target = 'zh-TW';
                  break;
                }
                if (lang === 'zh' || lang.indexOf('zh-') === 0) {
                  target = 'zh';
                  break;
                }
                var shortLang = lang.split('-')[0];
                if (supported.indexOf(shortLang) !== -1) {
                  target = shortLang;
                  break;
                }
              }
            }
            if (target) {
              window.location.replace(basePath + '/' + target + '/' + (window.location.search || '') + (window.location.hash || ''));
            }
          }
        } catch (e) {}
      })();
      `
}
