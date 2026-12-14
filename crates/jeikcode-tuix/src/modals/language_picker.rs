// crates/jeikcode-tuix/src/modals/language_picker.rs
//
// `/language` modal — language picker.
//
// Lists available locales with the current one pre-selected.
// Up/Down navigates, Enter selects (persists config + reloads the
// runtime prompt transactionally, then switches the UI locale), Esc
// cancels. Renders as a MenuPayload above the input box.

use anyhow::Result;
use crossterm::event::{KeyCode, KeyModifiers};

use super::{Modal, ModalAction};
use crate::event_loop::{build_status, Buffer, LoopCtx};
use crate::i18n::{self, Locale};
use crate::render::{MenuPayload, Renderer, UiLine};
use crate::state::UiState;

pub struct LanguagePicker {
    options: Vec<(Locale, String, String)>,
    selected: usize,
}

impl LanguagePicker {
    pub fn open() -> Self {
        let current = i18n::current_locale();
        // Labels lead with the ASCII English name (see
        // `Locale::display_label`): a terminal font without the native
        // script paints only tofu for the parenthetical half, so the row
        // must stay identifiable from its prefix. The trailing locale code
        // is ASCII in every case and doubles as the `/language <code>` key.
        let options: Vec<(Locale, String, String)> = Locale::ALL
            .iter()
            .map(|&locale| (locale, locale.display_label(), locale.to_string()))
            .collect();
        let selected = options
            .iter()
            .position(|(loc, _, _)| *loc == current)
            .unwrap_or(0);
        Self { options, selected }
    }
}

impl Modal for LanguagePicker {
    fn handle_key(
        &mut self,
        code: KeyCode,
        _mods: KeyModifiers,
        buf: &mut Buffer,
        state: &mut UiState,
        ctx: &mut LoopCtx,
        renderer: &mut dyn Renderer,
    ) -> Result<ModalAction> {
        match code {
            KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Down => {
                let max = self.options.len().saturating_sub(1);
                if self.selected < max {
                    self.selected += 1;
                }
                self.draw(buf, state, ctx, renderer);
                Ok(ModalAction::Continue)
            }
            KeyCode::Enter => {
                let (locale, _, _) = &self.options[self.selected];
                let locale = *locale;
                crate::event_loop::save_language_and_reload(ctx, locale, renderer);
                Ok(ModalAction::Close)
            }
            KeyCode::Esc => Ok(ModalAction::Close),
            _ => Ok(ModalAction::Continue),
        }
    }

    fn draw(&self, buf: &Buffer, state: &UiState, ctx: &LoopCtx, renderer: &mut dyn Renderer) {
        let items: Vec<(String, String)> = self
            .options
            .iter()
            .map(|(_, label, hint)| (label.clone(), hint.clone()))
            .collect();
        let payload = MenuPayload {
            items,
            selected: self.selected,
            kind: crate::render::MenuKind::SlashCommand,
        };
        renderer.render(UiLine::InputPrompt {
            buf: buf.text.clone(),
            cursor_byte: buf.cursor,
            menu: Some(payload),
            status: build_status(state, ctx),
            attachments: Vec::new(),
        });
        renderer.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_selects_current_locale() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::ZhCn);
        let picker = LanguagePicker::open();
        assert_eq!(picker.selected, 2); // Simplified Chinese is the third option
    }

    // Vietnamese should be selected from the global locale.
    #[test]
    fn open_selects_vietnamese_with_native_label() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::Vi);
        let picker = LanguagePicker::open();
        assert_eq!(picker.selected, 1);
        assert_eq!(picker.options.len(), 11);
        assert_eq!(picker.options[1].1, "Tiếng Việt");
        assert_eq!(picker.options[1].2, "vi-VN");
        let msg = crate::i18n::t(crate::i18n::Msg::LanguageSwitched {
            label: "Tiếng Việt",
            locale: "vi-VN",
        });
        assert!(msg.contains("Đã chuyển") && msg.contains("Tiếng Việt (vi-VN)"));
        assert!(msg.ends_with('\n'));
    }

    #[test]
    fn open_defaults_to_en() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::En);
        let picker = LanguagePicker::open();
        assert_eq!(picker.selected, 0); // En is first option
    }

    #[test]
    fn every_option_label_uses_native_name_without_parentheses() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::En);
        let picker = LanguagePicker::open();
        for (locale, label, code) in &picker.options {
            assert_eq!(label, locale.native_name());
            assert!(
                !label.contains('(') && !label.contains(')'),
                "{label:?} must not contain parentheses"
            );
            assert_eq!(code, &locale.to_string(), "hint is the /language key");
        }
    }

    /// Switching to zh_CN renders a Chinese confirmation line that
    /// includes the success checkmark + the picked label + the locale
    /// code. Regression guard for "no feedback after picking
    /// a language" — the Enter handler is supposed to push a
    /// CommandOutput line with these three markers visible, in the
    /// freshly-picked locale.
    #[test]
    fn switch_confirmation_zh_cn_has_checkmark_label_and_locale() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::ZhCn);
        let msg = crate::i18n::t(crate::i18n::Msg::LanguageSwitched {
            label: "简体中文",
            locale: "zh_CN",
        });
        assert!(msg.contains("✓"), "missing checkmark: {}", msg);
        assert!(msg.contains("简体中文"), "missing label: {}", msg);
        assert!(msg.contains("zh_CN"), "missing locale code: {}", msg);
        assert!(msg.contains("已切换"), "missing '已切换' verb: {}", msg);
        assert!(msg.ends_with('\n'), "missing trailing newline: {:?}", msg);
    }

    #[test]
    fn switch_confirmation_en_has_checkmark_label_and_locale() {
        let _g = crate::i18n::test_lock();
        crate::i18n::set_locale(Locale::En);
        let msg = crate::i18n::t(crate::i18n::Msg::LanguageSwitched {
            label: "English",
            locale: "en",
        });
        assert!(msg.contains("✓"), "missing checkmark: {}", msg);
        assert!(msg.contains("English"), "missing label: {}", msg);
        assert!(msg.contains("(en)"), "missing locale code: {}", msg);
        assert!(
            msg.to_lowercase().contains("switched"),
            "missing 'switched' verb: {}",
            msg
        );
        assert!(msg.ends_with('\n'), "missing trailing newline: {:?}", msg);
    }
}
