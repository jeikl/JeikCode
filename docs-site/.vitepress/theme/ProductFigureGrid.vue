<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import { getThemeMessages } from './i18n'
import { useProductLightbox } from './useProductLightbox'

const props = defineProps<{
  items: Array<{
    src: string
    alt: string
    title: string
    description: string
  }>
}>()

const { lang, localeIndex } = useData()
const m = computed(() => getThemeMessages(localeIndex.value, lang.value))
const { open, register } = useProductLightbox()

register(props.items)
</script>

<template>
  <div class="product-figure-grid">
    <figure v-for="(item, index) in items" :key="item.src" class="product-figure-card">
      <button type="button" class="product-figure-card-image" :aria-label="`${item.title} — ${m.enlarge}`" @click="open(item.src, props.items)">
        <img :src="item.src" :alt="item.alt" loading="lazy" />
        <span class="figure-zoom" aria-hidden="true">↗</span>
      </button>
      <figcaption>
        <strong>{{ item.title }}</strong>
        <span>{{ item.description }}</span>
      </figcaption>
    </figure>
  </div>
</template>

<style scoped>
.product-figure-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 12px;
  margin: 28px 0 40px;
}

.product-figure-card {
  min-width: 0;
  margin: 0;
  overflow: hidden;
  border: 1px solid var(--home-border-strong);
  border-radius: 12px;
  background: var(--home-surface);
  box-shadow: var(--home-panel-shadow);
}

.product-figure-card-image {
  position: relative;
  display: block;
  width: 100%;
  padding: 0;
  aspect-ratio: 16 / 10;
  overflow: hidden;
  border: 0;
  border-bottom: 1px solid var(--home-border);
  background: #0b0d14;
  cursor: zoom-in;
}

.product-figure-card-image img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top;
  transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
}

.product-figure-card-image:hover img {
  transform: scale(1.01);
}

.figure-zoom {
  position: absolute;
  right: 10px;
  bottom: 10px;
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  border: 1px solid var(--home-border-strong);
  border-radius: 6px;
  background: rgba(11, 13, 20, 0.86);
  color: #eef0f5;
  font-size: 14px;
}

.product-figure-card figcaption {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 14px 16px 16px;
}

.product-figure-card strong {
  color: var(--vp-c-text-1);
  font-size: 14px;
  font-weight: 500;
}

.product-figure-card figcaption span {
  color: var(--vp-c-text-3);
  font-size: 12px;
  line-height: 1.7;
}

@media (max-width: 767px) {
  .product-figure-grid {
    grid-template-columns: none;
    grid-auto-flow: column;
    grid-auto-columns: 82%;
    gap: 12px;
    margin: 24px -16px 32px;
    padding: 0 16px 8px;
    overflow-x: auto;
    overscroll-behavior-inline: contain;
    scroll-snap-type: inline mandatory;
    scrollbar-color: var(--home-border-strong) transparent;
    scrollbar-width: thin;
  }

  .product-figure-card {
    scroll-snap-align: start;
  }

  .product-figure-card figcaption {
    padding: 12px 14px 14px;
  }
}
</style>
