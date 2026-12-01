/** Pure selection resolution so ModelSelector never masks a missing configured id behind the default model. */
export interface ModelCatalogEntry {
  provider: string;
  is_default?: boolean;
}

export type ModelSelectionResolution<T extends ModelCatalogEntry> =
  | { status: 'matched'; model: T; requested: string }
  | { status: 'default'; model: T | undefined }
  | { status: 'loading'; requested: string }
  | { status: 'missing'; requested: string };

/**
 * Resolve a requested provider/selection id against the loaded model catalog.
 *
 * - Empty/null values follow the default entry (falling back to the first model).
 * - Non-empty ids return `matched` when found, `loading` before the catalog has loaded,
 *   and `missing` once the catalog has loaded without that id.
 */
export function resolveModelSelection<T extends ModelCatalogEntry>(
  models: readonly T[],
  value: string | null | undefined,
  loaded: boolean,
): ModelSelectionResolution<T> {
  const requested = typeof value === 'string' ? value.trim() : '';
  if (!requested) {
    const fallback = models.find((m) => m.is_default) ?? models[0];
    return { status: 'default', model: fallback };
  }

  const matched = models.find((m) => m.provider === requested);
  if (matched) {
    return { status: 'matched', model: matched, requested };
  }

  if (!loaded) {
    return { status: 'loading', requested };
  }

  return { status: 'missing', requested };
}

/** Return the trimmed missing selection id if `value` is explicitly set but absent from a loaded catalog. */
export function getMissingModelName(
  models: readonly ModelCatalogEntry[],
  value: string | null | undefined,
  loaded: boolean,
): string | null {
  const res = resolveModelSelection(models, value, loaded);
  return res.status === 'missing' ? res.requested : null;
}
