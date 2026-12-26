//! 轻量通用的可搜索选择列表状态，供 TUI 面板里的长列表选择（提供商、账号、端点）复用。
//!
//! 交互对齐 OpenCode `DialogSelect`：打开即可直接输入过滤、方向键 `↑`/`↓` 选择、
//! `PageUp`/`PageDown`/`Home`/`End` 快速跳转、`Enter` 确认、`Esc` 返回。

/// 单条可搜索候选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SelectOption {
    /// 选中后返回给调用方的稳定标识（如 provider id、account id、endpoint id）。
    pub key: String,
    /// 主标题（权重 ×2）。
    pub title: String,
    /// 右侧附加信息（如协议、端点数、账号名；权重 ×1）。
    pub desc: String,
    /// 不展示在主标题上的附加检索词（如内部 id、环境变量名、URL；权重 ×1）。
    pub search_text: String,
}

/// 独立可搜索选择子视图状态。
#[derive(Clone, Debug)]
pub(super) struct SearchableSelect {
    pub title: String,
    pub items: Vec<SelectOption>,
    /// 打开前已选中的项；查询为空时默认高亮该项。
    pub current_key: Option<String>,
    pub query: String,
    /// 指向 `filtered` 切片内的下标。
    pub selected: usize,
    filtered: Vec<usize>,
}

impl SearchableSelect {
    pub fn new(
        title: impl Into<String>,
        items: Vec<SelectOption>,
        current_key: Option<String>,
        initial_query: String,
    ) -> Self {
        let mut picker = Self {
            title: title.into(),
            items,
            current_key,
            query: initial_query,
            selected: 0,
            filtered: Vec::new(),
        };
        picker.recompute_filter(true);
        picker
    }

    pub fn filtered_indices(&self) -> &[usize] {
        &self.filtered
    }

    pub fn selected_option(&self) -> Option<&SelectOption> {
        let idx = *self.filtered.get(self.selected)?;
        self.items.get(idx)
    }

    pub fn push_char(&mut self, c: char) {
        self.query.push(c);
        self.recompute_filter(true);
    }

    pub fn push_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        self.query.push_str(s);
        self.recompute_filter(true);
    }

    pub fn pop_char(&mut self) {
        if self.query.pop().is_some() {
            self.recompute_filter(true);
        }
    }

    pub fn move_delta(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize);
        self.selected = next as usize;
    }

    pub fn move_page(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, len.saturating_sub(1) as isize);
        self.selected = next as usize;
    }

    pub fn move_home(&mut self) {
        self.selected = 0;
    }

    pub fn move_end(&mut self) {
        self.selected = self.filtered.len().saturating_sub(1);
    }

    fn recompute_filter(&mut self, reset_selection: bool) {
        let needle = self.query.trim().to_lowercase();
        if needle.is_empty() {
            self.filtered = (0..self.items.len()).collect();
            if reset_selection {
                self.selected = self
                    .current_key
                    .as_deref()
                    .and_then(|key| self.items.iter().position(|item| item.key == key))
                    .unwrap_or(0);
            } else if self.selected >= self.filtered.len() {
                self.selected = 0;
            }
            return;
        }

        let needle_chars: Vec<char> = needle.chars().collect();
        let mut scored: Vec<(i64, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let title_score = match_score(&needle, &needle_chars, &item.title);
                let search_score = match_score(&needle, &needle_chars, &item.search_text);
                let desc_score = match_score(&needle, &needle_chars, &item.desc);
                if title_score.is_none() && search_score.is_none() && desc_score.is_none() {
                    return None;
                }
                let total = title_score.unwrap_or(0) * 2
                    + search_score.unwrap_or(0)
                    + desc_score.unwrap_or(0);
                Some((total, idx))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| self.items[a.1].title.cmp(&self.items[b.1].title))
                .then_with(|| a.1.cmp(&b.1))
        });
        self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        self.selected = 0;
    }
}

/// 轻量加权匹配：精确匹配 > 前缀匹配 > 词首子串 > 普通子串 > 顺序子序列模糊匹配。
fn match_score(needle: &str, needle_chars: &[char], raw_haystack: &str) -> Option<i64> {
    if raw_haystack.is_empty() {
        return None;
    }
    let haystack = raw_haystack.to_lowercase();
    if haystack == needle {
        return Some(10_000);
    }
    let hay_chars: Vec<char> = haystack.chars().collect();
    let len_diff = hay_chars.len().saturating_sub(needle_chars.len()) as i64;
    if haystack.starts_with(needle) {
        return Some(5_000 - len_diff.min(500));
    }
    if let Some(byte_pos) = haystack.find(needle) {
        let char_pos = haystack[..byte_pos].chars().count();
        let at_boundary = char_pos > 0 && is_word_boundary(hay_chars[char_pos - 1]);
        let base = if at_boundary { 3_000 } else { 2_000 };
        return Some(base - (char_pos as i64).min(400) - len_diff.min(400));
    }
    // 顺序子序列模糊匹配（保留 typo / 缩写检索手感，例如 dpsk -> DeepSeek）。
    let mut ni = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut score: i64 = 100;
    for (hi, &hc) in hay_chars.iter().enumerate() {
        if hc == needle_chars[ni] {
            if let Some(prev) = prev_match {
                let gap = hi - prev - 1;
                if gap == 0 {
                    score += 35;
                } else {
                    score -= (gap as i64).min(15);
                }
            }
            if hi == 0 || is_word_boundary(hay_chars[hi - 1]) {
                score += 25;
            }
            prev_match = Some(hi);
            ni += 1;
            if ni == needle_chars.len() {
                return Some(score.max(1) - len_diff.min(80) / 4);
            }
        }
    }
    None
}

fn is_word_boundary(c: char) -> bool {
    matches!(c, ' ' | '-' | '_' | '/' | '.' | ':')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<SelectOption> {
        vec![
            SelectOption {
                key: "302ai".into(),
                title: "302.AI".into(),
                desc: "chat-completions".into(),
                search_text: "302ai 302AI_API_KEY https://api.302.ai/v1".into(),
            },
            SelectOption {
                key: "openai".into(),
                title: "OpenAI".into(),
                desc: "responses · 2".into(),
                search_text: "openai OPENAI_API_KEY https://api.openai.com/v1".into(),
            },
            SelectOption {
                key: "custom".into(),
                title: "Custom provider".into(),
                desc: "chat-completions".into(),
                search_text: "custom".into(),
            },
            SelectOption {
                key: "deepseek".into(),
                title: "DeepSeek".into(),
                desc: "chat-completions".into(),
                search_text: "deepseek DEEPSEEK_API_KEY https://api.deepseek.com/v1".into(),
            },
            SelectOption {
                key: "google-ai-plan".into(),
                title: "Gemini API key".into(),
                desc: "gemini".into(),
                search_text: "google-ai-plan gemini GEMINI_API_KEY".into(),
            },
        ]
    }

    #[test]
    fn empty_query_highlights_current_key_and_restore_on_clear() {
        let mut picker = SearchableSelect::new(
            "Select provider",
            sample_items(),
            Some("custom".into()),
            String::new(),
        );
        assert_eq!(picker.selected_option().unwrap().key, "custom");

        picker.push_str("deep");
        assert_eq!(picker.selected_option().unwrap().key, "deepseek");

        for _ in 0..4 {
            picker.pop_char();
        }
        assert_eq!(picker.selected_option().unwrap().key, "custom");
    }

    #[test]
    fn title_weight_and_search_text_aliases_rank_accurately() {
        let mut picker =
            SearchableSelect::new("Select provider", sample_items(), None, "openai".into());
        assert_eq!(picker.selected_option().unwrap().key, "openai");

        picker.query.clear();
        picker.push_str("GEMINI_API_KEY");
        assert_eq!(picker.selected_option().unwrap().key, "google-ai-plan");

        picker.query.clear();
        picker.push_str("dpsk");
        assert_eq!(picker.selected_option().unwrap().key, "deepseek");
    }

    #[test]
    fn navigation_wraps_and_handles_empty_results() {
        let mut picker = SearchableSelect::new(
            "Select provider",
            sample_items(),
            Some("302ai".into()),
            String::new(),
        );
        picker.move_delta(-1);
        assert_eq!(picker.selected_option().unwrap().key, "google-ai-plan");
        picker.move_delta(1);
        assert_eq!(picker.selected_option().unwrap().key, "302ai");
        picker.move_page(3);
        assert_eq!(picker.selected_option().unwrap().key, "deepseek");
        picker.move_end();
        assert_eq!(picker.selected_option().unwrap().key, "google-ai-plan");
        picker.move_home();
        assert_eq!(picker.selected_option().unwrap().key, "302ai");

        picker.push_str("zzz-no-match");
        assert!(picker.filtered_indices().is_empty());
        assert!(picker.selected_option().is_none());
        picker.move_delta(1);
        picker.move_page(10);
        assert_eq!(picker.selected, 0);
    }
}
