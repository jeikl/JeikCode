export type Theme = 'light' | 'dark' | 'system';
export type EffectiveTheme = 'light' | 'dark';

/** 与 theme.css 中的 --app-primary-background 保持一致，供 PWA / 手机浏览器状态栏动态同步。 */
export function themeColorForEffectiveTheme(t: EffectiveTheme): string {
  return t === 'light' ? '#ebedf0' : '#1b1c1e';
}

export function syncDocumentThemeColor(t: EffectiveTheme): void {
  if (typeof document === 'undefined') return;
  const color = themeColorForEffectiveTheme(t);
  let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
  if (!meta) {
    meta = document.createElement('meta');
    meta.name = 'theme-color';
    document.head?.appendChild(meta);
  }
  meta.removeAttribute('media');
  meta.content = color;
}

export function resolveEffectiveTheme(t: Theme): EffectiveTheme {
  if (t === 'light' || t === 'dark') return t;
  if (typeof window !== 'undefined' && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches) {
    return 'dark';
  }
  return 'light';
}
