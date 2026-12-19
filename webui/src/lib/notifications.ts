import { languageOptions, type Lang } from '../i18n';

/** Map the WebUI language code to the announcement file locale key. */
export function notificationLocaleForLang(lang: Lang): string {
  return lang === 'zh' ? 'zh-CN' : lang;
}

/** Native self-name for an announcement locale code (falls back to the raw code). */
export function notificationLocaleLabel(locale: string): string {
  const norm = locale.trim().toLowerCase();
  const match = languageOptions.find((opt) => {
    const value = (opt.value === 'zh' ? 'zh-CN' : opt.value).toLowerCase();
    return value === norm;
  });
  return match?.label || locale;
}

export function formatNotificationTime(raw: string | null | undefined): string {
  if (!raw) return '';
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return date.toLocaleString();
}
