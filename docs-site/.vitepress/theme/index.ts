import DefaultTheme from 'vitepress/theme'
import { h } from 'vue'
import type { EnhanceAppContext } from 'vitepress'
import './custom.css'
import HeroLogo from './HeroLogo.vue'
import HeroActions from './HeroActions.vue'
import HomeSections from './HomeSections.vue'
import ProductFigure from './ProductFigure.vue'
import ProductFigureGrid from './ProductFigureGrid.vue'
import ProductLightbox from './ProductLightbox.vue'

export default {
  extends: DefaultTheme,
  Layout() {
    return h(DefaultTheme.Layout, null, {
      'home-hero-image': () => h(HeroLogo),
      'home-hero-actions-after': () => h(HeroActions),
      'home-features-after': () => h(HomeSections),
      'layout-bottom': () => h(ProductLightbox),
    })
  },
  enhanceApp({ app, router }: EnhanceAppContext) {
    app.component('ProductFigure', ProductFigure)
    app.component('ProductFigureGrid', ProductFigureGrid)

    if (typeof window !== 'undefined') {
      router.onAfterRouteChanged = (to) => {
        try {
          if (to.startsWith('/zh/') || to === '/zh') {
            localStorage.setItem('jeikcode_docs_locale', 'zh')
          } else {
            localStorage.setItem('jeikcode_docs_locale', 'en')
          }
        } catch (e) {}
      }
    }
  },
}
