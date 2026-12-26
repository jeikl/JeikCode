import { useEffect, useRef, useState } from 'preact/hooks';
import { useT } from '../../settings';
import { textMatchesSearch } from '../../lib/canvasSearch';
import { latestReasoningSingleLine } from '../../lib/processDisplay';
import { highlightText } from './highlight';

export function ReasoningBlock({
  text,
  search,
  forceExpanded = false,
}: {
  text: string;
  search: string;
  /** Full-detail wait groups show inner thinking already unfolded (fold once only). */
  forceExpanded?: boolean;
}) {
  const t = useT();
  // Default expanded while streaming (short / growing); collapse once settled
  // if the user prefers — start open so live thinking is visible.
  const [open, setOpen] = useState(forceExpanded);
  const bodyRef = useRef<HTMLDivElement>(null);
  // 搜索命中思考块时必须展开：折叠态下命中文本不在 DOM 上，会出现“计数有、页面上却找不到”。
  useEffect(() => {
    if (forceExpanded || textMatchesSearch(text, search)) setOpen(true);
  }, [forceExpanded, search, text]);
  const expanded = forceExpanded || open;
  // Follow latest tokens at the bottom until the user scrolls up (same policy
  // as the main timeline: sticky follow, release on manual up-scroll).
  const followBottomRef = useRef(true);
  const scrollFrameRef = useRef<number | null>(null);
  const REASONING_BOTTOM_SLACK = 48;
  const recomputeFollow = () => {
    const el = bodyRef.current;
    if (!el) return;
    followBottomRef.current =
      el.scrollHeight - el.scrollTop - el.clientHeight <= REASONING_BOTTOM_SLACK;
  };
  useEffect(() => {
    if (!expanded || !followBottomRef.current || scrollFrameRef.current !== null) return;
    scrollFrameRef.current = requestAnimationFrame(() => {
      scrollFrameRef.current = null;
      const el = bodyRef.current;
      if (!el || !followBottomRef.current) return;
      el.scrollTop = el.scrollHeight;
    });
  }, [text, expanded]);
  useEffect(
    () => () => {
      if (scrollFrameRef.current !== null) {
        cancelAnimationFrame(scrollFrameRef.current);
        scrollFrameRef.current = null;
      }
    },
    [],
  );
  if (!text.trim()) return null;
  const preview = latestReasoningSingleLine(text);
  return (
    <div class={'reasoning-block' + (expanded ? ' is-open' : '')}>
      <button
        type="button"
        class="reasoning-toggle"
        onClick={() => {
          if (!forceExpanded) setOpen((v) => !v);
        }}
        aria-expanded={expanded}
        aria-disabled={forceExpanded || undefined}
      >
        <span class="reasoning-label">{t('chat.thinking')}</span>
        {!expanded && preview && (
          <span class="reasoning-preview" dir="auto" aria-hidden="true" title={text}>
            {preview}
          </span>
        )}
        <span class={'reasoning-chevron' + (expanded ? ' expanded' : '')}>▾</span>
      </button>
      {expanded && (
        <div class="reasoning-body" dir="auto" ref={bodyRef} onScroll={recomputeFollow}>
          {highlightText(text, search)}
        </div>
      )}
    </div>
  );
}
