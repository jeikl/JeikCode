# What is JeikCode?

This agent belongs to you.

JeikCode is a minimal, cache-obsessed, high-freedom AI coding agent built in Rust. Every prompt is shaped for lean context, aggressive caching, and clear intent. Every tool has been refined repeatedly by the author. Every interaction and design decision comes from observing nearly every agent on the market.

It works with tool-oriented models from lightweight to frontier, including Claude, Grok, DeepSeek, and Step, as well as terminal-oriented models such as GPT and Mimo.

## Cross-platform & ultra-low memory

JeikCode supports Windows, Linux, macOS, OpenWrt, iStoreOS, and almost every common platform. Without any MCP servers mounted, backend cold start uses as little as 20MB of memory. It runs on desktop, TUI, and web, and can even run on an ordinary 256MB router, Amlogic boxes, Raspberry Pi, NAS devices, and low-end servers. Remote access supports HTTP and HTTPS.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="JeikCode desktop workspace with sessions, code graph, and Git controls"
  title="Desktop workspace"
  description="Sessions, code graphs, Git operations, and the editor live in one workspace."
/>

Native SSH and a powerful Bot Team mode are on the roadmap.

## Minimal

An AI agent is not better simply because it is smaller.

If you have built agents seriously, you know the real work is reducing wheel reinvention, useless reasoning traces, tool errors, format errors, and syntax compatibility problems that code can solve. The model should focus on the problem itself, because that is the expensive part.

## High cache efficiency

Every JeikCode request follows the behavior of the four major AI protocols. Cache hit rates can reach 99% or higher, preserving first-token speed and keeping costs under control.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode token and cache usage panel"
  title="Cache hits and token usage"
  description="Inspect context, input, cache, and output usage directly after each request."
/>

## Speed

We drew inspiration from CodeGraph, the open-source code-graph MCP that became hugely popular. In production, however, it did not work well for us: it favors code symbols over natural language.

So the author created CodeExplore, a local vectorized code-graph tool built around that idea. It lets you find core business code directly through natural language, with an extremely restrained tool-context design.

## Full control

We have the freedom of Pi, but with more restraint than Pi's minimalism.

You can customize every JeikCode prompt, tool, MCP server, Skill, global rule, and project scope. Pi is a good agent product, but its reasoning experience can be hostile to agents: minimal tool design and context setup turn a one-step command into five steps of wheel reinvention, while irrelevant quoting errors waste more time.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode prompt and rule settings',
      title: 'Prompts and rules',
      description: 'Configure system rules, execution strategy, and prompt wrapping globally or per workspace.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode MCP server management',
      title: 'MCP servers',
      description: 'Manage external tools, connection health, and scope in one place.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode Skills management',
      title: 'Skills',
      description: 'Turn domain knowledge into reusable workflows that activate on demand.',
    },
  ]"
/>

## Interaction

Every shortcut and design detail comes from the author's own pain points.

You can answer agent questions with number keys, go back with Esc, submit with Enter, and use terminal-like up/down command history. The editor also supports VS Code-style Ctrl+Shift+V preview editing.

Once you get used to JeikCode, you will complain about every other agent's shortcut design.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode terminal TUI session"
  title="Terminal TUI"
  description="Commands, tool execution, and conversation history stay in one keyboard-first flow."
/>

## Models and protocols

JeikCode natively supports OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, and Google Gemini protocols, connecting to models such as Claude, GPT, DeepSeek, Grok, Step, and Mimo through those protocols.

## Roadmap

- Native SSH access
- Powerful Bot Team mode

## Next steps

- [Install JeikCode](./installation)
- [Quickstart](./getting-started)
- [Configure models](./configuration)
