export type DocsLocaleKey =
  | 'root'
  | 'vi'
  | 'zh'
  | 'zh-TW'
  | 'ja'
  | 'ko'
  | 'ru'
  | 'fr'
  | 'es'
  | 'de'
  | 'ar'

export type DocsLangCode =
  | 'en'
  | 'vi'
  | 'zh'
  | 'zh-TW'
  | 'ja'
  | 'ko'
  | 'ru'
  | 'fr'
  | 'es'
  | 'de'
  | 'ar'

export interface LocaleMeta {
  key: DocsLocaleKey
  label: string
  lang: string
  dir?: 'rtl'
  link: string
  prefix: string
  title: string
  titleTemplate: string
  description: string
  keywords: string
  ogTitle: string
  ogDescription: string
  navDocs: string
  navChangelog: string
  sidebar: {
    gettingStarted: string
    intro: string
    installation: string
    quickstart: string
    autostart: string
    updates: string
    commands: string
    features: string
    tools: string
    codegraph: string
    webui: string
    apiCompat: string
    configuration: string
    quickConfig: string
    models: string
    instructions: string
    mcp: string
    skills: string
  }
  outlineLabel: string
  editText: string
  footerMessage: string
  prevText: string
  nextText: string
  lastUpdatedText: string
  returnToTopLabel: string
  sidebarMenuLabel: string
  darkModeSwitchLabel: string
  langMenuLabel: string
  skipToContentLabel: string
  notFound: {
    title: string
    quote: string
    linkLabel: string
    linkText: string
  }
  search: {
    buttonText: string
    noResultsText: string
    resetButtonTitle: string
    selectText: string
    navigateText: string
    closeText: string
  }
}

export interface ThemeMessages {
  brandAriaLabel: string
  stable: string
  beta: string
  quickInstall: string
  autoInstallHint: string
  aiInstallTitle: string
  aiInstallPrompt: string
  copy: string
  copied: string
  desktopApp: string
  allInstallOptions: string
  readDocs: string
  enlarge: string
  lightboxLabel: string
  closePreview: string
  prevImage: string
  nextImage: string
  desktopShotTitle: string
  desktopShotDesc: string
  tuiShotTitle: string
  tuiShotDesc: string
  desktopTuiScreenshotsAria: string
  promptsShotTitle: string
  promptsShotDesc: string
  mcpShotDesc: string
  skillsShotDesc: string
  controlScreenshotsAria: string
  highlightIndexAria: string
  navCrossPlatform: string
  navMinimal: string
  navCache: string
  navSpeed: string
  navControl: string
  navInteraction: string
  hCrossPlatform: string
  pCrossPlatform: string
  hMinimal: string
  pMinimal: string
  minimalCodeLabel: string
  minimalCodeItems: [string, string, string, string]
  minimalModelLabel: string
  minimalModelItems: [string, string, string]
  hCache: string
  pCache: string
  cacheShotAlt: string
  cacheShotTitle: string
  cacheShotDesc: string
  cacheShotLabel: string
  hSpeed: string
  pSpeed: string
  speedQuery: string
  speedFlowLeft: string
  speedFlowRight: string
  hControl: string
  pControl: string
  hInteraction: string
  pInteraction: string
  keyQuickAnswers: string
  keyBackSubmit: string
  keyCommandHistory: string
  keyPreviewEditing: string
  sourceLabel: string
  regionGlobal: string
  regionChina: string
  mirrorPreferred: string
  mirrorCustomBadge: string
  mirrorCustomPlaceholder: string
  mirrorConfirmAria: string
  mirrorRemoveAria: string
  mirrorTesting: string
  mirrorTimeout: string
  mirrorRetest: string
  mirrorDropdownTitle: string
  mirrorActiveDirect: string
  mirrorCustomErrorInvalid: string
  mirrorCustomErrorDuplicate: string
  chinaJumpBanner: string
}

export interface DocsLocalePack {
  meta: LocaleMeta
  theme: ThemeMessages
}
