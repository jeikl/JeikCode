// Pure date-time parsing, smart `-`-separated input formatting, and
// search-modal filtering helpers (status + first-request / last-active time range).

import type { SessionMetaWithProject } from '../api';

export type SearchStatusFilter = 'all' | 'running' | 'idle';
export type SearchTimeField = 'last_active' | 'first_request';

export interface SearchFilterState {
  status: SearchStatusFilter;
  timeField: SearchTimeField;
  startText: string;
  endText: string;
}

export const DEFAULT_SEARCH_FILTER_STATE: SearchFilterState = {
  status: 'all',
  timeField: 'last_active',
  startText: '',
  endText: '',
};

export type ParsedDateTimeResult =
  | {
      ok: true;
      ms: number;
      formatted: string;
      year: number;
      month: number;
      day: number;
      hour: number;
      minute: number;
      second: number;
    }
  | {
      ok: false;
      empty?: boolean;
    };

export function pad2(n: number): string {
  return String(Math.max(0, Math.trunc(n))).padStart(2, '0');
}

export function daysInMonth(year: number, month: number): number {
  if (!Number.isInteger(year) || !Number.isInteger(month) || month < 1 || month > 12) {
    return 31;
  }
  return new Date(year, month, 0).getDate();
}

export function toEpochMs(ts?: number | null): number {
  if (typeof ts !== 'number' || !Number.isFinite(ts) || ts <= 0) return 0;
  return ts < 1e12 ? Math.trunc(ts * 1000) : Math.trunc(ts);
}

export function formatDateTimeParts(date: Date): string {
  return (
    `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`
  );
}

export function formatNumericDateTimeParts(parts: {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
  second: number;
}): string {
  return (
    `${String(parts.year).padStart(4, '0')}-${pad2(parts.month)}-${pad2(parts.day)} ` +
    `${pad2(parts.hour)}:${pad2(parts.minute)}:${pad2(parts.second)}`
  );
}

/**
 * Parse flexible `-`/`/`/`:`/space-separated date-time input into exact local timestamp (ms)
 * and canonical `YYYY-MM-DD HH:mm:ss` string.
 * Supports partial precision:
 *   - `YYYY-M-D` -> `00:00:00` (start) or `23:59:59` (end)
 *   - `YYYY-M-D H:m` (e.g. `2026-11-06 11:50`) -> `:00` (start) or `:59` (end)
 *   - `YYYY-M-D H:m:s` or `YYYY-M-D-H-m-s` -> exact second
 */
export function parseFlexibleDateTime(
  raw: string,
  edge: 'start' | 'end',
): ParsedDateTimeResult {
  const trimmed = raw.trim();
  if (!trimmed) return { ok: false, empty: true };
  if (!/^[\d\-/:.\sT]+$/.test(trimmed)) return { ok: false };

  const tokens = trimmed
    .replace(/[T\s]+/g, ' ')
    .split(/[-/:.\s]+/)
    .filter((tok) => tok.length > 0);
  if (tokens.length < 3 || tokens.length > 6) return { ok: false };
  if (tokens[0].length !== 4) return { ok: false };

  const nums = tokens.map((tok) => Number(tok));
  if (nums.some((n) => !Number.isInteger(n) || n < 0)) return { ok: false };

  const [year, month, day] = nums;
  if (year < 1970 || year > 2099) return { ok: false };
  if (month < 1 || month > 12) return { ok: false };
  if (day < 1 || day > daysInMonth(year, month)) return { ok: false };

  const defaultEnd = edge === 'end';
  const hour = tokens.length >= 4 ? nums[3] : defaultEnd ? 23 : 0;
  const minute = tokens.length >= 5 ? nums[4] : defaultEnd ? 59 : 0;
  const second = tokens.length >= 6 ? nums[5] : defaultEnd ? 59 : 0;

  if (hour < 0 || hour > 23) return { ok: false };
  if (minute < 0 || minute > 59) return { ok: false };
  if (second < 0 || second > 59) return { ok: false };

  const d = new Date(year, month - 1, day, hour, minute, second, defaultEnd ? 999 : 0);
  if (
    d.getFullYear() !== year ||
    d.getMonth() !== month - 1 ||
    d.getDate() !== day ||
    d.getHours() !== hour ||
    d.getMinutes() !== minute ||
    d.getSeconds() !== second
  ) {
    return { ok: false };
  }

  return {
    ok: true,
    ms: d.getTime(),
    formatted: formatNumericDateTimeParts({ year, month, day, hour, minute, second }),
    year,
    month,
    day,
    hour,
    minute,
    second,
  };
}

const SLOT_SEPARATORS = ['-', '-', ' ', ':', ':', ''] as const;

interface TokenPrefixState {
  slots: string[];
  trailingSep: boolean;
}

function tokenizeTypingPrefix(raw: string): TokenPrefixState | null {
  const slots: string[] = [''];
  let trailingSep = false;
  for (let i = 0; i < raw.length; i += 1) {
    const ch = raw[i];
    if (ch >= '0' && ch <= '9') {
      trailingSep = false;
      const idx = slots.length - 1;
      const maxLen = idx === 0 ? 4 : 2;
      if (slots[idx].length >= maxLen) {
        if (slots.length >= 6) return null;
        slots.push(ch);
      } else {
        slots[idx] += ch;
      }
    } else if (ch === '-' || ch === '/' || ch === '.' || ch === ' ' || ch === 'T' || ch === ':') {
      const idx = slots.length - 1;
      if (!slots[idx]) {
        // Ignore leading/duplicate separators at empty current slot
        continue;
      }
      if (slots.length >= 6) {
        trailingSep = true;
        continue;
      }
      slots.push('');
      trailingSep = true;
    } else {
      return null;
    }
  }
  return { slots, trailingSep };
}

function renderSlots(slots: string[], trailingSepForLast: boolean): string {
  let out = '';
  for (let i = 0; i < slots.length; i += 1) {
    const val = slots[i];
    if (i > 0) {
      out += SLOT_SEPARATORS[i - 1];
    }
    out += val;
  }
  if (trailingSepForLast && slots.length >= 1 && slots.length < 6 && slots[slots.length - 1] !== '') {
    out += SLOT_SEPARATORS[slots.length - 1];
  }
  return out;
}

function validateAndMaxTensForSlot(
  slotIdx: number,
  slots: string[],
): { min: number; max: number; maxTens: number } {
  switch (slotIdx) {
    case 1:
      return { min: 1, max: 12, maxTens: 1 };
    case 2: {
      const y = Number(slots[0]);
      const m = Number(slots[1]);
      const maxDay = Number.isInteger(y) && Number.isInteger(m) ? daysInMonth(y, m) : 31;
      return { min: 1, max: maxDay, maxTens: Math.floor(maxDay / 10) };
    }
    case 3:
      return { min: 0, max: 23, maxTens: 2 };
    case 4:
    case 5:
    default:
      return { min: 0, max: 59, maxTens: 5 };
  }
}

/**
 * Format single-character manual input / `-`-separated typing smoothly:
 * - Preserves Backspace/Delete and arbitrary mid-string edits untouched.
 * - Absorbs manual `-` / ` ` / `:` if auto-advance just inserted the boundary separator.
 * - Auto-pads unambiguous single digits to `0x` (e.g. Month `2..9` -> `02-`, Day `4..9` -> `04 `,
 *   Hour `3..9` -> `03:`, Minute/Second `6..9` -> `06:` / `06`), AND pads any `1`-digit slot
 *   to `0x` as soon as `-` / ` ` / `:` / `/` is entered after it (`2026-1-` -> `2026-01-`).
 * - Leaves `"2026-11-06 11:50"` clean without forcing a trailing `:`, while allowing immediate
 *   continuation with `:` / `-` / digits into seconds.
 */
export function formatSmartDateTimeTyping(prevValue: string, nextValue: string): string {
  // Never interfere with deletion or clearing.
  if (nextValue.length <= prevValue.length) {
    return nextValue;
  }
  // Only run character-by-character smart formatting when appending at the end.
  if (nextValue.length !== prevValue.length + 1 || !nextValue.startsWith(prevValue)) {
    return nextValue;
  }

  const ch = nextValue.slice(-1);
  const parsed = tokenizeTypingPrefix(prevValue);
  if (!parsed) return nextValue;

  const isSep = ch === '-' || ch === '/' || ch === '.' || ch === ' ' || ch === 'T' || ch === ':';
  const isDigit = ch >= '0' && ch <= '9';
  if (!isSep && !isDigit) return prevValue;

  const slots = [...parsed.slots];
  const lastIdx = slots.length - 1;
  const cur = slots[lastIdx];

  if (isSep) {
    // Absorb separator if previous char already left an empty next slot (just auto-advanced)
    if (cur === '') {
      return prevValue;
    }
    // Single-digit Month..Minute followed by `-` / ` ` / `:` -> pad to `0x` and advance!
    if (lastIdx >= 1 && lastIdx <= 4 && cur.length === 1) {
      const { min, max } = validateAndMaxTensForSlot(lastIdx, slots);
      const val = Number(cur);
      if (val < min || val > max) return prevValue;
      slots[lastIdx] = pad2(val);
      return renderSlots(slots, true);
    }
    // Single-digit Second followed by separator (rare) -> just pad `0x`
    if (lastIdx === 5 && cur.length === 1) {
      slots[lastIdx] = pad2(Number(cur));
      return renderSlots(slots, false);
    }
    // Full year or already-2-digit Month..Minute without trailing separator -> emit canonical separator
    if ((lastIdx === 0 && cur.length === 4) || (lastIdx >= 1 && lastIdx <= 4 && cur.length === 2)) {
      return renderSlots(slots, true);
    }
    return prevValue;
  }

  // Digit input:
  // If user is starting directly after Minute (`cur.length === 2` at slot 4, e.g. `"2026-11-06 11:50"` + `"3"`),
  // seamlessly advance into Second slot before handling digit!
  if (cur.length === 2 && lastIdx === 4) {
    slots.push('');
  } else if (cur.length === 2 && lastIdx >= 1 && lastIdx <= 3) {
    slots.push('');
  } else if (cur.length === 4 && lastIdx === 0) {
    slots.push('');
  } else if (cur.length >= 2 && lastIdx === 5) {
    return prevValue;
  }

  const activeIdx = slots.length - 1;
  const activeCur = slots[activeIdx];
  const digit = Number(ch);

  if (activeIdx === 0) {
    slots[0] = activeCur + ch;
    return renderSlots(slots, slots[0].length === 4);
  }

  const { min, max, maxTens } = validateAndMaxTensForSlot(activeIdx, slots);

  if (activeCur.length === 0) {
    // Single digit that unambiguously exceeds the tens digit max -> auto-pad to `0x` immediately!
    if (digit > maxTens && digit >= min && digit <= max) {
      slots[activeIdx] = pad2(digit);
      // Avoid forcing trailing `:` right after Minute (wait until user enters `:` or second digit),
      // while auto-advancing Date (`-` / ` `) and Hour (`:`) smoothly!
      const autoAdvance = activeIdx >= 1 && activeIdx <= 3;
      return renderSlots(slots, autoAdvance);
    }
    slots[activeIdx] = ch;
    return renderSlots(slots, false);
  }

  // activeCur.length === 1
  const two = Number(activeCur + ch);
  if (two >= min && two <= max) {
    slots[activeIdx] = pad2(two);
    // Do not force trailing `:` right after Minute `50` so `2026-11-06 11:50` stays clean;
    // advance Year/Month/Day/Hour automatically.
    const autoAdvance = activeIdx >= 1 && activeIdx <= 3;
    return renderSlots(slots, autoAdvance);
  }

  // Invalid 2-digit combo (e.g. Month `1` + `5` -> `01-05` if single-digit `1` is valid and activeIdx < 5)
  const firstOnly = Number(activeCur);
  if (activeIdx < 5 && firstOnly >= min && firstOnly <= max) {
    slots[activeIdx] = pad2(firstOnly);
    const nextBounds = validateAndMaxTensForSlot(activeIdx + 1, slots);
    if (digit > nextBounds.maxTens && digit >= nextBounds.min && digit <= nextBounds.max) {
      slots.push(pad2(digit));
      const autoAdvance = activeIdx + 1 <= 3;
      return renderSlots(slots, autoAdvance);
    }
    slots.push(ch);
    return renderSlots(slots, false);
  }

  return prevValue;
}

/** Format a single 2-digit HH/MM/SS manual input cell cleanly (auto-pad unambiguous single digits). */
export function formatTimeSegmentTyping(
  prevValue: string,
  nextValue: string,
  max: number,
): string {
  const cleaned = nextValue.replace(/\D/g, '').slice(0, 2);
  if (nextValue.length <= prevValue.length) return cleaned;
  if (!cleaned) return '';
  const num = Number(cleaned);
  if (num > max) return cleaned.slice(0, 1);
  if (cleaned.length === 1 && Number(cleaned) > Math.floor(max / 10)) {
    return pad2(num);
  }
  return cleaned;
}

export function getSessionFilterTimestampMs(
  s: Pick<SessionMetaWithProject, 'created_at' | 'updated_at' | 'first_request_at'>,
  field: SearchTimeField,
): number {
  if (field === 'first_request') {
    return toEpochMs(s.first_request_at ?? s.created_at);
  }
  return toEpochMs(s.updated_at || s.created_at);
}

export function countActiveSearchFilters(state: SearchFilterState): number {
  let count = 0;
  if (state.status !== 'all') count += 1;
  if (parseFlexibleDateTime(state.startText, 'start').ok || parseFlexibleDateTime(state.endText, 'end').ok) {
    count += 1;
  }
  return count;
}

export function hasActiveSearchFilters(state: SearchFilterState): boolean {
  return countActiveSearchFilters(state) > 0;
}

export function matchesSearchFilters(
  s: Pick<SessionMetaWithProject, 'id' | 'created_at' | 'updated_at' | 'first_request_at'>,
  state: SearchFilterState,
  activeIds: ReadonlySet<string>,
): boolean {
  if (state.status === 'running' && !activeIds.has(s.id)) return false;
  if (state.status === 'idle' && activeIds.has(s.id)) return false;

  const startParsed = parseFlexibleDateTime(state.startText, 'start');
  const endParsed = parseFlexibleDateTime(state.endText, 'end');
  if (startParsed.ok || endParsed.ok) {
    const tsMs = getSessionFilterTimestampMs(s, state.timeField);
    if (!tsMs) return false;
    if (startParsed.ok && tsMs < startParsed.ms) return false;
    if (endParsed.ok && tsMs > endParsed.ms) return false;
  }
  return true;
}
