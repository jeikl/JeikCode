export type UpdateRegion = 'global' | 'china';

export interface UpdateMirrorItem {
  url: string;
  preferred?: boolean;
  custom?: boolean;
}

export interface UpdateSourceSettings {
  region: UpdateRegion;
  mirror: string;
  custom_mirrors: string[];
}

export interface UpdateMirrorProbe {
  url: string;
  status: 'idle' | 'testing' | 'ok' | 'timeout';
  ms?: number;
}

export const BUILTIN_UPDATE_MIRRORS: UpdateMirrorItem[] = [
  { url: 'https://v4.gh-proxy.org', preferred: true },
  { url: 'https://gh-proxy.org' },
  { url: 'https://v6.gh-proxy.org' },
  { url: 'https://g.blfrp.cn' },
];

export const DEFAULT_CHINA_MIRROR = BUILTIN_UPDATE_MIRRORS[0].url;
const STORAGE_KEY_UPDATE_SOURCE = 'jeikcode_update_source_config_v1';

export function normalizeUpdateMirrorUrl(raw: string): string | null {
  const trimmed = raw.trim().replace(/\/+$/, '');
  if (!/^https?:\/\/[^/\s]+/i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    return parsed.origin + parsed.pathname.replace(/\/+$/, '');
  } catch {
    return null;
  }
}

export function mergeMirrorList(customMirrors: string[]): UpdateMirrorItem[] {
  const builtinLower = new Set(BUILTIN_UPDATE_MIRRORS.map((m) => m.url.toLowerCase()));
  const dedupedCustom: UpdateMirrorItem[] = [];
  const seen = new Set<string>(builtinLower);
  for (const raw of customMirrors) {
    const norm = normalizeUpdateMirrorUrl(raw);
    if (!norm) continue;
    const key = norm.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    dedupedCustom.push({ url: norm, custom: true });
  }
  return [...BUILTIN_UPDATE_MIRRORS, ...dedupedCustom];
}

export function loadFallbackUpdateSource(): UpdateSourceSettings {
  if (typeof window === 'undefined') {
    return { region: 'global', mirror: DEFAULT_CHINA_MIRROR, custom_mirrors: [] };
  }
  try {
    const raw = localStorage.getItem(STORAGE_KEY_UPDATE_SOURCE);
    if (raw) {
      const parsed = JSON.parse(raw);
      const custom = Array.isArray(parsed?.custom_mirrors)
        ? parsed.custom_mirrors
            .map((v: unknown) => (typeof v === 'string' ? normalizeUpdateMirrorUrl(v) : null))
            .filter((v: string | null): v is string => Boolean(v))
        : [];
      const region: UpdateRegion = parsed?.region === 'china' ? 'china' : 'global';
      const mirror =
        (typeof parsed?.mirror === 'string' && normalizeUpdateMirrorUrl(parsed.mirror)) ||
        DEFAULT_CHINA_MIRROR;
      return { region, mirror, custom_mirrors: custom };
    }
  } catch {
    // Ignore storage read errors.
  }
  return { region: 'global', mirror: DEFAULT_CHINA_MIRROR, custom_mirrors: [] };
}

export function saveFallbackUpdateSource(cfg: UpdateSourceSettings): void {
  if (typeof window === 'undefined') return;
  try {
    localStorage.setItem(STORAGE_KEY_UPDATE_SOURCE, JSON.stringify(cfg));
  } catch {
    // Ignore storage quota or private mode restrictions.
  }
}

export async function probeMirrorInBrowser(mirror: string, timeoutMs = 4500): Promise<UpdateMirrorProbe> {
  const clean = mirror.replace(/\/+$/, '');
  const probeUrl = `${clean}/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1?probe=${Date.now()}`;
  const start = performance.now();
  try {
    const resp = await fetch(probeUrl, {
      method: 'GET',
      mode: 'cors',
      cache: 'no-store',
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (!resp.ok) return { url: mirror, status: 'timeout' };
    return { url: mirror, status: 'ok', ms: Math.max(1, Math.round(performance.now() - start)) };
  } catch {
    const fallbackStart = performance.now();
    try {
      await fetch(probeUrl, {
        method: 'GET',
        mode: 'no-cors',
        cache: 'no-store',
        signal: AbortSignal.timeout(Math.min(timeoutMs, 3000)),
      });
      return {
        url: mirror,
        status: 'ok',
        ms: Math.max(1, Math.round(performance.now() - fallbackStart)),
      };
    } catch {
      return { url: mirror, status: 'timeout' };
    }
  }
}
