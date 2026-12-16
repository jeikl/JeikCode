import DefaultTheme from 'vitepress/theme'
import { h } from 'vue'
import type { EnhanceAppContext } from 'vitepress'
import './custom.css'
import HeroLogo from './HeroLogo.vue'
import HeroVersionBar from './HeroVersionBar.vue'
import HeroTagline from './HeroTagline.vue'
import HeroActions from './HeroActions.vue'
import HomeSections from './HomeSections.vue'
import ProductFigure from './ProductFigure.vue'
import ProductFigureGrid from './ProductFigureGrid.vue'
import ProductLightbox from './ProductLightbox.vue'
import InstallMirrorPresets from './InstallMirrorPresets.vue'
import ChinaMirrorBanner from './ChinaMirrorBanner.vue'
import {
  LEGACY_LOCALE_STORAGE_KEY,
  MANUAL_LOCALE_STORAGE_KEY,
  detectPreferredDocsLocale,
  extractLocaleFromHref,
} from './localeDetect'

export default {
  extends: DefaultTheme,
  Layout() {
    return h(DefaultTheme.Layout, null, {
      'home-hero-info-before': () => h(HeroVersionBar),
      'home-hero-info-after': () => h(HeroTagline),
      'home-hero-image': () => h(HeroLogo),
      'home-hero-actions-after': () => h(HeroActions),
      'home-features-after': () => h(HomeSections),
      'layout-bottom': () => h(ProductLightbox),
    })
  },
  enhanceApp({ app, router }: EnhanceAppContext) {
    app.component('ProductFigure', ProductFigure)
    app.component('ProductFigureGrid', ProductFigureGrid)
    app.component('InstallMirrorPresets', InstallMirrorPresets)
    app.component('ChinaMirrorBanner', ChinaMirrorBanner)

    if (typeof window !== 'undefined') {
      const baseUrl = import.meta.env.BASE_URL || '/'
      let activeLocale = extractLocaleFromHref(window.location.href, baseUrl, window.location.origin)
      try {
        localStorage.removeItem(LEGACY_LOCALE_STORAGE_KEY)
      } catch {}

      router.onAfterRouteChanged = (to) => {
        const nextLocale = extractLocaleFromHref(to, baseUrl, window.location.origin)
        if (nextLocale === activeLocale) return
        activeLocale = nextLocale
        try {
          // 仅在用户主动切换语种时记录手动偏好；切回浏览器首选语种则恢复自动检测。
          if (nextLocale === detectPreferredDocsLocale()) {
            localStorage.removeItem(MANUAL_LOCALE_STORAGE_KEY)
          } else {
            localStorage.setItem(MANUAL_LOCALE_STORAGE_KEY, nextLocale)
          }
        } catch {}
      }
    }
  },
}
