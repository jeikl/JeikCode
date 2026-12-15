<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import {
  DEFAULT_CHINA_MIRROR,
  buildInstallCommands,
  formatMirrorProbeDisplay,
  loadPersistedInstallSource,
  mergeInstallMirrors,
  normalizeMirrorUrl,
  probeMirrorLatency,
  savePersistedInstallSource,
  type MirrorPreset,
  type MirrorProbeState,
} from './installMirrors'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))

const selectedMirror = ref<string>(DEFAULT_CHINA_MIRROR)
const customMirrors = ref<string[]>([])
const customInput = ref('')
const customError = ref('')
const probes = ref<Record<string, MirrorProbeState>>({})
const copied = ref<'unix' | 'windows' | null>(null)

const mirrorList = computed<MirrorPreset[]>(() => mergeInstallMirrors(customMirrors.value))
const activeMirrorPreset = computed<MirrorPreset>(
  () => mirrorList.value.find((item) => item.url === selectedMirror.value) || mirrorList.value[0],
)
const commands = computed(() => buildInstallCommands('china', activeMirrorPreset.value.url))

function persistMirrors() {
  savePersistedInstallSource({
    region: 'china',
    selectedMirror: selectedMirror.value,
    customMirrors: customMirrors.value,
  })
}

let probeRunId = 0
async function runProbes(targets?: string[]) {
  const urls = targets && targets.length > 0 ? targets : mirrorList.value.map((item) => item.url)
  const runId = ++probeRunId
  const next: Record<string, MirrorProbeState> = { ...probes.value }
  for (const url of urls) {
    next[url] = { status: 'testing' }
  }
  probes.value = next

  await Promise.all(
    urls.map(async (url) => {
      const res = await probeMirrorLatency(url)
      if (runId !== probeRunId && targets?.length !== 1) return
      probes.value = {
        ...probes.value,
        [url]: res,
      }
    }),
  )
}

function selectMirror(url: string) {
  selectedMirror.value = url
  persistMirrors()
  void runProbes([url])
}

function removeCustomMirror(url: string) {
  customMirrors.value = customMirrors.value.filter((item) => item !== url)
  if (selectedMirror.value === url) {
    selectedMirror.value = DEFAULT_CHINA_MIRROR
  }
  persistMirrors()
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
  selectedMirror.value = normalized
  persistMirrors()
  void runProbes([normalized])
}

function formatProbe(url: string) {
  return formatMirrorProbeDisplay(probes.value[url], m.value)
}

async function copyCmd(target: 'unix' | 'windows') {
  const text = target === 'unix' ? commands.value.unixCommand : commands.value.windowsCommand
  try {
    await navigator.clipboard.writeText(text)
    copied.value = target
    window.setTimeout(() => {
      copied.value = null
    }, 1600)
  } catch {
    copied.value = null
  }
}

onMounted(() => {
  const restored = loadPersistedInstallSource('china')
  customMirrors.value = restored.customMirrors
  if (mirrorList.value.some((item) => item.url === restored.selectedMirror)) {
    selectedMirror.value = restored.selectedMirror
  }
  void runProbes()
})
</script>

<template>
  <div id="china-mirrors" class="mirror-presets-card">
    <div class="mirror-presets-head">
      <span class="mirror-presets-title">{{ m.mirrorDropdownTitle }}</span>
      <button type="button" class="mirror-presets-retest" @click="runProbes()">
        ↻ {{ m.mirrorRetest }}
      </button>
    </div>

    <div class="mirror-presets-list">
      <div
        v-for="item in mirrorList"
        :key="item.url"
        class="mirror-preset-row"
        :class="{ active: item.url === activeMirrorPreset.url }"
        role="button"
        tabindex="0"
        @click="selectMirror(item.url)"
        @keydown.enter.prevent="selectMirror(item.url)"
      >
        <span class="mirror-preset-left">
          <span class="mirror-preset-check" :class="{ visible: item.url === activeMirrorPreset.url }">✓</span>
          <span class="mirror-preset-url">{{ item.url }}</span>
          <span v-if="item.preferred" class="mirror-preset-badge preferred">{{ m.mirrorPreferred }}</span>
          <span v-else-if="item.custom" class="mirror-preset-badge custom">{{ m.mirrorCustomBadge }}</span>
        </span>
        <span class="mirror-preset-right">
          <span class="mirror-preset-latency" :class="formatProbe(item.url).tone">
            <span v-if="formatProbe(item.url).testing" class="mirror-preset-spin" aria-hidden="true" />
            {{ formatProbe(item.url).text }}
          </span>
          <button
            v-if="item.custom"
            type="button"
            class="mirror-preset-remove"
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
        </span>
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

    <div class="mirror-presets-commands">
      <div class="mirror-cmd-block">
        <div class="mirror-cmd-head">
          <span>Linux / macOS / OpenWrt</span>
          <button type="button" @click="copyCmd('unix')">
            {{ copied === 'unix' ? m.copied : m.copy }}
          </button>
        </div>
        <code>{{ commands.unixCommand }}</code>
      </div>

      <div class="mirror-cmd-block">
        <div class="mirror-cmd-head">
          <span>Windows (PowerShell)</span>
          <button type="button" @click="copyCmd('windows')">
            {{ copied === 'windows' ? m.copied : m.copy }}
          </button>
        </div>
        <code>{{ commands.windowsCommand }}</code>
      </div>
    </div>
  </div>
</template>

<style scoped>
.mirror-presets-card {
  margin: 14px 0 22px;
  padding: 14px;
  scroll-margin-top: calc(var(--vp-nav-height) + 64px);
  border: 1px solid var(--vp-c-divider);
  border-radius: 12px;
  background: var(--preview-surface);
}

.mirror-presets-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding-bottom: 10px;
  margin-bottom: 10px;
  border-bottom: 1px solid var(--vp-c-divider);
}

.mirror-presets-title {
  color: var(--vp-c-text-1);
  font-size: 13.5px;
  font-weight: 600;
}

.mirror-presets-retest {
  padding: 4px 10px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 7px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-size: 12px;
  cursor: pointer;
  transition: border-color 140ms ease, color 140ms ease;
}

.mirror-presets-retest:hover {
  border-color: var(--vp-c-brand-1);
  color: var(--vp-c-text-1);
}

.mirror-presets-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.mirror-preset-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 9px 12px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 9px;
  background: var(--preview-raised);
  text-align: left;
  cursor: pointer;
  transition: border-color 140ms ease, background-color 140ms ease;
}

.mirror-preset-row:hover {
  border-color: var(--vp-c-text-3);
}

.mirror-preset-row.active {
  border-color: var(--vp-c-brand-1);
  background: var(--preview-surface);
}

.mirror-preset-left {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.mirror-preset-check {
  width: 14px;
  font-size: 13px;
  font-weight: 700;
  color: transparent;
  flex-shrink: 0;
}

.mirror-preset-check.visible {
  color: var(--vp-c-brand-1);
}

.mirror-preset-url {
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  direction: ltr;
}

.mirror-preset-badge {
  padding: 1px 7px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  flex-shrink: 0;
}

.mirror-preset-badge.preferred {
  background: var(--preview-accent-soft);
  color: var(--vp-c-brand-1);
}

.mirror-preset-badge.custom {
  background: var(--vp-c-bg-soft);
  color: var(--vp-c-text-3);
}

.mirror-preset-right {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.mirror-preset-latency {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  font-weight: 600;
  direction: ltr;
}

.mirror-preset-latency.good { color: var(--preview-positive); }
.mirror-preset-latency.warn { color: #f59e0b; }
.mirror-preset-latency.error { color: #ef4444; }
.mirror-preset-latency.muted { color: var(--vp-c-text-3); }

.mirror-preset-spin {
  width: 11px;
  height: 11px;
  border: 1.5px solid var(--vp-c-divider);
  border-top-color: var(--vp-c-brand-1);
  border-radius: 50%;
  animation: preset-spin 0.75s linear infinite;
}

@keyframes preset-spin {
  to {
    transform: rotate(360deg);
  }
}

.mirror-preset-remove {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 24px;
  height: 24px;
  padding: 0;
  border: 0;
  border-radius: 6px;
  background: transparent;
  color: var(--vp-c-text-3);
  cursor: pointer;
}

.mirror-preset-remove:hover {
  background: var(--preview-surface);
  color: #ef4444;
}

.mirror-preset-remove svg {
  width: 14px;
  height: 14px;
}

.mirror-custom-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 10px;
  padding-top: 10px;
  border-top: 1px solid var(--vp-c-divider);
}

.mirror-custom-input {
  flex: 1;
  min-width: 0;
  height: 36px;
  padding: 0 12px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 8px;
  background: var(--preview-raised);
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 12.5px;
  direction: ltr;
}

.mirror-custom-input:focus {
  outline: none;
  border-color: var(--vp-c-brand-1);
}

.mirror-custom-confirm {
  height: 36px;
  min-width: 40px;
  padding: 0 12px;
  border: 0;
  border-radius: 8px;
  background: var(--vp-button-brand-bg);
  color: var(--vp-button-brand-text);
  font-size: 14px;
  font-weight: 700;
  cursor: pointer;
}

.mirror-custom-confirm:hover {
  background: var(--vp-button-brand-hover-bg);
}

.mirror-custom-error {
  margin: 6px 2px 0;
  color: #ef4444;
  font-size: 12px;
}

.mirror-presets-commands {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin-top: 12px;
  padding-top: 12px;
  border-top: 1px solid var(--vp-c-divider);
}

.mirror-cmd-block {
  padding: 10px 12px;
  border: 1px solid var(--vp-c-divider);
  border-radius: 9px;
  background: var(--vp-code-bg);
}

.mirror-cmd-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 6px;
}

.mirror-cmd-head span {
  color: var(--vp-c-text-2);
  font-size: 12px;
  font-weight: 600;
}

.mirror-cmd-head button {
  padding: 2px 8px;
  border: 1px solid rgba(238, 240, 245, 0.16);
  border-radius: 5px;
  background: #161b26;
  color: #dbe2ef;
  font-size: 11.5px;
  cursor: pointer;
}

.mirror-cmd-head button:hover {
  border-color: var(--vp-c-brand-1);
  color: #ffffff;
}

.mirror-cmd-block code {
  display: block;
  overflow-x: auto;
  padding: 0 0 3px;
  background: transparent;
  color: #dbe2ef;
  font-family: var(--vp-font-family-mono);
  font-size: 12.5px;
  line-height: 1.6;
  white-space: nowrap;
  direction: ltr;
  scrollbar-color: var(--preview-border-strong) transparent;
  scrollbar-width: thin;
}

.mirror-cmd-block code::-webkit-scrollbar {
  height: 4px;
}

.mirror-cmd-block code::-webkit-scrollbar-thumb {
  border-radius: 2px;
  background: var(--preview-border-strong);
}
</style>
