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
      const LOCALE_PREFIXES = ['vi', 'zh-TW', 'zh', 'ja', 'ko', 'ru', 'fr', 'es', 'de', 'ar']
      router.onAfterRouteChanged = (to) => {
        try {
          const base = (import.meta.env.BASE_URL || '/').replace(/\/+$/, '')
          const path = base && to.startsWith(base) ? to.slice(base.length) : to
          const matched = LOCALE_PREFIXES.find(
            (loc) => path === `/${loc}` || path.startsWith(`/${loc}/`),
          )
          localStorage.setItem('jeikcode_docs_locale', matched || 'en')
        } catch (e) {}
      }
    }
  },
}
