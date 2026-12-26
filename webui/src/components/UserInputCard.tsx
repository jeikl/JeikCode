// User input request card — mirrors PermissionCard structure/styling.
// Shown when the daemon emits a `user_input_request` on `/chat` or `/live`.
//
// Single question → post the answer directly. Multi-question batch (`req.questions`)
// → a sequential stepper (one question at a time, reusing the same question body),
// accumulating step drafts locally + in web storage and posting ONE batched response
// at the end. Switching center <-> dock, switching sessions, or refreshing preserves
// all filled steps, partial text, and attached images until accepted.

import type { RefObject } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import type { Dispatch, StateUpdater } from 'preact/hooks';
import type { ImageData } from '../api';
import { collectClipboardFiles } from '../lib/clipboard';
import {
  ACCEPTED_IMAGE_INPUT_ACCEPT,
  adaptiveImageBudget,
  appendImagesWithinBudget,
  fileToImageData,
  imageBase64Bytes,
  isImageFile,
  MAX_IMAGE_BYTES,
  MAX_IMAGE_MB,
  MAX_TOTAL_IMAGE_BASE64_BYTES,
} from '../lib/attachments';
import {
  answerStateToStepDraft,
  clearUserInputDraft,
  emptyAnswerState,
  emptyStepDraft,
  isStepDraftReady,
  isTextEditingTarget,
  loadUserInputDraft,
  OTHER_OPTION_SENTINEL,
  resolveMaxStepImageBytes,
  resolveUserInputActionShortcut,
  resolveUserInputOptionIndex,
  saveUserInputDraft,
  stepDraftToAnswerState,
  stepDraftToWireResponse,
  toggleSingleOptionSelection,
  type UserInputAnswerState,
  type UserInputStepDraft,
} from '../lib/userInputDraft';
import { AttachmentTray } from './chat/AttachmentTray';
import { convertPastedImages, pasteText } from './userInputImages';
import { showToast } from './Toast';
import { isUserInputBatch, UserInputAnswer, UserInputQuestion, UserInputRequestEvent, UserInputResponseBody } from '../api';
import type { CardHeaderDragProps, DragOffset } from '../lib/cardDrag';
import { UserInputRetiredError, type UserInputSubmitResult } from '../lib/pendingPermission';
import { useContextCompactionPrefs, useT } from '../settings';

interface UserInputCardProps {
  req: UserInputRequestEvent;
  sessionId?: string;
  onDone: () => void;
  /** 当服务端明确返回该提问已过期/已取消时触发，供外层弹出温和提示。 */
  onRetired?: () => void;
  submitAnswer: (body: UserInputAnswer) => Promise<UserInputSubmitResult>;
  /** Corner stack instead of a blocking overlay. */
  dock?: boolean;
  /** Non-blocking centered stage (foreground active session). */
  center?: boolean;
  /** Optional header pointer-drag handlers (desktop/non-mobile floating stage). */
  headerDrag?: CardHeaderDragProps;
  /** Center-stage drag offset applied to `.center-stage-stack`. */
  dragOffset?: DragOffset;
  /** 居中弹窗顶部展示的会话主题胶囊徽章。 */
  sessionBadge?: preact.ComponentChildren;
}

type AnswerState = UserInputAnswerState;

const declinedAnswer = (): UserInputResponseBody => ({ declined: true, selected: [], text: null });

/** 统一处理提交/跳过失败：若后端已确认请求过期失效，则直接撤卡而非死锁在弹窗上。 */
function handleUserInputSubmitError(
  err: unknown,
  opts: {
    doneRef: { current: boolean };
    sessionId?: string;
    req: UserInputRequestEvent;
    onRetired?: () => void;
    onDone: () => void;
    setLoading: (loading: boolean) => void;
    setError: (error: string | null) => void;
    fallbackError: string;
  },
) {
  if (err instanceof UserInputRetiredError) {
    opts.doneRef.current = true;
    clearUserInputDraft(opts.sessionId, opts.req);
    opts.onRetired?.();
    opts.onDone();
    return;
  }
  opts.setLoading(false);
  opts.setError(opts.fallbackError);
}

function shouldCardHandleKeyEvent(
  cardEl: HTMLElement | null,
  isCenter: boolean,
  isStandaloneOverlay: boolean,
  target: EventTarget | null,
): boolean {
  if (typeof document === 'undefined' || !cardEl) return false;
  const topOverlays = document.querySelectorAll('.modal-overlay, .fork-popover, .img-lightbox, .cwd-picker-modal');
  for (const overlay of topOverlays) {
    if (!overlay.contains(cardEl)) {
      return false;
    }
  }
  const activeEl = document.activeElement;
  if (activeEl && cardEl.contains(activeEl)) {
    return true;
  }
  if (activeEl instanceof Element && activeEl.closest('.permission-card')) {
    return false;
  }
  if (target instanceof Element && target.closest('.composer, .msg-search-float, [contenteditable="true"]')) {
    return false;
  }
  if (isStandaloneOverlay || isCenter) {
    return true;
  }
  return !document.querySelector('.center-stage .permission-card');
}

function useUserInputKeyboard(opts: {
  cardRef: RefObject<HTMLDivElement>;
  q: UserInputQuestion;
  setState: Dispatch<StateUpdater<AnswerState>>;
  canSubmitOrNext: boolean;
  canSkip: boolean;
  canGoBack: boolean;
  isLastStep: boolean;
  center?: boolean;
  dock?: boolean;
  disabled: boolean;
  onSubmitOrNext: () => void;
  onSkip: () => void;
  onBack: () => void;
}) {
  const latestRef = useRef(opts);
  latestRef.current = opts;

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onKeyDown = (e: KeyboardEvent) => {
      const cur = latestRef.current;
      if (!shouldCardHandleKeyEvent(cur.cardRef.current, Boolean(cur.center), !cur.dock && !cur.center, e.target)) {
        return;
      }

      const inTextInput = isTextEditingTarget(e.target);
      const action = resolveUserInputActionShortcut(e, {
        canGoBack: cur.canGoBack,
        isLastStep: cur.isLastStep,
        inTextInput,
      });
      if (action === 'next' || action === 'submit') {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        if (cur.canSubmitOrNext) cur.onSubmitOrNext();
        return;
      }
      if (action === 'skip') {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        if (cur.canSkip) cur.onSkip();
        return;
      }
      if (action === 'prev') {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        if (cur.canGoBack && !cur.disabled) cur.onBack();
        return;
      }
      if (action === 'prev_blocked') {
        // 在第 1 题或单题按 Ctrl+- / Ctrl+' 拦截但不执行动作，防止触发页面缩放等默认行为。
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        return;
      }

      if (cur.disabled) return;
      const showOther = cur.q.custom !== false;
      const optTarget = resolveUserInputOptionIndex(
        e,
        cur.q.options.length,
        showOther,
        isTextEditingTarget(e.target),
      );
      if (optTarget === null) return;

      e.preventDefault();
      if (cur.q.mode === 'single') {
        const nextVal =
          optTarget === 'other' ? OTHER_OPTION_SENTINEL : cur.q.options[optTarget]?.label ?? null;
        if (nextVal !== null) {
          cur.setState((prev) => ({
            ...prev,
            singleSelected: toggleSingleOptionSelection(prev.singleSelected, nextVal),
          }));
        }
        return;
      }
      if (cur.q.mode === 'multiple') {
        if (optTarget === 'other') {
          cur.setState((prev) => ({ ...prev, otherChecked: !prev.otherChecked }));
        } else {
          const label = cur.q.options[optTarget]?.label;
          if (!label) return;
          cur.setState((prev) => {
            const next = new Set(prev.multiSelected);
            if (next.has(label)) next.delete(label);
            else next.add(label);
            return { ...prev, multiSelected: next };
          });
        }
      }
    };

    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, []);
}

/** The options/text body for one question. Reused by the single card and the batch stepper. */
function QuestionBody({
  q,
  nameSuffix,
  state,
  setState,
  disabled,
  maxTotalBase64Bytes = MAX_TOTAL_IMAGE_BASE64_BYTES,
}: {
  q: UserInputQuestion;
  nameSuffix: string;
  state: AnswerState;
  setState: Dispatch<StateUpdater<AnswerState>>;
  disabled: boolean;
  maxTotalBase64Bytes?: number;
}) {
  const t = useT();
  const { maxSingleRequestImages, imageCompressionMode } = useContextCompactionPrefs();
  const freeTextRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const processingRef = useRef(false);
  const [isDragging, setIsDragging] = useState(false);
  // Offer the "type your own answer" row unless the question opts out (custom === false).
  const showOther = q.custom !== false;
  const singleOtherActive = q.mode === 'single' && state.singleSelected === OTHER_OPTION_SENTINEL;
  const multiOtherActive = q.mode === 'multiple' && state.otherChecked;
  useEffect(() => {
    if ((singleOtherActive || multiOtherActive) && freeTextRef.current) {
      const el = freeTextRef.current;
      el.focus();
      requestAnimationFrame(() => {
        el.scrollIntoView?.({ block: 'nearest' });
      });
    }
  }, [singleOtherActive, multiOtherActive]);

  const set = (patch: Partial<AnswerState>) => setState((prev) => ({ ...prev, ...patch }));
  const addImageFiles = (
    allFiles: File[],
    textInsert?: { text: string; start: number; end: number },
  ) => {
    if (disabled || processingRef.current || state.processing) return;
    const available = Math.max(0, maxSingleRequestImages - state.images.length);
    if (allFiles.length > available) {
      showToast(t('attach.maxImages', { limit: String(maxSingleRequestImages) }), 'error');
    }
    const files = allFiles.slice(0, available);
    const nextTextPatch = (prev: AnswerState) =>
      textInsert && textInsert.text
        ? { freeText: pasteText(prev.freeText, textInsert.text, textInsert.start, textInsert.end) }
        : {};
    if (!files.length) {
      if (textInsert?.text) setState((prev) => ({ ...prev, ...nextTextPatch(prev) }));
      return;
    }
    const budget = adaptiveImageBudget(
      imageBase64Bytes(state.images),
      state.images.length,
      files.length,
      maxTotalBase64Bytes,
      maxSingleRequestImages,
    );
    processingRef.current = true;
    setState((prev) => ({ ...prev, ...nextTextPatch(prev), processing: true }));
    void (async () => {
      try {
        const images = await convertPastedImages(
          files,
          MAX_IMAGE_BYTES,
          (file) => fileToImageData(file, budget, { compressionMode: imageCompressionMode }),
          (kind, file) => {
            const message = kind === 'large'
              ? t('attach.tooLarge', { mb: String(MAX_IMAGE_MB) })
              : file.name
                ? t('attach.undecodable', { name: file.name })
                : t('attach.pasteDecodeFailed');
            showToast(message, 'error');
          },
        );
        setState((prev) => {
          const { accepted, skippedByteBudget, skippedCountLimit } = appendImagesWithinBudget(
            prev.images,
            images,
            maxSingleRequestImages,
            maxTotalBase64Bytes,
          );
          if (skippedByteBudget > 0) {
            const limitMb = Math.max(1, Math.floor(maxTotalBase64Bytes / (1024 * 1024)));
            showToast(t('attach.totalTooLarge', { mb: String(limitMb) }), 'error');
          } else if (skippedCountLimit > 0) {
            showToast(t('attach.maxImages', { limit: String(maxSingleRequestImages) }), 'error');
          }
          return { ...prev, images: [...prev.images, ...accepted] };
        });
      } finally {
        processingRef.current = false;
        setState((prev) => ({ ...prev, processing: false }));
      }
    })();
  };

  const handlePaste = (e: ClipboardEvent) => {
    if (disabled) return;
    const dt = e.clipboardData;
    if (!dt) return;
    let allFiles: File[];
    try {
      allFiles = collectClipboardFiles(dt).filter(isImageFile);
    } catch {
      e.preventDefault();
      showToast(t('attach.pasteDecodeFailed'), 'error');
      return;
    }
    if (!allFiles.length) return;
    e.preventDefault();
    const target = e.target;
    const isTextTarget = target instanceof HTMLTextAreaElement
      || (target instanceof HTMLInputElement && (target.type === 'text' || !target.type));
    const textInsert = isTextTarget
      ? {
          text: dt.getData('text/plain'),
          start: target.selectionStart ?? target.value.length,
          end: target.selectionEnd ?? target.value.length,
        }
      : undefined;
    addImageFiles(allFiles, textInsert);
  };

  const handleDrop = (e: DragEvent) => {
    e.preventDefault();
    setIsDragging(false);
    if (disabled || !e.dataTransfer?.files?.length) return;
    const imageFiles = Array.from(e.dataTransfer.files).filter(isImageFile);
    if (imageFiles.length) addImageFiles(imageFiles);
  };

  const handleFileChange = (e: Event) => {
    const input = e.target as HTMLInputElement;
    if (input.files?.length) {
      const imageFiles = Array.from(input.files).filter(isImageFile);
      if (imageFiles.length) addImageFiles(imageFiles);
    }
    input.value = '';
  };
  const toggleMulti = (label: string) => {
    const next = new Set(state.multiSelected);
    if (next.has(label)) next.delete(label);
    else next.add(label);
    set({ multiSelected: next });
  };

  const otherIndex = q.options.length;
  const otherKeyHint = otherIndex < 9 ? String(otherIndex + 1) : null;

  return (
    <div
      class={`user-input-body${isDragging ? ' is-dragging' : ''}`}
      onPaste={handlePaste}
      onDragOver={(e) => {
        if (disabled) return;
        e.preventDefault();
        setIsDragging(true);
      }}
      onDragLeave={() => setIsDragging(false)}
      onDrop={handleDrop}
    >
      <p class="permission-lead" dir="auto">{q.question}</p>

      {q.mode === 'single' && q.options.length > 0 && (
        <div class="field-group">
          {q.options.map((opt, idx) => (
            <label
              key={opt.label}
              class="user-input-option"
              onClick={(e) => {
                e.preventDefault();
                if (!disabled) {
                  set({ singleSelected: toggleSingleOptionSelection(state.singleSelected, opt.label) });
                }
              }}
            >
              <input
                type="radio"
                name={`uiq-${nameSuffix}`}
                value={opt.label}
                checked={state.singleSelected === opt.label}
                onChange={() => {}}
                disabled={disabled}
              />
              {idx < 9 && (
                <kbd class="user-input-opt-key notranslate" translate={false} aria-hidden="true">
                  {idx + 1}
                </kbd>
              )}
              <span class="user-input-option-body">
                <span class="user-input-option-label" dir="auto">{opt.label}</span>
                {opt.description && <span class="user-input-option-desc" dir="auto">{opt.description}</span>}
              </span>
            </label>
          ))}
          {showOther && (
            <label
              class="user-input-option"
              onClick={(e) => {
                e.preventDefault();
                if (!disabled) {
                  set({ singleSelected: toggleSingleOptionSelection(state.singleSelected, OTHER_OPTION_SENTINEL) });
                }
              }}
            >
              <input
                type="radio"
                name={`uiq-${nameSuffix}`}
                value={OTHER_OPTION_SENTINEL}
                checked={state.singleSelected === OTHER_OPTION_SENTINEL}
                onChange={() => {}}
                disabled={disabled}
              />
              {otherKeyHint && (
                <kbd class="user-input-opt-key notranslate" translate={false} aria-hidden="true">
                  {otherKeyHint}
                </kbd>
              )}
              <span class="user-input-option-body">
                <span class="user-input-option-label" dir="auto">{t('userInput.other')}</span>
              </span>
            </label>
          )}
          {singleOtherActive && (
            <textarea
              ref={freeTextRef}
              class="user-input-textarea"
              dir="auto"
              rows={3}
              value={state.freeText}
              onInput={(e) => set({ freeText: (e.target as HTMLTextAreaElement).value })}
              disabled={disabled}
              placeholder={t('userInput.placeholder')}
            />
          )}
        </div>
      )}

      {q.mode === 'multiple' && q.options.length > 0 && (
        <div class="field-group">
          {q.options.map((opt, idx) => (
            <label key={opt.label} class="user-input-option">
              <input
                type="checkbox"
                value={opt.label}
                checked={state.multiSelected.has(opt.label)}
                onChange={() => toggleMulti(opt.label)}
                disabled={disabled}
              />
              {idx < 9 && (
                <kbd class="user-input-opt-key notranslate" translate={false} aria-hidden="true">
                  {idx + 1}
                </kbd>
              )}
              <span class="user-input-option-body">
                <span class="user-input-option-label" dir="auto">{opt.label}</span>
                {opt.description && <span class="user-input-option-desc" dir="auto">{opt.description}</span>}
              </span>
            </label>
          ))}
          {showOther && (
            <label class="user-input-option">
              <input
                type="checkbox"
                checked={state.otherChecked}
                onChange={() => set({ otherChecked: !state.otherChecked })}
                disabled={disabled}
              />
              {otherKeyHint && (
                <kbd class="user-input-opt-key notranslate" translate={false} aria-hidden="true">
                  {otherKeyHint}
                </kbd>
              )}
              <span class="user-input-option-body">
                <span class="user-input-option-label" dir="auto">{t('userInput.other')}</span>
              </span>
            </label>
          )}
          {multiOtherActive && (
            <textarea
              ref={freeTextRef}
              class="user-input-textarea"
              dir="auto"
              rows={3}
              value={state.freeText}
              onInput={(e) => set({ freeText: (e.target as HTMLTextAreaElement).value })}
              disabled={disabled}
              placeholder={t('userInput.placeholder')}
            />
          )}
        </div>
      )}

      {q.mode === 'text' && (
        <div class="field-group">
          <textarea
            class="user-input-textarea"
            dir="auto"
            rows={4}
            value={state.freeText}
            onInput={(e) => set({ freeText: (e.target as HTMLTextAreaElement).value })}
            disabled={disabled}
            placeholder=""
          />
        </div>
      )}
      <div class="user-input-attachments">
        <input
          ref={fileInputRef}
          type="file"
          accept={ACCEPTED_IMAGE_INPUT_ACCEPT}
          multiple
          style={{ display: 'none' }}
          onChange={handleFileChange}
        />
        <button
          type="button"
          class="user-input-attach-btn"
          disabled={disabled || state.processing}
          onClick={() => fileInputRef.current?.click()}
          title={`${t('attach.image')} (Ctrl+V)`}
          aria-label={t('attach.image')}
        >
          <svg
            width="15"
            height="15"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="1.8"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <rect x="3" y="4" width="18" height="16" rx="2.5" />
            <circle cx="8.5" cy="9.5" r="1.5" />
            <path d="m21 15-4.5-4.5a1.5 1.5 0 0 0-2.12 0L7 18" />
          </svg>
          <kbd class="user-input-attach-kbd notranslate" translate={false}>
            Ctrl+V
          </kbd>
        </button>
      </div>
      <AttachmentTray
        attach={state.images.map((image, index) => ({
          id: String(index),
          kind: 'image' as const,
          image,
        }))}
        disabled={disabled || state.processing}
        onRemove={(id) => {
          if (disabled || state.processing) return;
          const idx = Number(id);
          set({ images: state.images.filter((_, i) => i !== idx) });
        }}
      />
    </div>
  );
}

/** Modal chrome shared by the single card and the batch stepper. */
function CardShell({
  cardRef,
  title,
  children,
  footer,
  closing,
  onClose,
  dock,
  center,
  headerDrag,
  dragOffset,
  sessionBadge,
}: {
  cardRef?: RefObject<HTMLDivElement>;
  title: string;
  children: preact.ComponentChildren;
  footer: preact.ComponentChildren;
  closing: boolean;
  onClose: () => void;
  dock?: boolean;
  center?: boolean;
  headerDrag?: CardHeaderDragProps;
  dragOffset?: DragOffset;
  sessionBadge?: preact.ComponentChildren;
}) {
  const t = useT();
  const { maxSingleRequestImages, imageCompressionMode } = useContextCompactionPrefs();
  const centerTransform =
    center && dragOffset && (dragOffset.x !== 0 || dragOffset.y !== 0)
      ? { transform: `translate(${dragOffset.x}px, ${dragOffset.y}px)` }
      : undefined;
  const headerClass =
    'modal-header permission-header' +
    (headerDrag ? ' is-draggable' : '') +
    (headerDrag?.dragging ? ' is-dragging' : '');
  const card = (
      <div class="modal-card permission-card" ref={cardRef} data-user-input-card="true">
        <div
          class={headerClass}
          title={headerDrag?.title}
          onPointerDown={headerDrag?.onPointerDown}
          onPointerMove={headerDrag?.onPointerMove}
          onPointerUp={headerDrag?.onPointerUp}
          onPointerCancel={headerDrag?.onPointerCancel}
          onDblClick={headerDrag?.onDblClick}
        >
          {headerDrag && (
            <span class="card-drag-grip" aria-hidden="true">
              <svg width="10" height="14" viewBox="0 0 10 14" fill="currentColor">
                <circle cx="2.5" cy="2.5" r="1.25" />
                <circle cx="7.5" cy="2.5" r="1.25" />
                <circle cx="2.5" cy="7" r="1.25" />
                <circle cx="7.5" cy="7" r="1.25" />
                <circle cx="2.5" cy="11.5" r="1.25" />
                <circle cx="7.5" cy="11.5" r="1.25" />
              </svg>
            </span>
          )}
          <span class="permission-logo" aria-hidden="true">
            <svg width="22" height="22" viewBox="0 0 24 24" fill="none">
              <circle cx="12" cy="12" r="9" stroke="currentColor" stroke-width="1.8" />
              <line x1="12" y1="8" x2="12" y2="13" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              <circle cx="12" cy="16" r="0.9" fill="currentColor" />
            </svg>
          </span>
          <h3 class="permission-title">{title}</h3>
          <button
            type="button"
            class="ghost-btn modal-close"
            disabled={closing}
            onClick={onClose}
            aria-label={t('userInput.close')}
            title={t('userInput.close')}
          >
            ×
          </button>
        </div>
        <div class="modal-body">{children}</div>
        <div class="modal-footer permission-footer">{footer}</div>
      </div>
  );
  if (dock) return <div class="notify-card">{card}</div>;
  if (center) {
    return (
      <div class="center-stage">
        <div class="center-stage-stack" style={centerTransform}>
          {sessionBadge}
          {card}
        </div>
      </div>
    );
  }
  return (
    <div
      class="modal-overlay"
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) event.preventDefault();
        event.stopPropagation();
      }}
      onClick={(event) => event.stopPropagation()}
    >
      {card}
    </div>
  );
}

function SingleCard({
  req,
  sessionId,
  onDone,
  onRetired,
  submitAnswer,
  dock,
  center,
  headerDrag,
  dragOffset,
  sessionBadge,
}: UserInputCardProps) {
  const t = useT();
  const { maxSingleRequestImages, imageCompressionMode } = useContextCompactionPrefs();
  const cardRef = useRef<HTMLDivElement>(null);
  const doneRef = useRef(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [state, setStateRaw] = useState<AnswerState>(() => {
    const stored = loadUserInputDraft(sessionId, req);
    return stored ? stepDraftToAnswerState(stored.steps[0]) : emptyAnswerState();
  });

  const setState: Dispatch<StateUpdater<AnswerState>> = (updater) => {
    setStateRaw((prev) => {
      const next = typeof updater === 'function' ? updater(prev) : updater;
      if (!doneRef.current) {
        saveUserInputDraft(sessionId, req, 0, [answerStateToStepDraft(next)]);
      }
      return next;
    });
  };

  const q: UserInputQuestion = {
    header: req.header,
    question: req.question,
    mode: req.mode,
    options: req.options,
    custom: req.custom,
  };
  const stepDraft = answerStateToStepDraft(state);
  const submitDisabled = loading || state.processing || !isStepDraftReady(q, stepDraft);

  async function submit() {
    if (submitDisabled) return;
    setLoading(true);
    setError(null);
    try {
      const result = await submitAnswer({
        request_id: req.request_id,
        ...stepDraftToWireResponse(q, stepDraft),
      });
      if (result.expired) throw new UserInputRetiredError();
      if (!result.accepted) throw new Error('user input response was not accepted');
      doneRef.current = true;
      clearUserInputDraft(sessionId, req);
      onDone();
    } catch (err) {
      handleUserInputSubmitError(err, {
        doneRef,
        sessionId,
        req,
        onRetired,
        onDone,
        setLoading,
        setError,
        fallbackError: t('userInput.error'),
      });
    }
  }
  async function skip() {
    if (loading || state.processing) return;
    setLoading(true);
    setError(null);
    try {
      const result = await submitAnswer({ request_id: req.request_id, ...declinedAnswer() });
      if (result.expired) throw new UserInputRetiredError();
      if (!result.accepted) throw new Error('user input response was not accepted');
      doneRef.current = true;
      clearUserInputDraft(sessionId, req);
      onDone();
    } catch (err) {
      handleUserInputSubmitError(err, {
        doneRef,
        sessionId,
        req,
        onRetired,
        onDone,
        setLoading,
        setError,
        fallbackError: t('userInput.error'),
      });
    }
  }

  useUserInputKeyboard({
    cardRef,
    q,
    setState,
    canSubmitOrNext: !submitDisabled,
    canSkip: !loading && !state.processing,
    canGoBack: false,
    isLastStep: true,
    center,
    dock,
    disabled: loading,
    onSubmitOrNext: () => void submit(),
    onSkip: () => void skip(),
    onBack: () => {},
  });

  return (
    <CardShell
      cardRef={cardRef}
      title={q.header}
      dock={dock}
      center={center}
      headerDrag={headerDrag}
      dragOffset={dragOffset}
      sessionBadge={sessionBadge}
      closing={loading}
      onClose={() => void skip()}
      footer={
        <>
          <button
            type="button"
            class="btn"
            disabled={loading || state.processing}
            onClick={skip}
            title={`${t('userInput.skip')} (Esc)`}
          >
            <span>{t('userInput.skip')}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Esc
            </span>
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={submitDisabled}
            onClick={submit}
            title={`${t('userInput.submit')} (Ctrl+Enter)`}
          >
            <span>{t('userInput.submit')}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Ctrl + Enter
            </span>
          </button>
        </>
      }
    >
      <QuestionBody q={q} nameSuffix={String(req.request_id)} state={state} setState={setState} disabled={loading} />
      {error && <p class="user-input-error">{error}</p>}
    </CardShell>
  );
}

function BatchCard({
  req,
  sessionId,
  onDone,
  onRetired,
  submitAnswer,
  dock,
  center,
  headerDrag,
  dragOffset,
  sessionBadge,
}: UserInputCardProps) {
  const t = useT();
  const { maxSingleRequestImages, imageCompressionMode } = useContextCompactionPrefs();
  const qs = req.questions as UserInputQuestion[];
  const cardRef = useRef<HTMLDivElement>(null);
  const doneRef = useRef(false);

  const [initialDraft] = useState(() => loadUserInputDraft(sessionId, req));
  const [step, setStep] = useState<number>(() =>
    initialDraft ? Math.max(0, Math.min(qs.length - 1, initialDraft.step)) : 0,
  );
  const [steps, setSteps] = useState<UserInputStepDraft[]>(() =>
    initialDraft
      ? qs.map((_, i) => initialDraft.steps[i] ?? emptyStepDraft())
      : qs.map(emptyStepDraft),
  );
  const [state, setStateRaw] = useState<AnswerState>(() =>
    stepDraftToAnswerState(
      initialDraft ? (initialDraft.steps[Math.max(0, Math.min(qs.length - 1, initialDraft.step))] ?? emptyStepDraft()) : emptyStepDraft(),
    ),
  );
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const stepRef = useRef(step);
  stepRef.current = step;
  const stepsRef = useRef(steps);
  stepsRef.current = steps;
  const stateRef = useRef(state);
  stateRef.current = state;

  const setState: Dispatch<StateUpdater<AnswerState>> = (updater) => {
    const next = typeof updater === 'function' ? updater(stateRef.current) : updater;
    stateRef.current = next;
    const curStep = stepRef.current;
    const nextSteps = stepsRef.current.slice();
    nextSteps[curStep] = answerStateToStepDraft(next, false);
    stepsRef.current = nextSteps;
    setStateRaw(next);
    setSteps(nextSteps);
    if (!doneRef.current) {
      saveUserInputDraft(sessionId, req, curStep, nextSteps);
    }
  };

  const q = qs[step];
  const isLast = step === qs.length - 1;

  function goToStep(nextSteps: UserInputStepDraft[], target: number) {
    // 翻页时清理仍停留在页脚按钮上的焦点，避免后续在最后一题按回车误触旧按钮。
    if (
      typeof document !== 'undefined' &&
      document.activeElement instanceof HTMLButtonElement &&
      cardRef.current?.contains(document.activeElement)
    ) {
      document.activeElement.blur();
    }
    stepRef.current = target;
    stepsRef.current = nextSteps;
    const targetState = stepDraftToAnswerState(nextSteps[target]);
    stateRef.current = targetState;
    setSteps(nextSteps);
    setStep(target);
    setStateRaw(targetState);
    if (!doneRef.current) {
      saveUserInputDraft(sessionId, req, target, nextSteps);
    }
  }

  async function postAll(allSteps: UserInputStepDraft[]) {
    setLoading(true);
    setError(null);
    try {
      const responses = qs.map((question, idx) => stepDraftToWireResponse(question, allSteps[idx]));
      const result = await submitAnswer({ request_id: req.request_id, responses });
      if (result.expired) throw new UserInputRetiredError();
      if (!result.accepted) throw new Error('user input response was not accepted');
      doneRef.current = true;
      clearUserInputDraft(sessionId, req);
      onDone();
    } catch (err) {
      handleUserInputSubmitError(err, {
        doneRef,
        sessionId,
        req,
        onRetired,
        onDone,
        setLoading,
        setError,
        fallbackError: t('userInput.error'),
      });
    }
  }

  function next() {
    if (loading || state.processing) return;
    const nextSteps = stepsRef.current.slice();
    nextSteps[step] = answerStateToStepDraft(state, false);
    if (isLast) {
      stepsRef.current = nextSteps;
      setSteps(nextSteps);
      void postAll(nextSteps);
    } else {
      goToStep(nextSteps, step + 1);
    }
  }
  function back() {
    if (loading || state.processing || step === 0) return;
    // Preserve the current step's full draft (including unsubmitted partial text or
    // attached images) instead of discarding unready input on Back.
    const nextSteps = stepsRef.current.slice();
    const curWasDeclined = Boolean(nextSteps[step]?.declined);
    const hasEdit =
      state.singleSelected !== null ||
      state.multiSelected.size > 0 ||
      state.otherChecked ||
      state.freeText.length > 0 ||
      state.images.length > 0;
    nextSteps[step] = answerStateToStepDraft(state, !hasEdit && curWasDeclined);
    goToStep(nextSteps, step - 1);
  }
  function skipCurrent() {
    if (loading || state.processing) return;
    const nextSteps = stepsRef.current.slice();
    nextSteps[step] = { ...emptyStepDraft(), declined: true };
    if (isLast) {
      stepsRef.current = nextSteps;
      setSteps(nextSteps);
      void postAll(nextSteps);
    } else {
      goToStep(nextSteps, step + 1);
    }
  }
  async function skipAll() {
    if (loading || state.processing) return;
    setLoading(true);
    setError(null);
    try {
      const result = await submitAnswer({ request_id: req.request_id, responses: qs.map(declinedAnswer) });
      if (result.expired) throw new UserInputRetiredError();
      if (!result.accepted) throw new Error('user input response was not accepted');
      doneRef.current = true;
      clearUserInputDraft(sessionId, req);
      onDone();
    } catch (err) {
      handleUserInputSubmitError(err, {
        doneRef,
        sessionId,
        req,
        onRetired,
        onDone,
        setLoading,
        setError,
        fallbackError: t('userInput.error'),
      });
    }
  }

  const nextDisabled = loading || state.processing || !isStepDraftReady(q, answerStateToStepDraft(state));
  const maxStepBase64Bytes = resolveMaxStepImageBytes(steps, step);

  useUserInputKeyboard({
    cardRef,
    q,
    setState,
    canSubmitOrNext: !nextDisabled,
    canSkip: !loading && !state.processing,
    canGoBack: step > 0,
    isLastStep: isLast,
    center,
    dock,
    disabled: loading,
    onSubmitOrNext: next,
    onSkip: skipCurrent,
    onBack: back,
  });

  return (
    <CardShell
      cardRef={cardRef}
      title={`${q.header} (${step + 1}/${qs.length})`}
      dock={dock}
      center={center}
      headerDrag={headerDrag}
      dragOffset={dragOffset}
      sessionBadge={sessionBadge}
      closing={loading}
      onClose={() => void skipAll()}
      footer={
        <>
          <button type="button" class="btn user-input-skip-all" disabled={loading || state.processing} onClick={skipAll}>
            {t('userInput.skipAll')}
          </button>
          {step > 0 && (
            <button
              type="button"
              class="btn"
              disabled={loading || state.processing}
              onClick={back}
              title={`${t('userInput.prevQuestion')} (Ctrl+- / Ctrl+')`}
              aria-label={t('userInput.prevQuestion')}
            >
              <span>←</span>
              <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
                {"Ctrl + - / '"}
              </span>
            </button>
          )}
          <button
            type="button"
            class="btn"
            disabled={loading || state.processing}
            onClick={skipCurrent}
            title={`${t('userInput.skipQuestion')} (Esc)`}
          >
            <span>{t('userInput.skipQuestion')}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              Esc
            </span>
          </button>
          <button
            type="button"
            class="btn btn-primary"
            disabled={nextDisabled}
            onClick={next}
            title={isLast ? `${t('userInput.submit')} (Ctrl+Enter)` : `${t('userInput.nextQuestion')} (Enter)`}
            aria-label={isLast ? undefined : t('userInput.nextQuestion')}
          >
            <span>{isLast ? t('userInput.submit') : '→'}</span>
            <span class="save-shortcut-hint notranslate" translate={false} aria-hidden="true">
              {isLast ? 'Ctrl + Enter' : 'Enter'}
            </span>
          </button>
        </>
      }
    >
      <QuestionBody
        q={q}
        nameSuffix={`${req.request_id}-${step}`}
        state={state}
        setState={setState}
        disabled={loading}
        maxTotalBase64Bytes={maxStepBase64Bytes}
      />
      {error && <p class="user-input-error">{error}</p>}
    </CardShell>
  );
}

export function UserInputCard({
  req,
  sessionId,
  onDone,
  onRetired,
  submitAnswer,
  dock,
  center,
  headerDrag,
  dragOffset,
  sessionBadge,
}: UserInputCardProps) {
  const isBatch = isUserInputBatch(req);
  return isBatch
    ? (
      <BatchCard
        req={req}
        sessionId={sessionId}
        onDone={onDone}
        onRetired={onRetired}
        submitAnswer={submitAnswer}
        dock={dock}
        center={center}
        headerDrag={headerDrag}
        dragOffset={dragOffset}
        sessionBadge={sessionBadge}
      />
    )
    : (
      <SingleCard
        req={req}
        sessionId={sessionId}
        onDone={onDone}
        onRetired={onRetired}
        submitAnswer={submitAnswer}
        dock={dock}
        center={center}
        headerDrag={headerDrag}
        dragOffset={dragOffset}
        sessionBadge={sessionBadge}
      />
    );
}
