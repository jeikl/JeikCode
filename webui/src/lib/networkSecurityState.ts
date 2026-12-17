/** A remote snapshot may replace the editor only while no local edit or save is in flight. */
export function canSyncNetworkSecurity(dirty: boolean, saving: boolean): boolean {
  return !dirty && !saving;
}

export type SecurityMode = 'local' | 'intranet_https' | 'strict' | 'custom';

export interface PolicyShape {
  mode: SecurityMode;
  allow_loopback: boolean;
  allow_private: boolean;
  allow_link_local: boolean;
  allow_cgnat: boolean;
  allow_whitelist: boolean;
  whitelist: string[];
  require_intranet_https: boolean;
  require_public_https: boolean;
}

export function isValidIpv4(raw: string): boolean {
  const parts = raw.split('.');
  if (parts.length !== 4) return false;
  return parts.every((p) => {
    if (!/^\d{1,3}$/.test(p)) return false;
    if (p.length > 1 && p.startsWith('0')) return false;
    const n = Number(p);
    return Number.isInteger(n) && n >= 0 && n <= 255;
  });
}

export function isValidIpv6(raw: string): boolean {
  if (!raw || raw.includes('%')) return false;
  const doubleColons = raw.split('::');
  if (doubleColons.length > 2) return false;

  const parseGroups = (seg: string, allowTrailingV4: boolean): number | null => {
    if (!seg) return 0;
    const parts = seg.split(':');
    let count = 0;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      if (!part) return null;
      if (allowTrailingV4 && i === parts.length - 1 && part.includes('.')) {
        if (!isValidIpv4(part)) return null;
        count += 2;
      } else if (/^[0-9a-fA-F]{1,4}$/.test(part)) {
        count += 1;
      } else {
        return null;
      }
    }
    return count;
  };

  if (doubleColons.length === 2) {
    const leftCount = parseGroups(doubleColons[0], false);
    const rightCount = parseGroups(doubleColons[1], true);
    if (leftCount === null || rightCount === null) return false;
    return leftCount + rightCount < 8;
  }

  const total = parseGroups(raw, true);
  return total === 8;
}

/**
 * Normalize an IP / CIDR whitelist entry matching backend `[security.network]` rules:
 * - Bare 32-bit IPv4 (no `/mask`) automatically appends `/32`.
 * - Bare 128-bit IPv6 (no `/mask`) automatically appends `/128`.
 * - Explicit CIDR supports `/8`, `/16`, `/24`, `/32`, or any `/0..=32` (IPv4) and `/0..=128` (IPv6).
 * - Invalid entries return `null`.
 */
export function normalizeWhitelistEntry(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const slashIdx = trimmed.indexOf('/');
  if (slashIdx === -1) {
    if (isValidIpv4(trimmed)) return `${trimmed}/32`;
    if (isValidIpv6(trimmed)) return `${trimmed.toLowerCase()}/128`;
    return null;
  }

  if (trimmed.indexOf('/', slashIdx + 1) !== -1) return null;
  const addr = trimmed.slice(0, slashIdx).trim();
  const maskStr = trimmed.slice(slashIdx + 1).trim();
  if (!addr || !/^\d{1,3}$/.test(maskStr)) return null;
  if (maskStr.length > 1 && maskStr.startsWith('0')) return null;
  const prefix = Number(maskStr);

  if (isValidIpv4(addr)) {
    return prefix >= 0 && prefix <= 32 ? `${addr}/${prefix}` : null;
  }
  if (isValidIpv6(addr)) {
    return prefix >= 0 && prefix <= 128 ? `${addr.toLowerCase()}/${prefix}` : null;
  }
  return null;
}

/** Normalize and deduplicate a list of IP/CIDR whitelist strings. */
export function sanitizeWhitelist(entries: unknown): string[] {
  if (!Array.isArray(entries)) return [];
  const out: string[] = [];
  for (const item of entries) {
    if (typeof item !== 'string') continue;
    const norm = normalizeWhitelistEntry(item);
    if (norm && !out.includes(norm)) out.push(norm);
  }
  return out;
}

/** Apply a mode preset while preserving saved whitelist CIDR entries. */
export function applySecurityPresetMode(current: PolicyShape, mode: SecurityMode): PolicyShape {
  const whitelist = [...(current.whitelist ?? [])];
  if (mode === 'strict') {
    return {
      mode,
      allow_loopback: false,
      allow_private: false,
      allow_link_local: false,
      allow_cgnat: false,
      allow_whitelist: false,
      whitelist,
      require_intranet_https: false,
      require_public_https: false,
    };
  }
  if (mode === 'local' || mode === 'intranet_https') {
    return {
      mode,
      allow_loopback: true,
      allow_private: true,
      allow_link_local: false,
      allow_cgnat: true,
      allow_whitelist: false,
      whitelist,
      require_intranet_https: mode === 'intranet_https',
      require_public_https: false,
    };
  }
  return {
    ...current,
    mode: 'custom',
    whitelist,
  };
}

export function clonePolicyShape(raw: Partial<PolicyShape> | undefined, fallback: PolicyShape): PolicyShape {
  const mode: SecurityMode =
    raw?.mode === 'local' ||
    raw?.mode === 'intranet_https' ||
    raw?.mode === 'strict' ||
    raw?.mode === 'custom'
      ? raw.mode
      : fallback.mode;
  const whitelist = sanitizeWhitelist(raw?.whitelist ?? fallback.whitelist);
  const base: PolicyShape = {
    mode,
    allow_loopback: raw?.allow_loopback ?? fallback.allow_loopback,
    allow_private: raw?.allow_private ?? fallback.allow_private,
    allow_link_local: raw?.allow_link_local ?? fallback.allow_link_local,
    allow_cgnat: raw?.allow_cgnat ?? fallback.allow_cgnat,
    allow_whitelist: raw?.allow_whitelist ?? fallback.allow_whitelist,
    whitelist,
    require_intranet_https: raw?.require_intranet_https ?? fallback.require_intranet_https,
    require_public_https: raw?.require_public_https ?? fallback.require_public_https,
  };
  return mode === 'custom' ? base : applySecurityPresetMode(base, mode);
}
