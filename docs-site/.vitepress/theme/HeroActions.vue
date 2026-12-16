<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useData, withBase } from 'vitepress'
import { getLocalePrefix, getThemeMessages, resolveLangCode } from './i18n'
import {
  BUILTIN_INSTALL_MIRRORS,
  DEFAULT_CHINA_MIRROR,
  buildInstallCommands,
  formatMirrorProbeDisplay,
  loadPersistedInstallSource,
  mergeInstallMirrors,
  normalizeMirrorUrl,
  probeMirrorLatency,
  resolveDefaultInstallRegion,
  savePersistedInstallSource,
  type InstallRegion,
  type MirrorPreset,
  type MirrorProbeState,
} from './installMirrors'

const { lang, localeIndex } = useData()
const langCode = computed(() => resolveLangCode(localeIndex.value, lang.value))
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const prefix = computed(() => getLocalePrefix(localeIndex.value, lang.value))

const rootRef = ref<HTMLElement | null>(null)
const sourceRef = ref<HTMLElement | null>(null)
const open = ref(false)
const mirrorMenuOpen = ref(false)
const copied = ref<'ai' | 'unix' | 'windows' | null>(null)

const region = ref<InstallRegion>(resolveDefaultInstallRegion(langCode.value))
const selectedMirror = ref<string>(DEFAULT_CHINA_MIRROR)
const customMirrors = ref<string[]>([])
const customInput = ref('')
const customError = ref('')
const probes = ref<Record<string, MirrorProbeState>>({})

const mirrorList = computed<MirrorPreset[]>(() => mergeInstallMirrors(customMirrors.value))

const activeMirrorPreset = computed<MirrorPreset>(() => {
  return (
    mirrorList.value.find((item) => item.url === selectedMirror.value) ||
    BUILTIN_INSTALL_MIRRORS[0]
  )
})

const commandInfo = computed(() => buildInstallCommands(region.value, activeMirrorPreset.value.url))

function persistSourceState() {
  savePersistedInstallSource({
    region: region.value,
    selectedMirror: selectedMirror.value,
    customMirrors: customMirrors.value,
  })
}

let probeRunId = 0
async function runLatencyProbes(targets?: string[]) {
  const urls = targets && targets.length > 0 ? targets : mirrorList.value.map((item) => item.url)
  const runId = ++probeRunId
  const next = { ...probes.value }
  for (const url of urls) {
    next[url] = { status: 'testing' }
  }
  probes.value = next

  await Promise.all(
    urls.map(async (url) => {
      const result = await probeMirrorLatency(url)
      if (runId !== probeRunId && targets?.length !== 1) return
      probes.value = {
        ...probes.value,
        [url]: result,
      }
    }),
  )
}

function selectRegion(nextRegion: InstallRegion) {
  region.value = nextRegion
  if (nextRegion === 'china') {
    if (!mirrorList.value.some((item) => item.url === selectedMirror.value)) {
      selectedMirror.value = DEFAULT_CHINA_MIRROR
    }
    open.value = false
    mirrorMenuOpen.value = true
    persistSourceState()
    void runLatencyProbes()
    return
  }
  mirrorMenuOpen.value = false
  persistSourceState()
}

function toggleMirrorMenu() {
  mirrorMenuOpen.value = !mirrorMenuOpen.value
  if (mirrorMenuOpen.value) {
    open.value = false
    void runLatencyProbes()
  }
}

function selectMirror(url: string) {
  region.value = 'china'
  selectedMirror.value = url
  persistSourceState()
  void runLatencyProbes([url])
}

function removeCustomMirror(url: string) {
  customMirrors.value = customMirrors.value.filter((item) => item !== url)
  if (selectedMirror.value === url) {
    selectedMirror.value = DEFAULT_CHINA_MIRROR
  }
  persistSourceState()
}

function submitCustomMirror() {
  const normalized = normalizeMirrorUrl(customInput.value)
  if (!normalized) {
    customError.value = m.value.mirrorCustomErrorInvalid
    return
  }

  const existing = mirrorList.value.find(
    (item) => item.url.toLowerCase() === normalized.toLowerCase(),
  )
  if (existing) {
    customInput.value = ''
    customError.value = m.value.mirrorCustomErrorDuplicate
    selectMirror(existing.url)
    window.setTimeout(() => {
      if (customError.value === m.value.mirrorCustomErrorDuplicate) {
        customError.value = ''
      }
    }, 2400)
    return
  }

  customError.value = ''
  customMirrors.value = [...customMirrors.value, normalized]
  customInput.value = ''
  region.value = 'china'
  selectedMirror.value = normalized
  mirrorMenuOpen.value = true
  persistSourceState()
  void runLatencyProbes([normalized])
}

function formatProbe(url: string) {
  return formatMirrorProbeDisplay(probes.value[url], m.value)
}

function shortHost(url: string): string {
  return url.replace(/^https?:\/\//i, '')
}

function toggleOpen() {
  open.value = !open.value
  mirrorMenuOpen.value = false
}

function handleDocumentClick(event: MouseEvent) {
  const target = event.target as Node
  if (!sourceRef.value?.contains(target)) {
    mirrorMenuOpen.value = false
  }
  if (!rootRef.value?.contains(target)) {
    open.value = false
  }
}

function handleKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    mirrorMenuOpen.value = false
    open.value = false
  }
}

async function copyCommand(target: 'ai' | 'unix' | 'windows') {
  const command =
    target === 'ai'
      ? m.value.aiInstallPrompt
      : target === 'unix'
        ? commandInfo.value.unixCommand
        : commandInfo.value.windowsCommand
  try {
    await navigator.clipboard.writeText(command)
    copied.value = target
    window.setTimeout(() => {
      copied.value = null
    }, 1600)
  } catch {
    copied.value = null
  }
}

onMounted(() => {
  const recommendedRegion = resolveDefaultInstallRegion(langCode.value)
  const restored = loadPersistedInstallSource(recommendedRegion)
  const availableMirrors = mergeInstallMirrors(restored.customMirrors)
  // 进入页面时始终按当前语种推荐下载源（简体中文 -> 中国大陆，非简体中文 -> 全球），仅恢复镜像与自定义列表。
  region.value = recommendedRegion
  customMirrors.value = restored.customMirrors
  selectedMirror.value = availableMirrors.some((item) => item.url === restored.selectedMirror)
    ? restored.selectedMirror
    : DEFAULT_CHINA_MIRROR
  if (region.value === 'china') {
    void runLatencyProbes()
  }
  document.addEventListener('click', handleDocumentClick)
  document.addEventListener('keydown', handleKeydown)
})

watch(langCode, (code) => {
  if (typeof window === 'undefined') return
  // 手动或自动切换语种时同步切换推荐下载源。
  region.value = resolveDefaultInstallRegion(code)
  mirrorMenuOpen.value = false
  if (region.value === 'china') {
    void runLatencyProbes()
  }
})

onBeforeUnmount(() => {
  document.removeEventListener('click', handleDocumentClick)
  document.removeEventListener('keydown', handleKeydown)
})
</script>

<template>
  <div ref="rootRef" class="hero-actions">
    <!-- Download Source Bar (Matches Update Dialog Design) -->
    <div ref="sourceRef" class="hero-source-wrap">
      <div class="hero-source-bar">
        <span class="hero-source-label">{{ m.sourceLabel }}:</span>
        <div class="hero-region-toggle" role="group" :aria-label="m.sourceLabel">
          <button
            type="button"
            class="hero-region-btn"
            :class="{ active: region === 'global' }"
            @click="selectRegion('global')"
          >
            {{ m.regionGlobal }}
          </button>
          <button
            type="button"
            class="hero-region-btn"
            :class="{ active: region === 'china' }"
            @click="selectRegion('china')"
          >
            {{ m.regionChina }}
          </button>
        </div>

        <button
          v-if="region === 'china'"
          type="button"
          class="hero-mirror-trigger"
          :aria-expanded="mirrorMenuOpen"
          @click="toggleMirrorMenu"
        >
          <span class="mirror-dot" aria-hidden="true" />
          <span class="mirror-trigger-host">{{ shortHost(activeMirrorPreset.url) }}</span>
          <span v-if="activeMirrorPreset.preferred" class="mirror-preferred-pill">{{ m.mirrorPreferred }}</span>
          <span
            class="mirror-latency-pill"
            :class="formatProbe(activeMirrorPreset.url).tone"
          >
            {{ formatProbe(activeMirrorPreset.url).text }}
          </span>
          <span class="mirror-chevron" :class="{ open: mirrorMenuOpen }" aria-hidden="true">▾</span>
        </button>
        <span v-else class="hero-direct-note">{{ m.mirrorActiveDirect }}</span>
      </div>

      <div v-if="region === 'china' && mirrorMenuOpen" class="mirror-dropdown">
        <div class="mirror-dropdown-head">
          <span class="mirror-dropdown-title">{{ m.mirrorDropdownTitle }}</span>
          <button type="button" class="mirror-retest-btn" @click="runLatencyProbes()">
            <span aria-hidden="true">↻</span>
            <span>{{ m.mirrorRetest }}</span>
          </button>
        </div>

        <div class="mirror-dropdown-list">
          <div
            v-for="item in mirrorList"
            :key="item.url"
            class="mirror-item"
            :class="{ active: item.url === activeMirrorPreset.url }"
            role="button"
            tabindex="0"
            @click="selectMirror(item.url)"
            @keydown.enter.prevent="selectMirror(item.url)"
          >
            <div class="mirror-item-left">
              <span class="mirror-item-check" :class="{ visible: item.url === activeMirrorPreset.url }">✓</span>
              <span class="mirror-item-url">{{ item.url }}</span>
              <span v-if="item.preferred" class="mirror-badge preferred">{{ m.mirrorPreferred }}</span>
              <span v-else-if="item.custom" class="mirror-badge custom">{{ m.mirrorCustomBadge }}</span>
            </div>
            <div class="mirror-item-right">
              <span class="mirror-latency-pill" :class="formatProbe(item.url).tone">
                <span v-if="formatProbe(item.url).testing" class="mirror-spin" aria-hidden="true" />
                {{ formatProbe(item.url).text }}
              </span>
              <button
                v-if="item.custom"
                type="button"
                class="mirror-remove-btn"
                :aria-label="m.mirrorRemoveAria"
                :title="m.mirrorRemoveAria"
                @click.stop="removeCustomMirror(item.url)"
              >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                  <polyline points="3 6 5 6 21 6" />
                  <path d="M19 6l-1 14H6L5 6" />
                  <path d="M10 11v6" />
                  <path d="M14 11v6" />
                  <path d="M9 6V4h6v2" />
                </svg>
              </button>
            </div>
          </div>
        </div>

        <div class="mirror-custom-row">
          <input
            v-model="customInput"
            type="text"
            class="mirror-custom-input"
            :placeholder="m.mirrorCustomPlaceholder"
            @keydown.enter.prevent="submitCustomMirror"
          />
          <button
            type="button"
            class="mirror-custom-confirm"
            :aria-label="m.mirrorConfirmAria"
            @click="submitCustomMirror"
          >
            ✓
          </button>
        </div>
        <p v-if="customError" class="mirror-custom-error">{{ customError }}</p>
      </div>
    </div>

    <div class="hero-cta-row">
      <div class="install-wrap">
        <button
          type="button"
          class="install-trigger"
          :aria-expanded="open"
          aria-controls="hero-install-menu"
          @click="toggleOpen"
        >
          <span>{{ m.quickInstall }}</span>
          <span class="install-chevron" :class="{ open }" aria-hidden="true">⌄</span>
        </button>

        <div v-if="open" id="hero-install-menu" class="install-menu">
          <div class="install-option ai-install-option">
            <div class="install-option-head">
              <span class="install-option-title">
                <strong>{{ m.aiInstallTitle }}</strong>
              </span>
              <button type="button" @click="copyCommand('ai')">
                {{ copied === 'ai' ? m.copied : m.copy }}
              </button>
            </div>
            <p class="ai-prompt-text">{{ m.aiInstallPrompt }}</p>
          </div>

          <div class="install-option">
            <div class="install-option-head">
              <span class="install-option-title">
                <strong>macOS / Linux / OpenWrt</strong>
                <small class="install-option-note">{{ m.autoInstallHint }}</small>
              </span>
              <button type="button" @click="copyCommand('unix')">
                {{ copied === 'unix' ? m.copied : m.copy }}
              </button>
            </div>
            <code v-if="region === 'china'"><span class="syntax-command">curl</span> <span class="syntax-flag">-fsSL</span> <span class="syntax-url">{{ commandInfo.shUrl }}</span> <span class="syntax-pipe">|</span> <span class="syntax-env">JEIKCODE_MIRROR</span>=<span class="syntax-url">"{{ commandInfo.activeMirror }}"</span> <span class="syntax-command">sh</span></code>
            <code v-else><span class="syntax-command">curl</span> <span class="syntax-flag">-fsSL</span> <span class="syntax-url">{{ commandInfo.shUrl }}</span> <span class="syntax-pipe">|</span> <span class="syntax-command">sh</span></code>
          </div>

          <div class="install-option">
            <div class="install-option-head">
              <span class="install-option-title">
                <strong>Windows (PowerShell)</strong>
                <small class="install-option-note">{{ m.autoInstallHint }}</small>
              </span>
              <button type="button" @click="copyCommand('windows')">
                {{ copied === 'windows' ? m.copied : m.copy }}
              </button>
            </div>
            <code v-if="region === 'china'"><span class="syntax-env">$env:JEIKCODE_MIRROR</span>=<span class="syntax-url">"{{ commandInfo.activeMirror }}"</span>; <span class="syntax-command">irm</span> <span class="syntax-url">{{ commandInfo.ps1Url }}</span> <span class="syntax-pipe">|</span> <span class="syntax-command">iex</span></code>
            <code v-else><span class="syntax-command">irm</span> <span class="syntax-url">{{ commandInfo.ps1Url }}</span> <span class="syntax-pipe">|</span> <span class="syntax-command">iex</span></code>
          </div>

          <a class="desktop-option" :href="commandInfo.desktopUrl" target="_blank" rel="noopener noreferrer">
            <span>
              <strong>{{ m.desktopApp }}</strong>
              <small>Windows · macOS · Linux</small>
            </span>
            <span aria-hidden="true">↓</span>
          </a>

          <a class="all-options" :href="withBase(`${prefix}/guide/installation`)">
            {{ m.allInstallOptions }}
            <span aria-hidden="true">→</span>
          </a>
        </div>
      </div>

      <a class="docs-button" :href="withBase(`${prefix}/guide/introduction`)">
        {{ m.readDocs }}
      </a>
    </div>
  </div>
</template>

<style scoped>
.hero-actions {
  position: relative;
  z-index: 5;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 14px;
  margin-top: 22px;
}

.hero-cta-row {
  position: static;
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 14px;
}

.install-wrap {
  position: static;
}

.install-trigger,
.docs-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 12px;
  min-height: 50px;
  padding: 0 26px;
  border-radius: 10px;
  font-family: var(--vp-font-family-base);
  font-size: 16.5px;
  font-weight: 500;
  font-feature-settings: "cv11", "ss01";
  letter-spacing: -0.01em;
  line-height: 1;
  text-decoration: none;
  cursor: pointer;
  transition: color 160ms cubic-bezier(0.22, 1, 0.36, 1), background-color 160ms cubic-bezier(0.22, 1, 0.36, 1), border-color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.install-trigger {
  border: 1px solid transparent;
  background: var(--vp-button-brand-bg);
  color: var(--vp-button-brand-text);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.12);
}

.install-trigger:hover,
.install-trigger[aria-expanded="true"] {
  background: var(--vp-button-brand-hover-bg);
  color: var(--vp-button-brand-text);
}

.install-chevron {
  display: inline-flex;
  align-items: center;
  font-size: 14px;
  line-height: 1;
  transform: translateY(-2px);
  transition: transform 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.install-chevron.open {
  transform: translateY(1px) rotate(180deg);
}

.docs-button {
  border: 1px solid var(--vp-c-divider);
  background: var(--vp-button-alt-bg);
  color: var(--vp-button-alt-text);
}

.docs-button:hover {
  border-color: var(--vp-c-text-3);
  background: var(--vp-button-alt-hover-bg);
  color: var(--vp-button-alt-text);
}

/* Source Region & Mirror Bar ------------------------------------------------ */

.hero-source-wrap {
  position: relative;
  z-index: 30;
  display: flex;
  flex-direction: column;
  align-items: center;
  max-width: 100%;
}

.hero-source-bar {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: center;
  gap: 8px 10px;
  padding: 6px 12px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 12px;
  background: var(--preview-surface);
  box-shadow: var(--home-panel-shadow);
}

.hero-source-label {
  color: var(--vp-c-text-3);
  font-size: 12px;
  font-weight: 600;
}

.hero-region-toggle {
  display: inline-flex;
  padding: 2px;
  border: 1px solid var(--preview-border);
  border-radius: 8px;
  background: var(--preview-raised);
  gap: 2px;
}

.hero-region-btn {
  padding: 4px 10px;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--vp-c-text-2);
  font-size: 12px;
  font-weight: 600;
  line-height: 1.2;
  cursor: pointer;
  transition: all 150ms ease;
}

.hero-region-btn:hover {
  color: var(--vp-c-text-1);
}

.hero-region-btn.active {
  background: var(--preview-surface);
  color: var(--vp-c-brand-1);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.2);
}

.hero-mirror-trigger {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  padding: 4px 10px;
  border: 1px solid var(--preview-border);
  border-radius: 8px;
  background: var(--preview-raised);
  color: var(--vp-c-text-1);
  font-size: 12px;
  cursor: pointer;
  transition: border-color 150ms ease;
}

.hero-mirror-trigger:hover {
  border-color: var(--vp-c-brand-1);
}

.mirror-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--preview-positive);
  flex-shrink: 0;
}

.mirror-trigger-host {
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  font-weight: 500;
  direction: ltr;
}

.mirror-preferred-pill,
.mirror-badge {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  line-height: 1.4;
}

.mirror-preferred-pill,
.mirror-badge.preferred {
  background: var(--preview-accent-soft);
  color: var(--vp-c-brand-1);
}

.mirror-badge.custom {
  background: var(--vp-c-bg-soft);
  color: var(--vp-c-text-3);
}

.mirror-chevron {
  color: var(--vp-c-text-3);
  font-size: 12px;
  transition: transform 150ms ease;
}

.mirror-chevron.open {
  transform: rotate(180deg);
}

.hero-direct-note {
  color: var(--vp-c-text-3);
  font-size: 12px;
  padding-inline: 4px;
}

/* Mirror Dropdown Popover --------------------------------------------------- */

.mirror-dropdown {
  position: absolute;
  top: calc(100% + 8px);
  left: 50%;
  transform: translateX(-50%);
  z-index: 40;
  width: min(540px, calc(100vw - 32px));
  padding: 10px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 12px;
  background: var(--preview-surface);
  box-shadow: var(--preview-shadow);
  text-align: left;
}

.mirror-dropdown-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 2px 4px 8px;
  margin-bottom: 6px;
  border-bottom: 1px solid var(--preview-border);
}

.mirror-dropdown-title {
  color: var(--vp-c-text-1);
  font-size: 12px;
  font-weight: 600;
}

.mirror-retest-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  border: 1px solid var(--preview-border);
  border-radius: 6px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-size: 11px;
  cursor: pointer;
}

.mirror-retest-btn:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-text-1);
}

.mirror-dropdown-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.mirror-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 10px;
  border: 1px solid transparent;
  border-radius: 8px;
  cursor: pointer;
  transition: background-color 140ms ease, border-color 140ms ease;
}

.mirror-item:hover {
  background: var(--preview-raised);
  border-color: var(--preview-border);
}

.mirror-item.active {
  background: var(--preview-raised);
  border-color: var(--vp-c-brand-1);
}

.mirror-item-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.mirror-item-check {
  width: 14px;
  text-align: center;
  font-size: 12px;
  font-weight: 700;
  color: transparent;
  flex-shrink: 0;
}

.mirror-item-check.visible {
  color: var(--vp-c-brand-1);
}

.mirror-item-url {
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  direction: ltr;
}

.mirror-item-right {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.mirror-latency-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-family: var(--vp-font-family-mono);
  font-size: 11.5px;
  font-weight: 600;
  direction: ltr;
}

.mirror-latency-pill.good {
  color: var(--preview-positive);
}

.mirror-latency-pill.warn {
  color: #f59e0b;
}

.mirror-latency-pill.error {
  color: #ef4444;
}

.mirror-latency-pill.muted {
  color: var(--vp-c-text-3);
}

.mirror-spin {
  width: 10px;
  height: 10px;
  border: 1.5px solid var(--preview-border-strong);
  border-top-color: var(--vp-c-brand-1);
  border-radius: 50%;
  animation: mirror-spin 0.75s linear infinite;
}

@keyframes mirror-spin {
  to {
    transform: rotate(360deg);
  }
}

.mirror-remove-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: 0;
  border-radius: 5px;
  background: transparent;
  color: var(--vp-c-text-3);
  cursor: pointer;
}

.mirror-remove-btn:hover {
  background: var(--preview-surface);
  color: #ef4444;
}

.mirror-remove-btn svg {
  width: 13px;
  height: 13px;
}

.mirror-custom-row {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--preview-border);
}

.mirror-custom-input {
  flex: 1;
  min-width: 0;
  height: 32px;
  padding: 0 10px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 7px;
  background: var(--preview-raised);
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  direction: ltr;
}

.mirror-custom-input:focus {
  outline: none;
  border-color: var(--vp-c-brand-1);
}

.mirror-custom-confirm {
  height: 32px;
  min-width: 36px;
  padding: 0 10px;
  border: 0;
  border-radius: 7px;
  background: var(--vp-button-brand-bg);
  color: var(--vp-button-brand-text);
  font-size: 13px;
  font-weight: 700;
  cursor: pointer;
}

.mirror-custom-confirm:hover {
  background: var(--vp-button-brand-hover-bg);
}

.mirror-custom-error {
  margin: 6px 2px 0;
  color: #ef4444;
  font-size: 11.5px;
}

/* Quick Install Dropdown Menu ----------------------------------------------- */

.install-menu {
  position: absolute;
  top: calc(100% + 10px);
  left: 50%;
  transform: translateX(-50%);
  z-index: 20;
  width: min(820px, calc(100vw - 32px));
  padding: 8px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 14px;
  background: var(--preview-surface);
  box-shadow: var(--preview-shadow);
  text-align: left;
}

.install-option {
  padding: 11px 14px;
  border-bottom: 1px solid var(--preview-border);
}

.install-option-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  margin-bottom: 10px;
}

.install-option-title {
  display: inline-flex;
  align-items: baseline;
  flex-wrap: wrap;
  gap: 6px 10px;
}

.install-option-note {
  color: var(--vp-c-text-3);
  font-size: 12px;
  font-weight: 400;
  line-height: 1.4;
}

.install-option-head strong,
.desktop-option strong {
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-base);
  font-size: 17px;
  font-weight: 500;
  font-feature-settings: "cv11", "ss01";
  letter-spacing: -0.01em;
}

.install-option-head button {
  flex-shrink: 0;
  min-height: 28px;
  padding: 0 8px;
  border: 1px solid var(--preview-border);
  border-radius: 5px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-size: 11px;
  cursor: pointer;
}

.install-option-head button:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-text-1);
}

.ai-prompt-text {
  margin: 0;
  color: var(--vp-c-text-2);
  font-size: 13.5px;
  line-height: 1.65;
  white-space: normal;
  word-break: break-word;
}

.install-option code {
  display: block;
  overflow-x: auto;
  overflow-y: hidden;
  padding-bottom: 2px;
  color: var(--vp-c-text-2);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  font-variant-ligatures: none;
  line-height: 1.7;
  scrollbar-color: var(--preview-border-strong) transparent;
  scrollbar-width: thin;
  white-space: nowrap;
}

.install-option code::-webkit-scrollbar {
  height: 4px;
}

.install-option code::-webkit-scrollbar-thumb {
  border-radius: 2px;
  background: var(--preview-border-strong);
}

.syntax-command {
  color: #34d399;
}

.syntax-flag {
  color: #fbbf24;
}

.syntax-env {
  color: #c084fc;
}

.syntax-url {
  color: #38bdf8;
}

.syntax-pipe {
  color: #fb7185;
}

.desktop-option {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 54px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--preview-border);
  color: var(--vp-c-text-2);
  text-decoration: none;
}

.desktop-option:hover {
  color: var(--vp-c-text-1);
}

.desktop-option > span:first-child {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.desktop-option small {
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
}

.all-options {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 36px;
  padding: 6px 12px;
  color: var(--vp-c-text-3);
  font-size: 12px;
  text-decoration: none;
}

.all-options:hover {
  color: var(--vp-c-brand-1);
}

@media (max-width: 959px) {
  .hero-actions {
    margin-top: 18px;
  }
}

@media (max-width: 640px) {
  .hero-actions {
    margin-top: 16px;
  }

  .install-trigger,
  .docs-button {
    min-height: 44px;
    padding-inline: 18px;
    font-size: 14px;
  }

  .hero-source-bar {
    padding: 6px 10px;
  }

  .install-menu {
    top: calc(100% + 10px);
    width: calc(100vw - 32px);
  }

  .install-option {
    padding: 12px;
  }

  .install-option-head strong,
  .desktop-option strong {
    font-size: 15px;
  }

  .install-option code {
    font-size: 11px;
  }

  .desktop-option small {
    font-size: 10px;
  }

  .install-option-note {
    font-size: 11px;
  }

  .desktop-option {
    padding: 12px;
  }
}
</style>
