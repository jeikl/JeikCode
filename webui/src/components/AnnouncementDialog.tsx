import { useEffect, useRef, useState } from 'preact/hooks';
import {
  getNotificationBody,
  NotificationBodyResponse,
  NotificationLatestInfo,
} from '../api';
import { useBackdropDismiss } from '../lib/backdropDismiss';
import { copyTextToClipboard } from '../lib/clipboard';
import {
  formatNotificationTime,
  notificationLocaleLabel,
} from '../lib/notifications';
import { useT } from '../settings';
import { Markdown } from './Markdown';

interface AnnouncementDialogProps {
  latest: NotificationLatestInfo | null;
  initialLocale: string;
  onClose: () => void;
}

/**
 * 通知中心公告弹窗：复用「更新内容」弹窗的壳与 Markdown 渲染能力；
 * 正文由 daemon 本地缓存按需提供，切换语言时才拉取对应语言版本。
 */
export function AnnouncementDialog({ latest, initialLocale, onClose }: AnnouncementDialogProps) {
  const t = useT();
  const [locale, setLocale] = useState(initialLocale);
  const [bodyInfo, setBodyInfo] = useState<NotificationBodyResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadSeq, setReloadSeq] = useState(0);
  const [copied, setCopied] = useState<'idle' | 'ok' | 'fail'>('idle');
  const cacheRef = useRef<Record<string, NotificationBodyResponse>>({});
  const copyResetRef = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (copyResetRef.current !== null) window.clearTimeout(copyResetRef.current);
    },
    [],
  );

  useEffect(() => {
    setLocale(initialLocale);
  }, [initialLocale]);

  useEffect(() => {
    cacheRef.current = {};
    setBodyInfo(null);
    setCopied('idle');
  }, [latest?.id]);

  useEffect(() => {
    if (!latest) {
      setBodyInfo(null);
      setError(null);
      setLoading(false);
      return;
    }
    const cached = cacheRef.current[locale];
    if (cached) {
      setBodyInfo(cached);
      setError(null);
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    getNotificationBody(locale)
      .then((res) => {
        if (cancelled) return;
        cacheRef.current[locale] = res;
        setBodyInfo(res);
      })
      .catch((err) => {
        if (cancelled) return;
        setBodyInfo(null);
        setError(err instanceof Error ? err.message : String(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [locale, latest?.id, reloadSeq]);

  const backdropDismiss = useBackdropDismiss(onClose);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const title = bodyInfo?.title || latest?.title || t('notifications.entry');
  const publishedAt = formatNotificationTime(bodyInfo?.published_at || latest?.published_at);
  const manifestLocales = bodyInfo?.locales?.length
    ? bodyInfo.locales
    : latest?.locales || [];
  const localeOptions = manifestLocales.includes(locale)
    ? manifestLocales
    : [locale, ...manifestLocales];
  const notesText = bodyInfo?.body || '';

  const handleCopy = async () => {
    if (!notesText) return;
    const ok = await copyTextToClipboard(notesText);
    setCopied(ok ? 'ok' : 'fail');
    if (copyResetRef.current !== null) window.clearTimeout(copyResetRef.current);
    copyResetRef.current = window.setTimeout(() => {
      setCopied('idle');
      copyResetRef.current = null;
    }, 2000);
  };

  return (
    <div class="release-notes-overlay" {...backdropDismiss}>
      <div
        class="release-notes-card announcement-card"
        role="dialog"
        aria-modal="true"
        aria-labelledby="announcement-dialog-title"
      >
        <div class="release-notes-accent" />
        <div class="release-notes-header">
          <div class="release-notes-heading">
            <span class="release-notes-kicker">{t('notifications.kicker')}</span>
            <h3 id="announcement-dialog-title">{title}</h3>
            <div class="announcement-meta-row">
              {publishedAt && <time class="release-notes-time">{publishedAt}</time>}
              {localeOptions.length > 1 && (
                <label class="announcement-locale-picker">
                  <span class="announcement-locale-label">{t('notifications.languageLabel')}</span>
                  <select
                    class="announcement-locale-select"
                    value={locale}
                    aria-label={t('notifications.languageLabel')}
                    onChange={(e) => {
                      setLocale((e.target as HTMLSelectElement).value);
                      setCopied('idle');
                    }}
                  >
                    {localeOptions.map((code) => (
                      <option key={code} value={code}>
                        {notificationLocaleLabel(code)}
                      </option>
                    ))}
                  </select>
                </label>
              )}
              <button
                type="button"
                class={'msg-copy-btn announcement-copy-btn' + (copied === 'ok' ? ' copied' : '')}
                onClick={handleCopy}
                disabled={!notesText}
                title={
                  copied === 'ok'
                    ? t('copy.copied')
                    : copied === 'fail'
                      ? t('update.notesCopyFailed')
                      : t('copy.copy')
                }
                aria-label={
                  copied === 'ok'
                    ? t('copy.copied')
                    : copied === 'fail'
                      ? t('update.notesCopyFailed')
                      : t('copy.copy')
                }
              >
                {copied === 'ok' ? (
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                    <path d="M3.5 8.5 6.5 11.5 12.5 4.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                ) : (
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                    <rect x="5" y="5" width="8.5" height="8.5" rx="1.5" stroke="currentColor" stroke-width="1.2" />
                    <path d="M2.5 10.5V3.5A1.5 1.5 0 0 1 4 2h7" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
                  </svg>
                )}
              </button>
            </div>
          </div>
          <div class="release-notes-header-actions">
            <button
              type="button"
              class="ghost-btn modal-close"
              onClick={onClose}
              aria-label={t('notifications.close')}
            >
              ×
            </button>
          </div>
        </div>
        <div class="release-notes-body">
          {bodyInfo?.fallback && (
            <p class="announcement-fallback-notice">
              {t('notifications.fallback', { locale: notificationLocaleLabel(bodyInfo.resolved_locale) })}
            </p>
          )}
          {loading ? (
            <p class="release-notes-empty">{t('notifications.loading')}</p>
          ) : error ? (
            <div class="announcement-error">
              <p class="release-notes-empty">{t('notifications.loadFailed')}</p>
              <button
                type="button"
                class="release-notes-copy"
                onClick={() => setReloadSeq((n) => n + 1)}
              >
                {t('common.retry')}
              </button>
            </div>
          ) : notesText ? (
            <Markdown content={notesText} />
          ) : (
            <p class="release-notes-empty">{t('notifications.empty')}</p>
          )}
        </div>
      </div>
    </div>
  );
}
