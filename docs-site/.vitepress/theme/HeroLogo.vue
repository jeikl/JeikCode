<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
</script>

<template>
  <figure class="hero-showcase" :aria-label="m.desktopShotTitle">
    <div class="showcase-bar" aria-hidden="true">
      <div class="showcase-dots">
        <span />
        <span />
        <span />
      </div>
      <span class="showcase-title">JeikCode Desktop · CodeExplore</span>
    </div>
    <div class="showcase-frame">
      <img src="/images/product/desktop-workspace.png?v=2" :alt="m.desktopShotTitle" loading="eager" />
    </div>
  </figure>
</template>

<style scoped>
.hero-showcase {
  width: min(100%, 1260px);
  margin: 0 auto;
  border: 1px solid var(--preview-border-strong);
  border-radius: 16px;
  background: var(--preview-surface);
  box-shadow: var(--preview-shadow);
  overflow: hidden;
}

.showcase-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  height: 40px;
  padding: 0 16px;
  border-bottom: 1px solid var(--preview-border);
  background: var(--preview-raised);
}

.showcase-dots {
  display: flex;
  align-items: center;
  gap: 6px;
}

.showcase-dots span {
  width: 9px;
  height: 9px;
  border-radius: 50%;
  background: var(--preview-border-strong);
}

.showcase-title {
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  letter-spacing: 0.02em;
}

.showcase-frame {
  position: relative;
  background: #07090e;
}

.showcase-frame img {
  display: block;
  width: 100%;
  height: auto;
  aspect-ratio: 16 / 10;
  object-fit: cover;
  object-position: top left;
}

@media (max-width: 640px) {
  .hero-showcase {
    border-radius: 12px;
  }

  .showcase-bar {
    height: 30px;
    padding: 0 10px;
  }

  .showcase-dots span {
    width: 7px;
    height: 7px;
  }

  .showcase-title {
    font-size: 10px;
  }
}
</style>
