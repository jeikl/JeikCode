/** Parallelism for bulk MCP/Skills toggles and deletes. */
export const CAPABILITY_BATCH_CONCURRENCY = 4;

export interface SortableCapabilityLike {
  name: string;
  id?: string;
  updated_at?: number;
  addedAt?: number;
}

export interface FilterableCapabilityLike {
  name: string;
  id?: string;
  description?: string;
  error?: string;
  command?: string;
  url?: string;
  transport?: string;
  scope?: string;
  args?: string[];
}

export interface CapabilityBatchFailure<T> {
  item: T;
  cause: unknown;
}

function itemTimestamp(item: SortableCapabilityLike): number | null {
  const ts = item.updated_at ?? item.addedAt;
  return typeof ts === 'number' && Number.isFinite(ts) && ts > 0 ? ts : null;
}

/**
 * Sort MCP servers / Skills newest-first when timestamps exist, falling back to
 * case-insensitive alphabetical order (then `id`) when missing or tied.
 */
export function sortCapabilities<T extends SortableCapabilityLike>(items: readonly T[]): T[] {
  return [...items].sort((a, b) => {
    const bt = itemTimestamp(b);
    const at = itemTimestamp(a);
    if (bt !== null && at !== null && bt !== at) return bt - at;
    if (bt !== null && at === null) return 1;
    if (bt === null && at !== null) return -1;
    const byName = a.name.toLowerCase().localeCompare(b.name.toLowerCase());
    if (byName !== 0) return byName;
    if (a.name !== b.name) return a.name < b.name ? -1 : 1;
    const aid = a.id ?? '';
    const bid = b.id ?? '';
    return aid.toLowerCase().localeCompare(bid.toLowerCase());
  });
}

/** Filter MCP servers / Skills by case-insensitive substring across key metadata. */
export function filterCapabilities<T extends FilterableCapabilityLike>(
  items: readonly T[],
  query: string,
): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...items];
  return items.filter((item) => {
    if (item.name.toLowerCase().includes(q)) return true;
    if (item.id && item.id.toLowerCase().includes(q)) return true;
    if (item.description && item.description.toLowerCase().includes(q)) return true;
    if (item.error && item.error.toLowerCase().includes(q)) return true;
    if (item.transport && item.transport.toLowerCase().includes(q)) return true;
    if (item.command && item.command.toLowerCase().includes(q)) return true;
    if (item.url && item.url.toLowerCase().includes(q)) return true;
    if (item.scope && item.scope.toLowerCase().includes(q)) return true;
    if (item.args && item.args.join(' ').toLowerCase().includes(q)) return true;
    return false;
  });
}

/** Inclusive Shift-click range selection across the current visible row order. */
export function capabilityIdRange(
  order: readonly string[],
  anchorId: string | null,
  targetId: string,
): string[] {
  const targetIdx = order.indexOf(targetId);
  if (targetIdx === -1) return [];
  if (!anchorId) return [targetId];
  const anchorIdx = order.indexOf(anchorId);
  if (anchorIdx === -1) return [targetId];
  const start = Math.min(anchorIdx, targetIdx);
  const end = Math.max(anchorIdx, targetIdx);
  return order.slice(start, end + 1);
}

/**
 * Bounded worker-pool execution modeled after `deleteSessionsStreaming`:
 * invokes `onItemDone` immediately as each item finishes so the UI updates progressively
 * instead of blocking until the entire batch completes.
 */
export async function runCapabilityBatchStreaming<T>(
  items: readonly T[],
  runOne: (item: T) => Promise<void>,
  onItemDone: (item: T) => void,
  concurrency: number = CAPABILITY_BATCH_CONCURRENCY,
  onSettled?: () => void,
): Promise<{ succeeded: T[]; failed: CapabilityBatchFailure<T>[] }> {
  const succeeded: T[] = [];
  const failed: CapabilityBatchFailure<T>[] = [];
  if (items.length === 0) return { succeeded, failed };

  let cursor = 0;
  const workerCount = Math.max(1, Math.min(concurrency, items.length));
  await Promise.all(
    Array.from({ length: workerCount }, async () => {
      while (true) {
        const index = cursor;
        cursor += 1;
        if (index >= items.length) return;
        const item = items[index]!;
        try {
          await runOne(item);
          succeeded.push(item);
          onItemDone(item);
        } catch (cause) {
          failed.push({ item, cause });
        } finally {
          onSettled?.();
        }
      }
    }),
  );
  return { succeeded, failed };
}

/** Return names present in `baselineNames` that are no longer in `nextNames` (deduplicated). */
export function diffDeletedNames(
  baselineNames: readonly string[],
  nextNames: readonly string[],
): string[] {
  const nextSet = new Set(nextNames.map((n) => n.trim()).filter(Boolean));
  const seen = new Set<string>();
  const deleted: string[] = [];
  for (const raw of baselineNames) {
    const name = raw.trim();
    if (!name || seen.has(name) || nextSet.has(name)) continue;
    seen.add(name);
    deleted.push(name);
  }
  return deleted;
}
