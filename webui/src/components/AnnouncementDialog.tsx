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
            </div>
          </div>
          <div class="release-notes-header-actions">
            <button
              type="button"
              class="release-notes-copy"
              onClick={handleCopy}
              disabled={!notesText}
            >
              {copied === 'ok'
                ? t('update.notesCopied')
                : copied === 'fail'
                  ? t('update.notesCopyFailed')
                  : t('update.notesCopy')}
            </button>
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
