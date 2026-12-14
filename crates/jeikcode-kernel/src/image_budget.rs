//! 纯内核出站多模态图片预算投影（Outbound Wire Image Projection）：
//!
//! 1. **只作用于发包前临时拷贝**（`messages: &mut Vec<Message>`），绝不改写持久化历史
//!    `convo.messages`，从而保证 UI 回显无损、Precompute 语义指纹稳定且热切模型不丢图；
//! 2. **未超限 100% 零改写透传**：`max_history_images == 0` 且 `max_history_image_mb == 0`
//!    时直接跳过；仅当张数或累积解码内存触及红线（或上游返回媒体限制错误触发降级缩放）时
//!    才启用 50% 高低水位迟滞裁剪（Hysteresis），大幅保护 KV Cache 前缀命中率；
//! 3. **单调递增与铁律豁免**：
//!    - 永远优先清理历史工具返回图（`ToolOutput`），按从旧到新顺序单调推进清理前沿；
//!    - 硬保首轮真实用户需求图（First-turn `UserInput`）与最新图（确保当前回合可见）；
//!    - `request_user_input` 返回的用户图即使承载于 `synthetic_user_with_images`，也凭
//!      `ImageOriginKind::UserInput` 元数据免疫 `SyntheticOnly` 模式误清；
//!    - 被卸载的历史图片一律替换为带来源路径/工具名的英文防呆占位标记，严禁模型脑补；
//! 4. **纯文本模型降级**：`supports_vision == false` 时，在出站副本将图片替换成可读提示，
//!    防止非视觉网关拒收或报 400。

use crate::message::{
    ContextCompactionRuntimeConfig, ImageCleanScopeKind, ImageContent, ImageOriginKind, Message,
    Role,
};

/// 单次出站投影统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutgoingImageProjectionStats {
    pub initial_count: usize,
    pub initial_bytes: usize,
    pub kept_count: usize,
    pub kept_bytes: usize,
    pub evicted_count: usize,
    pub evicted_bytes: usize,
}

struct ImageSlot {
    msg_idx: usize,
    img_idx: usize,
    decoded_bytes: usize,
    origin_kind: ImageOriginKind,
    source_tool: Option<String>,
    source_path: Option<String>,
    exempt: bool,
    remove: bool,
}

fn format_vision_disabled_marker(
    kind: ImageOriginKind,
    source_tool: Option<&str>,
    source_path: Option<&str>,
) -> String {
    match kind {
        ImageOriginKind::ToolOutput => {
            let src = match (source_tool, source_path) {
                (Some(t), Some(p)) => format!("tool: {t}, path: {p}"),
                (Some(t), None) => format!("tool: {t}"),
                (None, Some(p)) => format!("path: {p}"),
                (None, None) => "tool output".to_string(),
            };
            format!(
                "[Image omitted: active model lacks vision support ({src}). Do NOT guess or fabricate visual details.]"
            )
        }
        ImageOriginKind::UserInput => {
            "[User image omitted: active model lacks vision support. Ask the user or switch to a vision-capable model if visual inspection is needed.]"
                .to_string()
        }
    }
}

fn format_evicted_history_marker(
    kind: ImageOriginKind,
    source_tool: Option<&str>,
    source_path: Option<&str>,
    slot_num: usize,
) -> String {
    match kind {
        ImageOriginKind::ToolOutput => {
            let detail = match (source_tool, source_path) {
                (Some(t), Some(p)) => format!("source tool: {t}, path: {p}"),
                (Some(t), None) => format!("source tool: {t}"),
                (None, Some(p)) => format!("path: {p}"),
                (None, None) => format!("tool image #{slot_num}"),
            };
            format!(
                "[Historical tool image omitted due to multimodal history budget ({detail}). Do NOT guess or fabricate pixels you cannot currently see; call `read` or the tool again if re-inspection is needed.]"
            )
        }
        ImageOriginKind::UserInput => {
            let detail = match source_path {
                Some(p) => format!("image #{slot_num}, path: {p}"),
                None => format!("image #{slot_num}"),
            };
            format!(
                "[Historical user image omitted due to multimodal history budget ({detail}). Do NOT guess or fabricate visual details you cannot currently see; ask the user to re-attach if needed.]"
            )
        }
    }
}

fn append_marker_lines(msg: &mut Message, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let joined = lines.join("\n");
    if msg.text.trim().is_empty() {
        msg.text = joined;
    } else {
        if !msg.text.ends_with('\n') {
            msg.text.push('\n');
        }
        msg.text.push_str(&joined);
    }
}

fn slot_metadata(
    msg: &Message,
    img: &ImageContent,
) -> (ImageOriginKind, Option<String>, Option<String>) {
    let kind = img.effective_origin_kind(msg.synthetic);
    let source_tool = img
        .origin
        .as_ref()
        .and_then(|o| o.source_tool.as_deref())
        .map(ToString::to_string);
    let source_path = img
        .origin
        .as_ref()
        .and_then(|o| o.source_path.as_deref())
        .map(ToString::to_string);
    (kind, source_tool, source_path)
}

/// 在发包前对临时消息数组执行无损历史之外的出站多模态投影：
/// - `supports_vision == false`：整包去除二进制图片，补充防呆可读说明；
/// - 未触及 `max_history_images` / `max_history_image_mb` 上限且无 `budget_scale_shift` 时 100% 透传；
/// - 触发任一上限后按 50% 目标迟滞清理，硬保首轮用户图与最新 1 张图，按范围优先清工具图。
pub fn project_outgoing_images(
    messages: &mut Vec<Message>,
    cfg: &ContextCompactionRuntimeConfig,
    supports_vision: bool,
    budget_scale_shift: u8,
) -> OutgoingImageProjectionStats {
    let norm = cfg.normalized();

    let mut initial_count = 0usize;
    let mut initial_bytes = 0usize;
    for msg in messages.iter() {
        if msg.images.is_empty() {
            continue;
        }
        for img in &msg.images {
            if img.data.is_empty() {
                continue;
            }
            initial_count += 1;
            initial_bytes = initial_bytes.saturating_add(img.decoded_byte_estimate());
        }
    }

    if initial_count == 0 {
        return OutgoingImageProjectionStats::default();
    }

    if !supports_vision {
        for msg in messages.iter_mut() {
            if msg.images.is_empty() {
                continue;
            }
            let mut notes = Vec::with_capacity(msg.images.len());
            for img in &msg.images {
                if img.data.is_empty() {
                    continue;
                }
                let (kind, tool, path) = slot_metadata(msg, img);
                notes.push(format_vision_disabled_marker(
                    kind,
                    tool.as_deref(),
                    path.as_deref(),
                ));
            }
            msg.images.clear();
            append_marker_lines(msg, &notes);
        }
        return OutgoingImageProjectionStats {
            initial_count,
            initial_bytes,
            kept_count: 0,
            kept_bytes: 0,
            evicted_count: initial_count,
            evicted_bytes: initial_bytes,
        };
    }

    let shift = u32::from(budget_scale_shift.min(6));
    let mut hi_count = if norm.max_history_images > 0 {
        ((norm.max_history_images as usize) >> shift).max(1)
    } else {
        usize::MAX
    };
    let mut hi_bytes = if norm.max_history_image_mb > 0 {
        (((norm.max_history_image_mb as usize) * 1024 * 1024) >> shift).max(64 * 1024)
    } else {
        usize::MAX
    };

    // 用户把历史张数与内存都设为「不限（0）」，但上游网关本身触发图片数/体积硬拒（budget_scale_shift > 0）时，
    // 按当前总量动态折半降载重试，避免永久死锁。
    if budget_scale_shift > 0 && hi_count == usize::MAX && hi_bytes == usize::MAX {
        hi_count = (initial_count >> shift).max(1);
        hi_bytes = (initial_bytes >> shift).max(64 * 1024);
    }

    let count_breached = initial_count > hi_count;
    let bytes_breached = initial_bytes > hi_bytes;

    if !count_breached && !bytes_breached {
        return OutgoingImageProjectionStats {
            initial_count,
            initial_bytes,
            kept_count: initial_count,
            kept_bytes: initial_bytes,
            evicted_count: 0,
            evicted_bytes: 0,
        };
    }

    // 高低水位迟滞目标：一旦跨越红线，一次性将对应维度削减回 50% 安全线，避免后续每轮都在边界抖动使 KV Cache 失效。
    let lo_count = if count_breached {
        if hi_count == usize::MAX {
            usize::MAX
        } else if budget_scale_shift > 0 {
            hi_count
        } else {
            (hi_count / 2).max(1)
        }
    } else {
        hi_count
    };
    let lo_bytes = if bytes_breached {
        if hi_bytes == usize::MAX {
            usize::MAX
        } else if budget_scale_shift > 0 {
            hi_bytes
        } else {
            (hi_bytes / 2).max(64 * 1024)
        }
    } else {
        hi_bytes
    };

    // 硬保锚点 1：会话首条非 synthetic 真实用户消息（Turn-1 首轮需求图）。
    let first_real_user_idx = messages
        .iter()
        .position(|m| m.role == Role::User && !m.synthetic && !m.is_steer);

    let mut slots: Vec<ImageSlot> = Vec::with_capacity(initial_count);
    for (msg_idx, msg) in messages.iter().enumerate() {
        if msg.images.is_empty() {
            continue;
        }
        let is_turn1_msg = Some(msg_idx) == first_real_user_idx;
        for (img_idx, img) in msg.images.iter().enumerate() {
            if img.data.is_empty() {
                continue;
            }
            let (origin_kind, source_tool, source_path) = slot_metadata(msg, img);
            let exempt = is_turn1_msg && origin_kind == ImageOriginKind::UserInput;
            slots.push(ImageSlot {
                msg_idx,
                img_idx,
                decoded_bytes: img.decoded_byte_estimate(),
                origin_kind,
                source_tool,
                source_path,
                exempt,
                remove: false,
            });
        }
    }

    // 硬保锚点 2：当前最新 1 张图无论如何均不清除（哪怕历史上限设为 1 或图片极小配额）。
    if let Some(last) = slots.last_mut() {
        last.exempt = true;
    }

    let mut cur_count = initial_count;
    let mut cur_bytes = initial_bytes;

    // 阶段一（仅 ToolOutput，或 All 模式下全局从旧到新单调淘汰）：
    // 先淘汰非豁免的工具返回图，满足迟滞 50% 低水位线 (`lo_count`, `lo_bytes`)。
    for slot in &mut slots {
        if cur_count <= lo_count && cur_bytes <= lo_bytes {
            break;
        }
        if slot.exempt {
            continue;
        }
        let eligible = match norm.image_clean_scope {
            ImageCleanScopeKind::SyntheticOnly => slot.origin_kind == ImageOriginKind::ToolOutput,
            ImageCleanScopeKind::All => true,
        };
        if eligible {
            slot.remove = true;
            cur_count = cur_count.saturating_sub(1);
            cur_bytes = cur_bytes.saturating_sub(slot.decoded_bytes);
        }
    }

    // 阶段二：在 `SyntheticOnly` 下若已清光全部工具图、但剩余的非首轮用户历史图本身仍超出硬红线 (`hi_count` / `hi_bytes`)，
    // 才按从旧到新清理至不超过硬红线（绝不在未超硬红线时按 50% 误删用户的截图）。
    if norm.image_clean_scope == ImageCleanScopeKind::SyntheticOnly
        && (cur_count > hi_count || cur_bytes > hi_bytes)
    {
        for slot in &mut slots {
            if cur_count <= hi_count && cur_bytes <= hi_bytes {
                break;
            }
            if slot.exempt || slot.remove {
                continue;
            }
            slot.remove = true;
            cur_count = cur_count.saturating_sub(1);
            cur_bytes = cur_bytes.saturating_sub(slot.decoded_bytes);
        }
    }

    let mut evicted_count = 0usize;
    let mut evicted_bytes = 0usize;

    // 按消息汇总待删除索引与防呆标记文本并原地剥离。
    let mut slot_cursor = 0usize;
    for msg_idx in 0..messages.len() {
        if messages[msg_idx].images.is_empty() {
            continue;
        }
        let orig_len = messages[msg_idx].images.len();
        let mut remove_flags = vec![false; orig_len];
        let mut notes = Vec::new();
        while slot_cursor < slots.len() && slots[slot_cursor].msg_idx == msg_idx {
            let slot = &slots[slot_cursor];
            if slot.remove {
                remove_flags[slot.img_idx] = true;
                evicted_count += 1;
                evicted_bytes = evicted_bytes.saturating_add(slot.decoded_bytes);
                notes.push(format_evicted_history_marker(
                    slot.origin_kind,
                    slot.source_tool.as_deref(),
                    slot.source_path.as_deref(),
                    slot_cursor + 1,
                ));
            }
            slot_cursor += 1;
        }
        if !notes.is_empty() {
            let mut idx = 0usize;
            messages[msg_idx].images.retain(|_| {
                let keep = !remove_flags[idx];
                idx += 1;
                keep
            });
            append_marker_lines(&mut messages[msg_idx], &notes);
        }
    }

    OutgoingImageProjectionStats {
        initial_count,
        initial_bytes,
        kept_count: cur_count,
        kept_bytes: cur_bytes,
        evicted_count,
        evicted_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{ImageCompressionModeKind, ImageOriginMeta};

    fn b64_of_decoded_bytes(decoded: usize) -> String {
        "A".repeat((decoded * 4) / 3)
    }

    fn user_img(decoded_bytes: usize) -> ImageContent {
        ImageContent::user("image/png", b64_of_decoded_bytes(decoded_bytes))
    }

    fn tool_img(decoded_bytes: usize, tool: &str, path: Option<&str>) -> ImageContent {
        ImageContent::tool(
            "image/png",
            b64_of_decoded_bytes(decoded_bytes),
            tool,
            path.map(ToString::to_string),
        )
    }

    #[test]
    fn within_limits_is_100_percent_passthrough() {
        let cfg = ContextCompactionRuntimeConfig::default(); // max_history_images=0, max_history_image_mb=32
        let mut msgs = vec![
            Message::user_with_images("turn 1", vec![user_img(1024 * 1024)]),
            Message::synthetic_user_with_images(
                "tool",
                vec![tool_img(2 * 1024 * 1024, "read", Some("a.png"))],
            ),
        ];
        let snap = msgs.clone();
        let stats = project_outgoing_images(&mut msgs, &cfg, true, 0);
        assert_eq!(stats.evicted_count, 0);
        assert_eq!(stats.kept_count, 2);
        assert_eq!(msgs, snap);
    }

    #[test]
    fn hysteresis_drops_count_to_50_percent_and_preserves_turn1_and_latest() {
        let cfg = ContextCompactionRuntimeConfig {
            max_history_images: 6,
            max_history_image_mb: 0,
            image_clean_scope: ImageCleanScopeKind::All,
            max_single_request_images: 10,
            image_compression_mode: ImageCompressionModeKind::Auto,
            ..ContextCompactionRuntimeConfig::default()
        };
        let mut msgs = vec![
            Message::user_with_images("first task", vec![user_img(100)]), // Turn-1 (exempt!)
        ];
        // 插入 6 张工具图 -> 总计 7 张 (> 6 上限)，触发一次性退回 50% (3 张)
        for i in 1..=6 {
            msgs.push(Message::synthetic_user_with_images(
                format!("t{i}"),
                vec![tool_img(100, "read", Some(&format!("p{i}.png")))],
            ));
        }
        let stats = project_outgoing_images(&mut msgs, &cfg, true, 0);
        assert_eq!(stats.kept_count, 3, "hysteresis target is 50% of 6 = 3");
        assert_eq!(stats.evicted_count, 4);
        assert_eq!(msgs[0].images.len(), 1, "Turn-1 user image MUST be kept");
        for i in 1..=4 {
            assert!(msgs[i].images.is_empty(), "old image {i} evicted");
            assert!(
                msgs[i].text.contains("source tool: read, path: p"),
                "foolproof marker missing in msg {i}"
            );
        }
        assert_eq!(msgs[5].images.len(), 1);
        assert_eq!(msgs[6].images.len(), 1, "latest image kept");
    }

    #[test]
    fn synthetic_only_preserves_request_user_input_and_evicts_tool_images_first() {
        let cfg = ContextCompactionRuntimeConfig {
            max_history_images: 4,
            max_history_image_mb: 0,
            image_clean_scope: ImageCleanScopeKind::SyntheticOnly,
            ..ContextCompactionRuntimeConfig::default()
        };
        let mut ask_img = ImageContent::user("image/png", b64_of_decoded_bytes(100));
        ask_img.origin = Some(ImageOriginMeta::user_input());
        let mut msgs = vec![
            Message::user("first"),
            // 交互提问图借用 synthetic_user_with_images 携带，但携带了 UserInput 元数据
            Message::synthetic_user_with_images("ask answer", vec![ask_img]),
            Message::synthetic_user_with_images(
                "read 1",
                vec![tool_img(100, "read", Some("a.png"))],
            ),
            Message::synthetic_user_with_images(
                "read 2",
                vec![tool_img(100, "read", Some("b.png"))],
            ),
            Message::synthetic_user_with_images(
                "read 3",
                vec![tool_img(100, "read", Some("c.png"))],
            ),
            Message::synthetic_user_with_images(
                "read 4",
                vec![tool_img(100, "read", Some("d.png"))],
            ),
        ];
        // 共 5 张 (>4)，迟滞目标 = 2，清最旧 3 张工具图后，交互图和最后一张 read 4 留存。
        let stats = project_outgoing_images(&mut msgs, &cfg, true, 0);
        assert_eq!(stats.kept_count, 2);
        assert_eq!(
            msgs[1].images.len(),
            1,
            "request_user_input image MUST NOT be cleared as tool image"
        );
        assert!(msgs[2].images.is_empty());
        assert!(msgs[3].images.is_empty());
        assert!(msgs[4].images.is_empty());
        assert_eq!(msgs[5].images.len(), 1);
    }

    #[test]
    fn memory_limit_evicts_oldest_down_to_half_budget() {
        let cfg = ContextCompactionRuntimeConfig {
            max_history_images: 0,
            max_history_image_mb: 10, // high=10 MiB, low=5 MiB
            image_clean_scope: ImageCleanScopeKind::All,
            ..ContextCompactionRuntimeConfig::default()
        };
        // Turn-1 = 1 MiB, 随后 4 张各 3 MiB -> 13 MiB (> 10 MiB)
        // 目标 <= 5 MiB -> 清掉最旧 3 张 (13 - 9 = 4 MiB <= 5 MiB!)
        let mut msgs = vec![
            Message::user_with_images("turn1", vec![user_img(1024 * 1024)]),
            Message::synthetic_user_with_images("t2", vec![tool_img(3 * 1024 * 1024, "mcp", None)]),
            Message::synthetic_user_with_images("t3", vec![tool_img(3 * 1024 * 1024, "mcp", None)]),
            Message::synthetic_user_with_images("t4", vec![tool_img(3 * 1024 * 1024, "mcp", None)]),
            Message::synthetic_user_with_images("t5", vec![tool_img(3 * 1024 * 1024, "mcp", None)]),
        ];
        let stats = project_outgoing_images(&mut msgs, &cfg, true, 0);
        assert_eq!(stats.kept_count, 2);
        assert!(stats.kept_bytes <= 5 * 1024 * 1024);
        assert_eq!(msgs[0].images.len(), 1);
        assert_eq!(msgs[4].images.len(), 1);
    }

    #[test]
    fn non_vision_model_strips_all_images_with_markers() {
        let cfg = ContextCompactionRuntimeConfig::default();
        let mut msgs = vec![
            Message::user_with_images("u", vec![user_img(100)]),
            Message::synthetic_user_with_images("t", vec![tool_img(100, "read", Some("shot.png"))]),
        ];
        let stats = project_outgoing_images(&mut msgs, &cfg, false, 0);
        assert_eq!(stats.kept_count, 0);
        assert_eq!(stats.evicted_count, 2);
        assert!(msgs[0].images.is_empty());
        assert!(msgs[1].images.is_empty());
        assert!(msgs[0].text.contains("lacks vision support"));
        assert!(msgs[1].text.contains("tool: read, path: shot.png"));
    }
}
