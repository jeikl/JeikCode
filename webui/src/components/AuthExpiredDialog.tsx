// 认证失效全屏锁定页：服务端已作废旧 token / 登录态过期后，彻底卸载业务视图
// （会话列表、标题与消息均不在 DOM 中），且不可取消或点击遮罩绕过。

import { useEffect, useRef, useState } from 'preact/hooks';
import { useT } from '../settings';
import { applyWebuiToken, getAuthLockReason, isAuthExpired, onAuthExpiredChange } from '../api';

export interface AuthExpiredDialogProps {
  /** 由 App 的 authLocked 分支直接挂载时传 true，保证首帧即渲染解锁页。 */
  forceOpen?: boolean;
}

export function AuthExpiredDialog({ forceOpen = false }: AuthExpiredDialogProps = {}) {
  const t = useT();
  const [expired, setExpired] = useState(isAuthExpired);
  const [lockReason, setLockReason] = useState(getAuthLockReason);
  const [value, setValue] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const visible = forceOpen || expired;

  useEffect(() => {
    const unsubscribe = onAuthExpiredChange((next) => {
      setExpired(next);
      setLockReason(getAuthLockReason());
      if (next) {
        setBusy(false);
        setError(null);
      }
    });
    // 订阅后补同步一次，防止 401 在首帧渲染与 useEffect 挂载之间到达而漏通知。
    if (isAuthExpired()) {
      setExpired(true);
      setLockReason(getAuthLockReason());
    }
    return unsubscribe;
  }, []);

  useEffect(() => {
    if (visible) inputRef.current?.focus();
  }, [visible]);

  if (!visible) return null;

  const submit = async () => {
    if (busy) return;
    const raw = value.trim();
    if (!raw) return;
    setBusy(true);
    setError(null);
    try {
      await applyWebuiToken(raw);
      window.location.reload();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message === 'invalid token' ? t('auth.invalidToken') : t('auth.verifyFailed'));
      setBusy(false);
    }
  };

  const lockScreen = (
    <div class="auth-locked-screen" role="dialog" aria-modal="true" aria-label={t('auth.expiredTitle')}>
      <form
        class="modal-card modal-card-sm auth-locked-card"
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <div class="auth-locked-head">
          <span class="auth-locked-icon" aria-hidden="true">
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <rect x="3" y="11" width="18" height="11" rx="2" ry="2" />
              <path d="M7 11V7a5 5 0 0 1 10 0v4" />
            </svg>
          </span>
          <div>
            <h3 class="auth-locked-title">{t('auth.expiredTitle')}</h3>
            <p class="auth-locked-subtitle">
              {lockReason === 'external_change' ? t('auth.externalChangedBody') : t('auth.expiredBody')}
            </p>
          </div>
        </div>
        <div class="modal-input-wrap">
          <input
            ref={inputRef}
            type="text"
            class="input modal-input"
            value={value}
            placeholder={t('auth.tokenPlaceholder')}
            onInput={(e) => setValue((e.target as HTMLInputElement).value)}
            disabled={busy}
            autocomplete="off"
            spellcheck={false}
          />
        </div>
        {error && <div class="modal-error">{error}</div>}
        <div class="modal-footer auth-locked-footer">
          <button type="submit" class="btn btn-primary" disabled={busy || !value.trim()}>
            {busy ? t('auth.reconnecting') : t('auth.reconnect')}
          </button>
        </div>
      </form>
    </div>
  );

  // 直接内联渲染（CSS 已为 position: fixed; inset: 0; z-index: 200000），避免依赖 document.body Portal。
  return lockScreen;
}
