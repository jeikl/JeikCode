// Generic confirmation modal. Replaces native window.confirm/alert/prompt so every
// confirmation shares the webui modal style (adaptive to light & dark themes).

import { createPortal } from 'preact/compat';
import { useEffect, useState, useRef } from 'preact/hooks';
import { useT } from '../settings';
import { useBackdropDismiss } from '../lib/backdropDismiss';

export type ConfirmDialogIcon = 'warning' | 'info' | 'edit' | 'question' | 'reset';

export interface ConfirmDialogCheckbox {
  label: string;
  hint?: string;
  dangerWarning?: string;
  defaultChecked?: boolean;
}

export interface ConfirmDialogProps {
  title: string;
  /** Already-translated body text. */
  body: string;
  confirmLabel?: string;
  /** Optional override for confirm button label when checkbox is checked. */
  confirmLabelChecked?: string;
  cancelLabel?: string;
  /** 弹窗标题图标语义类型（统一渲染为 16×16 线性 SVG）。 */
  icon?: ConfirmDialogIcon;
  /** Style the confirm button as destructive (red). Defaults to true. */
  danger?: boolean;
  /** When true, only show the confirm button (alert modal). */
  alertOnly?: boolean;
  /** Initial focused / Enter-bound button. Defaults to 'confirm'. */
  defaultFocus?: 'confirm' | 'cancel';
  /** Optional confirmation checkbox (e.g. cascade purge option), unchecked by default unless configured. */
  checkbox?: ConfirmDialogCheckbox;
  /** Optional input field (replaces window.prompt). */
  input?: {
    defaultValue?: string;
    placeholder?: string;
    type?: string;
    autoFocus?: boolean;
  };
  /** Runs on confirm. Receives the optional input value and checkbox state. If it throws, the message
   *  is shown inline and the dialog stays open; on success the dialog closes. */
  onConfirm: (inputValue?: string, checked?: boolean) => Promise<void> | void;
  onClose: () => void;
}

export function ConfirmDialog({
  title,
  body,
  confirmLabel,
  confirmLabelChecked,
  cancelLabel,
  icon,
  danger = true,
  alertOnly = false,
  defaultFocus = 'confirm',
  checkbox,
  input,
  onConfirm,
  onClose,
}: ConfirmDialogProps) {
  const t = useT();
  const [checked, setChecked] = useState(Boolean(checkbox?.defaultChecked));
  const effectiveConfirm = (checked && confirmLabelChecked ? confirmLabelChecked : confirmLabel) || t('common.confirm') || 'Confirm';
  const effectiveCancel = cancelLabel || t('common.cancel') || 'Cancel';
  const resolvedIcon: ConfirmDialogIcon = icon ?? (danger ? 'warning' : input ? 'edit' : 'info');
  const modalIcon =
    resolvedIcon === 'warning' ? (
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M8 2.2l6 10.8H2z" />
        <path d="M8 6v3.2" />
        <circle cx="8" cy="11.4" r="0.6" fill="currentColor" stroke="none" />
      </svg>
    ) : resolvedIcon === 'edit' ? (
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M11.3 2.4a1.4 1.4 0 0 1 2 2L5.5 12.2l-3 .7.7-3 8.1-7.5Z" />
        <path d="M9.9 3.8l2.3 2.3" />
      </svg>
    ) : resolvedIcon === 'question' ? (
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <circle cx="8" cy="8" r="6" />
        <path d="M6.2 6.3a1.9 1.9 0 0 1 3.7.6c0 1.2-1.9 1.5-1.9 2.7" />
        <circle cx="8" cy="11.7" r="0.6" fill="currentColor" stroke="none" />
      </svg>
    ) : resolvedIcon === 'reset' ? (
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M2.6 8a5.4 5.4 0 1 0 1.5-3.8" />
        <path d="M2.6 2.8v3.5h3.5" />
      </svg>
    ) : (
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" aria-hidden="true">
        <circle cx="8" cy="8" r="6" />
        <path d="M8 7v4" />
        <circle cx="8" cy="4.9" r="0.6" fill="currentColor" stroke="none" />
      </svg>
    );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [inputValue, setInputValue] = useState(input?.defaultValue ?? '');
  const inputRef = useRef<HTMLInputElement>(null);
  const cancelBtnRef = useRef<HTMLButtonElement>(null);
  const confirmBtnRef = useRef<HTMLButtonElement>(null);
  const [selectedOption, setSelectedOption] = useState<'cancel' | 'confirm'>(
    !alertOnly && defaultFocus === 'cancel' ? 'cancel' : 'confirm',
  );

  // 遮罩空白处点击关闭：仅在「按下」与「松开」都落在遮罩本身时生效，避免拖拽划词误关。
  const backdropDismiss = useBackdropDismiss(() => {
    if (!busy) onClose();
  });

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (busy) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        onClose();
        return;
      }
      // 如果焦点在输入框中，左右键由文本框自行移动光标
      if (input && document.activeElement === inputRef.current) {
        return;
      }
      // 支持方向键左右切换选项
      if (!alertOnly) {
        if (e.key === 'ArrowLeft') {
          e.preventDefault();
          setSelectedOption('cancel');
          cancelBtnRef.current?.focus();
          return;
        }
        if (e.key === 'ArrowRight') {
          e.preventDefault();
          setSelectedOption('confirm');
          confirmBtnRef.current?.focus();
          return;
        }
      }
      // 回车确认当前选中的选项（若焦点落在复选框上则交给原生/默认行为或保持安全取消优先）
      if (e.key === 'Enter') {
        if (
          document.activeElement === cancelBtnRef.current ||
          (!alertOnly && selectedOption === 'cancel' && document.activeElement !== confirmBtnRef.current)
        ) {
          e.preventDefault();
          onClose();
        } else {
          e.preventDefault();
          void handleConfirm();
        }
      }
    }
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [busy, onClose, alertOnly, selectedOption, input, checked]);

  useEffect(() => {
    if (input) {
      if (inputRef.current) {
        inputRef.current.focus();
        inputRef.current.select();
      }
    } else if (!alertOnly && defaultFocus === 'cancel') {
      cancelBtnRef.current?.focus();
    } else {
      // 默认聚焦在确认按钮上，用户可直接回车确认或用方向键切换到取消
      confirmBtnRef.current?.focus();
    }
  }, [input, alertOnly, defaultFocus]);

  async function handleConfirm() {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await onConfirm(input ? inputValue : undefined, checkbox ? checked : undefined);
      onClose();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  }

  const overlay = (
    <div
      class="modal-overlay confirm-modal-overlay"
      {...backdropDismiss}
    >
      <div class="modal-card modal-card-sm" role="dialog" aria-modal="true">
        <div class="modal-header">
          <span class="confirm-modal-icon" aria-hidden="true">{modalIcon}</span>
          <h3>{title}</h3>
          <button class="ghost-btn modal-close" onClick={onClose} aria-label={cancelLabel}>
            ×
          </button>
        </div>
        <div class="modal-body">
          {body ? <p class="field-hint" style="margin: 0; line-height: 1.5;">{body}</p> : null}
          {checkbox && (
            <div class="confirm-checkbox-block">
              <label class="confirm-checkbox-row">
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={busy}
                  onChange={(e) => setChecked((e.target as HTMLInputElement).checked)}
                />
                <span class="confirm-checkbox-label">{checkbox.label}</span>
              </label>
              {checkbox.hint && (
                <div class="confirm-checkbox-hint">{checkbox.hint}</div>
              )}
              {checked && checkbox.dangerWarning && (
                <div class="confirm-checkbox-warning" role="alert">
                  {checkbox.dangerWarning}
                </div>
              )}
            </div>
          )}
          {input && (
            <div class="modal-input-wrap">
              <input
                ref={inputRef}
                type={input.type || 'text'}
                class="input modal-input"
                value={inputValue}
                placeholder={input.placeholder}
                onInput={(e) => setInputValue((e.target as HTMLInputElement).value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    handleConfirm();
                  }
                }}
                disabled={busy}
              />
            </div>
          )}
          {error && <div class="modal-error">{error}</div>}
        </div>
        <div class="modal-footer">
          {!alertOnly && (
            <button
              ref={cancelBtnRef}
              class={`btn btn-secondary ${selectedOption === 'cancel' ? 'modal-btn-selected' : ''}`}
              onClick={onClose}
              onFocus={() => setSelectedOption('cancel')}
              disabled={busy}
              style={selectedOption === 'cancel' ? { outline: '2px solid var(--app-primary, #3b82f6)', outlineOffset: '2px' } : undefined}
            >
              {effectiveCancel}
            </button>
          )}
          <button
            ref={confirmBtnRef}
            class={`btn ${danger ? 'btn-danger' : 'btn-primary'} ${selectedOption === 'confirm' ? 'modal-btn-selected' : ''}`}
            onClick={handleConfirm}
            onFocus={() => setSelectedOption('confirm')}
            disabled={busy}
            style={selectedOption === 'confirm' ? { outline: '2px solid var(--app-primary, #3b82f6)', outlineOffset: '2px' } : undefined}
          >
            {effectiveConfirm}
          </button>
        </div>
      </div>
    </div>
  );

  // 挂到 body，避免被 SettingsModal（z-index: 99999）等已 portal 的窗口盖住。
  return typeof document !== 'undefined' ? createPortal(overlay, document.body) : overlay;
}

// ─────────────────────────────────────────────────────────────────────────────
// 全局命令式 Promise API (无侵入式替代 window.confirm / prompt / alert)
// ─────────────────────────────────────────────────────────────────────────────

type ModalHostState = {
  props: ConfirmDialogProps;
} | null;

let setGlobalModalState: ((state: ModalHostState) => void) | null = null;

export function ConfirmModalHost() {
  const [modal, setModal] = useState<ModalHostState>(null);

  useEffect(() => {
    setGlobalModalState = setModal;
    return () => {
      setGlobalModalState = null;
    };
  }, []);

  if (!modal) return null;
  return <ConfirmDialog {...modal.props} />;
}

export function modalConfirm(options: {
  title?: string;
  body: string;
  icon?: ConfirmDialogIcon;
  danger?: boolean;
  confirmLabel?: string;
  cancelLabel?: string;
}): Promise<boolean> {
  return new Promise((resolve) => {
    if (!setGlobalModalState) {
      resolve(window.confirm(options.body));
      return;
    }
    setGlobalModalState({
      props: {
        title: options.title || '确认操作',
        body: options.body,
        icon: options.icon || (options.danger ? 'warning' : 'question'),
        danger: options.danger ?? true,
        confirmLabel: options.confirmLabel,
        cancelLabel: options.cancelLabel,
        onConfirm: () => {
          resolve(true);
        },
        onClose: () => {
          resolve(false);
          setGlobalModalState?.(null);
        },
      },
    });
  });
}

export function modalPrompt(options: {
  title?: string;
  body?: string;
  defaultValue?: string;
  placeholder?: string;
  icon?: ConfirmDialogIcon;
  confirmLabel?: string;
  cancelLabel?: string;
}): Promise<string | null> {
  return new Promise((resolve) => {
    if (!setGlobalModalState) {
      resolve(window.prompt(options.body || options.title || '', options.defaultValue));
      return;
    }
    setGlobalModalState({
      props: {
        title: options.title || '',
        body: options.body || '',
        icon: options.icon || 'edit',
        danger: false,
        confirmLabel: options.confirmLabel,
        cancelLabel: options.cancelLabel,
        input: {
          defaultValue: options.defaultValue,
          placeholder: options.placeholder,
        },
        onConfirm: (val) => {
          resolve(val ?? '');
        },
        onClose: () => {
          resolve(null);
          setGlobalModalState?.(null);
        },
      },
    });
  });
}

export function modalAlert(options: {
  title?: string;
  body: string;
  icon?: ConfirmDialogIcon;
  confirmLabel?: string;
}): Promise<void> {
  return new Promise((resolve) => {
    if (!setGlobalModalState) {
      window.alert(options.body);
      resolve();
      return;
    }
    setGlobalModalState({
      props: {
        title: options.title || '提示',
        body: options.body,
        icon: options.icon || 'info',
        danger: false,
        alertOnly: true,
        confirmLabel: options.confirmLabel,
        onConfirm: () => {
          resolve();
        },
        onClose: () => {
          resolve();
          setGlobalModalState?.(null);
        },
      },
    });
  });
}
