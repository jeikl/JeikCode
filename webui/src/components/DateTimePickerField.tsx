import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { createPortal } from 'preact/compat';
import type { MsgKey } from '../i18n';
import {
  daysInMonth,
  formatDateTimeParts,
  formatNumericDateTimeParts,
  formatSmartDateTimeTyping,
  formatTimeSegmentTyping,
  pad2,
  parseFlexibleDateTime,
} from '../lib/searchFilter';
import { getPageZoom } from '../lib/pageZoom';

type Translate = (key: MsgKey, params?: Record<string, string | number>) => string;

function CalendarClockIcon() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
      <rect x="2" y="3" width="12" height="11" rx="1.8" stroke="currentColor" stroke-width="1.25" />
      <path d="M5 1.8V4M11 1.8V4M2 6.2H14" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" />
      <circle cx="11.2" cy="10.8" r="2.7" fill="var(--app-menu-background, #18181b)" stroke="currentColor" stroke-width="1.2" />
      <path d="M11.2 9.5V10.9L12.1 11.4" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round" />
    </svg>
  );
}

interface CalendarCell {
  year: number;
  month: number;
  day: number;
  outside: boolean;
}

function buildCalendarCells(viewYear: number, viewMonth: number): CalendarCell[] {
  const firstDowMon0 = (new Date(viewYear, viewMonth - 1, 1).getDay() + 6) % 7;
  const curDays = daysInMonth(viewYear, viewMonth);
  const prevMonth = viewMonth === 1 ? 12 : viewMonth - 1;
  const prevYear = viewMonth === 1 ? viewYear - 1 : viewYear;
  const prevDays = daysInMonth(prevYear, prevMonth);
  const nextMonth = viewMonth === 12 ? 1 : viewMonth + 1;
  const nextYear = viewMonth === 12 ? viewYear + 1 : viewYear;

  const cells: CalendarCell[] = [];
  for (let i = firstDowMon0 - 1; i >= 0; i -= 1) {
    cells.push({ year: prevYear, month: prevMonth, day: prevDays - i, outside: true });
  }
  for (let d = 1; d <= curDays; d += 1) {
    cells.push({ year: viewYear, month: viewMonth, day: d, outside: false });
  }
  while (cells.length < 42) {
    const nextDay = cells.length - (firstDowMon0 + curDays) + 1;
    cells.push({ year: nextYear, month: nextMonth, day: nextDay, outside: true });
  }
  return cells;
}

const HOURS = Array.from({ length: 24 }, (_, i) => i);
const SIXTY = Array.from({ length: 60 }, (_, i) => i);

export interface DateTimePickerFieldProps {
  value: string;
  edge: 'start' | 'end';
  placeholder: string;
  ariaLabel: string;
  open: boolean;
  onOpenChange: (next: boolean) => void;
  onChange: (next: string) => void;
  t: Translate;
}

export function DateTimePickerField({
  value,
  edge,
  placeholder,
  ariaLabel,
  open,
  onOpenChange,
  onChange,
  t,
}: DateTimePickerFieldProps) {
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const hourListRef = useRef<HTMLDivElement | null>(null);
  const minuteListRef = useRef<HTMLDivElement | null>(null);
  const secondListRef = useRef<HTMLDivElement | null>(null);

  const [invalid, setInvalid] = useState(false);
  const parsed = useMemo(() => parseFlexibleDateTime(value, edge), [value, edge]);

  const nowDate = useMemo(() => new Date(), [open]);
  const baseParts = useMemo(() => {
    if (parsed.ok) {
      return {
        year: parsed.year,
        month: parsed.month,
        day: parsed.day,
        hour: parsed.hour,
        minute: parsed.minute,
        second: parsed.second,
      };
    }
    const defaultEnd = edge === 'end';
    return {
      year: nowDate.getFullYear(),
      month: nowDate.getMonth() + 1,
      day: nowDate.getDate(),
      hour: defaultEnd ? 23 : 0,
      minute: defaultEnd ? 59 : 0,
      second: defaultEnd ? 59 : 0,
    };
  }, [parsed, nowDate, edge]);

  const [viewYear, setViewYear] = useState(baseParts.year);
  const [viewMonth, setViewMonth] = useState(baseParts.month);
  const [hourDraft, setHourDraft] = useState(pad2(baseParts.hour));
  const [minuteDraft, setMinuteDraft] = useState(pad2(baseParts.minute));
  const [secondDraft, setSecondDraft] = useState(pad2(baseParts.second));
  const [popPos, setPopPos] = useState<{ left: number; top: number }>({ left: 16, top: 120 });

  useEffect(() => {
    if (open) {
      setViewYear(baseParts.year);
      setViewMonth(baseParts.month);
    }
  }, [open, baseParts.year, baseParts.month]);

  useEffect(() => {
    setHourDraft(pad2(baseParts.hour));
    setMinuteDraft(pad2(baseParts.minute));
    setSecondDraft(pad2(baseParts.second));
  }, [baseParts.hour, baseParts.minute, baseParts.second]);

  useEffect(() => {
    if (!value.trim() || parsed.ok) {
      setInvalid(false);
    }
  }, [value, parsed.ok]);

  const updatePopoverPosition = () => {
    const anchor = wrapRef.current;
    if (!anchor) return;
    // :root CSS zoom 下 getBoundingClientRect / window 尺寸为缩放后的视觉坐标，
    // fixed 弹层的 top/left 又会二次放大，统一除以缩放比例归一化。
    const zoom = getPageZoom() || 1.0;
    const vv = window.visualViewport;
    const vpLeft = (vv?.offsetLeft ?? 0) / zoom;
    const vpTop = (vv?.offsetTop ?? 0) / zoom;
    const vw = (vv?.width ?? window.innerWidth) / zoom;
    const vh = (vv?.height ?? window.innerHeight) / zoom;
    const rect = anchor.getBoundingClientRect();
    const popW = Math.min(430, vw - 16);
    const popH = Math.min(340, vh - 16);
    const left = Math.max(vpLeft + 8, Math.min(rect.left / zoom, vpLeft + vw - popW - 8));
    const roomBelow = vpTop + vh - rect.bottom / zoom - 8;
    const top =
      roomBelow >= popH || roomBelow >= rect.top / zoom - vpTop - 8
        ? Math.min(rect.bottom / zoom + 6, vpTop + vh - popH - 8)
        : Math.max(vpTop + 8, rect.top / zoom - popH - 6);
    setPopPos({ left, top });
  };

  useLayoutEffect(() => {
    if (!open) return;
    updatePopoverPosition();
    const scrollActive = (container: HTMLDivElement | null, val: number) => {
      const btn = container?.querySelector<HTMLButtonElement>(`[data-val="${val}"]`);
      if (btn && container) {
        container.scrollTop = Math.max(0, btn.offsetTop - container.clientHeight / 2 + btn.clientHeight / 2);
      }
    };
    scrollActive(hourListRef.current, baseParts.hour);
    scrollActive(minuteListRef.current, baseParts.minute);
    scrollActive(secondListRef.current, baseParts.second);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onResize = () => updatePopoverPosition();
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (!target) return;
      if (wrapRef.current?.contains(target) || popoverRef.current?.contains(target)) {
        return;
      }
      onOpenChange(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onOpenChange(false);
      }
    };
    const vv = window.visualViewport;
    window.addEventListener('resize', onResize);
    window.addEventListener('scroll', onResize, true);
    window.addEventListener('jeikcode:zoom_change', onResize);
    vv?.addEventListener('resize', onResize);
    vv?.addEventListener('scroll', onResize);
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('resize', onResize);
      window.removeEventListener('scroll', onResize, true);
      window.removeEventListener('jeikcode:zoom_change', onResize);
      vv?.removeEventListener('resize', onResize);
      vv?.removeEventListener('scroll', onResize);
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open, onOpenChange]);

  const applyParts = (next: {
    year?: number;
    month?: number;
    day?: number;
    hour?: number;
    minute?: number;
    second?: number;
  }) => {
    const merged = { ...baseParts, ...next };
    merged.day = Math.min(merged.day, daysInMonth(merged.year, merged.month));
    setInvalid(false);
    onChange(formatNumericDateTimeParts(merged));
  };

  const commitTextInput = () => {
    const trimmed = value.trim();
    if (!trimmed) {
      setInvalid(false);
      onChange('');
      return;
    }
    const res = parseFlexibleDateTime(trimmed, edge);
    if (res.ok) {
      setInvalid(false);
      if (res.formatted !== value) {
        onChange(res.formatted);
      }
    } else {
      setInvalid(true);
    }
  };

  const handleSegmentInput = (
    kind: 'hour' | 'minute' | 'second',
    prevSeg: string,
    rawNext: string,
  ) => {
    const max = kind === 'hour' ? 23 : 59;
    // Allow separator (`:` / `-`) after a single digit to pad to `0x` immediately.
    if (prevSeg.length === 1 && /[:\-\s]/.test(rawNext)) {
      const padded = pad2(Math.min(max, Number(prevSeg) || 0));
      if (kind === 'hour') setHourDraft(padded);
      else if (kind === 'minute') setMinuteDraft(padded);
      else setSecondDraft(padded);
      applyParts({ [kind]: Number(padded) });
      return;
    }
    const formatted = formatTimeSegmentTyping(prevSeg, rawNext, max);
    if (kind === 'hour') setHourDraft(formatted);
    else if (kind === 'minute') setMinuteDraft(formatted);
    else setSecondDraft(formatted);

    if (formatted.length > 0) {
      const n = Number(formatted);
      if (Number.isInteger(n) && n >= 0 && n <= max) {
        applyParts({ [kind]: n });
      }
    }
  };

  const handleSegmentBlur = (kind: 'hour' | 'minute' | 'second', rawSeg: string) => {
    const max = kind === 'hour' ? 23 : 59;
    const curVal = baseParts[kind];
    const parsedSeg = rawSeg.trim() === '' ? curVal : Math.min(max, Math.max(0, Number(rawSeg) || 0));
    const padded = pad2(parsedSeg);
    if (kind === 'hour') setHourDraft(padded);
    else if (kind === 'minute') setMinuteDraft(padded);
    else setSecondDraft(padded);
    applyParts({ [kind]: parsedSeg });
  };

  const stepSegmentKey = (
    e: KeyboardEvent,
    kind: 'hour' | 'minute' | 'second',
  ) => {
    const max = kind === 'hour' ? 23 : 59;
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      const next = (baseParts[kind] + 1) % (max + 1);
      applyParts({ [kind]: next });
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      const next = (baseParts[kind] + max) % (max + 1);
      applyParts({ [kind]: next });
    } else if (e.key === 'Enter') {
      e.preventDefault();
      handleSegmentBlur(kind, (e.target as HTMLInputElement).value);
      onOpenChange(false);
    }
  };

  const cells = useMemo(() => buildCalendarCells(viewYear, viewMonth), [viewYear, viewMonth]);
  const weekdays = useMemo(() => {
    const raw = t('sidebar.searchPickerWeekdays').split(',');
    return raw.length === 7 ? raw : ['Mo', 'Tu', 'We', 'Th', 'Fr', 'Sa', 'Su'];
  }, [t]);

  const shiftMonth = (delta: number) => {
    const d = new Date(viewYear, viewMonth - 1 + delta, 1);
    setViewYear(d.getFullYear());
    setViewMonth(d.getMonth() + 1);
  };

  const today = new Date();
  const isToday = (c: CalendarCell) =>
    c.year === today.getFullYear() &&
    c.month === today.getMonth() + 1 &&
    c.day === today.getDate();
  const isSelectedDay = (c: CalendarCell) =>
    parsed.ok && c.year === parsed.year && c.month === parsed.month && c.day === parsed.day;

  return (
    <div
      ref={wrapRef}
      class={'dt-picker-field' + (open ? ' is-open' : '') + (invalid ? ' is-invalid' : '')}
      title={invalid ? t('sidebar.searchPickerInvalid') : undefined}
    >
      <input
        ref={inputRef}
        type="text"
        inputMode="numeric"
        class="dt-picker-input"
        placeholder={placeholder}
        aria-label={ariaLabel}
        value={value}
        onInput={(e) => {
          const input = e.target as HTMLInputElement;
          const next = formatSmartDateTimeTyping(value, input.value);
          if (next !== input.value) {
            input.value = next;
          }
          setInvalid(false);
          onChange(next);
        }}
        onBlur={commitTextInput}
        onKeyDown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            commitTextInput();
          }
        }}
      />
      {value && (
        <button
          type="button"
          class="dt-picker-icon-btn dt-picker-clear"
          title={t('sidebar.searchPickerClear')}
          aria-label={t('sidebar.searchPickerClear')}
          onClick={() => {
            setInvalid(false);
            onChange('');
            inputRef.current?.focus();
          }}
        >
          ×
        </button>
      )}
      <button
        type="button"
        class="dt-picker-icon-btn dt-picker-trigger"
        title={t('sidebar.searchPickerOpen')}
        aria-label={t('sidebar.searchPickerOpen')}
        aria-expanded={open}
        onClick={() => onOpenChange(!open)}
      >
        <CalendarClockIcon />
      </button>

      {open &&
        createPortal(
          <div
            ref={popoverRef}
            class="dt-picker-popover"
            role="dialog"
            aria-label={ariaLabel}
            style={{ left: `${popPos.left}px`, top: `${popPos.top}px` }}
            onPointerDown={(e) => e.stopPropagation()}
          >
            <div class="dt-picker-body">
              <div class="dt-cal-pane">
                <div class="dt-cal-header">
                  <button
                    type="button"
                    class="dt-cal-nav-btn"
                    onClick={() => setViewYear((y) => Math.max(1970, y - 1))}
                    aria-label="Prev year"
                  >
                    «
                  </button>
                  <button
                    type="button"
                    class="dt-cal-nav-btn"
                    onClick={() => shiftMonth(-1)}
                    aria-label="Prev month"
                  >
                    ‹
                  </button>
                  <span class="dt-cal-title">
                    {viewYear}-{pad2(viewMonth)}
                  </span>
                  <button
                    type="button"
                    class="dt-cal-nav-btn"
                    onClick={() => shiftMonth(1)}
                    aria-label="Next month"
                  >
                    ›
                  </button>
                  <button
                    type="button"
                    class="dt-cal-nav-btn"
                    onClick={() => setViewYear((y) => Math.min(2099, y + 1))}
                    aria-label="Next year"
                  >
                    »
                  </button>
                </div>

                <div class="dt-cal-weekdays">
                  {weekdays.map((wd) => (
                    <span key={wd} class="dt-cal-weekday">{wd}</span>
                  ))}
                </div>

                <div class="dt-cal-grid">
                  {cells.map((c) => (
                    <button
                      key={`${c.year}-${c.month}-${c.day}`}
                      type="button"
                      class={
                        'dt-cal-day' +
                        (c.outside ? ' is-outside' : '') +
                        (isToday(c) ? ' is-today' : '') +
                        (isSelectedDay(c) ? ' is-selected' : '')
                      }
                      onClick={() => {
                        setViewYear(c.year);
                        setViewMonth(c.month);
                        applyParts({ year: c.year, month: c.month, day: c.day });
                      }}
                    >
                      {c.day}
                    </button>
                  ))}
                </div>
              </div>

              <div class="dt-time-pane">
                <div class="dt-time-inputs-row">
                  <label class="dt-time-seg">
                    <span>{t('sidebar.searchPickerHour')}</span>
                    <input
                      type="text"
                      inputMode="numeric"
                      aria-label={t('sidebar.searchPickerHour')}
                      value={hourDraft}
                      onInput={(e) => {
                        const el = e.target as HTMLInputElement;
                        handleSegmentInput('hour', hourDraft, el.value);
                      }}
                      onBlur={(e) => handleSegmentBlur('hour', (e.target as HTMLInputElement).value)}
                      onKeyDown={(e) => stepSegmentKey(e, 'hour')}
                    />
                  </label>
                  <span class="dt-time-colon">:</span>
                  <label class="dt-time-seg">
                    <span>{t('sidebar.searchPickerMinute')}</span>
                    <input
                      type="text"
                      inputMode="numeric"
                      aria-label={t('sidebar.searchPickerMinute')}
                      value={minuteDraft}
                      onInput={(e) => {
                        const el = e.target as HTMLInputElement;
                        handleSegmentInput('minute', minuteDraft, el.value);
                      }}
                      onBlur={(e) => handleSegmentBlur('minute', (e.target as HTMLInputElement).value)}
                      onKeyDown={(e) => stepSegmentKey(e, 'minute')}
                    />
                  </label>
                  <span class="dt-time-colon">:</span>
                  <label class="dt-time-seg">
                    <span>{t('sidebar.searchPickerSecond')}</span>
                    <input
                      type="text"
                      inputMode="numeric"
                      aria-label={t('sidebar.searchPickerSecond')}
                      value={secondDraft}
                      onInput={(e) => {
                        const el = e.target as HTMLInputElement;
                        handleSegmentInput('second', secondDraft, el.value);
                      }}
                      onBlur={(e) => handleSegmentBlur('second', (e.target as HTMLInputElement).value)}
                      onKeyDown={(e) => stepSegmentKey(e, 'second')}
                    />
                  </label>
                </div>

                <div class="dt-time-columns">
                  <div ref={hourListRef} class="dt-time-col" aria-label={t('sidebar.searchPickerHour')}>
                    {HOURS.map((h) => (
                      <button
                        key={h}
                        type="button"
                        data-val={h}
                        class={'dt-time-cell' + (baseParts.hour === h ? ' is-selected' : '')}
                        onClick={() => applyParts({ hour: h })}
                      >
                        {pad2(h)}
                      </button>
                    ))}
                  </div>
                  <div ref={minuteListRef} class="dt-time-col" aria-label={t('sidebar.searchPickerMinute')}>
                    {SIXTY.map((m) => (
                      <button
                        key={m}
                        type="button"
                        data-val={m}
                        class={'dt-time-cell' + (baseParts.minute === m ? ' is-selected' : '')}
                        onClick={() => applyParts({ minute: m })}
                      >
                        {pad2(m)}
                      </button>
                    ))}
                  </div>
                  <div ref={secondListRef} class="dt-time-col" aria-label={t('sidebar.searchPickerSecond')}>
                    {SIXTY.map((s) => (
                      <button
                        key={s}
                        type="button"
                        data-val={s}
                        class={'dt-time-cell' + (baseParts.second === s ? ' is-selected' : '')}
                        onClick={() => applyParts({ second: s })}
                      >
                        {pad2(s)}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            </div>

            <div class="dt-picker-footer">
              <div class="dt-picker-footer-left">
                <button
                  type="button"
                  class="dt-picker-text-btn"
                  onClick={() => {
                    const now = new Date();
                    setInvalid(false);
                    setViewYear(now.getFullYear());
                    setViewMonth(now.getMonth() + 1);
                    onChange(formatDateTimeParts(now));
                  }}
                >
                  {t('sidebar.searchPickerNow')}
                </button>
                <button
                  type="button"
                  class="dt-picker-text-btn"
                  onClick={() => {
                    setInvalid(false);
                    onChange('');
                    onOpenChange(false);
                  }}
                >
                  {t('sidebar.searchPickerClear')}
                </button>
              </div>
              <button
                type="button"
                class="dt-picker-confirm-btn"
                onClick={() => {
                  applyParts({});
                  onOpenChange(false);
                }}
              >
                {t('sidebar.searchPickerConfirm')}
              </button>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
