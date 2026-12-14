import assert from 'node:assert/strict';
import test from 'node:test';
import {
  countActiveSearchFilters,
  formatSmartDateTimeTyping,
  formatTimeSegmentTyping,
  matchesSearchFilters,
  parseFlexibleDateTime,
} from './searchFilter.ts';

test('parseFlexibleDateTime parses exact, minute-precision, and date-only `-`-separated inputs', () => {
  const exact = parseFlexibleDateTime('2026-11-6 9:5:8', 'start');
  assert.equal(exact.ok, true);
  if (exact.ok) {
    assert.equal(exact.formatted, '2026-11-06 09:05:08');
    assert.equal(exact.second, 8);
  }

  const dashAll = parseFlexibleDateTime('2026-11-6-11-50-7', 'start');
  assert.equal(dashAll.ok, true);
  if (dashAll.ok) {
    assert.equal(dashAll.formatted, '2026-11-06 11:50:07');
  }

  const minuteStart = parseFlexibleDateTime('2026-11-06 11:50', 'start');
  const minuteEnd = parseFlexibleDateTime('2026-11-06 11:50', 'end');
  assert.equal(minuteStart.ok && minuteStart.formatted, '2026-11-06 11:50:00');
  assert.equal(minuteEnd.ok && minuteEnd.formatted, '2026-11-06 11:50:59');

  const dateOnlyStart = parseFlexibleDateTime('2026-2-5', 'start');
  const dateOnlyEnd = parseFlexibleDateTime('2026-2-5', 'end');
  assert.equal(dateOnlyStart.ok && dateOnlyStart.formatted, '2026-02-05 00:00:00');
  assert.equal(dateOnlyEnd.ok && dateOnlyEnd.formatted, '2026-02-05 23:59:59');

  // Invalid calendar date rejected cleanly
  assert.equal(parseFlexibleDateTime('2026-02-30 10:00:00', 'start').ok, false);
  assert.equal(parseFlexibleDateTime('2026-13-01 00:00:00', 'start').ok, false);
});

test('formatSmartDateTimeTyping auto-pads single digits to 0x and absorbs separators', () => {
  // User types 2026-11-06 11:50 smoothly
  let v = '';
  for (const ch of '2026-11-06 11:50') {
    v = formatSmartDateTimeTyping(v, v + ch);
  }
  assert.equal(v, '2026-11-06 11:50');

  // Continuing into seconds with `-` or direct digits works cleanly
  let vDash = formatSmartDateTimeTyping(v, v + '-');
  assert.equal(vDash, '2026-11-06 11:50:');
  vDash = formatSmartDateTimeTyping(vDash, vDash + '9');
  assert.equal(vDash, '2026-11-06 11:50:09');

  // Typing unambiguous single digits without typing leading 0 automatically writes 0x
  let fast = '';
  for (const ch of '202626978') {
    fast = formatSmartDateTimeTyping(fast, fast + ch);
  }
  assert.equal(fast, '2026-02-06 09:07:08');

  // Typing ambiguous single digits (e.g. month 1, day 2, hour 1, minute 5) separated by `-` writes 0x
  let dashSingle = '';
  for (const ch of '2026-1-2-1-5-3') {
    dashSingle = formatSmartDateTimeTyping(dashSingle, dashSingle + ch);
  }
  assert.equal(dashSingle, '2026-01-02 01:05:3');

  // Backspace never re-inserts deleted characters
  assert.equal(formatSmartDateTimeTyping('2026-11-06 11:50', '2026-11-06 11:5'), '2026-11-06 11:5');
  assert.equal(formatTimeSegmentTyping('', '7', 23), '07');
  assert.equal(formatTimeSegmentTyping('07', '0', 23), '0');
});

test('matchesSearchFilters filters by running/idle state and first_request/last_active range (sec + ms)', () => {
  const active = new Set(['s-run']);
  const runningSess = {
    id: 's-run',
    created_at: Math.floor(new Date(2026, 10, 6, 11, 40, 0).getTime() / 1000),
    first_request_at: new Date(2026, 10, 6, 11, 42, 10).getTime(),
    updated_at: new Date(2026, 10, 6, 11, 50, 30).getTime(),
  };
  const idleSess = {
    id: 's-idle',
    created_at: Math.floor(new Date(2026, 10, 5, 9, 0, 0).getTime() / 1000),
    updated_at: Math.floor(new Date(2026, 10, 6, 11, 51, 5).getTime() / 1000),
  };

  const stateRun = {
    status: 'running' as const,
    timeField: 'first_request' as const,
    startText: '2026-11-06 11:42:00',
    endText: '2026-11-06 11:43:00',
  };
  assert.equal(matchesSearchFilters(runningSess, stateRun, active), true);
  assert.equal(matchesSearchFilters(idleSess, stateRun, active), false);
  assert.equal(countActiveSearchFilters(stateRun), 2);

  // Switch time field to last_active -> runningSess updated_at (11:50:30) falls inside 11:50..11:50:59
  const stateLast = {
    status: 'all' as const,
    timeField: 'last_active' as const,
    startText: '2026-11-06 11:50',
    endText: '2026-11-06 11:50',
  };
  assert.equal(matchesSearchFilters(runningSess, stateLast, active), true);
  assert.equal(matchesSearchFilters(idleSess, stateLast, active), false);

  // Idle only matches idleSess when range covers 11:51:05
  const stateIdle = {
    status: 'idle' as const,
    timeField: 'last_active' as const,
    startText: '2026-11-06 11:51:00',
    endText: '2026-11-06 11:51:10',
  };
  assert.equal(matchesSearchFilters(runningSess, stateIdle, active), false);
  assert.equal(matchesSearchFilters(idleSess, stateIdle, active), true);
});
