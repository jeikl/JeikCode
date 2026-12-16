import assert from 'node:assert/strict'
import { test } from 'node:test'
import vm from 'node:vm'
import {
  MANUAL_LOCALE_STORAGE_KEY,
  buildDetectLangInlineScript,
  detectPreferredDocsLocale,
  extractLocaleFromHref,
} from './localeDetect.ts'
import { resolveDefaultInstallRegion } from './installMirrors.ts'

function runInlineDetectScript(options: {
  base?: string
  pathname: string
  search?: string
  hash?: string
  languages?: string[]
  language?: string
  userLanguage?: string
  manualSaved?: string | null
}) {
  const storage = new Map<string, string>()
  if (options.manualSaved !== undefined && options.manualSaved !== null) {
    storage.set(MANUAL_LOCALE_STORAGE_KEY, options.manualSaved)
  }

  let replacedTo: string | null = null
  const sandbox = {
    window: {
      location: {
        pathname: options.pathname,
        search: options.search ?? '',
        hash: options.hash ?? '',
        replace(url: string) {
          replacedTo = url
        },
      },
    },
    navigator: {
      languages: options.languages,
      language: options.language,
      userLanguage: options.userLanguage,
    },
    localStorage: {
      getItem(key: string) {
        return storage.has(key) ? storage.get(key)! : null
      },
    },
  }

  const code = buildDetectLangInlineScript(options.base ?? '/')
  vm.runInNewContext(code, sandbox)
  return replacedTo
}

test('detectPreferredDocsLocale respects browser preferred language order and distinguishes zh vs zh-TW', () => {
  assert.equal(detectPreferredDocsLocale(['zh-CN', 'en-US']), 'zh')
  assert.equal(detectPreferredDocsLocale(['zh-SG', 'en']), 'zh')
  assert.equal(detectPreferredDocsLocale(['zh-Hans-CN', 'en']), 'zh')
  assert.equal(detectPreferredDocsLocale(['zh']), 'zh')

  assert.equal(detectPreferredDocsLocale(['zh-TW', 'zh-CN']), 'zh-TW')
  assert.equal(detectPreferredDocsLocale(['zh-HK', 'en-US']), 'zh-TW')
  assert.equal(detectPreferredDocsLocale(['zh-MO', 'zh']), 'zh-TW')
  assert.equal(detectPreferredDocsLocale(['zh-Hant', 'zh-Hans']), 'zh-TW')

  assert.equal(detectPreferredDocsLocale(['en-US', 'zh-CN']), 'en')
  assert.equal(detectPreferredDocsLocale(['ja-JP', 'zh-CN']), 'ja')
  assert.equal(detectPreferredDocsLocale(['ko-KR']), 'ko')
  assert.equal(detectPreferredDocsLocale(['vi-VN']), 'vi')
  assert.equal(detectPreferredDocsLocale(['pt-BR', 'zh-CN']), 'zh')
  assert.equal(detectPreferredDocsLocale(['pt-BR']), 'en')
  assert.equal(detectPreferredDocsLocale([]), 'en')
})

test('resolveDefaultInstallRegion selects china only for Simplified Chinese and global for all other locales', () => {
  assert.equal(resolveDefaultInstallRegion('zh'), 'china')

  for (const locale of ['en', 'zh-TW', 'ja', 'ko', 'vi', 'ru', 'fr', 'es', 'de', 'ar']) {
    assert.equal(resolveDefaultInstallRegion(locale), 'global')
  }
})

test('extractLocaleFromHref parses locale prefix cleanly with or without base path', () => {
  assert.equal(extractLocaleFromHref('/', '/'), 'en')
  assert.equal(extractLocaleFromHref('/zh/', '/'), 'zh')
  assert.equal(extractLocaleFromHref('/zh-TW/guide/installation', '/'), 'zh-TW')
  assert.equal(extractLocaleFromHref('/JeikCode/zh/guide/intro?x=1#a', '/JeikCode/'), 'zh')
  assert.equal(extractLocaleFromHref('/JeikCode/', '/JeikCode/'), 'en')
})

test('inline detect-lang script redirects root based on browser preferred languages and manual override', () => {
  assert.equal(
    runInlineDetectScript({ pathname: '/', languages: ['zh-CN', 'en'] }),
    '/zh/',
  )
  assert.equal(
    runInlineDetectScript({ pathname: '/', languages: ['zh-TW', 'zh-CN'] }),
    '/zh-TW/',
  )
  assert.equal(
    runInlineDetectScript({ pathname: '/', languages: ['en-US', 'zh-CN'] }),
    null,
  )
  assert.equal(
    runInlineDetectScript({ pathname: '/JeikCode/', base: '/JeikCode/', languages: ['zh-CN'] }),
    '/JeikCode/zh/',
  )
  assert.equal(
    runInlineDetectScript({
      pathname: '/',
      languages: ['zh-CN'],
      manualSaved: 'zh-TW',
    }),
    '/zh-TW/',
  )
  assert.equal(
    runInlineDetectScript({
      pathname: '/',
      languages: ['zh-CN'],
      manualSaved: 'en',
    }),
    null,
  )
  assert.equal(
    runInlineDetectScript({ pathname: '/zh-TW/', languages: ['zh-CN'] }),
    null,
  )
})
