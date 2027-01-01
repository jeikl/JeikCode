// IPv4/IPv6 CIDR 监听规则解析、归一化、同族互斥与 Token 生效周期换算工具。

export type TokenTtlUnit = 's' | 'm' | 'h' | 'd' | 'mo' | 'y';

export const DEFAULT_WEBUI_TOKEN_TTL_SECS = 7 * 86400; // 7 天

export const TOKEN_TTL_UNITS: ReadonlyArray<{ unit: TokenTtlUnit; secs: number }> = [
  { unit: 's', secs: 1 },
  { unit: 'm', secs: 60 },
  { unit: 'h', secs: 3600 },
  { unit: 'd', secs: 86400 },
  { unit: 'mo', secs: 86400 * 30 },
  { unit: 'y', secs: 86400 * 365 },
];

export const CIDR_SCENARIOS = {
  loopback: ['127.0.0.1/32', '::1/128'],
  lan: [
    '127.0.0.1/32',
    '192.168.0.0/16',
    '10.0.0.0/8',
    '172.16.0.0/12',
    '::1/128',
    'fc00::/7',
    'fe80::/10',
  ],
  all: ['0.0.0.0/0', '::/0'],
} as const;

export const IPV4_PRESET_CIDRS = [
  '0.0.0.0/0',
  '127.0.0.1/32',
  '192.168.0.0/16',
  '10.0.0.0/8',
  '172.16.0.0/12',
] as const;

export const IPV6_PRESET_CIDRS = [
  '::/0',
  '::1/128',
  'fc00::/7',
  'fe80::/10',
] as const;

export function parseIpv4(ip: string): number | null {
  const parts = ip.trim().split('.');
  if (parts.length !== 4) return null;
  let value = 0;
  for (const part of parts) {
    if (!/^\d{1,3}$/.test(part)) return null;
    const n = Number(part);
    if (n < 0 || n > 255) return null;
    value = ((value << 8) | n) >>> 0;
  }
  return value;
}

export function isValidIpv6(raw: string): boolean {
  const ip = raw.trim().replace(/^\[|\]$/g, '');
  if (!ip || !ip.includes(':') || ip.includes(':::')) return false;
  const halves = ip.split('::');
  if (halves.length > 2) return false;
  const left = halves[0] ? halves[0].split(':') : [];
  const right = halves.length === 2 && halves[1] ? halves[1].split(':') : [];
  const hexOk = (seg: string) => /^[0-9a-fA-F]{1,4}$/.test(seg);
  if (!left.every(hexOk) || !right.every(hexOk)) return false;
  return halves.length === 2 ? left.length + right.length < 8 : left.length === 8;
}

export function expandIpv6ToHextets(raw: string): number[] | null {
  const ip = raw.trim().replace(/^\[|\]$/g, '');
  if (!isValidIpv6(ip)) return null;
  const halves = ip.split('::');
  const left = halves[0] ? halves[0].split(':').map((s) => parseInt(s, 16)) : [];
  const right =
    halves.length === 2 && halves[1] ? halves[1].split(':').map((s) => parseInt(s, 16)) : [];
  if (halves.length === 1) return left;
  return [...left, ...Array<number>(8 - left.length - right.length).fill(0), ...right];
}

export function ipv6ToBigInt(raw: string): bigint | null {
  const hextets = expandIpv6ToHextets(raw);
  if (!hextets) return null;
  let value = 0n;
  for (const h of hextets) {
    value = (value << 16n) | BigInt(h);
  }
  return value;
}

export function ipv6Prefix64(raw: string): string | null {
  const hextets = expandIpv6ToHextets(raw);
  if (!hextets) return null;
  return `${hextets
    .slice(0, 4)
    .map((n) => n.toString(16))
    .join(':')}::/64`;
}

export function cidrFamily(cidr: string): 'v4' | 'v6' {
  return cidr.includes(':') ? 'v6' : 'v4';
}

export function normalizeCidrEntry(raw: string): { cidr?: string; family?: 'v4' | 'v6'; invalidReason?: 'ipv6' | 'prefix_v4' | 'prefix_v6' | 'format' } {
  const text = raw.trim().replace(/^\[|\]$/g, '');
  if (!text) return {};
  const slashIdx = text.indexOf('/');
  const ipPart = (slashIdx >= 0 ? text.slice(0, slashIdx) : text).trim().replace(/^\[|\]$/g, '');
  const prefixPart = slashIdx >= 0 ? text.slice(slashIdx + 1).trim() : null;

  if (ipPart.includes(':')) {
    if (!isValidIpv6(ipPart)) return { invalidReason: 'ipv6' };
    const prefix = prefixPart === null ? (ipv6ToBigInt(ipPart) === 0n ? 0 : 128) : Number(prefixPart);
    if (prefixPart !== null && (!/^\d+$/.test(prefixPart) || prefix < 0 || prefix > 128)) {
      return { invalidReason: 'prefix_v6' };
    }
    return { cidr: `${ipPart.toLowerCase()}/${prefix}`, family: 'v6' };
  }

  const v4 = parseIpv4(ipPart);
  if (v4 === null) return { invalidReason: 'format' };
  const prefix = prefixPart === null ? (v4 === 0 ? 0 : 32) : Number(prefixPart);
  if (prefixPart !== null && (!/^\d+$/.test(prefixPart) || prefix < 0 || prefix > 32)) {
    return { invalidReason: 'prefix_v4' };
  }
  return { cidr: `${ipPart}/${prefix}`, family: 'v4' };
}

/**
 * 将 `--host` 字符串（兼容旧 `0.0.0.0`、`127.0.0.1`、`::`、`::1` 以及逗号分隔 CIDR）
 * 解析为规范化的 CIDR 气泡列表。
 */
export function parseHostCidrList(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  const out: string[] = [];
  const push = (cidr: string) => {
    if (!out.includes(cidr)) out.push(cidr);
  };
  for (const piece of trimmed.split(',')) {
    const part = piece.trim();
    if (!part) continue;
    if (part.toLowerCase() === 'localhost') {
      push('127.0.0.1/32');
      push('::1/128');
      continue;
    }
    if (part === '0.0.0.0' || part === '0.0.0.0/0') {
      push('0.0.0.0/0');
      if (!trimmed.includes(',')) push('::/0');
      continue;
    }
    if (part === '::' || part === '[::]') {
      push('::/0');
      continue;
    }
    if (part === '127.0.0.1' && !trimmed.includes(',')) {
      push('127.0.0.1/32');
      push('::1/128');
      continue;
    }
    const norm = normalizeCidrEntry(part);
    if (norm.cidr) push(norm.cidr);
  }
  return out;
}

export function toggleCidrWithExclusivity(prev: string[], rawCidr: string): string[] {
  const norm = normalizeCidrEntry(rawCidr);
  if (!norm.cidr || !norm.family) return prev;
  const target = norm.cidr;
  if (prev.includes(target)) {
    return prev.filter((item) => item !== target);
  }
  if (target === '0.0.0.0/0') {
    return [...prev.filter((item) => cidrFamily(item) !== 'v4'), target];
  }
  if (target === '::/0') {
    return [...prev.filter((item) => cidrFamily(item) !== 'v6'), target];
  }
  const next = prev.filter((item) =>
    norm.family === 'v4' ? item !== '0.0.0.0/0' : item !== '::/0',
  );
  return [...next, target];
}

export function addCidrWithExclusivity(prev: string[], rawCidr: string): string[] {
  const norm = normalizeCidrEntry(rawCidr);
  if (!norm.cidr || !norm.family) return prev;
  if (prev.includes(norm.cidr)) return prev;
  return toggleCidrWithExclusivity(prev, norm.cidr);
}

export function sameCidrSet(a: readonly string[], b: readonly string[]): boolean {
  if (a.length !== b.length) return false;
  const setA = new Set(a);
  return b.every((item) => setA.has(item));
}

export function ipv4InCidr(ipStr: string, cidr: string): boolean {
  const [netStr, pStr] = cidr.split('/');
  const ip = parseIpv4(ipStr);
  const net = parseIpv4(netStr ?? '');
  const prefix = Number(pStr ?? '32');
  if (ip === null || net === null || Number.isNaN(prefix) || prefix < 0 || prefix > 32) {
    return false;
  }
  if (prefix === 0) return true;
  const mask = (0xffffffff << (32 - prefix)) >>> 0;
  return (ip & mask) === (net & mask);
}

export function ipv6InCidr(ipStr: string, cidr: string): boolean {
  const [netStr, pStr] = cidr.split('/');
  const ip = ipv6ToBigInt(ipStr);
  const net = ipv6ToBigInt(netStr ?? '');
  const prefix = Number(pStr ?? '128');
  if (ip === null || net === null || Number.isNaN(prefix) || prefix < 0 || prefix > 128) {
    return false;
  }
  if (prefix === 0) return true;
  const shift = BigInt(128 - prefix);
  return (ip >> shift) === (net >> shift);
}

export function ipMatchesAnyCidr(rawIp: string, cidrs: readonly string[]): boolean {
  const ip = rawIp.trim().replace(/^\[|\]$/g, '');
  if (!ip) return false;
  if (ip.toLowerCase() === 'localhost') {
    return cidrs.some((c) => ipv4InCidr('127.0.0.1', c) || ipv6InCidr('::1', c));
  }
  if (ip.includes(':')) {
    return cidrs.some((c) => cidrFamily(c) === 'v6' && ipv6InCidr(ip, c));
  }
  if (parseIpv4(ip) !== null) {
    return cidrs.some((c) => cidrFamily(c) === 'v4' && ipv4InCidr(ip, c));
  }
  return true;
}

export function isLoopbackOnlyCidrs(cidrs: readonly string[]): boolean {
  if (cidrs.length === 0) return false;
  return cidrs.every((cidr) => {
    if (cidrFamily(cidr) === 'v6') {
      return cidr === '::1/128';
    }
    const [netStr, pStr] = cidr.split('/');
    const prefix = Number(pStr ?? '32');
    return prefix >= 8 && ipv4InCidr(netStr ?? '', '127.0.0.0/8');
  });
}

export function isIpLiteralHost(raw: string): boolean {
  const host = raw.trim().replace(/^\[|\]$/g, '');
  return parseIpv4(host) !== null || isValidIpv6(host);
}

export function ttlSecsToParts(secs: number): { enabled: boolean; amount: number; unit: TokenTtlUnit } {
  if (!Number.isFinite(secs) || secs <= 0) {
    return { enabled: false, amount: 7, unit: 'd' };
  }
  const clean = Math.max(1, Math.round(secs));
  for (const meta of [...TOKEN_TTL_UNITS].reverse()) {
    if (clean >= meta.secs && clean % meta.secs === 0) {
      return { enabled: true, amount: Math.min(9999, clean / meta.secs), unit: meta.unit };
    }
  }
  return { enabled: true, amount: Math.min(9999, clean), unit: 's' };
}

export function ttlPartsToSecs(amount: number, unit: TokenTtlUnit): number {
  const meta = TOKEN_TTL_UNITS.find((u) => u.unit === unit) ?? TOKEN_TTL_UNITS[3]!;
  return Math.max(1, Math.min(9999, Math.round(amount || 1))) * meta.secs;
}
