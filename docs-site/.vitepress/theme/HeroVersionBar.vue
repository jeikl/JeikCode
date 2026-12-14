<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))

const stableVersion = ref('v7.5.6')
const betaVersion = ref('v7.5.6-beta.9')

onMounted(async () => {
  try {
    const response = await fetch('https://jeikcode.top/api/releases')
    if (!response.ok) return

    const releases = await response.json()
    if (!Array.isArray(releases)) return

    const stable = releases.find((release) => !release.prerelease)
    const beta = releases.find((release) => release.prerelease)

    if (stable?.tag_name) {
      stableVersion.value = stable.tag_name.startsWith('v')
        ? stable.tag_name
        : `v${stable.tag_name}`
    }
    if (beta?.tag_name) {
      betaVersion.value = beta.tag_name.startsWith('v')
        ? beta.tag_name
        : `v${beta.tag_name}`
    }
  } catch {
    // 离线时保留构建期版本号。
  }
})
</script>

<template>
  <div class="hero-top-cluster" :aria-label="m.brandAriaLabel">
    <img src="/logo.svg" alt="JeikCode" class="hero-top-logo" />
    <div class="version-row">
      <a class="version-stable" :href="`https://github.com/jeikl/JeikCode/releases/tag/${stableVersion}`" target="_blank" rel="noopener noreferrer">
        <span class="version-label">{{ m.stable }}</span>
        <span class="version-value">{{ stableVersion }}</span>
      </a>
      <a v-if="betaVersion" class="version-beta" :href="`https://github.com/jeikl/JeikCode/releases/tag/${betaVersion}`" target="_blank" rel="noopener noreferrer">
        <span class="version-label">{{ m.beta }}</span>
        <span class="version-value">{{ betaVersion }}</span>
      </a>
    </div>
  </div>
</template>

<style scoped>
.hero-top-cluster {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 16px;
  margin-bottom: 20px;
}

.hero-top-logo {
  width: 120px;
  height: 120px;
  filter: drop-shadow(0 12px 32px rgba(56, 189, 248, 0.28));
}

.version-row {
  display: flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: 10px;
}

.version-row a {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 34px;
  padding: 5px 14px;
  border: 1px solid var(--preview-border-strong);
  border-radius: 999px;
  background: var(--preview-raised);
  color: var(--vp-c-text-2);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  line-height: 1;
  text-decoration: none;
  transition: color 160ms cubic-bezier(0.22, 1, 0.36, 1), background-color 160ms cubic-bezier(0.22, 1, 0.36, 1), border-color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.version-row a::before {
  content: "";
  width: 6px;
  height: 6px;
  flex: 0 0 auto;
  border-radius: 50%;
  background: var(--vp-c-text-3);
}

.version-row a:hover {
  border-color: var(--vp-c-brand-1);
  background: var(--preview-surface);
  color: var(--vp-c-text-1);
}

.version-row .version-stable::before {
  background: var(--vp-c-brand-1);
}

.version-row .version-beta::before {
  background: #f59e0b;
}

.version-row .version-beta:hover {
  border-color: #f59e0b;
}

.version-label {
  color: var(--vp-c-text-3);
  font-size: 12px;
}

.version-value {
  color: var(--vp-c-text-1);
  font-size: 13px;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}

.version-stable .version-value {
  color: var(--vp-c-brand-1);
}

@media (max-width: 640px) {
  .hero-top-cluster {
    gap: 12px;
    margin-bottom: 14px;
  }

  .hero-top-logo {
    width: 80px;
    height: 80px;
  }
}
</style>
