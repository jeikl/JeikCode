import type { ImageData, UserInputQuestion, UserInputRequestEvent, UserInputResponseBody } from '../api';
import { imageBase64Bytes, MAX_TOTAL_IMAGE_BASE64_BYTES } from './attachments.ts';

function isBatchRequest(req: UserInputRequestEvent): boolean {
  return Array.isArray(req.questions) && req.questions.length > 0;
}

export const OTHER_OPTION_SENTINEL = '__other__';
export const STORAGE_KEY_USER_INPUT_DRAFT_PREFIX = 'jeikcode:user_input_draft:';
export const BATCH_MAX_TOTAL_IMAGE_BASE64_BYTES = 24 * 1024 * 1024;

export interface UserInputStepDraft {
  singleSelected: string | null;
  multiSelected: string[];
  otherChecked: boolean;
  freeText: string;
  images?: ImageData[];
  /** True when the user explicitly skipped this step via "Skip question". */
  declined?: boolean;
}

export interface UserInputAnswerState {
  singleSelected: string | null;
  multiSelected: Set<string>;
  otherChecked: boolean;
  freeText: string;
  images: ImageData[];
  processing: boolean;
}

export interface StoredUserInputDraft {
  requestId: number;
  fingerprint: string;
  step: number;
  steps: UserInputStepDraft[];
}

const memoryDraftStore = new Map<string, StoredUserInputDraft>();

export function emptyStepDraft(): UserInputStepDraft {
  return {
    singleSelected: null,
    multiSelected: [],
    otherChecked: false,
    freeText: '',
  };
}

export function emptyAnswerState(): UserInputAnswerState {
  return {
    singleSelected: null,
    multiSelected: new Set(),
    otherChecked: false,
    freeText: '',
    images: [],
    processing: false,
  };
}

export function answerStateToStepDraft(
  state: UserInputAnswerState,
  declined = false,
): UserInputStepDraft {
  return {
    singleSelected: state.singleSelected,
    multiSelected: Array.from(state.multiSelected),
    otherChecked: state.otherChecked,
    freeText: state.freeText,
    ...(state.images.length > 0 ? { images: state.images.slice() } : {}),
    ...(declined ? { declined: true } : {}),
  };
}

export function stepDraftToAnswerState(draft?: UserInputStepDraft | null): UserInputAnswerState {
  if (!draft) return emptyAnswerState();
  return {
    singleSelected: draft.singleSelected ?? null,
    multiSelected: new Set(Array.isArray(draft.multiSelected) ? draft.multiSelected : []),
    otherChecked: Boolean(draft.otherChecked),
    freeText: typeof draft.freeText === 'string' ? draft.freeText : '',
    images: Array.isArray(draft.images) ? draft.images.slice() : [],
    processing: false,
  };
}

export function isStepDraftReady(q: UserInputQuestion, draft?: UserInputStepDraft | null): boolean {
  if (!draft) return false;
  if (draft.images && draft.images.length > 0) return true;
  if (q.mode === 'text') return (draft.freeText || '').trim() !== '';
  if (q.mode === 'single') {
    if (draft.singleSelected === null) return false;
    if (draft.singleSelected === OTHER_OPTION_SENTINEL) {
      return (draft.freeText || '').trim() !== '';
    }
    return true;
  }
  return (
    (draft.multiSelected && draft.multiSelected.length > 0) ||
    (Boolean(draft.otherChecked) && (draft.freeText || '').trim() !== '')
  );
}

export function stepDraftToWireResponse(
  q: UserInputQuestion,
  draft?: UserInputStepDraft | null,
): UserInputResponseBody {
  if (!draft || draft.declined || !isStepDraftReady(q, draft)) {
    return { declined: true, selected: [], text: null };
  }
  const images = draft.images && draft.images.length > 0 ? { images: draft.images } : {};
  if (q.mode === 'text') {
    return { declined: false, selected: [], text: draft.freeText || null, ...images };
  }
  if (q.mode === 'single') {
    const chosen =
      draft.singleSelected === OTHER_OPTION_SENTINEL
        ? draft.freeText.trim()
          ? [draft.freeText.trim()]
          : []
        : draft.singleSelected
          ? [draft.singleSelected]
          : [];
    return { declined: false, selected: chosen, text: null, ...images };
  }
  const chosen = [...(draft.multiSelected || [])];
  if (draft.otherChecked && draft.freeText.trim()) {
    chosen.push(draft.freeText.trim());
  }
  return { declined: false, selected: chosen, text: null, ...images };
}

export function resolveMaxStepImageBytes(
  steps: ReadonlyArray<UserInputStepDraft>,
  activeStep: number,
): number {
  const otherStepsBytes = steps.reduce(
    (sum, item, idx) =>
      idx === activeStep || !item.images?.length ? sum : sum + imageBase64Bytes(item.images),
    0,
  );
  return Math.min(
    MAX_TOTAL_IMAGE_BASE64_BYTES,
    Math.max(0, BATCH_MAX_TOTAL_IMAGE_BASE64_BYTES - otherStepsBytes),
  );
}

export function computeUserInputFingerprint(req: UserInputRequestEvent): string {
  const canonical = isBatchRequest(req)
    ? req.questions!.map((q) => ({
        h: q.header,
        q: q.question,
        m: q.mode,
        c: q.custom ?? true,
        o: q.options.map((opt) => opt.label),
      }))
    : {
        h: req.header,
        q: req.question,
        m: req.mode,
        c: req.custom ?? true,
        o: (req.options || []).map((opt) => opt.label),
      };
  const json = JSON.stringify(canonical);
  let hash = 0x811c9dc5;
  for (let i = 0; i < json.length; i++) {
    hash ^= json.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, '0');
}

function normalizeScopeSessionId(
  sessionId: string | null | undefined,
  req: Pick<UserInputRequestEvent, 'session_id'>,
): string {
  const raw = (sessionId || req.session_id || 'live').trim();
  return raw || 'live';
}

export function getUserInputDraftStorageKey(
  sessionId: string | null | undefined,
  req: Pick<UserInputRequestEvent, 'session_id'>,
): string {
  return `${STORAGE_KEY_USER_INPUT_DRAFT_PREFIX}${normalizeScopeSessionId(sessionId, req)}`;
}

function getMemoryDraftKey(
  sessionId: string | null | undefined,
  req: UserInputRequestEvent,
  fingerprint: string,
): string {
  return `${normalizeScopeSessionId(sessionId, req)}::${req.request_id}::${fingerprint}`;
}

function stepDraftHasContent(step: UserInputStepDraft): boolean {
  return Boolean(
    step.declined ||
      step.singleSelected !== null ||
      (step.multiSelected && step.multiSelected.length > 0) ||
      step.otherChecked ||
      (step.freeText && step.freeText.length > 0) ||
      (step.images && step.images.length > 0),
  );
}

function normalizeStoredDraft(
  parsed: unknown,
  req: UserInputRequestEvent,
  expectedFp: string,
): StoredUserInputDraft | null {
  if (!parsed || typeof parsed !== 'object') return null;
  const obj = parsed as Partial<StoredUserInputDraft>;
  if (obj.requestId !== req.request_id || obj.fingerprint !== expectedFp) return null;
  const totalSteps = isBatchRequest(req) ? req.questions!.length : 1;
  const rawSteps = Array.isArray(obj.steps) ? obj.steps : [];
  const steps: UserInputStepDraft[] = [];
  for (let i = 0; i < totalSteps; i++) {
    const item = rawSteps[i];
    if (!item || typeof item !== 'object') {
      steps.push(emptyStepDraft());
      continue;
    }
    steps.push({
      singleSelected: typeof item.singleSelected === 'string' ? item.singleSelected : null,
      multiSelected: Array.isArray(item.multiSelected) ? item.multiSelected.map(String) : [],
      otherChecked: Boolean(item.otherChecked),
      freeText: typeof item.freeText === 'string' ? item.freeText : '',
      ...(Array.isArray(item.images) && item.images.length > 0
        ? { images: item.images.slice() }
        : {}),
      ...(item.declined ? { declined: true } : {}),
    });
  }
  const step =
    typeof obj.step === 'number' && Number.isFinite(obj.step)
      ? Math.max(0, Math.min(totalSteps - 1, Math.trunc(obj.step)))
      : 0;
  return {
    requestId: req.request_id,
    fingerprint: expectedFp,
    step,
    steps,
  };
}

export function loadUserInputDraft(
  sessionId: string | null | undefined,
  req: UserInputRequestEvent,
): StoredUserInputDraft | null {
  const fp = computeUserInputFingerprint(req);
  const memKey = getMemoryDraftKey(sessionId, req, fp);
  const inMem = memoryDraftStore.get(memKey);
  if (inMem) {
    const normalized = normalizeStoredDraft(inMem, req, fp);
    if (normalized) return normalized;
  }
  if (typeof window === 'undefined') return null;
  try {
    const key = getUserInputDraftStorageKey(sessionId, req);
    const raw = window.localStorage?.getItem(key) || window.sessionStorage?.getItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    const normalized = normalizeStoredDraft(parsed, req, fp);
    if (normalized) {
      memoryDraftStore.set(memKey, normalized);
    }
    return normalized;
  } catch {
    return null;
  }
}

export function saveUserInputDraft(
  sessionId: string | null | undefined,
  req: UserInputRequestEvent,
  step: number,
  steps: ReadonlyArray<UserInputStepDraft>,
): void {
  const fp = computeUserInputFingerprint(req);
  const memKey = getMemoryDraftKey(sessionId, req, fp);
  const storageKey = getUserInputDraftStorageKey(sessionId, req);

  const hasData = step > 0 || steps.some(stepDraftHasContent);
  if (!hasData) {
    memoryDraftStore.delete(memKey);
    if (typeof window !== 'undefined') {
      try {
        window.localStorage?.removeItem(storageKey);
        window.sessionStorage?.removeItem(storageKey);
      } catch {}
    }
    return;
  }

  const totalSteps = isBatchRequest(req) ? req.questions!.length : 1;
  const clampedStep = Math.max(0, Math.min(totalSteps - 1, Math.trunc(step)));
  const payload: StoredUserInputDraft = {
    requestId: req.request_id,
    fingerprint: fp,
    step: clampedStep,
    steps: steps.map((s) => ({
      singleSelected: s.singleSelected,
      multiSelected: [...s.multiSelected],
      otherChecked: Boolean(s.otherChecked),
      freeText: s.freeText,
      ...(s.images && s.images.length > 0 ? { images: s.images.slice() } : {}),
      ...(s.declined ? { declined: true } : {}),
    })),
  };

  // Preserve full images in memory even if browser web storage hits quota limits.
  memoryDraftStore.set(memKey, payload);

  if (typeof window === 'undefined') return;
  try {
    const serialized = JSON.stringify(payload);
    window.localStorage?.setItem(storageKey, serialized);
    window.sessionStorage?.setItem(storageKey, serialized);
  } catch {
    // Fallback to text/option selections when embedded images exceed localStorage quota.
    try {
      const compact: StoredUserInputDraft = {
        ...payload,
        steps: payload.steps.map(({ images: _omit, ...rest }) => rest),
      };
      const serialized = JSON.stringify(compact);
      window.localStorage?.setItem(storageKey, serialized);
      window.sessionStorage?.setItem(storageKey, serialized);
    } catch {}
  }
}

export function clearUserInputDraft(
  sessionId: string | null | undefined,
  req: UserInputRequestEvent,
): void {
  const fp = computeUserInputFingerprint(req);
  memoryDraftStore.delete(getMemoryDraftKey(sessionId, req, fp));
  if (typeof window === 'undefined') return;
  try {
    const storageKey = getUserInputDraftStorageKey(sessionId, req);
    window.localStorage?.removeItem(storageKey);
    window.sessionStorage?.removeItem(storageKey);
  } catch {}
}

export interface KeyEventLike {
  key: string;
  code?: string;
  keyCode?: number;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  shiftKey?: boolean;
  isComposing?: boolean;
}

/** Whether pressing digits should type text instead of triggering numeric option selection. */
export function isTextEditingTarget(target: EventTarget | null): boolean {
  if (!target || typeof target !== 'object') return false;
  const el = target as { tagName?: string; type?: string; isContentEditable?: boolean };
  if (el.isContentEditable) return true;
  const tag = (el.tagName || '').toUpperCase();
  if (tag === 'TEXTAREA') return true;
  if (tag === 'INPUT') {
    const t = (el.type || 'text').toLowerCase();
    return t !== 'radio' && t !== 'checkbox' && t !== 'button' && t !== 'submit' && t !== 'file';
  }
  return false;
}

/** Maps numeric keys 1..9 to an option index (0-based) or 'other'. */
export function resolveUserInputOptionIndex(
  event: KeyEventLike,
  optionCount: number,
  showOther: boolean,
  inTextInput: boolean,
): number | 'other' | null {
  if (inTextInput) return null;
  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing || event.keyCode === 229) return null;
  if (!/^[1-9]$/.test(event.key)) return null;
  const idx = Number(event.key) - 1;
  if (idx < optionCount) return idx;
  if (showOther && idx === optionCount) return 'other';
  return null;
}

export type UserInputActionShortcut = 'next' | 'submit' | 'prev' | 'prev_blocked' | 'skip' | null;

/** Resolves global keyboard shortcuts for the active UserInputCard. */
export function resolveUserInputActionShortcut(
  event: KeyEventLike,
  opts: { canGoBack: boolean; isLastStep: boolean; inTextInput?: boolean },
): UserInputActionShortcut {
  if (event.isComposing || event.keyCode === 229) return null;
  const mod = Boolean(event.ctrlKey || event.metaKey);

  // Esc 统一跳过当前题目（单题直接跳过，多题为跳过本题）。
  if (!mod && !event.altKey && !event.shiftKey && event.key === 'Escape') {
    return 'skip';
  }

  // 非最后一题按 Enter 进入下一题（但在文本框内保留换行，避免劫持 Other 输入）；
  // 最后一题或单题仅接受 Ctrl+Enter 提交（Shift+Enter 保留换行）。
  if (event.key === 'Enter' && !event.altKey && !event.shiftKey) {
    if (!opts.isLastStep && !mod) {
      return opts.inTextInput ? null : 'next';
    }
    if (opts.isLastStep && mod) {
      return 'submit';
    }
    return null;
  }

  // 上一题同时兼容 Ctrl+-（含主键盘与小键盘减号）和 Ctrl+'，并在首题/单题屏蔽浏览器缩放。
  const isPrevKey =
    event.code === 'Minus' ||
    event.code === 'NumpadSubtract' ||
    event.code === 'Quote' ||
    event.key === '-' ||
    event.key === '－' ||
    event.key === 'Subtract' ||
    event.key === "'" ||
    event.key === '’' ||
    event.key === '‘';
  if (mod && !event.altKey && !event.shiftKey && isPrevKey) {
    return opts.canGoBack ? 'prev' : 'prev_blocked';
  }

  return null;
}

/** Toggles a single-choice option (repeating the active option clears it so the user can skip). */
export function toggleSingleOptionSelection(current: string | null, next: string | null): string | null {
  if (next === null) return current;
  return current === next ? null : next;
}
