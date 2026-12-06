<script setup lang="ts">
import { useData } from 'vitepress'
import { useProductLightbox } from './useProductLightbox'

const { lang } = useData()
const isZh = lang.value.startsWith('zh')
const { open, register } = useProductLightbox()

const desktopShot = {
  src: '/images/product/desktop-workspace.png',
  alt: 'JeikCode desktop workspace',
  title: isZh ? '桌面端工作区' : 'Desktop workspace',
  description: isZh ? '会话、代码图谱、Git 操作与编辑器集中在同一个工作区。' : 'Sessions, code graphs, Git operations, and the editor live in one workspace.',
}

const tuiShot = {
  src: '/images/product/tui-session.png',
  alt: 'JeikCode terminal TUI',
  title: isZh ? '终端 TUI' : 'Terminal TUI',
  description: isZh ? '命令、工具执行与对话历史在终端内连续推进。' : 'Commands, tool execution, and conversation history stay in one flow.',
}

register([desktopShot, tuiShot])
</script>

<template>
  <div class="product-stack" :aria-label="isZh ? '桌面端与 TUI 产品截图' : 'Desktop and TUI product screenshots'">
    <button type="button" class="stack-shot stack-desktop" :aria-label="`${desktopShot.title} — enlarge`" @click="open(desktopShot.src, [desktopShot, tuiShot])">
      <img :src="desktopShot.src" :alt="desktopShot.alt" loading="lazy" />
      <span class="stack-label">Desktop</span>
    </button>
    <button type="button" class="stack-shot stack-tui" :aria-label="`${tuiShot.title} — enlarge`" @click="open(tuiShot.src, [desktopShot, tuiShot])">
      <img :src="tuiShot.src" :alt="tuiShot.alt" loading="lazy" />
      <span class="stack-label">TUI</span>
    </button>
  </div>
</template>

<style scoped>
.product-stack {
  position: relative;
  min-height: 380px;
  padding: 0 0 36px 28px;
}

.stack-shot {
  position: absolute;
  display: block;
  padding: 0;
  overflow: hidden;
  border: 1px solid var(--home-border-strong);
  border-radius: 14px;
  background: #0b0d14;
  box-shadow: 0 24px 64px rgba(0, 0, 0, 0.28);
  cursor: zoom-in;
  transition: border-color 160ms cubic-bezier(0.22, 1, 0.36, 1), transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
}

.stack-shot:hover {
  border-color: var(--vp-c-brand-1);
  transform: translateY(-3px);
}

.stack-shot img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  object-position: top;
}

.stack-desktop {
  top: 0;
  right: 0;
  width: 94%;
  height: 300px;
}

.stack-tui {
  bottom: 0;
  left: 0;
  z-index: 2;
  width: 62%;
  height: 190px;
  border-color: var(--home-accent-border);
}

.stack-label {
  position: absolute;
  right: 10px;
  bottom: 10px;
  padding: 4px 7px;
  border: 1px solid var(--home-border-strong);
  border-radius: 5px;
  background: rgba(11, 13, 20, 0.88);
  color: #eef0f5;
  font-family: var(--vp-font-family-mono);
  font-size: 9px;
  letter-spacing: 0.04em;
}

.stack-tui .stack-label {
  color: var(--vp-c-brand-1);
}

@media (max-width: 960px) {
  .product-stack {
    min-height: 360px;
  }

  .stack-desktop {
    height: 280px;
  }

  .stack-tui {
    height: 175px;
  }
}

@media (max-width: 640px) {
  .product-stack {
    min-height: 280px;
    padding: 0 0 24px 16px;
  }

  .stack-shot {
    border-radius: 10px;
  }

  .stack-desktop {
    width: 96%;
    height: 210px;
  }

  .stack-tui {
    width: 66%;
    height: 135px;
  }
}
</style>
