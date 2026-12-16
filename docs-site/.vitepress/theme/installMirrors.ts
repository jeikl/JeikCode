export type InstallRegion = 'global' | 'china'

export interface MirrorPreset {
  url: string
  preferred?: boolean
  custom?: boolean
}

export interface MirrorProbeState {
  status: 'idle' | 'testing' | 'ok' | 'timeout'
  ms?: number
}

export const BUILTIN_INSTALL_MIRRORS: MirrorPreset[] = [
  { url: 'https://v4.gh-proxy.org', preferred: true },
  { url: 'https://gh-proxy.org' },
  { url: 'https://v6.gh-proxy.org' },
  { url: 'https://g.blfrp.cn' },
]

export const DEFAULT_CHINA_MIRROR = BUILTIN_INSTALL_MIRRORS[0].url

export const RAW_INSTALL_SH_URL =
  'https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh'
export const RAW_INSTALL_PS1_URL =
  'https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1'
export const RAW_DESKTOP_LATEST_URL =
  'https://github.com/jeikl/JeikCode/releases/latest'

export const INSTALL_SOURCE_STORAGE_KEY = 'jeikcode_docs_install_source_v1'

/** 仅简体中文自动推荐中国大陆源，其余语种自动选择全球直连。 */
export function resolveDefaultInstallRegion(langCode: string): InstallRegion {
  return langCode === 'zh' ? 'china' : 'global'
}

export interface PersistedInstallSource {
  region: InstallRegion
  selectedMirror: string
  customMirrors: string[]
}

export function normalizeMirrorUrl(raw: string): string | null {
  const trimmed = raw.trim().replace(/\/+$/, '')
  if (!/^https?:\/\/[^/\s]+/i.test(trimmed)) return null
  try {
    const parsed = new URL(trimmed)
    return parsed.origin + parsed.pathname.replace(/\/+$/, '')
  } catch {
    return null
  }
}

export function applyMirrorUrl(mirror: string, rawUrl: string): string {
  const clean = mirror.replace(/\/+$/, '')
  if (clean.includes('{url}')) {
    return clean.replace('{url}', rawUrl)
  }
  return `${clean}/${rawUrl}`
}

export function mergeInstallMirrors(customMirrors: string[]): MirrorPreset[] {
  const seen = new Set(BUILTIN_INSTALL_MIRRORS.map((item) => item.url.toLowerCase()))
  const customEntries: MirrorPreset[] = []
  for (const raw of customMirrors) {
    const normalized = normalizeMirrorUrl(raw)
    if (!normalized) continue
    const key = normalized.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    customEntries.push({ url: normalized, custom: true })
  }
  return [...BUILTIN_INSTALL_MIRRORS, ...customEntries]
}

export function formatMirrorProbeDisplay(
  entry: MirrorProbeState | undefined,
  labels: { mirrorTesting: string; mirrorTimeout: string },
) {
  if (!entry || entry.status === 'idle') {
    return { text: '--', tone: 'muted' as const, testing: false }
  }
  if (entry.status === 'testing') {
    return { text: labels.mirrorTesting, tone: 'muted' as const, testing: true }
  }
  if (entry.status === 'timeout') {
    return { text: labels.mirrorTimeout, tone: 'error' as const, testing: false }
  }
  const ms = entry.ms ?? 0
  const tone = ms <= 250 ? ('good' as const) : ms <= 900 ? ('warn' as const) : ('error' as const)
  return { text: `${ms} ms`, tone, testing: false }
}

export function buildInstallCommands(region: InstallRegion, mirror: string) {
  if (region === 'china') {
    const activeMirror = normalizeMirrorUrl(mirror) || DEFAULT_CHINA_MIRROR
    const shUrl = applyMirrorUrl(activeMirror, RAW_INSTALL_SH_URL)
    const ps1Url = applyMirrorUrl(activeMirror, RAW_INSTALL_PS1_URL)
    return {
      activeMirror,
      shUrl,
      ps1Url,
      desktopUrl: RAW_DESKTOP_LATEST_URL,
      unixCommand: `curl -fsSL ${shUrl} | JEIKCODE_MIRROR="${activeMirror}" sh`,
      windowsCommand: `$env:JEIKCODE_MIRROR="${activeMirror}"; irm ${ps1Url} | iex`,
    }
  }

  return {
    activeMirror: '',
    shUrl: RAW_INSTALL_SH_URL,
    ps1Url: RAW_INSTALL_PS1_URL,
    desktopUrl: RAW_DESKTOP_LATEST_URL,
    unixCommand: `curl -fsSL ${RAW_INSTALL_SH_URL} | sh`,
    windowsCommand: `irm ${RAW_INSTALL_PS1_URL} | iex`,
  }
}

export function loadPersistedInstallSource(defaultRegion: InstallRegion): PersistedInstallSource {
  if (typeof window === 'undefined') {
    return {
      region: defaultRegion,
      selectedMirror: DEFAULT_CHINA_MIRROR,
      customMirrors: [],
    }
  }
  try {
    const raw = localStorage.getItem(INSTALL_SOURCE_STORAGE_KEY)
    if (raw) {
      const parsed = JSON.parse(raw)
      const customMirrors = Array.isArray(parsed.customMirrors)
        ? parsed.customMirrors
            .map((item: unknown) => (typeof item === 'string' ? normalizeMirrorUrl(item) : null))
            .filter((item: string | null): item is string => Boolean(item))
        : []
      const region: InstallRegion = parsed.region === 'china' || parsed.region === 'global'
        ? parsed.region
        : defaultRegion
      const normalizedSelected =
        typeof parsed.selectedMirror === 'string' ? normalizeMirrorUrl(parsed.selectedMirror) : null
      return {
        region,
        selectedMirror: normalizedSelected || DEFAULT_CHINA_MIRROR,
        customMirrors,
      }
    }
  } catch {
    // Ignore malformed localStorage state.
  }
  return {
    region: defaultRegion,
    selectedMirror: DEFAULT_CHINA_MIRROR,
    customMirrors: [],
  }
}

export function savePersistedInstallSource(state: PersistedInstallSource): void {
  if (typeof window === 'undefined') return
  try {
    localStorage.setItem(INSTALL_SOURCE_STORAGE_KEY, JSON.stringify(state))
  } catch {
    // Ignore storage quota or private mode restrictions.
  }
}

export async function probeMirrorLatency(mirror: string, timeoutMs = 4500): Promise<MirrorProbeState> {
  const target = `${applyMirrorUrl(mirror, RAW_INSTALL_PS1_URL)}?probe=${Date.now()}`
  const started = performance.now()
  try {
    const res = await fetch(target, {
      method: 'GET',
      mode: 'cors',
      cache: 'no-store',
      signal: AbortSignal.timeout(timeoutMs),
    })
    if (!res.ok) {
      return { status: 'timeout' }
    }
    return { status: 'ok', ms: Math.max(1, Math.round(performance.now() - started)) }
  } catch {
    // Fallback to no-cors probe for mirrors without CORS headers while keeping real timeout/network failure detection.
    const fallbackStart = performance.now()
    try {
      await fetch(target, {
        method: 'GET',
        mode: 'no-cors',
        cache: 'no-store',
        signal: AbortSignal.timeout(Math.min(timeoutMs, 3000)),
      })
      return { status: 'ok', ms: Math.max(1, Math.round(performance.now() - fallbackStart)) }
    } catch {
      return { status: 'timeout' }
    }
  }
}
