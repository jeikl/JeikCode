<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'

type TokenKind = 'text' | 'core' | 'spec'

interface TaglineToken {
  text: string
  kind: TokenKind
}

const SPEC_KEYWORDS = [
  '仅有 512MB 内存的路由器',
  '僅有 512MB 記憶體的路由器',
  'router with just 512MB of RAM',
  '512MB のメモリしか搭載していないルーター',
  '512MB 메모리의 라우터',
  'router chỉ có 512MB RAM',
  'роутере с 512MB ОЗУ',
  'routeur doté de seulement 512MB de RAM',
  'router con solo 512MB de RAM',
  'Router mit nur 512MB RAM',
  'جهاز راوتر بذاكرة 512MB فقط',
]

const CORE_KEYWORDS = [
  // zh-CN
  '极简',
  '高缓存',
  '高自由度',
  '低成本',
  '跨平台',
  '代码图谱',
  '并发工具调用',
  // zh-TW
  '極簡',
  '高快取',
  '高自由度',
  '跨平台',
  '程式碼圖譜',
  '並行工具呼叫',
  // en
  'minimal',
  'cache-obsessed',
  'high-freedom',
  'low-cost',
  'cross-platform',
  'code graph',
  'concurrent tool execution',
  // ja
  'ミニマル',
  '高キャッシュ',
  'クロスプラットフォーム',
  'コードグラフ',
  '並列ツール実行',
  // ko
  '미니멀',
  '높은 캐시 효율',
  '고자유도',
  '저비용',
  '크로스 플랫폼',
  '코드 그래프',
  '병렬 도구 호출',
  // vi
  'đa nền tảng',
  'tối giản',
  'tối ưu cache',
  'tự do tùy biến',
  'chi phí thấp',
  'đồ thị mã nguồn',
  'gọi công cụ song song',
  // ru
  'кроссплатформенный',
  'минималистичный',
  'экономичный',
  'высокой эффективностью кэша',
  'свободой настройки',
  'графом кода',
  'высококонкурентным вызовом инструментов',
  // fr
  'multiplateforme',
  'minimaliste',
  'axé sur le cache',
  'à coût réduit',
  'grande liberté',
  'graphe de code',
  "appels d'outils hautement concurrents",
  // es
  'multiplataforma',
  'minimalista',
  'alto caché',
  'bajo costo',
  'gran libertad',
  'grafo de código',
  'ejecución de herramientas altamente concurrente',
  // de
  'plattformübergreifender',
  'minimalistischer',
  'kostengünstiger',
  'hoher Cache-Effizienz',
  'maximaler Freiheit',
  'Code-Graphen',
  'parallele Tool-Ausführung',
  // ar
  'متعدد المنصات',
  'بسيط التصميم',
  'منخفض التكلفة',
  'عالي الكاش والحرية',
  'رسم بياني قوي للشيفرة البرمجية',
  'تنفيذ متزامن عالي للأدوات',
]

function escapeRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

const SPEC_SET = new Set(SPEC_KEYWORDS)
const ALL_KEYWORDS = [...SPEC_KEYWORDS, ...CORE_KEYWORDS].sort((a, b) => b.length - a.length)
const KEYWORD_REGEX = new RegExp(`(${ALL_KEYWORDS.map(escapeRegex).join('|')})`, 'g')

const { frontmatter } = useData()

const rawTagline = computed(() => {
  const hero = frontmatter.value?.hero
  return typeof hero?.tagline === 'string' ? hero.tagline : ''
})

const tokens = computed<TaglineToken[]>(() => {
  const text = rawTagline.value
  if (!text) return []

  const result: TaglineToken[] = []
  let lastIndex = 0
  for (const match of text.matchAll(KEYWORD_REGEX)) {
    const idx = match.index ?? 0
    if (idx > lastIndex) {
      result.push({ text: text.slice(lastIndex, idx), kind: 'text' })
    }
    const matched = match[0]
    result.push({
      text: matched,
      kind: SPEC_SET.has(matched) ? 'spec' : 'core',
    })
    lastIndex = idx + matched.length
  }
  if (lastIndex < text.length) {
    result.push({ text: text.slice(lastIndex), kind: 'text' })
  }
  return result
})
</script>

<template>
  <p v-if="tokens.length" class="tagline hero-tagline-enhanced">
    <template v-for="(token, index) in tokens" :key="index">
      <span
        v-if="token.kind !== 'text'"
        :class="['tech-kw', token.kind === 'spec' ? 'tech-kw-spec' : 'tech-kw-core']"
      >{{ token.text }}</span>
      <template v-else>{{ token.text }}</template>
    </template>
  </p>
</template>

<style scoped>
.hero-tagline-enhanced {
  width: 100%;
  max-width: min(880px, 100%);
  margin: 16px auto 0;
  padding: 0;
  color: var(--vp-c-text-2);
  font-size: 16.5px;
  font-weight: 400;
  letter-spacing: 0;
  line-height: 1.8;
}

.tech-kw {
  color: #e2e8f0;
  font-weight: 500;
}

@media (max-width: 640px) {
  .hero-tagline-enhanced {
    font-size: 14.5px;
    line-height: 1.78;
  }
}
</style>
