import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import { AlertTriangle } from 'lucide-react';
import {
  formatCodeContent,
  highlightJsonc,
  highlightPrompt,
  stripJsonComments,
} from '../lib/codeHighlight';
import {
  createEditorUndoState,
  pushEditorUndoState,
  stepEditorUndoState,
} from '../lib/promptsSync';
import { useT } from '../settings';

export interface PromptCodeEditorProps {
  value: string;
  onChange?: (next: string) => void;
  mode: 'prompt' | 'json' | 'markdown';
  readOnly?: boolean;
  protectedPhrases?: string[];
  atomicVariables?: boolean;
  onVariableCopy?: (token: string) => void;
  placeholder?: string;
  minHeight?: number;
  maxHeight?: number;
  title?: string;
  allowFullscreen?: boolean;
  class?: string;
}

function LockIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="3" y="11" width="18" height="11" rx="2" ry="2" />
      <path d="M7 11V7a5 5 0 0 1 10 0v4" />
    </svg>
  );
}

function MaximizeIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="15 3 21 3 21 9" />
      <polyline points="9 21 3 21 3 15" />
      <line x1="21" y1="3" x2="14" y2="10" />
      <line x1="3" y1="21" x2="10" y2="14" />
    </svg>
  );
}

function MinimizeIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="4 14 10 14 10 20" />
      <polyline points="20 10 14 10 14 4" />
      <line x1="14" y1="10" x2="21" y2="3" />
      <line x1="3" y1="21" x2="10" y2="14" />
    </svg>
  );
}

function FormatIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5a2 2 0 0 0 2 2h1" />
      <path d="M16 3h1a2 2 0 0 1 2 2v5a2 2 0 0 0 2 2 2 2 0 0 0-2 2v5a2 2 0 0 1-2 2h-1" />
    </svg>
  );
}

/**
 * 根据换行与长行软折行估算编辑器所需理想高度（保证尾行完整展示不被裁剪）。
 */
function estimateIdealHeight(text: string, minHeight: number, maxHeight: number): number {
  const rawLines = (text || '').split('\n');
  let visualLines = 1;
  for (const line of rawLines) {
    visualLines += Math.max(1, Math.ceil(Math.max(1, line.length) / 72));
  }
  const ideal = visualLines * 21 + 32;
  return Math.min(maxHeight, Math.max(minHeight, ideal));
}

/**
 * 将已高亮的 HTML 中的受保护静态标签（仅在非 HTML 标签文本节点内）包上浅色锁定标记。
 */
function markProtectedPhrasesInHtml(html: string, phrases: string[]): string {
  if (!phrases.length) return html;
  const escaped = phrases.map((p) => p.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  const re = new RegExp(`(${escaped.join('|')})`, 'g');
  const parts = html.split(/(<[^>]+>)/g);
  return parts
    .map((chunk, idx) =>
      idx % 2 === 1 ? chunk : chunk.replace(re, '<span class="hl-locked-prefix">$1</span>'),
    )
    .join('');
}

interface ProtectedSpan {
  start: number;
  end: number;
  text: string;
  kind: 'phrase' | 'var';
}

function collectProtectedSpans(
  text: string,
  protectedPhrases: string[],
  atomicVariables: boolean,
): ProtectedSpan[] {
  const spans: ProtectedSpan[] = [];
  for (const phrase of protectedPhrases) {
    if (!phrase) continue;
    let from = 0;
    while (from <= text.length) {
      const idx = text.indexOf(phrase, from);
      if (idx < 0) break;
      spans.push({ start: idx, end: idx + phrase.length, text: phrase, kind: 'phrase' });
      from = idx + phrase.length;
    }
  }
  if (atomicVariables) {
    const varRe = /\{\{[a-zA-Z_][\w.-]*\}\}/g;
    let m: RegExpExecArray | null;
    while ((m = varRe.exec(text)) !== null) {
      const start = m.index;
      const end = start + m[0].length;
      if (!spans.some((s) => start < s.end && end > s.start)) {
        spans.push({ start, end, text: m[0], kind: 'var' });
      }
    }
  }
  spans.sort((a, b) => a.start - b.start);
  return spans;
}

function countOccurrences(haystack: string, needle: string): number {
  if (!needle) return 0;
  let count = 0;
  let idx = 0;
  while ((idx = haystack.indexOf(needle, idx)) >= 0) {
    count++;
    idx += needle.length;
  }
  return count;
}

async function copyTextSafe(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const tmp = document.createElement('textarea');
    tmp.value = text;
    tmp.style.position = 'fixed';
    tmp.style.opacity = '0';
    document.body.appendChild(tmp);
    tmp.select();
    document.execCommand('copy');
    document.body.removeChild(tmp);
  }
}

/**
 * 双层高亮 + 自动软换行大尺寸编辑器：支持 Prompt（XML 标签解析/模板变量/Markdown）与 JSON/JSONC，
 * 并可选支持模板变量点击整体复制/整体移动与静态前缀标签不可编辑保护。
 */
export function PromptCodeEditor({
  value,
  onChange,
  mode,
  readOnly = false,
  protectedPhrases = [],
  atomicVariables = false,
  onVariableCopy,
  placeholder,
  minHeight = 200,
  maxHeight = 460,
  title,
  allowFullscreen = true,
  class: className,
}: PromptCodeEditorProps) {
  const t = useT();
  const [fullscreen, setFullscreen] = useState(false);
  const [heightPx, setHeightPx] = useState<number>(() =>
    estimateIdealHeight(value, minHeight, maxHeight),
  );
  const taRef = useRef<HTMLTextAreaElement>(null);
  const lastSelRef = useRef<{ start: number; end: number }>({ start: 0, end: 0 });
  const composingRef = useRef(false);
  const copyToastTimerRef = useRef<number | null>(null);
  const undoStateRef = useRef(createEditorUndoState(value || ''));
  const applyingUndoRef = useRef(false);

  useEffect(() => {
    if (applyingUndoRef.current) {
      applyingUndoRef.current = false;
      return;
    }
    const ta = taRef.current;
    const selStart = ta ? (ta.selectionStart ?? lastSelRef.current.start) : lastSelRef.current.start;
    const selEnd = ta ? (ta.selectionEnd ?? lastSelRef.current.end) : lastSelRef.current.end;
    undoStateRef.current = pushEditorUndoState(undoStateRef.current, value || '', selStart, selEnd);
  }, [value]);

  const applyHistoryStep = (delta: -1 | 1) => {
    if (readOnly || !onChange) return;
    const { nextState, entry } = stepEditorUndoState(undoStateRef.current, delta);
    if (!entry) return;
    undoStateRef.current = nextState;
    applyingUndoRef.current = true;
    onChange(entry.value);
    requestAnimationFrame(() => {
      const ta = taRef.current;
      if (!ta) return;
      const len = entry.value.length;
      const s = Math.min(entry.selStart, len);
      const end = Math.min(entry.selEnd, len);
      ta.focus();
      ta.setSelectionRange(s, end);
      lastSelRef.current = { start: s, end };
    });
  };

  useEffect(() => {
    return () => {
      if (copyToastTimerRef.current) window.clearTimeout(copyToastTimerRef.current);
    };
  }, []);

  const protectedSpans = useMemo(
    () => collectProtectedSpans(value || '', protectedPhrases, atomicVariables),
    [value, protectedPhrases, atomicVariables],
  );

  const highlightedHtml = useMemo(() => {
    const src = value || '';
    let html = mode === 'json' ? highlightJsonc(src) : highlightPrompt(src);
    if (mode !== 'json' && protectedPhrases.length > 0) {
      html = markProtectedPhrasesInHtml(html, protectedPhrases);
    }
    // 末尾补零宽换行对齐空行高度
    return html.endsWith('\n') ? `${html}\u200b` : html;
  }, [value, mode, protectedPhrases]);

  const jsonValidation = useMemo(() => {
    if (mode !== 'json') return null;
    try {
      JSON.parse(stripJsonComments(value || '{}'));
      return { valid: true as const, error: '' };
    } catch (err: any) {
      return { valid: false as const, error: err?.message || 'Invalid JSON' };
    }
  }, [value, mode]);

  // 自动根据内容（含软换行）撑开高度，避免尾行被底边裁剪
  useEffect(() => {
    const ideal = estimateIdealHeight(value, minHeight, maxHeight);
    setHeightPx((prev) => (readOnly ? ideal : Math.max(prev, ideal)));
  }, [value, minHeight, maxHeight, readOnly]);

  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        setFullscreen(false);
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [fullscreen]);

  const handleFormatJson = () => {
    if (readOnly || !onChange || mode !== 'json') return;
    onChange(formatCodeContent(value, 'mcp.json'));
  };

  const renderBody = (isModal: boolean) => (
    <div
      class={
        'prompt-editor-shell' +
        (readOnly ? ' is-readonly' : '') +
        (isModal ? ' is-fullscreen' : '') +
        (className ? ' ' + className : '')
      }
    >
      {/* JSON 仅在语法错误时显示校验提示栏；其余状态与 Prompt/Markdown 一致直接进入编辑区 */}
      {mode === 'json' && jsonValidation && !jsonValidation.valid && (
        <div class="prompt-editor-bar">
          <div class="prompt-editor-meta">
            <span
              class="prompt-status-pill is-error"
              title={jsonValidation.error || 'JSON'}
            >
              <AlertTriangle size={12} strokeWidth={2} aria-hidden="true" />
              <span>{jsonValidation.error}</span>
            </span>
          </div>
        </div>
      )}

      {(readOnly || (mode === 'json' && !readOnly) || (allowFullscreen && !isModal)) && (
        <div class="prompt-editor-float-actions">
          {readOnly && (
            <span
              class="prompt-lock-badge"
              title={t('settings.lockedReadonly')}
              aria-label={t('settings.lockedReadonly')}
            >
              <LockIcon />
            </span>
          )}
          {mode === 'json' && !readOnly && (
            <button
              type="button"
              class="prompt-icon-btn"
              onClick={handleFormatJson}
              title={t('editor.format')}
              aria-label={t('editor.format')}
            >
              <FormatIcon />
            </button>
          )}
          {allowFullscreen && !isModal && (
            <button
              type="button"
              class="prompt-icon-btn"
              onClick={() => setFullscreen(true)}
              title={t('diagram.fullscreen')}
              aria-label={t('diagram.fullscreen')}
            >
              <MaximizeIcon />
            </button>
          )}
        </div>
      )}

      {/* 单滚动容器 + CSS Grid 同格叠加，避免 textarea 独立滚动合成层在暗色主题下残留绘制伪影 */}
      <div
        class="prompt-editor-stage"
        style={isModal ? undefined : { height: `${heightPx}px`, minHeight: `${minHeight}px` }}
      >
        <div class="prompt-editor-grid">
          <pre class="prompt-editor-highlight" aria-hidden="true">
            <code dangerouslySetInnerHTML={{ __html: highlightedHtml }} />
          </pre>
          <textarea
            ref={taRef}
            rows={1}
            class="prompt-editor-textarea"
            value={value}
            readOnly={readOnly}
            placeholder={placeholder}
            wrap="soft"
            spellcheck={false}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={(e) => {
              composingRef.current = false;
              if (readOnly || !onChange) return;
              const ta = e.currentTarget;
              const raw = ta.value;
              if (protectedPhrases.length > 0) {
                for (const phrase of protectedPhrases) {
                  if (countOccurrences(raw, phrase) < countOccurrences(value || '', phrase)) {
                    const cur = lastSelRef.current.start;
                    ta.value = value || '';
                    ta.setSelectionRange(cur, cur);
                    return;
                  }
                }
              }
              lastSelRef.current = {
                start: ta.selectionStart ?? raw.length,
                end: ta.selectionEnd ?? raw.length,
              };
              onChange(raw);
            }}
          onMouseUp={(e) => {
            const ta = e.currentTarget;
            const s = ta.selectionStart ?? 0;
            const end = ta.selectionEnd ?? s;
            lastSelRef.current = { start: s, end };
            if (s !== end || protectedSpans.length === 0) return;

            for (const sp of protectedSpans) {
              if (s > sp.start && s < sp.end) {
                if (sp.kind === 'var') {
                  ta.setSelectionRange(sp.start, sp.end);
                  lastSelRef.current = { start: sp.start, end: sp.end };
                  void copyTextSafe(sp.text);
                  onVariableCopy?.(sp.text);
                } else {
                  const snap = s - sp.start <= sp.end - s ? sp.start : sp.end;
                  ta.setSelectionRange(snap, snap);
                  lastSelRef.current = { start: snap, end: snap };
                }
                break;
              }
            }
          }}
          onSelect={(e) => {
            const ta = e.currentTarget;
            lastSelRef.current = {
              start: ta.selectionStart ?? 0,
              end: ta.selectionEnd ?? 0,
            };
          }}
          onKeyDown={(e) => {
            if (readOnly) return;
            const mod = (e.ctrlKey || e.metaKey) && !e.altKey;
            if (mod && onChange) {
              const lowerKey = e.key.toLowerCase();
              if (lowerKey === 'z' && !e.shiftKey) {
                e.preventDefault();
                applyHistoryStep(-1);
                return;
              }
              if ((lowerKey === 'z' && e.shiftKey) || (lowerKey === 'y' && !e.shiftKey)) {
                e.preventDefault();
                applyHistoryStep(1);
                return;
              }
            }
            if (protectedSpans.length === 0) return;
            const ta = e.currentTarget;
            const s = ta.selectionStart ?? 0;
            const end = ta.selectionEnd ?? s;
            lastSelRef.current = { start: s, end };

            // 方向键在锁定标签和原子变量边界间整块跳转，避免停留在锁定文本内部
            if (!e.shiftKey && !e.ctrlKey && !e.metaKey && !e.altKey) {
              if (e.key === 'ArrowLeft' && s === end) {
                const hit = protectedSpans.find((sp) => s > sp.start && s <= sp.end);
                if (hit) {
                  e.preventDefault();
                  ta.setSelectionRange(hit.start, hit.start);
                  lastSelRef.current = { start: hit.start, end: hit.start };
                  return;
                }
              }
              if (e.key === 'ArrowRight' && s === end) {
                const hit = protectedSpans.find((sp) => s >= sp.start && s < sp.end);
                if (hit) {
                  e.preventDefault();
                  ta.setSelectionRange(hit.end, hit.end);
                  lastSelRef.current = { start: hit.end, end: hit.end };
                  return;
                }
              }
            }

            const passiveKeys = new Set([
              'ArrowLeft',
              'ArrowRight',
              'ArrowUp',
              'ArrowDown',
              'Home',
              'End',
              'PageUp',
              'PageDown',
              'Escape',
              'Tab',
              'Shift',
              'Control',
              'Alt',
              'Meta',
            ]);
            if (passiveKeys.has(e.key) || e.key.startsWith('F')) return;
            if ((e.ctrlKey || e.metaKey) && ['a', 'c', 'v', 'z', 'y'].includes(e.key.toLowerCase())) {
              return;
            }

            // 1. 静态锁定标签（如 Current date: / Current session ID:）严格禁止修改或删除
            for (const sp of protectedSpans) {
              if (sp.kind !== 'phrase') continue;
              const overlaps = s < sp.end && end > sp.start;
              const bsInto = s === end && e.key === 'Backspace' && s === sp.end;
              const delInto = s === end && e.key === 'Delete' && s === sp.start;
              if (overlaps || bsInto || delInto) {
                e.preventDefault();
                return;
              }
            }

            // 2. 原子变量（如 {{input}}）：禁止拆分修改，但支持整块选中、删除与剪切移动，前后均可自由输入
            for (const sp of protectedSpans) {
              if (sp.kind !== 'var') continue;
              if (s === end) {
                if (s > sp.start && s < sp.end) {
                  if (e.key === 'Backspace' || e.key === 'Delete') {
                    e.preventDefault();
                    ta.setSelectionRange(sp.start, sp.end);
                    lastSelRef.current = { start: sp.start, end: sp.end };
                    return;
                  }
                  const edge = s - sp.start <= sp.end - s ? sp.start : sp.end;
                  ta.setSelectionRange(edge, edge);
                  lastSelRef.current = { start: edge, end: edge };
                  return;
                }
                if (e.key === 'Backspace' && s === sp.end) {
                  e.preventDefault();
                  ta.setSelectionRange(sp.start, sp.end);
                  lastSelRef.current = { start: sp.start, end: sp.end };
                  return;
                }
                if (e.key === 'Delete' && s === sp.start) {
                  e.preventDefault();
                  ta.setSelectionRange(sp.start, sp.end);
                  lastSelRef.current = { start: sp.start, end: sp.end };
                  return;
                }
              } else {
                const exactSelected = s === sp.start && end === sp.end;
                const partialOverlap = !exactSelected && s < sp.end && end > sp.start;
                if (partialOverlap) {
                  const nextS = Math.min(s, sp.start);
                  const nextE = Math.max(end, sp.end);
                  ta.setSelectionRange(nextS, nextE);
                  lastSelRef.current = { start: nextS, end: nextE };
                }
              }
            }
          }}
          onInput={(e) => {
            if (readOnly || !onChange) return;
            const ta = e.target as HTMLTextAreaElement;
            const raw = ta.value;
            const isComposing = composingRef.current || Boolean((e as any).isComposing);

            if (!isComposing && protectedPhrases.length > 0) {
              for (const phrase of protectedPhrases) {
                if (countOccurrences(raw, phrase) < countOccurrences(value || '', phrase)) {
                  const cur = lastSelRef.current.start;
                  ta.value = value || '';
                  ta.setSelectionRange(cur, cur);
                  return;
                }
              }
            }

            if (!isComposing && atomicVariables && protectedSpans.some((sp) => sp.kind === 'var')) {
              const prevSel = lastSelRef.current;
              const touchedPartial = protectedSpans.some(
                (sp) =>
                  sp.kind === 'var' &&
                  prevSel.start < sp.end &&
                  prevSel.end > sp.start &&
                  !(prevSel.start <= sp.start && prevSel.end >= sp.end),
              );
              if (touchedPartial) {
                ta.value = value || '';
                ta.setSelectionRange(prevSel.start, prevSel.end);
                return;
              }
            }

            if (!isComposing) {
              lastSelRef.current = {
                start: ta.selectionStart ?? raw.length,
                end: ta.selectionEnd ?? raw.length,
              };
            }
            onChange(raw);
          }}
        />
        </div>
      </div>
    </div>
  );

  return (
    <>
      {renderBody(false)}
      {fullscreen &&
        createPortal(
          <div
            class="modal-overlay prompt-fullscreen-overlay"
            onClick={() => setFullscreen(false)}
            role="dialog"
            aria-modal="true"
          >
            <div class="prompt-fullscreen-card" onClick={(e) => e.stopPropagation()}>
              {title && (
                <div class="prompt-fullscreen-header">
                  <span class="prompt-fullscreen-title">{title}</span>
                  <button
                    type="button"
                    class="prompt-icon-btn"
                    onClick={() => setFullscreen(false)}
                    title={t('diagram.exitFullscreen')}
                    aria-label={t('diagram.exitFullscreen')}
                  >
                    <MinimizeIcon />
                  </button>
                </div>
              )}
              {renderBody(true)}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
