/**
 * Parse `task` tool fan-out progress into a parallel subtask panel model.
 *
 * Mirrors the TUI's `subtask_progress_from_args` / `update_subtask_progress`
 * (event_loop/mod.rs): the `task` tool emits marker-prefixed progress lines
 * like `explore#1 · reading files · tokens=384`. Webui previously overwrote a
 * single progress string so explore#1 / explore#3 alternated; here we keep
 * one row per subtask and update them independently — same parallel view.
 */

/** Same marker the task tool prefixes onto live progress (U+001E). */
export const SUBAGENT_ACTIVITY_MARKER = '\u{1e}';

export type SubtaskStatus = 'pending' | 'running' | 'completed' | 'failed';

export interface SubtaskItem {
  label: string;
  description: string;
  model: string;
  activity: string;
  outputTokens: number;
  status: SubtaskStatus;
}

const TERMINAL_SUBTASK_STATUSES = new Set<SubtaskStatus>(['completed', 'failed']);

function isTerminalSubtask(status: SubtaskStatus): boolean {
  return TERMINAL_SUBTASK_STATUSES.has(status);
}

function hasDetailedActivity(activity: string): boolean {
  return activity.length > 0
    && activity !== 'waiting'
    && activity !== 'running'
    && activity !== 'completed'
    && activity !== 'failed';
}

function sameSubtask(a: SubtaskItem, b: SubtaskItem): boolean {
  return a.label === b.label
    && a.description === b.description
    && a.model === b.model
    && a.activity === b.activity
    && a.outputTokens === b.outputTokens
    && a.status === b.status;
}

/**
 * Merge one subtask without moving its lifecycle backwards.
 *
 * `pending -> running -> completed/failed` is monotonic. Replayed `queued`
 * events and freshly seeded task arguments must never erase a running child's
 * activity or tokens. A persisted `<task state="failed">` block is
 * authoritative and may correct an already-terminal live row.
 */
function mergeSubtaskItem(
  previous: SubtaskItem,
  incoming: SubtaskItem,
  authoritative = false,
): SubtaskItem {
  if (isTerminalSubtask(previous.status)) {
    if (!authoritative || !isTerminalSubtask(incoming.status)) return previous;
    const keepDetailedActivity = incoming.status === previous.status
      && !hasDetailedActivity(incoming.activity)
      && hasDetailedActivity(previous.activity);
    const merged: SubtaskItem = {
      label: previous.label,
      description: incoming.description || previous.description,
      model: incoming.model || previous.model,
      activity: keepDetailedActivity
        ? previous.activity
        : incoming.activity || previous.activity || incoming.status,
      outputTokens: Math.max(previous.outputTokens, incoming.outputTokens),
      status: incoming.status,
    };
    return sameSubtask(previous, merged) ? previous : merged;
  }

  let status = previous.status;
  if (isTerminalSubtask(incoming.status)) status = incoming.status;
  else if (previous.status === 'pending' && incoming.status === 'running') status = 'running';

  let activity: string;
  if (status === 'completed') {
    activity = 'completed';
  } else if (status === 'failed') {
    activity = hasDetailedActivity(incoming.activity) ? incoming.activity : 'failed';
  } else if (status === 'running') {
    activity = hasDetailedActivity(incoming.activity)
      ? incoming.activity
      : hasDetailedActivity(previous.activity)
        ? previous.activity
        : 'running';
  } else {
    activity = incoming.activity || previous.activity;
  }

  const merged: SubtaskItem = {
    label: previous.label,
    description: incoming.description || previous.description,
    model: incoming.model || previous.model,
    activity,
    outputTokens: Math.max(previous.outputTokens, incoming.outputTokens),
    status,
  };
  return sameSubtask(previous, merged) ? previous : merged;
}

/**
 * Merge subtask panels by stable label, preserving existing order and any
 * live-only rows. Missing rows are appended; existing rows can only advance.
 */
export function mergeSubtaskItems(
  current: SubtaskItem[] | undefined,
  incoming: SubtaskItem[] | undefined,
  opts?: { authoritative?: boolean },
): SubtaskItem[] | undefined {
  if (!incoming) return current;
  if (!current || current.length === 0) return incoming;

  let result = current;
  for (const next of incoming) {
    const index = result.findIndex((item) => item.label === next.label);
    if (index < 0) {
      if (result === current) result = current.slice();
      result.push(next);
      continue;
    }
    const merged = mergeSubtaskItem(result[index]!, next, opts?.authoritative === true);
    if (merged !== result[index]) {
      if (result === current) result = current.slice();
      result[index] = merged;
    }
  }
  return result;
}

/** Seed the panel from `task` tool arguments (`{ tasks: [...] }`). */
export function subtasksFromTaskArgs(argsJson: string): SubtaskItem[] | null {
  let value: unknown;
  try {
    value = JSON.parse(argsJson);
  } catch {
    return null;
  }
  if (!value || typeof value !== 'object') return null;
  const tasks = (value as { tasks?: unknown }).tasks;
  if (!Array.isArray(tasks) || tasks.length === 0) return null;
  return tasks.map((task, index) => {
    const t = task && typeof task === 'object' ? (task as Record<string, unknown>) : {};
    const rawKind = [t.subagent_type, t.type, t.agent_type, t.role].find(
      (value): value is string => typeof value === 'string' && value.trim() !== '',
    );
    const kind = rawKind ? rawKind.trim() : 'explore';
    const rawDescription = [t.description, t.desc, t.name, t.title].find(
      (value): value is string => typeof value === 'string' && value.trim() !== '',
    );
    const promptLine =
      typeof t.prompt === 'string'
        ? t.prompt.trim().split(/\r?\n/)[0]?.slice(0, 40) ?? ''
        : '';
    const description = rawDescription ? rawDescription.trim() : promptLine;
    return {
      label: `${kind}#${index + 1}`,
      description,
      model: '',
      activity: '',
      outputTokens: 0,
      status: 'pending' as const,
    };
  });
}

/**
 * Fold one progress chunk into the subtask list. Returns a new array when
 * something changed, otherwise the same reference.
 */
export function applySubtaskProgress(
  items: SubtaskItem[],
  rawChunk: string,
): SubtaskItem[] {
  const chunk = rawChunk.startsWith(SUBAGENT_ACTIVITY_MARKER)
    ? rawChunk.slice(SUBAGENT_ACTIVITY_MARKER.length)
    : rawChunk;
  if (!chunk.trim()) return items;

  // TUI splits on " · " (U+00B7 middle dot with spaces).
  const parts = chunk.split(' \u{b7} ');
  const first = parts[0] ?? '';

  let label = '';
  let model: string | undefined;
  let activity: string | undefined;
  let status: SubtaskStatus = 'running';

  if (first === '\u{25cb} queued') {
    label = parts[1] ?? '';
    model = parts[2];
    activity = 'waiting';
    status = 'pending';
  } else if (first.startsWith('\u{21bb} ')) {
    label = first.slice('\u{21bb} '.length);
    model = parts[1];
    activity = 'running';
    status = 'running';
  } else if (first === '\u{2713} done') {
    label = parts[1] ?? '';
    model = parts[2];
    activity = 'completed';
    status = 'completed';
  } else if (first.startsWith('\u{2717} failed')) {
    label = parts[1] ?? '';
    model = parts[2];
    activity = first;
    status = 'failed';
  } else if (/^[a-z]+#\d+$/i.test(first)) {
    // Mid-flight activity: `explore#1 · reading files · tokens=384`
    label = first;
    activity = parts[1];
    status = 'running';
  } else {
    // Unstructured progress — leave list unchanged; caller may still show it.
    return items;
  }

  if (!label) return items;
  const idx = items.findIndex((item) => item.label === label);
  if (idx < 0) return items;

  const prev = items[idx]!;
  let outputTokens = prev.outputTokens;
  for (const part of parts) {
    if (part.startsWith('tokens=')) {
      const n = Number(part.slice('tokens='.length));
      if (Number.isFinite(n)) outputTokens = Math.max(outputTokens, n);
    }
  }

  const next = mergeSubtaskItem(prev, {
    label,
    description: prev.description,
    model: model ?? '',
    activity: activity ?? '',
    outputTokens,
    status,
  });
  if (next === prev) return items;

  const copy = items.slice();
  copy[idx] = next;
  return copy;
}

export function subtaskCounts(items: SubtaskItem[]): {
  completed: number;
  running: number;
  pending: number;
  failed: number;
  total: number;
} {
  let completed = 0;
  let running = 0;
  let pending = 0;
  let failed = 0;
  for (const item of items) {
    if (item.status === 'completed') completed++;
    else if (item.status === 'running') running++;
    else if (item.status === 'failed') failed++;
    else pending++;
  }
  return { completed, running, pending, failed, total: items.length };
}

/**
 * After reload, `task` tool output is often persisted as XML-ish blocks:
 *   `<task id="worker#1" model="auto" state="completed">…</task>`
 * Fold those into the parallel subtask panel so history matches the live view
 * (instead of dumping raw JSON args + XML output).
 */
export function applySubtaskResultsFromOutput(
  items: SubtaskItem[],
  output: string,
): SubtaskItem[] {
  if (!items.length || !output) return items;

  // Prefer opening tags with attributes; also accept self-closing / bare.
  const tagRe = /<task\b([^>]*)>/gi;
  let copy = items;
  let changed = false;
  let match: RegExpExecArray | null;
  while ((match = tagRe.exec(output)) !== null) {
    const attrs = match[1] ?? '';
    const id = /(?:^|\s)id="([^"]+)"/i.exec(attrs)?.[1]
      ?? /(?:^|\s)id='([^']+)'/i.exec(attrs)?.[1];
    if (!id) continue;
    const stateRaw = (
      /(?:^|\s)state="([^"]+)"/i.exec(attrs)?.[1]
      ?? /(?:^|\s)state='([^']+)'/i.exec(attrs)?.[1]
      ?? 'completed'
    ).toLowerCase();
    const model =
      /(?:^|\s)model="([^"]+)"/i.exec(attrs)?.[1]
      ?? /(?:^|\s)model='([^']+)'/i.exec(attrs)?.[1]
      ?? '';

    const status: SubtaskStatus =
      stateRaw === 'failed' || stateRaw === 'error'
        ? 'failed'
        : stateRaw === 'running' || stateRaw === 'in_progress'
          ? 'running'
          : stateRaw === 'pending' || stateRaw === 'queued'
            ? 'pending'
            : 'completed';

    let idx = copy.findIndex((item) => item.label === id);
    if (idx < 0) {
      // Args seed as explore#1 / worker#1; output id may match either form.
      idx = copy.findIndex(
        (item) =>
          item.label.endsWith(`#${id}`) ||
          id.endsWith(item.label) ||
          item.label.replace(/^.*#/, '') === id.replace(/^.*#/, ''),
      );
    }
    if (idx < 0) continue;

    const prev = copy[idx]!;
    const merged = mergeSubtaskItem(prev, {
      label: prev.label,
      description: prev.description,
      model,
      activity: status === 'running' ? 'running' : status,
      outputTokens: prev.outputTokens,
      status,
    }, true);
    if (merged === prev) continue;
    if (copy === items) copy = items.slice();
    copy[idx] = merged;
    changed = true;
  }

  // If output exists but no tags matched, and every row is still pending,
  // mark all completed (legacy summaries without structured tags).
  if (!changed && output.trim() && items.every((i) => i.status === 'pending')) {
    return items.map((i) => ({
      ...i,
      status: 'completed' as const,
      activity: 'completed',
    }));
  }

  return changed ? copy : items;
}

/**
 * Settle a FINISHED `task` tool result into its subtask rows.
 *
 * The live panel is driven by ephemeral `tool_progress` lines, so a row only
 * turns terminal when its `✓ done` / `✗ failed` line lands. Those lines are
 * best-effort: a lost/deduped one used to leave the row stuck on `running`
 * even though the tool result (and the header badge) already said done. This
 * folds the authoritative `<task id=… state=…>` blocks back in, seeding from
 * the dispatch args when the panel was never created.
 *
 * Returns `undefined` when there is nothing to settle, so callers can spread
 * it into a patch without triggering a pointless re-render.
 */
export function settleSubtasksFromOutput(
  tool: { name?: string; args?: string; subtasks?: SubtaskItem[] },
  output: string | undefined,
): { subtasks: SubtaskItem[] } | undefined {
  if (!output) return undefined;
  const seeded =
    tool.subtasks && tool.subtasks.length > 0
      ? tool.subtasks
      : tool.name === 'task'
        ? (subtasksFromTaskArgs(tool.args ?? '') ?? undefined)
        : undefined;
  if (!seeded || seeded.length === 0) return undefined;
  const next = applySubtaskResultsFromOutput(seeded, output);
  return next === seeded ? undefined : { subtasks: next };
}

/** Compact header detail for `task` (avoid dumping full JSON in the tool row). */
export function taskArgsSummary(argsJson: string): string {
  const items = subtasksFromTaskArgs(argsJson);
  if (!items || items.length === 0) return '';
  return `${items.length} subagents`;
}
