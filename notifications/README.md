# 公告发布说明

本目录存放 JeikCode 客户端「通知中心」的公告内容。客户端会同时读取 `main` 与 `beta` 分支的 `notifications/manifest.json`，比较 `version` 并展示版本较高的一份（`version` 相同时比较 `updated_at`，仍相同则优先 `beta`）。

## 目录结构

- `manifest.json`：公告版本与多语言索引（唯一元数据来源）
- `<locale>.md`：各语言公告正文，语言代码为 `zh-CN`、`zh-TW`、`en`、`vi`、`ja`、`ko`、`ru`、`fr`、`es`、`de`、`ar`

## manifest.json 字段

- `schema`：固定为 `1`
- `version`：公告版本号，正整数，发布新公告时必须递增；`main` 与 `beta` 之间按此字段比较取较大者
- `id`：公告唯一标识（例如 `2026-12-19-01`），用于已读与自动弹出的一次性去重；发布新公告时必须更换
- `updated_at`：RFC 3339 UTC 时间，例如 `2026-12-19T13:00:00Z`
- `default_locale`：默认回退语言，必须出现在 `locales` 中
- `title`：各语言标题，建议覆盖 `locales` 中列出的所有语言
- `locales`：语言代码到正文文件的映射；`file` 只能是本目录下的 `.md` 文件名，`rev` 在正文内容变化时同步修改

## 发布新公告

1. 更新所有需要的 `<locale>.md` 正文（至少包含 `default_locale` 对应文件）。
2. 修改 `manifest.json`：`version` 加一、更换 `id`、更新 `updated_at`、同步 `title`，并为改动的语言更新 `rev`。
3. 仅修正错别字或补充翻译时：只改对应 md 与 `rev`，**不要**改 `version` 和 `id`，这样不会重新亮绿点或再次自动弹出。
4. 本地校验：`node scripts/check-notifications.mjs`。

## 注意事项

- 提交到 `main` / `beta` 的纯 `notifications/**` 变更已被 CI 路径过滤忽略，不会触发任何 CI 流水线。
- 正文支持完整 Markdown，客户端使用与「更新内容」弹窗相同的 Markdown 渲染组件展示。
