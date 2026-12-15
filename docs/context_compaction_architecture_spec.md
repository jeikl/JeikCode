# JeikCode 上下文治理与压缩：待落地演进项

> **文档范围**：仅保留当前代码尚未实现的中长期演进事项。

## 后续演进清单（按季度规划）

- **P3-1 Provider 原生压缩**：`LlmProvider::native_compaction_mode()` 支持 OpenAI Responses `/compact` 与 Anthropic `compact_20260112` 服务端加密节点回放，跨模型或异常自动回退本地锚定摘要。
- **P3-2 `recall` FTS5 索引升级**：基于 [`RecallIndex`](../crates/jeikcode-capabilities/src/session/recall.rs#L33-L36) trait 提供 `SqliteFts5Index` 实现。
