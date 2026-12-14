import type { ContextReference } from '../api';

export type HashReferenceLabel = ContextReference & { label: string };

export interface HashReferenceRange {
  start: number;
  end: number;
  query: string;
}

export const MAX_HASH_REFERENCES = 8;

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Check whether `label` appears in `text` as a standalone `&...` token (start/whitespace bounded). */
export function hasReferenceLabel(text: string, label: string): boolean {
  if (!label) return false;
  const re = new RegExp(`(?:^|\\s)${escapeRegExp(label)}(?:$|\\s)`);
  return re.test(text);
}

/** Add or update a reference label while deduplicating `(project_hash, session_id)` and capping at `max`. */
export function upsertHashReference(
  list: HashReferenceLabel[],
  next: HashReferenceLabel,
  max = MAX_HASH_REFERENCES,
): HashReferenceLabel[] {
  const keyOf = (item: ContextReference) => `${item.project_hash}\0${item.session_id ?? ''}`;
  const targetKey = keyOf(next);
  const filtered = list.filter((item) => keyOf(item) !== targetKey);
  const combined = [...filtered, next];
  return combined.length > max ? combined.slice(combined.length - max) : combined;
}

/** Merge two reference label lists without duplicates, preserving order. */
export function mergeHashReferences(
  existing: HashReferenceLabel[],
  incoming: HashReferenceLabel[],
  max = MAX_HASH_REFERENCES,
): HashReferenceLabel[] {
  let acc = [...existing];
  for (const item of incoming) {
    acc = upsertHashReference(acc, item, max);
  }
  return acc;
}

/**
 * Detect an active `&` cross-project reference token at `cursor`.
 * Ignores `&` inside URLs/words (e.g. `a=1&b=2`) and `&&`, and supports inline
 * multi-reference composition as well as project/session names containing spaces
 * once `activeProjectName` has been chosen.
 */
export function detectHashReferenceRange(
  text: string,
  cursor: number,
  activeProjectName: string | null,
  existingRefs: HashReferenceLabel[] = [],
): HashReferenceRange | null {
  const prefix = text.slice(0, cursor);
  if (activeProjectName) {
    const marker = `&${activeProjectName}/`;
    const start = prefix.lastIndexOf(marker);
    if (start < 0) return null;
    if (start > 0 && !/\s/.test(prefix[start - 1])) return null;
    const query = prefix.slice(start + marker.length);
    if (query.includes('\n')) return null;
    return { start, end: cursor, query };
  }

  const start = prefix.lastIndexOf('&');
  if (start < 0) return null;
  if (start > 0 && !/\s/.test(prefix[start - 1])) return null;
  const afterAmp = prefix.slice(start + 1);
  if (afterAmp.startsWith('&') || /\s/.test(afterAmp)) return null;

  const tail = text.slice(start);
  if (
    existingRefs.some(
      (ref) => tail.startsWith(ref.label) && /\s/.test(tail[ref.label.length] ?? ''),
    )
  ) {
    return null;
  }

  const restAfterAmp = text.slice(start + 1);
  const wsOffset = restAfterAmp.search(/\s/);
  const end = wsOffset >= 0 ? start + 1 + wsOffset : text.length;
  return { start, end, query: afterAmp };
}

/** Replace the detected `&...` range with `replacement` and return updated text + cursor offset. */
export function replaceHashReferenceRange(
  text: string,
  range: HashReferenceRange,
  replacement: string,
): { text: string; cursor: number } {
  const next = text.slice(0, range.start) + replacement + text.slice(range.end);
  return { text: next, cursor: range.start + replacement.length };
}
