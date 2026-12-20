/** Linkify log lines without altering the original text used for copy/selection. */

export type LogLinkSegment =
  | { kind: 'text'; text: string }
  | { kind: 'link'; text: string; url: string };

type RawMatch = {
  start: number;
  end: number;
  text: string;
  url: string;
  explicit: boolean;
};

const PATH_CHARS = `[^\\s<>"'\`，。；、）】》」』]`;
const EXPLICIT_URL_RE = new RegExp(
  `(?<![A-Za-z0-9_])https?:\\/\\/(?:\\[[0-9A-Fa-f:.]+\\]|localhost|(?:\\d{1,3}\\.){3}\\d{1,3}|[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*)(?::\\d+)?(?:[/?#]${PATH_CHARS}*)?(?![A-Za-z0-9])`,
  'gi',
);
const HOST_PORT_RE = new RegExp(
  `(?<![A-Za-z0-9_.-])(?:localhost|(?:\\d{1,3}\\.){3}\\d{1,3}|\\[[0-9A-Fa-f:.]+\\]|(?:[A-Za-z][A-Za-z0-9-]*(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*)|(?:(?:[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?\\.)+[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)):(\\d{1,5})(?:[/?#]${PATH_CHARS}*)?(?![A-Za-z0-9])`,
  'gi',
);

function isValidPort(raw: string): boolean {
  if (!/^\d+$/.test(raw)) return false;
  const port = Number(raw);
  return Number.isInteger(port) && port > 0 && port <= 65535;
}

function isValidIpv4(raw: string): boolean {
  const parts = raw.split('.');
  return (
    parts.length === 4 &&
    parts.every((part) => /^\d{1,3}$/.test(part) && Number(part) <= 255)
  );
}

function isValidSchemelessHost(host: string): boolean {
  if (host.startsWith('[')) return host.endsWith(']') && host.length > 2;
  if (/^\d+(?:\.\d+){3}$/.test(host)) return isValidIpv4(host);
  return host.length > 0 && !host.startsWith('.') && !host.endsWith('.');
}

function splitAuthority(authority: string): { host: string; port: string | null } | null {
  if (!authority) return null;
  if (authority.startsWith('[')) {
    const close = authority.indexOf(']');
    if (close <= 1) return null;
    const host = authority.slice(0, close + 1);
    const rest = authority.slice(close + 1);
    if (!rest) return { host, port: null };
    if (!rest.startsWith(':')) return null;
    return { host, port: rest.slice(1) };
  }
  const colon = authority.lastIndexOf(':');
  if (colon < 0) return { host: authority, port: null };
  return { host: authority.slice(0, colon), port: authority.slice(colon + 1) };
}

function trimTrailingPunctuation(raw: string): string {
  let end = raw.length;
  const simpleTrailing = '.,;:!?，。；：！？';
  while (end > 0) {
    const ch = raw[end - 1];
    if (simpleTrailing.includes(ch)) {
      end -= 1;
      continue;
    }
    if (ch === ')' || ch === ']' || ch === '}') {
      const open = ch === ')' ? '(' : ch === ']' ? '[' : '{';
      const slice = raw.slice(0, end);
      let opens = 0;
      let closes = 0;
      for (const c of slice) {
        if (c === open) opens += 1;
        else if (c === ch) closes += 1;
      }
      if (closes > opens) {
        end -= 1;
        continue;
      }
    }
    break;
  }
  return raw.slice(0, end);
}

function buildExplicitMatch(match: RegExpExecArray): RawMatch | null {
  const trimmed = trimTrailingPunctuation(match[0]);
  if (!trimmed) return null;
  const schemeMatch = trimmed.match(/^(https?):\/\/([^/?#]*)/i);
  if (!schemeMatch) return null;
  const authority = splitAuthority(schemeMatch[2]);
  if (!authority || !authority.host) return null;
  if (authority.host.startsWith('[')) {
    if (!authority.host.endsWith(']')) return null;
  } else if (/^\d+(?:\.\d+){3}$/.test(authority.host)) {
    if (!isValidIpv4(authority.host)) return null;
  } else if (!/^[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]*[A-Za-z0-9])?)*$/.test(authority.host)) {
    return null;
  }
  if (authority.port !== null && !isValidPort(authority.port)) return null;
  return {
    start: match.index,
    end: match.index + trimmed.length,
    text: trimmed,
    url: trimmed,
    explicit: true,
  };
}

function buildHostPortMatch(match: RegExpExecArray): RawMatch | null {
  const trimmed = trimTrailingPunctuation(match[0]);
  if (!trimmed) return null;
  const authorityRaw = trimmed.split(/[/?#]/, 1)[0];
  const authority = splitAuthority(authorityRaw);
  if (!authority || authority.port === null) return null;
  if (!isValidSchemelessHost(authority.host)) return null;
  if (!isValidPort(authority.port)) return null;
  return {
    start: match.index,
    end: match.index + trimmed.length,
    text: trimmed,
    url: `http://${trimmed}`,
    explicit: false,
  };
}

function collectMatches(line: string): RawMatch[] {
  const matches: RawMatch[] = [];
  EXPLICIT_URL_RE.lastIndex = 0;
  for (const match of line.matchAll(EXPLICIT_URL_RE)) {
    const parsed = buildExplicitMatch(match as RegExpExecArray);
    if (parsed) matches.push(parsed);
  }
  HOST_PORT_RE.lastIndex = 0;
  for (const match of line.matchAll(HOST_PORT_RE)) {
    const parsed = buildHostPortMatch(match as RegExpExecArray);
    if (parsed) matches.push(parsed);
  }
  matches.sort((a, b) => a.start - b.start || (a.explicit === b.explicit ? 0 : a.explicit ? -1 : 1));
  const nonOverlapping: RawMatch[] = [];
  let cursor = 0;
  for (const match of matches) {
    if (match.start < cursor) continue;
    nonOverlapping.push(match);
    cursor = match.end;
  }
  return nonOverlapping;
}

export function tokenizeLogLine(line: string): LogLinkSegment[] {
  if (!line) return [{ kind: 'text', text: line }];
  const matches = collectMatches(line);
  if (matches.length === 0) return [{ kind: 'text', text: line }];

  const segments: LogLinkSegment[] = [];
  let cursor = 0;
  for (const match of matches) {
    if (match.start > cursor) {
      segments.push({ kind: 'text', text: line.slice(cursor, match.start) });
    }
    segments.push({ kind: 'link', text: match.text, url: match.url });
    cursor = match.end;
  }
  if (cursor < line.length) {
    segments.push({ kind: 'text', text: line.slice(cursor) });
  }
  return segments;
}
