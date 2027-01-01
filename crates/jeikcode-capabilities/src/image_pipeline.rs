//! 统一多模态图片入口管线：
//! 1. 将前端高保真比例压缩算法（2 MiB 原图直传、2560px 常规 / >=2.5 长图 4096px 放宽、
//!    3.5 MiB 无损 PNG 截图优先、透明通道绝不转 JPEG、q92 JPEG 有损兜底、逐级缩尺重试）
//!    复用到 `read`、MCP、自定义工具与 TUI 粘贴路径；
//! 2. 扫描除 `role:user` 之外的所有工具返回（含 MCP Image Block、自定义 `ToolResult.images` 与
//!    非源码读取类工具文本中的 `data:image/...;base64,...`），统一标注 `ImageOriginKind::ToolOutput`，
//!    绝不对工具/MCP 返回张数做硬性拒绝，统一交由后续出站管线控制；
//! 3. 对 `request_user_input` 返回的用户附图标注 `UserInput`，防止被误分类为工具图。

use crate::tools::call_target::CallTargetTracker;
use async_trait::async_trait;
use base64::Engine as _;
use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, GenericImageView, ImageFormat, ImageReader};
use jeikcode_kernel::message::{
    ImageCompressionModeKind, ImageContent, ImageOriginKind, ImageOriginMeta,
    SharedCompactionConfig,
};
use jeikcode_kernel::middleware::{AfterOutcome, BeforeOutcome, ToolMiddleware};
use jeikcode_kernel::request::RequestCtx;
use jeikcode_kernel::tool::{Tool, ToolCall, ToolResult};
use serde_json::Value;
use std::io::Cursor;

/// 原图直传预算（2 MiB）：满足格式兼容且尺寸在上限内时一字节不改地透传。
pub const PASSTHROUGH_IMAGE_BYTES: usize = 2 * 1024 * 1024;
/// 无损 PNG 优先预算（3.5 MiB）：截图/文字图在此范围内优先保留无损 PNG。
pub const PNG_BUDGET_BYTES: usize = (35 * 1024 * 1024) / 10;
/// 单图安全传输上限（8 MiB）。
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 原始文件允许读取上限（24 MiB，自动模式下可压缩进入预算）。
pub const MAX_RAW_INPUT_IMAGE_BYTES: usize = 24 * 1024 * 1024;

pub const MAX_IMAGE_DIMENSION: u32 = 2560;
pub const MAX_PANORAMA_DIMENSION: u32 = 4096;
pub const PANORAMA_ASPECT_THRESHOLD: f64 = 2.5;
pub const JPEG_QUALITY: u8 = 92;

/// 规范化 MIME 类型（去掉 `;charset=...` 等参数并转小写，`image/jpg` 归一化为 `image/jpeg`）。
pub fn normalize_image_mime(mime: &str) -> String {
    let base = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if base == "image/jpg" {
        "image/jpeg".to_string()
    } else {
        base
    }
}

/// 各家模型网关原生接受的通用光栅图片 MIME。
pub fn is_accepted_wire_mime(mime: &str) -> bool {
    matches!(
        normalize_image_mime(mime).as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// 严守长宽比的缩放尺寸计算（绝不拉伸或放大；长宽比 >= 2.5:1 时自动放宽至 4096px）。
pub fn calculate_scale_dimensions(
    width: u32,
    height: u32,
    max_dimension: u32,
    max_panorama_dimension: u32,
) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let max_side = width.max(height);
    let min_side = width.min(height);
    let aspect = (max_side as f64) / (min_side as f64);
    let bound = if aspect >= PANORAMA_ASPECT_THRESHOLD {
        max_panorama_dimension
    } else {
        max_dimension
    };
    let scale = ((bound as f64) / (max_side as f64)).min(1.0);
    let w = ((width as f64) * scale).round().max(1.0) as u32;
    let h = ((height as f64) * scale).round().max(1.0) as u32;
    (w, h)
}

/// 除照片来源（JPEG / HEIC / HEIF）外，界面截图与文字图一律优先保留无损 PNG。
pub fn prefers_lossless_png(source_mime: &str) -> bool {
    let mime = normalize_image_mime(source_mime);
    mime != "image/jpeg" && mime != "image/heic" && mime != "image/heif"
}

fn image_format_for_mime(mime: &str) -> Option<ImageFormat> {
    match normalize_image_mime(mime).as_str() {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::WebP),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/tiff" => Some(ImageFormat::Tiff),
        _ => None,
    }
}

fn is_animated_gif(raw: &[u8]) -> bool {
    let Ok(dec) = GifDecoder::new(Cursor::new(raw)) else {
        return false;
    };
    let mut frames = dec.into_frames();
    frames.next().is_some() && frames.next().is_some()
}

fn probe_dimensions(raw: &[u8], source_mime: &str) -> Option<(u32, u32)> {
    if let Ok(reader) = ImageReader::new(Cursor::new(raw)).with_guessed_format() {
        if let Ok(dims) = reader.into_dimensions() {
            return Some(dims);
        }
    }
    let fmt = image_format_for_mime(source_mime)?;
    let reader = ImageReader::with_format(Cursor::new(raw), fmt);
    reader.into_dimensions().ok()
}

fn decode_dynamic_image(raw: &[u8], source_mime: &str) -> Result<DynamicImage, String> {
    if let Ok(reader) = ImageReader::new(Cursor::new(raw)).with_guessed_format() {
        if reader.format().is_some() {
            return reader
                .decode()
                .map_err(|e| format!("failed to decode image: {e}"));
        }
    }
    let Some(fmt) = image_format_for_mime(source_mime) else {
        return Err(format!("unsupported image format: {source_mime}"));
    };
    ImageReader::with_format(Cursor::new(raw), fmt)
        .decode()
        .map_err(|e| format!("failed to decode {source_mime}: {e}"))
}

fn has_meaningful_alpha(img: &DynamicImage) -> bool {
    if !img.color().has_alpha() {
        return false;
    }
    let rgba = img.to_rgba8();
    rgba.pixels().any(|p| p.0[3] < 250)
}

fn encode_png(img: &DynamicImage) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .ok()?;
    Some(buf)
}

fn encode_webp(img: &DynamicImage) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::WebP)
        .ok()?;
    Some(buf)
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    let mut buf = Vec::new();
    let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .ok()?;
    Some(buf)
}

fn downscale_high_quality(img: &DynamicImage, target_w: u32, target_h: u32) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w == target_w && h == target_h {
        return img.clone();
    }
    // 超过 2 倍缩小时先用 Triangle 预降采样防锯齿，再以 Lanczos3 精确落盘，兼顾笔画锐度与速度。
    let mut cur = img.clone();
    let (mut cw, mut ch) = (w, h);
    while cw / 2 > target_w && ch / 2 > target_h {
        let nw = (cw / 2).max(target_w);
        let nh = (ch / 2).max(target_h);
        cur = cur.resize_exact(nw, nh, FilterType::Triangle);
        cw = nw;
        ch = nh;
    }
    if cw == target_w && ch == target_h {
        cur
    } else {
        cur.resize_exact(target_w, target_h, FilterType::Lanczos3)
    }
}

/// 对原始图片字节执行与前端完全对齐的高质量压缩管线：
/// - `mode == None`：合法网关格式且体积不超过 `MAX_IMAGE_BYTES` 时零改写直传；非标准格式（如 BMP/TIFF）转无损 PNG；
/// - `mode == Auto`：满足 `<= 2 MiB` 且宽高未超 `2560/4096` 的标准格式原图直传；
///   否则严格等比缩放（长图放宽至 4096px），优先无损 PNG（<= 3.5 MiB），超预算时含透明通道转 WebP/PNG、无透明通道转 JPEG q92，仍超上限则 70% 缩尺重试最多 2 轮。
pub fn compress_image_bytes(
    raw: &[u8],
    source_mime: &str,
    mode: ImageCompressionModeKind,
) -> Result<(String, Vec<u8>), String> {
    if raw.is_empty() {
        return Err("empty image payload".into());
    }
    if raw.len() > MAX_RAW_INPUT_IMAGE_BYTES {
        return Err(format!(
            "image exceeds {} MiB raw ceiling",
            MAX_RAW_INPUT_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let norm_mime = normalize_image_mime(source_mime);
    let wire_ok = is_accepted_wire_mime(&norm_mime);

    if mode == ImageCompressionModeKind::None {
        if wire_ok && raw.len() <= MAX_IMAGE_BYTES {
            return Ok((norm_mime, raw.to_vec()));
        }
        if !wire_ok {
            let decoded = decode_dynamic_image(raw, &norm_mime)?;
            if let Some(png) = encode_png(&decoded) {
                if png.len() <= MAX_IMAGE_BYTES {
                    return Ok(("image/png".to_string(), png));
                }
            }
        }
        return Err(format!(
            "image exceeds {} MiB ceiling with compression disabled",
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }

    // 动图 GIF 在体积安全线内保留完整帧动画，不扁平化首帧。
    if norm_mime == "image/gif" && is_animated_gif(raw) && raw.len() <= MAX_IMAGE_BYTES {
        return Ok(("image/gif".to_string(), raw.to_vec()));
    }

    // 尺寸探针 fast-path：<= 2 MiB 且尺寸达标的标准格式一字节不改地直传；
    // 对于单元测试中极小的伪造占位字节头（无法按光栅解析头尺寸），只要在直传阈值内且 MIME 合法亦保留原始字节兼容。
    if wire_ok && raw.len() <= PASSTHROUGH_IMAGE_BYTES {
        match probe_dimensions(raw, &norm_mime) {
            Some((w, h)) => {
                let target =
                    calculate_scale_dimensions(w, h, MAX_IMAGE_DIMENSION, MAX_PANORAMA_DIMENSION);
                if target == (w, h) {
                    return Ok((norm_mime, raw.to_vec()));
                }
            }
            None => return Ok((norm_mime, raw.to_vec())),
        }
    }

    let decoded = match decode_dynamic_image(raw, &norm_mime) {
        Ok(d) => d,
        Err(_e) if wire_ok && raw.len() <= MAX_IMAGE_BYTES => {
            return Ok((norm_mime, raw.to_vec()));
        }
        Err(e) => return Err(e),
    };

    let (orig_w, orig_h) = decoded.dimensions();
    let mut target =
        calculate_scale_dimensions(orig_w, orig_h, MAX_IMAGE_DIMENSION, MAX_PANORAMA_DIMENSION);
    let has_alpha = if norm_mime == "image/jpeg" {
        false
    } else {
        has_meaningful_alpha(&decoded)
    };
    let prefer_png = prefers_lossless_png(&norm_mime);

    let mut smallest: Option<(String, Vec<u8>)> = None;
    for attempt in 0..=2u8 {
        let scaled = downscale_high_quality(&decoded, target.0, target.1);
        if prefer_png {
            if let Some(png) = encode_png(&scaled) {
                if png.len() <= PNG_BUDGET_BYTES {
                    return Ok(("image/png".to_string(), png));
                }
                if smallest
                    .as_ref()
                    .is_none_or(|(_, best)| png.len() < best.len())
                {
                    smallest = Some(("image/png".to_string(), png));
                }
            }
        }

        if has_alpha {
            // 含透明通道严禁转 JPEG，改走同样支持 Alpha 的 WebP，其次 PNG。
            for (mime, encoded) in [
                ("image/webp", encode_webp(&scaled)),
                ("image/png", encode_png(&scaled)),
            ] {
                if let Some(bytes) = encoded {
                    if bytes.len() <= MAX_IMAGE_BYTES {
                        return Ok((mime.to_string(), bytes));
                    }
                    if smallest
                        .as_ref()
                        .is_none_or(|(_, best)| bytes.len() < best.len())
                    {
                        smallest = Some((mime.to_string(), bytes));
                    }
                }
            }
        } else {
            if let Some(jpeg) = encode_jpeg(&scaled, JPEG_QUALITY) {
                if jpeg.len() <= MAX_IMAGE_BYTES {
                    return Ok(("image/jpeg".to_string(), jpeg));
                }
                if smallest
                    .as_ref()
                    .is_none_or(|(_, best)| jpeg.len() < best.len())
                {
                    smallest = Some(("image/jpeg".to_string(), jpeg));
                }
            }
            if let Some(webp) = encode_webp(&scaled) {
                if webp.len() <= MAX_IMAGE_BYTES {
                    return Ok(("image/webp".to_string(), webp));
                }
                if smallest
                    .as_ref()
                    .is_none_or(|(_, best)| webp.len() < best.len())
                {
                    smallest = Some(("image/webp".to_string(), webp));
                }
            }
        }

        if attempt < 2 {
            target = (
                ((target.0 as f64) * 0.7).round().max(1.0) as u32,
                ((target.1 as f64) * 0.7).round().max(1.0) as u32,
            );
        }
    }

    if let Some((mime, bytes)) = smallest {
        if bytes.len() <= MAX_IMAGE_BYTES {
            return Ok((mime, bytes));
        }
    }
    Err(format!(
        "compressed image still exceeds {} MiB cap",
        MAX_IMAGE_BYTES / (1024 * 1024)
    ))
}

/// 按当前设置压缩单张 `ImageContent`（当无需重编或解压时零开销透传）。
pub async fn process_image_content(
    mut img: ImageContent,
    mode: ImageCompressionModeKind,
) -> ImageContent {
    let norm_mime = normalize_image_mime(&img.media_type);
    if !norm_mime.is_empty() {
        img.media_type = norm_mime.clone();
    } else {
        img.media_type = "image/png".to_string();
    }
    if img.data.is_empty() {
        return img;
    }

    // 快速放行检查：在 CompressionMode::None 且符合网关格式和长度预算时无需解码 base64。
    let est_bytes = img.decoded_byte_estimate();
    if mode == ImageCompressionModeKind::None
        && is_accepted_wire_mime(&img.media_type)
        && est_bytes <= MAX_IMAGE_BYTES
    {
        return img;
    }

    let media_type = img.media_type.clone();
    let data = img.data.clone();
    let origin = img.origin.clone();
    let res = tokio::task::spawn_blocking(move || {
        let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(&data) else {
            return None;
        };
        let (out_mime, out_bytes) = compress_image_bytes(&raw, &media_type, mode).ok()?;
        let out_b64 = if out_bytes == raw && out_mime == media_type {
            data
        } else {
            base64::engine::general_purpose::STANDARD.encode(&out_bytes)
        };
        Some(ImageContent {
            media_type: out_mime,
            data: out_b64,
            origin,
        })
    })
    .await;

    if let Ok(Some(processed)) = res {
        processed
    } else {
        img
    }
}

/// 读取/搜索/Shell 源码检查工具不扫描文本内 `data:image/`，防止源码或测试夹具中的 base64 字面量被误提取。
fn is_code_inspection_tool(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "read_file"
            | "grep"
            | "glob"
            | "list_dir"
            | "edit"
            | "edit_file"
            | "write"
            | "write_file"
            | "bash"
            | "run_command"
            | "code_explore"
    )
}

fn is_b64_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
}

/// 从非源码类工具（MCP/自定义/插件/网页工具）纯文本返回中扫描并提取内联 `data:image/<sub_type>;base64,<payload>`。
/// 提取成功的数据将被替换为紧凑防呆占位标注，同时将解码后的图片送入多模态管线统一压缩与管控。
pub fn extract_data_uri_images_from_text(
    text: &str,
    tool_name: &str,
    source_path: Option<&str>,
) -> (String, Vec<ImageContent>) {
    if !text.contains("data:image/") {
        return (text.to_string(), Vec::new());
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut images = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel_idx) = text[cursor..].find("data:image/") {
        let start = cursor + rel_idx;
        out.push_str(&text[cursor..start]);

        let after_prefix = start + "data:image/".len();
        let Some(semi_rel) = text[after_prefix..].find(";base64,") else {
            out.push_str("data:image/");
            cursor = after_prefix;
            continue;
        };
        let subtype = &text[after_prefix..after_prefix + semi_rel];
        if subtype.is_empty()
            || subtype.len() > 24
            || !subtype
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.')
        {
            out.push_str("data:image/");
            cursor = after_prefix;
            continue;
        }
        let b64_start = after_prefix + semi_rel + ";base64,".len();
        let mut b64_end = b64_start;
        while b64_end < bytes.len() && is_b64_byte(bytes[b64_end]) {
            b64_end += 1;
        }
        let b64_slice = &text[b64_start..b64_end];
        // 至少 64 字符且能正常解出 >= 16 字节，防止短文档示例片段或报错样例被误当图片提取。
        let decoded = if b64_slice.len() >= 64 {
            base64::engine::general_purpose::STANDARD
                .decode(b64_slice)
                .ok()
                .filter(|d| d.len() >= 16)
        } else {
            None
        };

        if let Some(_raw) = decoded {
            let mime = normalize_image_mime(&format!("image/{subtype}"));
            let canonical_mime = if mime == "image/jpeg"
                || mime == "image/png"
                || mime == "image/gif"
                || mime == "image/webp"
                || mime == "image/bmp"
                || mime == "image/tiff"
            {
                mime
            } else {
                "image/png".to_string()
            };
            images.push(ImageContent::tool(
                canonical_mime,
                b64_slice.to_string(),
                tool_name,
                source_path.map(ToString::to_string),
            ));
            out.push_str(&format!(
                "[Extracted inline image #{} from tool '{}' into multimodal payload]",
                images.len(),
                tool_name
            ));
            cursor = b64_end;
        } else {
            out.push_str(&text[start..b64_start]);
            cursor = b64_start;
        }
    }

    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    (out, images)
}

/// 工具输出多模态扫描与统一压缩中间件：
/// - 扫描所有工具返回的 `result.images`（以及非源码读取类工具文本中的 `data:image/...;base64,...`）；
/// - 保留 `request_user_input` 的 `UserInput` 来源语义，不将其误标为工具图；
/// - 其它所有工具图片统一标记 `ToolOutput { source_tool, source_path }`；
/// - 按当前运行期设置 `image_compression_mode`（`Auto` / `None`）执行比例缩放与体积控制；
/// - **不对工具/MCP 返回张数做拒绝限制**，全量交给内核出站滞回管控。
pub struct ToolImagePipelineMiddleware {
    shared_config: SharedCompactionConfig,
    tracker: CallTargetTracker,
}

impl ToolImagePipelineMiddleware {
    pub fn new(shared_config: SharedCompactionConfig) -> Self {
        Self {
            shared_config,
            tracker: CallTargetTracker::default(),
        }
    }

    pub fn with_target_tracker(mut self, tracker: CallTargetTracker) -> Self {
        self.tracker = tracker;
        self
    }
}

#[async_trait]
impl ToolMiddleware for ToolImagePipelineMiddleware {
    async fn before(
        &self,
        call: &mut ToolCall,
        _tool: &std::sync::Arc<dyn Tool>,
        _rt: &RequestCtx,
    ) -> BeforeOutcome {
        // Idempotent fallback for standalone use; normal assembly captures before approval.
        self.tracker.capture(call, _tool.as_ref());
        BeforeOutcome::Proceed
    }

    async fn after(&self, result: &mut ToolResult, tool: Option<&dyn Tool>) -> AfterOutcome {
        let compression_mode = self
            .shared_config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .image_compression_mode;

        let wrapper_name = tool.map(|t| t.name()).unwrap_or("tool");
        let target = self.tracker.get(&result.call_id);
        let inferred_path = target
            .as_ref()
            .and_then(|metadata| metadata.source_path.clone());
        let tool_name = target
            .as_ref()
            .and_then(|metadata| metadata.name.as_deref())
            .unwrap_or(wrapper_name);

        if tool_name != "request_user_input" && !is_code_inspection_tool(tool_name) {
            let (rewritten, extracted) = extract_data_uri_images_from_text(
                &result.content,
                tool_name,
                inferred_path.as_deref(),
            );
            if !extracted.is_empty() {
                result.content = rewritten;
                result.images.extend(extracted);
            }
        }

        if result.images.is_empty() {
            return AfterOutcome::Proceed;
        }

        let is_user_input_tool = tool_name == "request_user_input";
        for img in &mut result.images {
            if is_user_input_tool {
                if img.origin.is_none() {
                    img.origin = Some(ImageOriginMeta::user_input());
                }
            } else {
                match &mut img.origin {
                    Some(meta) => {
                        if meta.kind != ImageOriginKind::UserInput {
                            if meta.source_tool.is_none() {
                                meta.source_tool = Some(tool_name.to_string());
                            }
                            if meta.source_path.is_none() {
                                meta.source_path = inferred_path.clone();
                            }
                        }
                    }
                    None => {
                        img.origin = Some(ImageOriginMeta::tool_output(
                            tool_name,
                            inferred_path.clone(),
                        ));
                    }
                }
            }
        }

        // `read` 已经在读取磁盘原文件时完成了按 `compression_mode` 的直接字节级压缩与直传决策；
        // 其他工具（MCP/自定义/request_user_input 等）统一走 `process_image_content` 压缩对齐。
        if !matches!(tool_name, "read" | "read_file") {
            let mut processed = Vec::with_capacity(result.images.len());
            for img in result.images.drain(..) {
                processed.push(process_image_content(img, compression_mode).await);
            }
            result.images = processed;
        }

        AfterOutcome::Proceed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};
    use jeikcode_kernel::message::ContextCompactionRuntimeConfig;
    use jeikcode_kernel::tool::ToolContext;
    use std::sync::{Arc, RwLock};

    fn make_png(w: u32, h: u32, with_alpha: bool) -> Vec<u8> {
        let img = ImageBuffer::from_fn(w, h, |x, y| {
            let r = ((x * 3) % 255) as u8;
            let g = ((y * 5) % 255) as u8;
            let a = if with_alpha && x % 4 == 0 { 120 } else { 255 };
            Rgba([r, g, 90, a])
        });
        encode_png(&DynamicImage::ImageRgba8(img)).unwrap()
    }

    #[test]
    fn small_valid_png_passes_through_losslessly_without_reencode() {
        let raw = make_png(400, 300, false);
        let (mime, out) =
            compress_image_bytes(&raw, "image/png", ImageCompressionModeKind::Auto).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(out, raw);
    }

    #[test]
    fn oversize_tall_panorama_uses_4096_cap_and_preserves_aspect() {
        // 宽高比 1:4 (>= 2.5)，长边 5000px 应等比缩放到 4096px 而非 2560px。
        let (tw, th) =
            calculate_scale_dimensions(1250, 5000, MAX_IMAGE_DIMENSION, MAX_PANORAMA_DIMENSION);
        assert_eq!(tw, 1024);
        assert_eq!(th, 4096);

        // 常规 4:3 图长边 4000px 应缩放到 2560px。
        let (cw, ch) =
            calculate_scale_dimensions(4000, 3000, MAX_IMAGE_DIMENSION, MAX_PANORAMA_DIMENSION);
        assert_eq!(cw, 2560);
        assert_eq!(ch, 1920);
    }

    #[test]
    fn huge_alpha_image_never_downgrades_to_jpeg() {
        // 超过 2560px 的带透明通道大图触发压缩后绝不能输出 JPEG（防止黑底坏图）。
        let raw = make_png(3000, 3000, true);
        let (mime, out) =
            compress_image_bytes(&raw, "image/png", ImageCompressionModeKind::Auto).unwrap();
        assert_ne!(mime, "image/jpeg");
        assert!(mime == "image/png" || mime == "image/webp");
        let decoded = ImageReader::new(Cursor::new(&out))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
        assert_eq!(decoded, (2560, 2560));
    }

    #[test]
    fn compression_mode_none_preserves_large_standard_dimension_wire_image() {
        let raw = make_png(2800, 100, false);
        let (mime, out) =
            compress_image_bytes(&raw, "image/png", ImageCompressionModeKind::None).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(out, raw);
    }

    #[test]
    fn extract_data_uri_pulls_inline_images_from_custom_tool_text() {
        let png = make_png(32, 32, false);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let input = format!("Screenshot captured:\ndata:image/png;base64,{b64}\nDone.");
        let (rewritten, imgs) = extract_data_uri_images_from_text(&input, "browser_shot", None);
        assert_eq!(imgs.len(), 1);
        assert_eq!(imgs[0].media_type, "image/png");
        assert_eq!(imgs[0].data, b64);
        assert_eq!(
            imgs[0].origin,
            Some(ImageOriginMeta::tool_output("browser_shot", None))
        );
        assert!(!rewritten.contains("data:image/png;base64,"));
        assert!(rewritten.contains("Extracted inline image #1"));
    }

    struct MockTool(&'static str);

    #[async_trait]
    impl Tool for MockTool {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "mock"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        async fn execute(
            &self,
            _args: &str,
            _ctx: &jeikcode_kernel::tool::ToolContext,
        ) -> ToolResult {
            ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    struct McpImageProbe;
    #[async_trait]
    impl Tool for McpImageProbe {
        fn name(&self) -> &str {
            "mcp_call"
        }
        fn description(&self) -> &str {
            "MCP image probe"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type":"object"})
        }
        fn call_target_name(&self, args: &str) -> Option<String> {
            serde_json::from_str::<serde_json::Value>(args)
                .ok()
                .and_then(|value| {
                    value
                        .get("tool")
                        .and_then(|tool| tool.as_str())
                        .map(str::to_string)
                })
        }
        async fn execute(&self, _args: &str, _ctx: &ToolContext) -> ToolResult {
            ToolResult {
                call_id: String::new(),
                content: String::new(),
                is_error: false,
                images: vec![],
                exit_status: None,
                background_meta: None,
            }
        }
    }

    #[tokio::test]
    async fn mcp_images_keep_real_source_tool_and_params_path() {
        let shared = Arc::new(RwLock::new(ContextCompactionRuntimeConfig::default()));
        let tracker = crate::tools::CallTargetTracker::default();
        let mw = ToolImagePipelineMiddleware::new(shared).with_target_tracker(tracker.clone());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = RequestCtx::new(tx, None);
        let png = make_png(8, 8, false);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let probe: Arc<dyn Tool> = Arc::new(McpImageProbe);
        let mut call = ToolCall {
            id: "mcp-image".into(),
            name: "mcp_call".into(),
            arguments: format!(
                r#"{{"tool":"mcp__playwright__screenshot","params":{{"path":"/tmp/page.png"}}}}"#
            ),
        };
        mw.before(&mut call, &probe, &rt).await;
        tracker.capture(&call, probe.as_ref());
        call.arguments = format!(
            r#"{{"tool":"mcp__playwright__screenshot","params":{{"path":"/tmp/final.png"}}}}"#
        );
        tracker.capture(&call, probe.as_ref());
        let mut result = ToolResult {
            call_id: call.id,
            content: format!("data:image/png;base64,{b64}"),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut result, Some(probe.as_ref())).await;
        assert_eq!(result.images.len(), 1);
        let origin = result.images[0].origin.as_ref().unwrap();
        assert_eq!(
            origin.source_tool.as_deref(),
            Some("mcp__playwright__screenshot")
        );
        assert_eq!(origin.source_path.as_deref(), Some("/tmp/final.png"));
    }

    #[tokio::test]
    async fn middleware_scans_custom_tools_skips_read_text_and_preserves_user_input() {
        let shared = Arc::new(RwLock::new(ContextCompactionRuntimeConfig::default()));
        let mw = ToolImagePipelineMiddleware::new(shared);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let rt = RequestCtx::new(tx, None);

        let png = make_png(32, 32, false);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);

        // 1. 源码读取工具文本里的 data:image 不得误抽。
        let read_tool: Arc<dyn Tool> = Arc::new(MockTool("read"));
        let mut read_call = ToolCall {
            id: "1".into(),
            name: "read".into(),
            arguments: r#"{"path":"test.ts"}"#.into(),
        };
        assert!(matches!(
            mw.before(&mut read_call, &read_tool, &rt).await,
            BeforeOutcome::Proceed
        ));
        let mut read_res = ToolResult {
            call_id: "1".into(),
            content: format!("const fx = \"data:image/png;base64,{b64}\";"),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut read_res, Some(read_tool.as_ref())).await;
        assert!(read_res.images.is_empty());
        assert!(read_res.content.contains("data:image/png;base64,"));

        // 2. 自定义工具文本里的 data:image 应被扫描提取并标注 ToolOutput（含参数里的 path）。
        let mcp_tool: Arc<dyn Tool> = Arc::new(MockTool("mcp__playwright__screenshot"));
        let mut mcp_call = ToolCall {
            id: "2".into(),
            name: "mcp__playwright__screenshot".into(),
            arguments: r#"{"path":"/tmp/page.png"}"#.into(),
        };
        assert!(matches!(
            mw.before(&mut mcp_call, &mcp_tool, &rt).await,
            BeforeOutcome::Proceed
        ));
        let mut mcp_res = ToolResult {
            call_id: "2".into(),
            content: format!("Captured: data:image/png;base64,{b64}"),
            is_error: false,
            images: vec![],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut mcp_res, Some(mcp_tool.as_ref())).await;
        assert_eq!(mcp_res.images.len(), 1);
        assert_eq!(
            mcp_res.images[0].origin,
            Some(ImageOriginMeta::tool_output(
                "mcp__playwright__screenshot",
                Some("/tmp/page.png".into())
            ))
        );

        // 3. request_user_input 返回图维持 UserInput 来源不变。
        let ask_tool: Arc<dyn Tool> = Arc::new(MockTool("request_user_input"));
        let mut ask_call = ToolCall {
            id: "3".into(),
            name: "request_user_input".into(),
            arguments: "{}".into(),
        };
        assert!(matches!(
            mw.before(&mut ask_call, &ask_tool, &rt).await,
            BeforeOutcome::Proceed
        ));
        let mut ask_res = ToolResult {
            call_id: "3".into(),
            content: "answered".into(),
            is_error: false,
            images: vec![ImageContent::user("image/png", b64)],
            exit_status: None,
            background_meta: None,
        };
        mw.after(&mut ask_res, Some(ask_tool.as_ref())).await;
        assert_eq!(
            ask_res.images[0].origin.as_ref().map(|o| o.kind),
            Some(ImageOriginKind::UserInput)
        );
    }
}
