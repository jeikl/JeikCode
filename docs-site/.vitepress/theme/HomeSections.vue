<script setup lang="ts">
import { computed } from 'vue'
import { useData } from 'vitepress'
import ProductImageStack from './ProductImageStack.vue'
import ProductShot from './ProductShot.vue'
import ControlImageStack from './ControlImageStack.vue'

const { lang } = useData()
const isZh = computed(() => lang.value.startsWith('zh'))
</script>

<template>
  <div class="home-sections">
    <section id="highlights" class="home-section highlights-section">
      <div class="highlight-index" :aria-label="isZh ? '核心亮点索引' : 'Highlight index'">
        <a href="#highlight-cross-platform">
          <span>01</span>
          <strong>{{ isZh ? '跨平台' : 'Cross-platform' }}</strong>
          <small>runtime</small>
        </a>
        <a href="#highlight-minimal">
          <span>02</span>
          <strong>{{ isZh ? '极简' : 'Minimal' }}</strong>
          <small>focus</small>
        </a>
        <a href="#highlight-cache">
          <span>03</span>
          <strong>{{ isZh ? '高缓存' : 'Cache' }}</strong>
          <small>latency</small>
        </a>
        <a href="#highlight-speed">
          <span>04</span>
          <strong>{{ isZh ? '极速' : 'Speed' }}</strong>
          <small>CodeExplore</small>
        </a>
        <a href="#highlight-control">
          <span>05</span>
          <strong>{{ isZh ? '自由度' : 'Control' }}</strong>
          <small>customize</small>
        </a>
        <a href="#highlight-interaction">
          <span>06</span>
          <strong>{{ isZh ? '交互友好' : 'Interaction' }}</strong>
          <small>keyboard</small>
        </a>
      </div>

      <div class="highlight-list">
        <article id="highlight-cross-platform" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">01</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '跨平台' : 'Cross-platform' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? '支持 Windows、Linux、macOS、OpenWrt、iStoreOS 等几乎所有常见平台，支持桌面端、TUI、网页端。你甚至可以在普通的 512MB 内存路由器、Armbian、树莓派、NAS、低端服务器等各种系统中运行，并且支持 HTTP、HTTPS 异地访问。后续还会推出原生 SSH 和强大的 Bot Team 模式。'
                  : 'JeikCode supports Windows, Linux, macOS, OpenWrt, iStoreOS, and almost every common platform. It runs on desktop, TUI, and web, and can even run on an ordinary 512MB router, Amlogic boxes, Raspberry Pi, NAS devices, and low-end servers. Remote access supports HTTP and HTTPS. Native SSH and a powerful Bot Team mode are on the roadmap.'
              }}
            </p>
          </div>
          <ProductImageStack />
        </article>

        <article id="highlight-minimal" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">02</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '极简' : 'Minimal' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? '一个 AI 智能体，不是越简洁越好。如果你深度做过 Agent 开发，就会知道 Agent 的开发核心是：尽量减少 AI 造轮子、对任务无效的推理轨迹，以及减少我们代码能解决的工具报错、格式报错、语法兼容等问题，让 AI 尽量聚焦于问题本身，而不是造轮子，因为它是最耗时的部分。'
                  : 'An AI agent is not better simply because it is smaller. If you have built agents seriously, you know the real work is reducing wheel reinvention, useless reasoning traces, tool errors, format errors, and syntax compatibility problems that code can solve. The model should focus on the problem itself, because that is the expensive part.'
              }}
            </p>
          </div>
          <div class="highlight-visual minimal-visual" data-figure="FIG.02 / FOCUS" aria-hidden="true">
            <div class="compare-panel">
              <div class="compare-column">
                <span class="compare-label">{{ isZh ? '交给代码' : 'Handled by code' }}</span>
                <ul>
                  <li>{{ isZh ? '工具报错' : 'Tool errors' }}</li>
                  <li>{{ isZh ? '格式错误' : 'Format errors' }}</li>
                  <li>{{ isZh ? '语法兼容' : 'Syntax compatibility' }}</li>
                  <li>{{ isZh ? '重复机械工作' : 'Repeated mechanical work' }}</li>
                </ul>
              </div>
              <div class="compare-column compare-column-accent">
                <span class="compare-label">{{ isZh ? '交给模型' : 'Left to the model' }}</span>
                <ul>
                  <li>{{ isZh ? '理解任务' : 'Understand the task' }}</li>
                  <li>{{ isZh ? '推理方案' : 'Reason about the solution' }}</li>
                  <li>{{ isZh ? '编写代码' : 'Write the code' }}</li>
                </ul>
              </div>
            </div>
          </div>
        </article>

        <article id="highlight-cache" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">03</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '高缓存' : 'High cache efficiency' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? 'JeikCode 的每一句请求都严格遵循四大 AI 协议的特点，缓存命中率最高可达 97% 以上，最大程度保证首字速度和成本。'
                  : 'Every JeikCode request follows the behavior of the four major AI protocols. Cache hit rates can reach 97% or higher, preserving first-token speed and keeping costs under control.'
              }}
            </p>
          </div>
          <ProductShot
            src="/images/product/cache-hit-rate.png"
            :alt="isZh ? 'JeikCode Token 与缓存用量面板' : 'JeikCode token and cache usage panel'"
            :title="isZh ? '缓存命中与 Token 用量' : 'Cache hits and token usage'"
            :description="isZh ? '请求结束后直接查看上下文、输入、缓存与输出用量。' : 'Inspect context, input, cache, and output usage after each request.'"
            :label="isZh ? '缓存命中 97%' : '97% cache hit'"
          />
        </article>

        <article id="highlight-speed" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">04</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '极速' : 'Speed' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? '我们借鉴了 CodeGraph 这个爆火的开源代码图谱 MCP，但是在生产环境中使用效果并不好：它并不支持自然语言，而是更倾向于通过代码符号检索代码。因此作者借其思想独创了本地向量化的 CodeExplore 代码图谱工具。它支持通过自然语言直接检索到核心业务代码，并且有极度克制的工具上下文设计。'
                  : 'We drew inspiration from CodeGraph, the open-source code-graph MCP that became hugely popular. In production, however, it did not work well for us: it favors code symbols over natural language. So the author created CodeExplore, a local vectorized code-graph tool built around that idea. It lets you find core business code directly through natural language, with an extremely restrained tool-context design.'
              }}
            </p>
          </div>
          <div class="highlight-visual speed-visual" data-figure="FIG.04 / RETRIEVAL" aria-hidden="true">
            <div class="speed-panel">
              <div class="speed-query">
                <span>›</span>
                {{ isZh ? '订单超时未支付如何自动取消？' : 'How is an expired unpaid order cancelled?' }}
              </div>
              <div class="speed-flow">
                <span>{{ isZh ? '自然语言' : 'Natural language' }}</span>
                <i>→</i>
                <span>CodeExplore</span>
                <i>→</i>
                <span>{{ isZh ? '业务代码' : 'Business code' }}</span>
              </div>
              <div class="speed-result">
                <strong>cancel_expired_order</strong>
                <span>orders/timeout.rs</span>
              </div>
            </div>
          </div>
        </article>

        <article id="highlight-control" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">05</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '自由度' : 'Full control' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? '我们有 Pi 的自由度，但比 Pi 的精简更克制。你可以自定义 JeikCode 的所有提示、工具、MCP、Skills、全局、项目作用域。Pi 在设计上是很好的 Agent 产品，但是在推理上却对 Agent 极度不友好：极简的工具设计和上下文设置，导致本来一步能到位的命令，Agent 却需要造轮子 5 步才能完成，还有可能在对任务无所谓的引号错误等报错上浪费时间。'
                  : 'We have the freedom of Pi, but with more restraint than Pi’s minimalism. You can customize every JeikCode prompt, tool, MCP server, Skill, global rule, and project scope. Pi is a good agent product, but its reasoning experience can be hostile to agents: minimal tool design and context setup turn a one-step command into five steps of wheel reinvention, while irrelevant quoting errors waste more time.'
              }}
            </p>
          </div>
          <ControlImageStack />
        </article>

        <article id="highlight-interaction" class="highlight-row">
          <div class="highlight-copy">
            <div class="highlight-heading">
              <span class="highlight-number">06</span>
              <span class="highlight-separator" aria-hidden="true">/</span>
              <h3>{{ isZh ? '交互友好' : 'Interaction' }}</h3>
            </div>
            <p>
              {{
                isZh
                  ? '所有快捷键和设计都经过作者的痛点反馈设计。你都可以通过快捷键操作，比如 Agent 提问时可以通过数字键作答，Esc 回退，Enter 提交，甚至还有像终端一样的上下命令记忆快捷键；编辑区还无缝兼容 VS Code 的 Ctrl+Shift+V 进行预览编辑。如果你用过 JeikCode 习惯了以后，一定会吐槽其他 Agent 的快捷键设计。'
                  : 'Every shortcut and design detail comes from the author’s own pain points. You can answer agent questions with number keys, go back with Esc, submit with Enter, and use terminal-like up/down command history. The editor also supports VS Code-style Ctrl+Shift+V preview editing. Once you get used to JeikCode, you will complain about every other agent’s shortcut design.'
              }}
            </p>
          </div>
          <div class="highlight-visual interaction-visual" data-figure="FIG.06 / INPUT" aria-hidden="true">
            <div class="keys-panel">
              <div class="key-row">
                <div class="key-group"><kbd>1</kbd><kbd>2</kbd><kbd>3</kbd></div>
                <span>{{ isZh ? '快速作答' : 'Quick answers' }}</span>
              </div>
              <div class="key-row">
                <div class="key-group"><kbd>Esc</kbd><kbd>Enter</kbd></div>
                <span>{{ isZh ? '回退 / 提交' : 'Back / submit' }}</span>
              </div>
              <div class="key-row">
                <div class="key-group"><kbd>↑</kbd><kbd>↓</kbd></div>
                <span>{{ isZh ? '命令历史' : 'Command history' }}</span>
              </div>
              <div class="key-row">
                <div class="key-group"><kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>V</kbd></div>
                <span>{{ isZh ? '预览编辑' : 'Preview editing' }}</span>
              </div>
            </div>
          </div>
        </article>
      </div>
    </section>
  </div>
</template>

<style scoped>
.home-sections {
  width: min(100%, 1200px);
  margin-inline: auto;
  padding: 40px 32px 128px;
  color: var(--vp-c-text-1);
}

.home-section {
  padding: 80px 0;
  border-top: 1px solid var(--home-border);
  scroll-margin-top: calc(var(--vp-nav-height) + 24px);
}

.home-section.highlights-section {
  padding-top: 40px;
  border-top: 0;
}

.section-index {
  display: block;
  margin: 0;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  letter-spacing: 0.02em;
}

.highlight-index {
  display: flex;
  flex-wrap: wrap;
  gap: 12px 28px;
  padding: 24px 0;
  border-top: 1px solid var(--home-border);
  border-bottom: 1px solid var(--home-border);
}

.highlight-index a {
  display: inline-flex;
  align-items: baseline;
  gap: 8px;
  color: var(--vp-c-text-2);
  text-decoration: none;
  transition: color 160ms cubic-bezier(0.22, 1, 0.36, 1);
}

.highlight-index a:hover {
  color: var(--vp-c-text-1);
}

.highlight-index a > span {
  color: var(--vp-c-brand-1);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
}

.highlight-index strong {
  color: inherit;
  font-size: 14px;
  font-weight: 500;
}

.highlight-index small {
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 10px;
}

.highlight-list {
  border-top: 1px solid var(--home-border);
}

.highlight-row {
  scroll-margin-top: calc(var(--vp-nav-height) + 24px);
  display: grid;
  grid-template-columns: minmax(0, 0.92fr) minmax(0, 1.08fr);
  gap: 88px;
  align-items: center;
  padding: 104px 0;
  border-bottom: 1px solid var(--home-border);
}

.highlight-row:nth-child(even) .highlight-visual {
  order: -1;
}

.highlight-copy {
  max-width: 560px;
}

.highlight-heading {
  display: flex;
  align-items: baseline;
  gap: 12px;
  margin-bottom: 20px;
}

.highlight-number,
.highlight-separator {
  flex: 0 0 auto;
  font-family: var(--vp-font-family-mono);
  font-size: 15px;
  font-weight: 500;
  line-height: 1;
}

.highlight-number {
  color: var(--vp-c-brand-1);
  font-variant-numeric: tabular-nums;
}

.highlight-separator {
  color: var(--vp-c-text-3);
  opacity: 0.55;
}

.highlight-copy h3 {
  margin: 0;
  color: var(--vp-c-text-1);
  font-size: clamp(32px, 3.6vw, 46px);
  font-weight: 500;
  letter-spacing: -0.025em;
  line-height: 1.1;
}

.highlight-copy p {
  margin: 0;
  color: var(--vp-c-text-2);
  font-size: 16px;
  line-height: 1.95;
}

.highlight-visual {
  position: relative;
  min-width: 0;
  min-height: 360px;
  padding: 56px 28px 28px;
  border: 1px solid var(--home-border-strong);
  border-radius: 16px;
  background: linear-gradient(180deg, color-mix(in srgb, var(--home-surface) 94%, var(--vp-c-text-1) 6%), var(--home-surface));
  box-shadow: var(--home-panel-shadow);
}

.highlight-visual::before {
  content: attr(data-figure);
  position: absolute;
  top: 18px;
  left: 24px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 10px;
  letter-spacing: 0.04em;
}

.highlight-visual::after {
  content: "";
  position: absolute;
  top: 18px;
  right: 24px;
  width: 28px;
  height: 8px;
  border-top: 1px solid var(--home-accent-border);
  border-right: 1px solid var(--home-accent-border);
  opacity: 0.8;
}

.platform-visual,
.speed-visual,
.freedom-visual {
  background-image:
    radial-gradient(circle at 1px 1px, var(--home-border-strong) 1px, transparent 0),
    linear-gradient(180deg, color-mix(in srgb, var(--home-surface) 94%, var(--vp-c-text-1) 6%), var(--home-surface));
  background-size: 16px 16px, auto;
}

.visual-window,
.compare-panel,
.cache-panel,
.speed-panel,
.freedom-panel,
.keys-panel {
  height: 100%;
  min-height: 272px;
}

.visual-titlebar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  min-height: 40px;
  padding: 0 16px;
  border: 1px solid var(--home-border);
  border-radius: 9px;
  background: var(--home-raised);
  box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.04);
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
}

.platform-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
  margin-top: 16px;
}

.platform-grid span {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-height: 56px;
  padding: 8px;
  border: 1px solid var(--home-border);
  border-radius: 8px;
  color: var(--vp-c-text-2);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  text-align: center;
}

.visual-command {
  margin-top: 16px;
  padding: 16px;
  border: 1px solid var(--home-border);
  border-radius: 8px;
  background: var(--vp-code-bg);
  color: var(--vp-code-color);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  line-height: 1.7;
  overflow-wrap: anywhere;
}

.visual-command span {
  margin-right: 8px;
  color: var(--vp-c-brand-1);
}

.compare-panel {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  overflow: hidden;
  border: 1px solid var(--home-border);
  border-radius: 10px;
}

.compare-column {
  padding: 24px;
  background: var(--home-raised);
}

.compare-column + .compare-column {
  border-left: 1px solid var(--home-border);
}

.compare-column-accent {
  background: var(--home-accent-surface);
}

.compare-label {
  display: block;
  margin-bottom: 20px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
}

.compare-column-accent .compare-label {
  color: var(--vp-c-brand-1);
}

.compare-column ul {
  display: flex;
  flex-direction: column;
  gap: 12px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.compare-column li {
  position: relative;
  padding-left: 16px;
  color: var(--vp-c-text-2);
  font-size: 14px;
  line-height: 1.6;
}

.compare-column li::before {
  content: "";
  position: absolute;
  top: 8px;
  left: 0;
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: var(--vp-c-text-3);
}

.compare-column-accent li::before {
  background: var(--vp-c-brand-1);
}

.cache-panel {
  display: flex;
  flex-direction: column;
  justify-content: center;
  padding: 8px 16px;
}

.cache-number {
  color: var(--vp-c-text-1);
  font-size: clamp(72px, 8vw, 104px);
  font-weight: 500;
  letter-spacing: -0.05em;
  line-height: 1;
  font-variant-numeric: tabular-nums;
}

.cache-number span {
  margin-left: 4px;
  color: var(--vp-c-brand-1);
  font-size: 0.38em;
  letter-spacing: -0.02em;
}

.cache-label {
  margin-top: 12px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
}

.cache-bar {
  height: 8px;
  margin-top: 32px;
  overflow: hidden;
  border-radius: 4px;
  background: var(--home-raised);
}

.cache-bar span {
  display: block;
  width: 97%;
  height: 100%;
  border-radius: inherit;
  background: var(--vp-c-brand-1);
}

.protocol-row {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 20px;
}

.protocol-row span {
  padding: 5px 8px;
  border: 1px solid var(--home-border);
  border-radius: 5px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
}

.speed-panel {
  display: flex;
  flex-direction: column;
  justify-content: center;
}

.speed-query {
  padding: 16px;
  border: 1px solid var(--home-border);
  border-radius: 9px;
  background: var(--home-raised);
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 13px;
  line-height: 1.7;
}

.speed-query span {
  margin-right: 8px;
  color: var(--vp-c-brand-1);
}

.speed-flow {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  align-items: center;
  margin: 24px 0;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
}

.speed-flow span {
  padding: 6px 8px;
  border: 1px solid var(--home-border);
  border-radius: 5px;
}

.speed-flow span:nth-of-type(2) {
  border-color: var(--home-accent-border);
  color: var(--vp-c-brand-1);
}

.speed-flow i {
  font-style: normal;
}

.speed-result {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 16px;
  border: 1px solid var(--home-accent-border);
  border-radius: 9px;
  background: var(--home-accent-surface);
  font-family: var(--vp-font-family-mono);
}

.speed-result strong {
  color: var(--vp-c-brand-1);
  font-size: 14px;
  font-weight: 500;
}

.speed-result span {
  color: var(--vp-c-text-3);
  font-size: 12px;
}

.freedom-panel {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 8px;
}

.freedom-row {
  display: grid;
  grid-template-columns: 88px minmax(0, 1fr);
  gap: 16px;
  align-items: center;
  min-height: 36px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
}

.freedom-row i {
  display: block;
  height: 8px;
  border-radius: 4px;
  background: var(--home-raised);
}

.freedom-row:nth-child(2) i {
  width: 88%;
}

.freedom-row:nth-child(3) i {
  width: 76%;
}

.freedom-row:nth-child(4) i {
  width: 64%;
}

.freedom-row:nth-child(5) i {
  width: 52%;
}

.freedom-row-accent {
  color: var(--vp-c-brand-1);
}

.freedom-row-accent i {
  width: 92%;
  background: var(--vp-c-brand-1);
}

.keys-panel {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 12px;
}

.key-row {
  display: grid;
  grid-template-columns: minmax(160px, 0.8fr) minmax(0, 1fr);
  gap: 20px;
  align-items: center;
  min-height: 52px;
  padding: 8px 12px;
  border: 1px solid var(--home-border);
  border-radius: 9px;
  background: var(--home-raised);
}

.key-group {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

kbd {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 30px;
  min-height: 30px;
  padding: 0 8px;
  border: 1px solid var(--home-border-strong);
  border-bottom-width: 2px;
  border-radius: 6px;
  background: var(--home-surface);
  color: var(--vp-c-text-1);
  font-family: var(--vp-font-family-mono);
  font-size: 11px;
}

.key-row > span {
  color: var(--vp-c-text-3);
  font-size: 13px;
}

.docs-intro .section-index {
  display: block;
  margin-bottom: 16px;
  color: var(--vp-c-text-3);
  font-family: var(--vp-font-family-mono);
  font-size: 12px;
  letter-spacing: 0.02em;
}

.docs-intro p {
  margin-top: 16px;
}

@media (max-width: 1100px) {
  .highlight-row {
    gap: 56px;
    padding: 88px 0;
  }

  .platform-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}

@media (max-width: 960px) {
  .home-sections {
    padding-inline: 24px;
  }

  .home-section {
    padding: 80px 0;
  }

  .home-section.highlights-section {
    padding-top: 24px;
  }

  .highlight-index {
    gap: 10px 24px;
    padding: 16px 0;
  }

  .highlight-index small {
    display: none;
  }

  .highlight-row,
  .highlight-row:nth-child(even) {
    grid-template-columns: 1fr;
    gap: 40px;
    padding: 72px 0;
  }

  .highlight-row:nth-child(even) .highlight-visual {
    order: initial;
  }

  .highlight-copy {
    max-width: 720px;
  }

  .highlight-visual {
    min-height: 340px;
  }

}

@media (max-width: 640px) {
  .home-sections {
    padding: 16px 16px 96px;
  }

  .home-section {
    padding: 64px 0;
  }

  .home-section.highlights-section {
    padding-top: 16px;
  }

  .highlight-copy p {
    font-size: 14px;
    line-height: 1.85;
  }

  .highlight-row,
  .highlight-row:nth-child(even) {
    gap: 28px;
    padding: 56px 0;
  }

  .highlight-heading {
    gap: 8px;
    margin-bottom: 16px;
  }

  .highlight-number,
  .highlight-separator {
    font-size: 12px;
  }

  .highlight-copy h3 {
    font-size: 32px;
  }

  .highlight-visual {
    min-height: 0;
    padding: 48px 16px 16px;
    border-radius: 12px;
  }

  .highlight-visual::before {
    top: 16px;
    left: 16px;
  }

  .highlight-visual::after {
    top: 16px;
    right: 16px;
  }

  .highlight-index {
    gap: 10px 20px;
    padding-top: 12px;
  }

  .visual-window,
  .compare-panel,
  .cache-panel,
  .speed-panel,
  .freedom-panel,
  .keys-panel {
    min-height: 248px;
  }

  .compare-panel {
    grid-template-columns: 1fr;
  }

  .compare-column + .compare-column {
    border-top: 1px solid var(--home-border);
    border-left: 0;
  }

  .cache-number {
    font-size: 76px;
  }

  .key-row {
    grid-template-columns: 1fr;
    gap: 8px;
  }

}
</style>
