import { defineConfig, type DefaultTheme, type LocaleSpecificConfig } from 'vitepress'
import { LOCALE_METAS, type LocaleMeta } from './locales'
import { buildDetectLangInlineScript } from './theme/localeDetect'

const base = process.env.VITEPRESS_BASE || '/'

function makeSidebar(m: LocaleMeta): DefaultTheme.SidebarItem[] {
  const p = m.prefix
  const s = m.sidebar
  return [
    {
      text: s.gettingStarted,
      collapsed: false,
      items: [
        { text: s.intro, link: `${p}/guide/introduction` },
        { text: s.installation, link: `${p}/guide/installation` },
        { text: s.quickstart, link: `${p}/guide/getting-started` },
        { text: s.autostart, link: `${p}/guide/autostart-and-remote` },
        { text: s.updates, link: `${p}/guide/updates` },
        { text: s.commands, link: `${p}/usage/slash-commands` },
      ],
    },
    {
      text: s.features,
      collapsed: false,
      items: [
        { text: s.tools, link: `${p}/advanced/tools` },
        { text: s.codegraph, link: `${p}/usage/codegraph` },
        { text: s.webui, link: `${p}/usage/webui` },
        { text: s.apiCompat, link: `${p}/usage/api-compat` },
      ],
    },
    {
      text: s.configuration,
      collapsed: false,
      items: [
        { text: s.quickConfig, link: `${p}/guide/configuration` },
        { text: s.models, link: `${p}/guide/login` },
        { text: s.instructions, link: `${p}/advanced/markdown-instructions` },
        { text: s.mcp, link: `${p}/advanced/mcp` },
        { text: s.skills, link: `${p}/advanced/skills` },
      ],
    },
  ]
}

const locales: Record<string, LocaleSpecificConfig<DefaultTheme.Config>> = {}
const searchLocales: Record<
  string,
  {
    translations: {
      button: { buttonText: string; buttonAriaLabel: string }
      modal: {
        noResultsText: string
        resetButtonTitle: string
        footer: { selectText: string; navigateText: string; closeText: string }
      }
    }
  }
> = {}

for (const m of LOCALE_METAS) {
  locales[m.key] = {
    label: m.label,
    lang: m.lang,
    ...(m.dir ? { dir: m.dir } : {}),
    ...(m.key === 'root' ? {} : { link: m.link }),
    title: m.title,
    titleTemplate: m.titleTemplate,
    description: m.description,
    head: [
      ['meta', { name: 'keywords', content: m.keywords }],
      ['meta', { property: 'og:title', content: m.ogTitle }],
      ['meta', { property: 'og:description', content: m.ogDescription }],
      ['meta', { property: 'og:type', content: 'website' }],
      ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
      ['meta', { name: 'twitter:title', content: m.ogTitle }],
      ['meta', { name: 'twitter:description', content: m.ogDescription }],
    ],
    themeConfig: {
      siteTitle: 'JeikCode',
      nav: [
        { text: m.navDocs, link: `${m.prefix}/guide/introduction` },
        { text: m.navChangelog, link: 'https://github.com/jeikl/JeikCode/releases' },
      ],
      sidebar: makeSidebar(m),
      outline: {
        level: [2, 3],
        label: m.outlineLabel,
      },
      editLink: {
        pattern: 'https://github.com/jeikl/JeikCode/edit/main/docs-site/:path',
        text: m.editText,
      },
      footer: {
        message: m.footerMessage,
        copyright: 'Copyright © 2026 JeikCode Contributors',
      },
      docFooter: {
        prev: m.prevText,
        next: m.nextText,
      },
      lastUpdated: {
        text: m.lastUpdatedText,
        formatOptions: {
          dateStyle: 'short',
          timeStyle: 'medium',
        },
      },
      returnToTopLabel: m.returnToTopLabel,
      sidebarMenuLabel: m.sidebarMenuLabel,
      darkModeSwitchLabel: m.darkModeSwitchLabel,
      langMenuLabel: m.langMenuLabel,
      skipToContentLabel: m.skipToContentLabel,
      notFound: m.notFound,
    },
  }

  searchLocales[m.key] = {
    translations: {
      button: {
        buttonText: m.search.buttonText,
        buttonAriaLabel: m.search.buttonText,
      },
      modal: {
        noResultsText: m.search.noResultsText,
        resetButtonTitle: m.search.resetButtonTitle,
        footer: {
          selectText: m.search.selectText,
          navigateText: m.search.navigateText,
          closeText: m.search.closeText,
        },
      },
    },
  }
}

export default defineConfig({
  title: 'JeikCode',
  base,
  appearance: 'force-dark',
  head: [
    ['link', { rel: 'icon', href: `${base}favicon.ico` }],
    ['meta', { name: 'theme-color', content: '#0284c7' }],
    ['meta', { name: 'robots', content: 'index, follow, max-image-preview:large' }],
    [
      'script',
      { id: 'theme-init' },
      `
      (function() {
        document.documentElement.classList.add('dark');
        document.documentElement.style.colorScheme = 'dark';
        try {
          localStorage.removeItem('vitepress-theme-appearance');
        } catch (e) {}
      })();
      `,
    ],
    [
      'script',
      { id: 'detect-lang' },
      buildDetectLangInlineScript(base),
    ],
  ],

  themeConfig: {
    logo: '/logo.svg',
    socialLinks: [
      { icon: 'github', link: 'https://github.com/jeikl/JeikCode' },
    ],
    search: {
      provider: 'local',
      options: {
        locales: searchLocales,
      },
    },
  },

  locales,
})
