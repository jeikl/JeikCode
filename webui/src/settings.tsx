// Settings store: theme (light/dark/system) + language (en/vi/zh), persisted to
// localStorage and exposed via a Preact context. `t()` does message lookup +
// {placeholder} interpolation against the i18n catalog.

import { createContext, ComponentChildren } from 'preact';
import { useContext, useEffect, useRef, useState } from 'preact/hooks';
import { messages, ensureLocaleLoaded, Lang, MsgKey } from './i18n';
import {
  getBootstrap,
  getConfig,
  getContextCompactionSettings,
  getDesktopSettings,
  postAutoGitSync,
  postDesktopSettings,
  postLanguage,
  type ContextCompactionSettings,
  type DesktopSettings,
  type ImageCompressionMode,
  type ProcessDisplayMode,
} from './api';
import {
  Theme,
  EffectiveTheme,
  resolveEffectiveTheme,
  syncDocumentThemeColor,
  themeColorForEffectiveTheme,
} from './lib/theme';

export type { Theme, EffectiveTheme, ProcessDisplayMode };
export { resolveEffectiveTheme, themeColorForEffectiveTheme };

/** Default action when clicking a changed file link in a model answer. */
export type ChatModifiedFileAction = 'preview' | 'diff';

/** Which settings dialog to open from the sidebar settings menu. */
export type SettingsSection = 'theme' | 'language' | 'model' | 'context' | 'system' | 'agent_mode';

export type TParams = Record<string, string | number>;

interface SettingsCtx {
  theme: Theme;
  effectiveTheme: EffectiveTheme;
  setTheme: (t: Theme) => void;
  lang: Lang;
  setLang: (l: Lang) => Promise<void>;
  t: (key: MsgKey, params?: TParams) => string;
  githubLogo: boolean;
  updateDead: boolean;
  /** Agent 执行 git 变更命令后是否自动同步/刷新（来自 /config，默认开启）。 */
  autoGitSync: boolean;
  setAutoGitSync: (v: boolean) => Promise<void>;
  /** ESC 是否执行“撤销上一条消息 / 取消待发卡片 / 退出编辑”（默认开启）。 */
  escUndoEnabled: boolean;
  setEscUndoEnabled: (v: boolean) => void;
  /** 模型回答中的已修改文件默认动作：预览或直接查看差异（默认预览）。 */
  chatModifiedFileAction: ChatModifiedFileAction;
  setChatModifiedFileAction: (v: ChatModifiedFileAction) => void;
  /** 是否在窄屏与手机端把顶栏快捷按钮收纳进更多菜单（默认关闭：外显纯图标）。 */
  headerFoldEnabled: boolean;
  setHeaderFoldEnabled: (v: boolean) => void;
  /** 工作过程展示模式：'key_details'（关键细节）或 'full'（完整过程）。 */
  processDisplayMode: ProcessDisplayMode;
  setProcessDisplayMode: (mode: ProcessDisplayMode) => Promise<void>;
  /** 单次请求最大图片张数（粘贴/编辑/交互提问同步读取）。 */
  maxSingleRequestImages: number;
  /** 图片压缩模式（'auto' | 'none'）。 */
  imageCompressionMode: ImageCompressionMode;
}

const DEFAULT_MAX_SINGLE_REQUEST_IMAGES = 10;

function normalizeSingleImagesPref(raw: unknown): number {
  if (typeof raw !== 'number' || !Number.isFinite(raw)) return DEFAULT_MAX_SINGLE_REQUEST_IMAGES;
  const n = Math.round(raw);
  return n <= 0 ? DEFAULT_MAX_SINGLE_REQUEST_IMAGES : Math.min(100, Math.max(1, n));
}

function normalizeCompressionPref(raw: unknown): ImageCompressionMode {
  return raw === 'none' ? 'none' : 'auto';
}

const Ctx = createContext<SettingsCtx | null>(null);

const THEME_KEY = 'jeikcode.theme';
const LANG_KEY = 'jeikcode.lang';
const ESC_UNDO_KEY = 'jeikcode.escUndo';
const CHAT_MODIFIED_FILE_ACTION_KEY = 'jeikcode.chatModifiedFileAction';
const HEADER_FOLD_KEY = 'jeikcode.headerFold';
const PROCESS_DISPLAY_MODE_KEY = 'jeikcode.processDisplayMode';

function readTheme(): Theme {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'light' || v === 'dark' || v === 'system') return v;
  } catch {
    /* ignore */
  }
  // No explicit choice yet: follow the OS until the user picks light/dark.
  return 'system';
}

export function detectBrowserPreferredLang(): Lang | null {
  if (typeof navigator === 'undefined') return null;
  // Google-style preferred language array matching across navigator.languages
  if (Array.isArray(navigator.languages) && navigator.languages.length > 0) {
    for (const candidate of navigator.languages) {
      const match = normalizeServerLang(candidate);
      if (match) return match;
    }
  }
  // Single language fallback
  if (navigator.language) {
    const match = normalizeServerLang(navigator.language);
    if (match) return match;
  }
  return null;
}

function readEscUndo(): boolean {
  try {
    const v = localStorage.getItem(ESC_UNDO_KEY);
    if (v === '0' || v === 'false') return false;
  } catch {
    /* ignore */
  }
  // Default on: ESC keeps its historical undo/restore behavior until opted out.
  return true;
}

function readChatModifiedFileAction(): ChatModifiedFileAction {
  try {
    const v = localStorage.getItem(CHAT_MODIFIED_FILE_ACTION_KEY);
    if (v === 'diff' || v === 'preview') return v;
  } catch {
    /* ignore */
  }
  // Safe default: unchanged file-opening behavior; diff is opt-in.
  return 'preview';
}

function readHeaderFold(): boolean {
  try {
    const v = localStorage.getItem(HEADER_FOLD_KEY);
    if (v === '1' || v === 'true') return true;
  } catch {
    /* ignore */
  }
  // 模型选择器移至输入框后，默认外显顶栏纯图标以节省空间；需要时可切回折叠模式。
  return false;
}

export function normalizeProcessDisplayMode(value: unknown): ProcessDisplayMode | null {
  if (typeof value !== 'string') return null;
  const norm = value.trim().toLowerCase();
  if (norm === 'full') return 'full';
  if (norm === 'key_details' || norm === 'standard') return 'key_details';
  return null;
}

function readProcessDisplayMode(): ProcessDisplayMode {
  try {
    const v = localStorage.getItem(PROCESS_DISPLAY_MODE_KEY);
    const normalized = normalizeProcessDisplayMode(v);
    if (normalized) return normalized;
  } catch {
    /* ignore */
  }
  return 'key_details';
}

function readLang(): Lang {
  try {
    const v = localStorage.getItem(LANG_KEY);
    const normalized = normalizeServerLang(v ?? undefined);
    if (normalized) return normalized;
  } catch {
    /* ignore */
  }
  // Auto-detect browser/system language preferences when unconfigured
  const detected = detectBrowserPreferredLang();
  if (detected) return detected;
  // English baseline fallback
  return 'en';
}

export function normalizeServerLang(value: string | undefined): Lang | null {
  if (!value) return null;
  const norm = value.trim().toLowerCase().replace('_', '-');
  if (norm === 'en' || norm.startsWith('en-')) return 'en';
  if (norm === 'vi' || norm.startsWith('vi-')) return 'vi';
  if (
    norm === 'zh-tw' ||
    norm.startsWith('zh-tw') ||
    norm === 'zh-hk' ||
    norm.startsWith('zh-hk') ||
    norm === 'zh-hant' ||
    norm.startsWith('zh-hant')
  ) {
    return 'zh-TW';
  }
  if (norm === 'zh' || norm.startsWith('zh-')) return 'zh';
  if (norm === 'ja' || norm.startsWith('ja-')) return 'ja';
  if (norm === 'ko' || norm.startsWith('ko-')) return 'ko';
  if (norm === 'ru' || norm.startsWith('ru-')) return 'ru';
  if (norm === 'fr' || norm.startsWith('fr-')) return 'fr';
  if (norm === 'es' || norm.startsWith('es-')) return 'es';
  if (norm === 'de' || norm.startsWith('de-')) return 'de';
  if (norm === 'ar' || norm.startsWith('ar-')) return 'ar';
  return null;
}

export function SettingsProvider({ children }: { children: ComponentChildren }) {
  const [theme, setThemeState] = useState<Theme>(readTheme);
  const [effectiveTheme, setEffectiveTheme] = useState<EffectiveTheme>(() => resolveEffectiveTheme(readTheme()));
  const [lang, setLangState] = useState<Lang>(readLang);
  const [githubLogo, setGithubLogo] = useState<boolean>(true);
  const [updateDead, setUpdateDead] = useState<boolean>(false);
  const [autoGitSync, setAutoGitSyncState] = useState<boolean>(true);
  const [escUndoEnabled, setEscUndoEnabledState] = useState<boolean>(readEscUndo);
  const [chatModifiedFileAction, setChatModifiedFileActionState] = useState<ChatModifiedFileAction>(readChatModifiedFileAction);
  const [headerFoldEnabled, setHeaderFoldEnabledState] = useState<boolean>(readHeaderFold);
  const [processDisplayMode, setProcessDisplayModeState] = useState<ProcessDisplayMode>(readProcessDisplayMode);
  const [maxSingleRequestImages, setMaxSingleRequestImages] = useState<number>(DEFAULT_MAX_SINGLE_REQUEST_IMAGES);
  const [imageCompressionMode, setImageCompressionMode] = useState<ImageCompressionMode>('auto');
  const [, setLocaleRevision] = useState<number>(0);

  // 若选用按需拆分的非默认语种，后台拉取对应分包并在到达后平滑刷新文案
  useEffect(() => {
    let active = true;
    if (typeof ensureLocaleLoaded === 'function') {
      ensureLocaleLoaded(lang)
        .then((loaded) => {
          if (active && loaded) setLocaleRevision((n) => n + 1);
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [lang]);

  const selectionVersion = useRef(0);
  const processDisplayVersion = useRef(0);
  const themeVersion = useRef(0);
  const escUndoVersion = useRef(0);
  const modifiedFileActionVersion = useRef(0);
  const headerFoldVersion = useRef(0);
  const pendingSave = useRef(Promise.resolve());

  // The config file is the global switch. A missing choice stays English.
  useEffect(() => {
    let cancelled = false;
    const version = selectionVersion.current;
    getConfig()
      .then((cfg) => {
        if (cancelled || version !== selectionVersion.current) return;
        const next = normalizeServerLang(cfg.language);
        if (next) setLangState(next);
        if (typeof cfg.github_logo === 'boolean') {
          setGithubLogo(cfg.github_logo);
        }
        if (typeof cfg.update_dead === 'boolean') {
          setUpdateDead(cfg.update_dead);
        }
        if (typeof cfg.auto_git_sync === 'boolean') {
          setAutoGitSyncState(cfg.auto_git_sync);
        }
      })
      .catch(() => {});

    const handleReload = () => {
      const reloadVersion = selectionVersion.current;
      getConfig().then((cfg) => {
        if (cancelled) return;
        // 语言（小地球）是全局设置：别的实例改了要立刻跟随；
        // 仅当本次拉取期间本端又触发了新的本地切换时，才保留本端选择，避免慢请求回写旧值。
        if (reloadVersion === selectionVersion.current) {
          const next = normalizeServerLang(cfg.language);
          if (next) setLangState(next);
        }
        if (typeof cfg.github_logo === 'boolean') {
          setGithubLogo(cfg.github_logo);
        }
        if (typeof cfg.update_dead === 'boolean') {
          setUpdateDead(cfg.update_dead);
        }
        if (typeof cfg.auto_git_sync === 'boolean') {
          setAutoGitSyncState(cfg.auto_git_sync);
        }
      }).catch(() => {});
    };
    if (typeof window !== 'undefined') {
      window.addEventListener('jeikcode:config-reloaded', handleReload);
    }
    return () => {
      cancelled = true;
      if (typeof window !== 'undefined') {
        window.removeEventListener('jeikcode:config-reloaded', handleReload);
      }
    };
  }, []);

  function setLang(next: Lang): Promise<void> {
    selectionVersion.current += 1;
    setLangState(next);
    // Serialize writes so a slower earlier request cannot replace a newer choice.
    const save = pendingSave.current.then(() => postLanguage(next));
    // Keep the promise chain alive on error while propagating rejection to caller.
    pendingSave.current = save.catch(() => {});
    return save;
  }

  function applyEscUndoMirror(next: boolean): void {
    setEscUndoEnabledState(next);
    try {
      localStorage.setItem(ESC_UNDO_KEY, next ? '1' : '0');
    } catch {
      /* private mode / quota */
    }
  }

  function applyChatModifiedFileActionMirror(next: ChatModifiedFileAction): void {
    setChatModifiedFileActionState(next);
    try {
      localStorage.setItem(CHAT_MODIFIED_FILE_ACTION_KEY, next);
    } catch {
      /* private mode / quota */
    }
  }

  function applyHeaderFoldMirror(next: boolean): void {
    setHeaderFoldEnabledState(next);
    try {
      localStorage.setItem(HEADER_FOLD_KEY, next ? '1' : '0');
    } catch {
      /* private mode / quota */
    }
  }

  function applyProcessDisplayMirror(mode: ProcessDisplayMode): void {
    setProcessDisplayModeState(mode);
    try {
      localStorage.setItem(PROCESS_DISPLAY_MODE_KEY, mode);
    } catch {
      /* private mode / quota */
    }
  }

  function persistDesktopPreference(update: Partial<DesktopSettings>): Promise<void> {
    if (typeof postDesktopSettings !== 'function') {
      return Promise.resolve();
    }
    const save = pendingSave.current
      .then(() => postDesktopSettings(update))
      .then((saved) => {
        if (typeof window !== 'undefined' && saved) {
          window.dispatchEvent(
            new CustomEvent('jeikcode:desktop_settings_changed', {
              detail: { settings: saved },
            }),
          );
        }
      });
    pendingSave.current = save.catch(() => {});
    return save;
  }

  function setTheme(next: Theme): void {
    themeVersion.current += 1;
    setThemeState(next);
    void persistDesktopPreference({ theme: next });
  }

  function setEscUndoEnabled(next: boolean): void {
    escUndoVersion.current += 1;
    applyEscUndoMirror(next);
    void persistDesktopPreference({ esc_undo_enabled: next });
  }

  function setChatModifiedFileAction(next: ChatModifiedFileAction): void {
    modifiedFileActionVersion.current += 1;
    applyChatModifiedFileActionMirror(next);
    void persistDesktopPreference({ chat_modified_file_action: next });
  }

  function setHeaderFoldEnabled(next: boolean): void {
    headerFoldVersion.current += 1;
    applyHeaderFoldMirror(next);
    void persistDesktopPreference({ header_fold_enabled: next });
  }

  // 全局 UI 偏好（过程展示 / 主题 / ESC 撤销 / 修改文件动作 / 顶栏折叠）：
  // 冷启动从 bootstrap/desktop-settings 对齐，变更后写盘并广播全端。
  useEffect(() => {
    let cancelled = false;
    const initialVersions = {
      process: processDisplayVersion.current,
      theme: themeVersion.current,
      escUndo: escUndoVersion.current,
      fileAction: modifiedFileActionVersion.current,
      headerFold: headerFoldVersion.current,
    };

    const applyRemoteSettings = (
      settings: Partial<DesktopSettings> | null | undefined,
      versions: typeof initialVersions,
    ) => {
      if (cancelled || !settings) return;
      if (versions.process === processDisplayVersion.current) {
        const normalized = normalizeProcessDisplayMode(settings.process_display_mode);
        if (normalized) applyProcessDisplayMirror(normalized);
      }
      if (
        versions.theme === themeVersion.current &&
        (settings.theme === 'light' || settings.theme === 'dark' || settings.theme === 'system')
      ) {
        setThemeState(settings.theme);
      }
      if (
        versions.escUndo === escUndoVersion.current &&
        typeof settings.esc_undo_enabled === 'boolean'
      ) {
        applyEscUndoMirror(settings.esc_undo_enabled);
      }
      if (
        versions.fileAction === modifiedFileActionVersion.current &&
        (settings.chat_modified_file_action === 'preview' || settings.chat_modified_file_action === 'diff')
      ) {
        applyChatModifiedFileActionMirror(settings.chat_modified_file_action);
      }
      if (
        versions.headerFold === headerFoldVersion.current &&
        typeof settings.header_fold_enabled === 'boolean'
      ) {
        applyHeaderFoldMirror(settings.header_fold_enabled);
      }
    };

    if (typeof getBootstrap === 'function') {
      getBootstrap()
        .then((boot) => {
          if (cancelled) return;
          if (boot?.desktop_settings) {
            applyRemoteSettings(boot.desktop_settings, initialVersions);
            return;
          }
          if (typeof getDesktopSettings === 'function') {
            return getDesktopSettings().then((settings) => {
              if (!cancelled) applyRemoteSettings(settings, initialVersions);
            });
          }
        })
        .catch(() => {
          if (cancelled) return;
          if (typeof getDesktopSettings === 'function') {
            void getDesktopSettings()
              .then((settings) => {
                if (!cancelled) applyRemoteSettings(settings, initialVersions);
              })
              .catch(() => {});
          }
        });
    } else if (typeof getDesktopSettings === 'function') {
      getDesktopSettings()
        .then((settings) => {
          if (!cancelled) applyRemoteSettings(settings, initialVersions);
        })
        .catch(() => {});
    }

    const onDesktopSettings = (event: Event) => {
      const settings = (event as CustomEvent<{ settings?: Partial<DesktopSettings> }>).detail?.settings;
      if (!settings) return;
      const currentVersions = {
        process: processDisplayVersion.current,
        theme: themeVersion.current,
        escUndo: escUndoVersion.current,
        fileAction: modifiedFileActionVersion.current,
        headerFold: headerFoldVersion.current,
      };
      applyRemoteSettings(settings, currentVersions);
    };
    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
      window.addEventListener('jeikcode:desktop_settings_changed', onDesktopSettings);
    }
    return () => {
      cancelled = true;
      if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
        window.removeEventListener('jeikcode:desktop_settings_changed', onDesktopSettings);
      }
    };
  }, []);

  // 同步多模态单次上限与压缩开关，确保主对话框、气泡编辑重发与交互提问卡片即时生效
  useEffect(() => {
    let cancelled = false;
    const applyContextPrefs = (settings: Partial<ContextCompactionSettings> | null | undefined) => {
      if (cancelled || !settings) return;
      setMaxSingleRequestImages(normalizeSingleImagesPref(settings.max_single_request_images));
      setImageCompressionMode(normalizeCompressionPref(settings.image_compression_mode));
    };
    if (typeof getContextCompactionSettings === 'function') {
      void getContextCompactionSettings()
        .then(applyContextPrefs)
        .catch(() => {});
    }
    const onContextSettings = (event: Event) => {
      const settings = (event as CustomEvent<{ settings?: Partial<ContextCompactionSettings> }>).detail?.settings;
      applyContextPrefs(settings);
    };
    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
      window.addEventListener('jeikcode:context_settings_changed', onContextSettings);
    }
    return () => {
      cancelled = true;
      if (typeof window !== 'undefined' && typeof window.removeEventListener === 'function') {
        window.removeEventListener('jeikcode:context_settings_changed', onContextSettings);
      }
    };
  }, []);

  function setProcessDisplayMode(next: ProcessDisplayMode): Promise<void> {
    processDisplayVersion.current += 1;
    applyProcessDisplayMirror(next);
    return persistDesktopPreference({ process_display_mode: next });
  }

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onStorage = (event: StorageEvent) => {
      if (event.key !== ESC_UNDO_KEY) return;
      setEscUndoEnabledState(readEscUndo());
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onStorage = (event: StorageEvent) => {
      if (event.key !== CHAT_MODIFIED_FILE_ACTION_KEY) return;
      setChatModifiedFileActionState(readChatModifiedFileAction());
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  // Theme / language are browser-local mirrors of global preferences. A sibling
  // tab changing either must apply here immediately instead of waiting for a
  // reload (the server config broadcast covers cross-instance language, but a
  // local-only fallback keeps offline/daemon-down tabs consistent too).
  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onStorage = (event: StorageEvent) => {
      if (event.key === THEME_KEY) {
        setThemeState(readTheme());
        return;
      }
      if (event.key === HEADER_FOLD_KEY) {
        setHeaderFoldEnabledState(readHeaderFold());
        return;
      }
      if (event.key === PROCESS_DISPLAY_MODE_KEY) {
        setProcessDisplayModeState(readProcessDisplayMode());
        return;
      }
      if (event.key === LANG_KEY) {
        const next = readLang();
        if (next) setLangState(next);
      }
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  // 乐观切换 Git 自动同步开关：失败时回滚，保证 UI 与磁盘配置一致。
  function setAutoGitSync(next: boolean): Promise<void> {
    setAutoGitSyncState(next);
    const save = pendingSave.current.then(() => postAutoGitSync(next));
    pendingSave.current = save.catch(() => {});
    return save.catch((err) => {
      setAutoGitSyncState((prev) => (prev === next ? !next : prev));
      throw err;
    });
  }

  // Apply theme to <html data-theme>; theme.css and app.css key light/dark off this.
  // When theme is 'system', dynamically resolve to 'light' or 'dark' and listen to system preference changes.
  useEffect(() => {
    const applyResolved = () => {
      const eff = resolveEffectiveTheme(theme);
      setEffectiveTheme(eff);
      document.documentElement.setAttribute('data-theme', eff);
      document.documentElement.setAttribute('data-theme-preference', theme);
      syncDocumentThemeColor(eff);
    };

    applyResolved();

    try {
      localStorage.setItem(THEME_KEY, theme);
    } catch {
      /* ignore */
    }

    if (theme === 'system' && typeof window !== 'undefined' && window.matchMedia) {
      const media = window.matchMedia('(prefers-color-scheme: dark)');
      const listener = () => {
        applyResolved();
      };
      if (typeof media.addEventListener === 'function') {
        media.addEventListener('change', listener);
        return () => media.removeEventListener('change', listener);
      } else if (typeof (media as any).addListener === 'function') {
        (media as any).addListener(listener);
        return () => (media as any).removeListener(listener);
      }
    }
  }, [theme]);

  // 保持应用外壳始终为 LTR 空间布局（不随阿拉伯语翻转侧栏/工具栏），同时记录当前应用语言供双向文本自然排版。
  useEffect(() => {
    if (typeof document !== 'undefined') {
      document.documentElement.setAttribute('lang', lang === 'zh' ? 'zh-CN' : lang);
      document.documentElement.setAttribute('dir', 'ltr');
      document.documentElement.dir = 'ltr';
      document.documentElement.setAttribute('data-app-lang', lang);
    }
    try {
      localStorage.setItem(LANG_KEY, lang);
    } catch {
      /* ignore */
    }
  }, [lang]);

  function t(key: MsgKey, params?: TParams): string {
    const fallback = lang === 'zh-TW' ? messages.zh : messages.en;
    const table = messages[lang] ?? fallback;
    let s = table[key] ?? messages.en[key] ?? key;
    if (params) {
      for (const k of Object.keys(params)) {
        s = s.split(`{${k}}`).join(String(params[k]));
      }
    }
    return s;
  }

  return (
    <Ctx.Provider
      value={{ theme, effectiveTheme, setTheme, lang, setLang, t, githubLogo, updateDead, autoGitSync, setAutoGitSync, escUndoEnabled, setEscUndoEnabled, chatModifiedFileAction, setChatModifiedFileAction, headerFoldEnabled, setHeaderFoldEnabled, processDisplayMode, setProcessDisplayMode, maxSingleRequestImages, imageCompressionMode }}
    >
      {children}
    </Ctx.Provider>
  );
}

export function useSettings(): SettingsCtx {
  const c = useContext(Ctx);
  if (!c) throw new Error('useSettings must be used within <SettingsProvider>');
  return c;
}

/** 读取多模态粘贴上限与压缩偏好；在独立测试/未挂载 Provider 时安全回退默认值。 */
export function useContextCompactionPrefs(): {
  maxSingleRequestImages: number;
  imageCompressionMode: ImageCompressionMode;
} {
  const c = useContext(Ctx);
  return {
    maxSingleRequestImages: c?.maxSingleRequestImages ?? DEFAULT_MAX_SINGLE_REQUEST_IMAGES,
    imageCompressionMode: c?.imageCompressionMode ?? 'auto',
  };
}

/** Convenience hook when a component only needs the translator. */
export function useT(): SettingsCtx['t'] {
  const c = useContext(Ctx);
  if (!c) {
    // 优雅兜底降级：当组件在独立 DOM 挂载点（如 Markdown 中的 Mermaid 渲染孤岛）脱离 Provider 时，安全使用当前配置的语言
    const fallbackLang = readLang();
    return (key: MsgKey, params?: TParams): string => {
      const table = messages[fallbackLang] ?? messages.en;
      let s = table[key] ?? messages.en[key] ?? key;
      if (params) {
        for (const k of Object.keys(params)) {
          s = s.split(`{${k}}`).join(String(params[k]));
        }
      }
      return s;
    };
  }
  return c.t;
}
