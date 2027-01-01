# JeikCode 是什么

这款 Agent，是属于你的。

JeikCode 是一个基于 Rust 构建的极简、高缓存、高自由度的极速 AI 智能体。每一句提示词都是精简、极致的缓存设计和意图引导；每一个工具都经过作者的反复锤炼；每一个交互和设计点，都来自作者对市面上几乎所有 Agent 的观察。

它兼容从轻量到前沿的 Claude、Grok、DeepSeek、Step 等工具流模型，也兼容 GPT、Mimo 等终端流模型。

## 跨平台、极致内存优化

支持 Windows、Linux、macOS、OpenWrt、iStoreOS 等几乎所有常见平台，在无任何 MCP 挂载的情况下，后端冷启动最低仅需20MB内存，支持桌面端、TUI、网页端。你甚至可以在普通的 256MB 内存的路由器、Armbian、树莓派、NAS、低端服务器等各种系统中运行，并且支持 HTTP、HTTPS 异地访问。

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="JeikCode 桌面端工作区，展示会话、代码图谱与版本控制"
  title="桌面端工作区"
  description="会话、代码图谱、Git 操作与编辑器集中在同一个工作区。"
/>

后续还会推出原生 SSH 和强大的 Bot Team 模式。

## 极简

一个 AI 智能体，不是越简洁越好。

如果你深度做过 Agent 开发，就会知道 Agent 的开发核心是：尽量减少 AI 造轮子、对任务无效的推理轨迹，以及减少我们代码能解决的工具报错、格式报错、语法兼容等问题，让 AI 尽量聚焦于问题本身，而不是造轮子，因为它是最耗时的部分。

## 高缓存

JeikCode 的每一句请求都严格遵循四大 AI 协议的特点，缓存命中率最高可达 99% 以上，最大程度保证首字速度和成本。

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode Token 与缓存用量面板"
  title="缓存命中与 Token 用量"
  description="请求结束后直接查看上下文、输入、缓存与输出用量，缓存状态一目了然。"
/>

## 极速

我们借鉴了 CodeGraph 这个爆火的开源代码图谱 MCP，但是在生产环境中使用效果并不好：它并不支持自然语言，而是更倾向于通过代码符号检索代码。

因此作者借其思想独创了本地向量化的 CodeExplore 代码图谱工具。它支持通过自然语言直接检索到核心业务代码，并且有极度克制的工具上下文设计。

## 自由度

我们有 Pi 的自由度，但比 Pi 的精简更克制。

你可以自定义 JeikCode 的所有提示、工具、MCP、Skills、全局、项目作用域。Pi 在设计上是很好的 Agent 产品，但是在推理上却对 Agent 极度不友好：极简的工具设计和上下文设置，导致本来一步能到位的命令，Agent 却需要造轮子 5 步才能完成，还有可能在对任务无所谓的引号错误等报错上浪费时间。

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode 提示词与规则设置界面',
      title: '提示词与规则',
      description: '系统规则、执行策略与输入包装，按全局或项目独立配置。',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode MCP 服务管理界面',
      title: 'MCP 服务',
      description: '集中管理外部工具、连接状态与启用范围。',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode Skills 技能管理界面',
      title: 'Skills 技能',
      description: '把领域经验封装成可复用工作流，按需启用。',
    },
  ]"
/>

## 交互友好

所有快捷键和设计都经过作者的痛点反馈设计。

你都可以通过快捷键操作，比如 Agent 提问时可以通过数字键作答，Esc 回退，Enter 提交，甚至还有像终端一样的上下命令记忆快捷键；编辑区还无缝兼容 VS Code 的 Ctrl+Shift+V 进行预览编辑。

如果你用过 JeikCode 习惯了以后，一定会吐槽其他 Agent 的快捷键设计。

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode 终端 TUI 会话界面"
  title="终端 TUI"
  description="命令、工具执行与对话历史在终端内连续推进，适合键盘工作流。"
/>

## 模型与协议

JeikCode 原生支持 OpenAI Chat Completions、OpenAI Responses、Anthropic Messages 和 Google Gemini 协议，并通过这些协议接入 Claude、GPT、DeepSeek、Grok、Step、Mimo 等模型。

## 路线图

- 原生 SSH 访问
- 强大的 Bot Team 模式

## 下一步

- [安装 JeikCode](./installation)
- [快速开始](./getting-started)
- [配置模型](./configuration)
