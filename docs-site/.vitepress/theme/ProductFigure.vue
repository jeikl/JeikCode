<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import { useProductLightbox } from './useProductLightbox'

const props = defineProps<{
  src: string
  alt: string
  title: string
  description?: string
}>()

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const { open, register } = useProductLightbox()

register([props])
</script>

<template>
  <figure class="product-figure">
    <button type="button" class="product-figure-image" :aria-label="`${title} — ${m.enlarge}`" @click="open(src, [props])">
      <img :src="src" :alt="alt" loading="lazy" />
      <span class="figure-zoom" aria-hidden="true">↗</span>
    </button>
    <figcaption>
      <span class="figure-index" aria-hidden="true">FIG</span>
      <span class="figure-copy">
        <strong>{{ title }}</strong>
        <span v-if="description">{{ description }}</span>
      </span>
    </figcaption>
  </figure>
</template>

<style scoped>
.product-figure {
  margin: 28px 0 40px;
}

.product-figure-image {
  position: relative;
  display: block;
  width: 100%;
  padding: 0;
  overflow: hidden;
  border: 1px solid var(--home-border-strong);
  border-radius: 14px;
  background: #0b0d14;
  box-shadow: var(--home-panel-shadow);
  cursor: zoom-in;
}

.product-figure-image img {
  display: block;
  width: 100%;
  height: auto;
  transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
}

.product-figure-image:hover img {
  transform: scale(1.01);
}

.figure-zoom {
  position: absolute;
  right: 12px;
  bottom: 12px;
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  border: 1px solid var(--home-border-strong);
  border-radius: 7px;
  background: rgba(11, 13, 20, 0.86);
  color: #eef0f5;
  font-size: 16px;
}

.product-figure figcaption {
  display: grid;
  grid-template-columns: 40px minmax(0, 1fr);
  gap: 12px;
  align-items: baseline;
  padding: 14px 4px 0;
}

.figure-index {
  color: var(--vp-c-brand-1);
  font-family: var(--vp-font-family-mono);
  font-size: 10px;
  letter-spacing: 0.08em;
}

.figure-copy {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.figure-copy strong {
  color: var(--vp-c-text-1);
  font-size: 14px;
  font-weight: 500;
}

.figure-copy > span {
  color: var(--vp-c-text-3);
  font-size: 12px;
  line-height: 1.7;
}

@media (max-width: 767px) {
  .product-figure {
    margin: 24px 0 32px;
  }

  .product-figure-image {
    border-radius: 10px;
  }

  .product-figure figcaption {
    grid-template-columns: 32px minmax(0, 1fr);
    gap: 8px;
  }
}
</style>
