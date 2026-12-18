// crates/jeikcode-tuix/src/render/theme.rs
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::style::Color;

use crate::highlight::theme as md_theme;
use crate::terminal::TerminalCaps;

/// Global truecolor switch. Resolved once at TUI startup from the terminal
/// environment (`COLORTERM`, known modern emulator markers). Unit tests keep
/// the default (`false`) so they assert the portable 256-colour fallback.
static TRUECOLOR: AtomicBool = AtomicBool::new(false);

pub fn set_truecolor(enabled: bool) {
    TRUECOLOR.store(enabled, Ordering::Relaxed);
}

pub fn truecolor_enabled() -> bool {
    TRUECOLOR.load(Ordering::Relaxed)
}

/// Whether the current environment advertises 24-bit colour support.
/// Conservative: unknown/legacy hosts fall back to the 256-colour palette.
pub fn env_supports_truecolor() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    let colorterm = std::env::var("COLORTERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if colorterm.contains("truecolor") || colorterm.contains("24bit") {
        return true;
    }
    if std::env::var_os("WT_SESSION").is_some() {
        return true;
    }
    if std::env::var("TERM_PROGRAM")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    let term = std::env::var("TERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    ["kitty", "wezterm", "alacritty", "foot", "ghostty"]
        .iter()
        .any(|marker| term.contains(marker))
}

/// One WebUI-derived palette tone: the exact dark/light RGB token plus the
/// closest xterm-256 fallback for hosts without truecolor.
#[derive(Debug, Clone, Copy)]
struct Tone {
    rgb: Color,
    fallback: Color,
}

const fn tone(r: u8, g: u8, b: u8, fallback: u8) -> Tone {
    Tone {
        rgb: Color::Rgb { r, g, b },
        fallback: Color::AnsiValue(fallback),
    }
}

fn resolve(t: Tone) -> Color {
    if truecolor_enabled() {
        t.rgb
    } else {
        t.fallback
    }
}

/// WebUI dark tokens (see webui/src/styles/theme.css and app.css):
/// canvas #131314, surfaces #1e1f20 / #282a2c, brand #3b82f6 / #60a5fa,
/// success #34d399, error #f87171, warning #fbbf24, reasoning amber #fbbf24.
mod tones {
    use super::{tone, Tone};

    pub const BRAND: Tone = tone(96, 165, 250, 75);
    pub const ACCENT: Tone = tone(59, 130, 246, 69);
    pub const LINK: Tone = tone(96, 165, 250, 75);
    pub const TOOL_NAME: Tone = tone(109, 168, 255, 75);
    pub const TOOL_BATCH: Tone = tone(96, 165, 250, 75);
    pub const TOOL_CHILD: Tone = tone(148, 163, 184, 246);
    pub const TOOL_SUCCESS: Tone = tone(52, 211, 153, 79);
    pub const TOOL_ERROR: Tone = tone(248, 113, 113, 210);
    pub const SUCCESS: Tone = tone(52, 211, 153, 79);
    pub const ERROR: Tone = tone(248, 113, 113, 210);
    pub const WARNING: Tone = tone(251, 191, 36, 214);
    pub const DIFF_ADD: Tone = tone(52, 211, 153, 79);
    pub const DIFF_REMOVE: Tone = tone(248, 113, 113, 210);
    pub const MUTED: Tone = tone(148, 163, 184, 109);
    /// High-contrast cool slate-blue for explanatory/description text
    /// (welcome tips, status meta, hint lines). Deliberately not SGR-2 faint:
    /// dimming the terminal default fg renders near-black on dark consoles.
    pub const HINT: Tone = tone(154, 169, 200, 110);
    pub const THINKING_HEADER: Tone = tone(251, 191, 36, 214);
    pub const THINKING_BODY: Tone = tone(148, 163, 184, 246);
    pub const BORDER: Tone = tone(75, 85, 99, 240);
    pub const SURFACE: Tone = tone(30, 31, 32, 234);
    pub const SURFACE_ALT: Tone = tone(40, 42, 44, 235);
    pub const SURFACE_BORDER: Tone = tone(42, 44, 47, 236);
    pub const INPUT_BORDER: Tone = tone(59, 130, 246, 69);
    pub const FOLD_BG: Tone = tone(28, 29, 31, 234);
    pub const FOLD_FG: Tone = tone(203, 213, 225, 252);
    pub const FOLD_FG_STRONG: Tone = tone(226, 232, 240, 254);
    pub const FOLD_MUTED: Tone = tone(148, 163, 184, 109);
    pub const FOLD_RAIL: Tone = tone(75, 85, 99, 240);
    pub const PROCESS_META: Tone = tone(148, 163, 184, 246);
    pub const MODE: Tone = tone(129, 140, 248, 105);
    pub const PLAN: Tone = tone(251, 191, 36, 214);
    pub const SHELL: Tone = tone(167, 139, 250, 141);
    pub const PANEL_FG: Tone = tone(227, 227, 227, 254);
    pub const PANEL_BG: Tone = tone(30, 31, 32, 234);
    pub const TASK_PROMOTED: Tone = tone(96, 165, 250, 75);
    pub const TASK_DETACHED: Tone = tone(45, 212, 191, 44);
    pub const TASK_PULSE: Tone = tone(56, 189, 248, 117);
    pub const EVENT_COMPLETED: Tone = tone(52, 211, 153, 79);
    pub const EVENT_FAILED: Tone = tone(248, 113, 113, 210);
    pub const EVENT_WARNING: Tone = tone(251, 191, 36, 214);
    pub const EVENT_STOPPED: Tone = tone(148, 163, 184, 246);
    pub const EVENT_PULSE: Tone = tone(56, 189, 248, 117);
    pub const TOKEN_INPUT: Tone = tone(176, 180, 184, 249);
    pub const TOKEN_OUTPUT: Tone = tone(52, 211, 153, 79);
    pub const TOKEN_CACHED: Tone = tone(234, 179, 8, 178);
    pub const TOKEN_REASONING: Tone = tone(251, 191, 36, 214);
    pub const TOKEN_TOTAL: Tone = tone(227, 227, 227, 254);
}

/// WebUI light tokens (theme.css `:root[data-theme='light']`).
mod light_tones {
    use super::{tone, Tone};

    pub const BRAND: Tone = tone(37, 99, 235, 26);
    pub const ACCENT: Tone = tone(37, 99, 235, 26);
    pub const LINK: Tone = tone(29, 78, 216, 25);
    pub const TOOL_NAME: Tone = tone(29, 78, 216, 25);
    pub const TOOL_BATCH: Tone = tone(29, 78, 216, 25);
    pub const TOOL_CHILD: Tone = tone(100, 116, 139, 242);
    pub const TOOL_SUCCESS: Tone = tone(21, 128, 61, 28);
    pub const TOOL_ERROR: Tone = tone(220, 38, 38, 160);
    pub const SUCCESS: Tone = tone(21, 128, 61, 28);
    pub const ERROR: Tone = tone(220, 38, 38, 160);
    pub const WARNING: Tone = tone(180, 83, 9, 130);
    pub const DIFF_ADD: Tone = tone(21, 128, 61, 28);
    pub const DIFF_REMOVE: Tone = tone(220, 38, 38, 160);
    pub const MUTED: Tone = tone(100, 116, 139, 242);
    pub const HINT: Tone = tone(82, 96, 122, 60);
    pub const THINKING_HEADER: Tone = tone(180, 83, 9, 130);
    pub const THINKING_BODY: Tone = tone(100, 116, 139, 242);
    pub const BORDER: Tone = tone(200, 205, 212, 250);
    pub const SURFACE: Tone = tone(246, 248, 250, 255);
    pub const SURFACE_ALT: Tone = tone(225, 228, 232, 253);
    pub const SURFACE_BORDER: Tone = tone(200, 205, 212, 250);
    pub const INPUT_BORDER: Tone = tone(37, 99, 235, 26);
    pub const FOLD_BG: Tone = tone(236, 239, 243, 253);
    pub const FOLD_FG: Tone = tone(71, 85, 105, 240);
    pub const FOLD_FG_STRONG: Tone = tone(30, 41, 59, 235);
    pub const FOLD_MUTED: Tone = tone(100, 116, 139, 242);
    pub const FOLD_RAIL: Tone = tone(200, 205, 212, 250);
    pub const PROCESS_META: Tone = tone(100, 116, 139, 242);
    pub const MODE: Tone = tone(37, 99, 235, 26);
    pub const PLAN: Tone = tone(180, 83, 9, 130);
    pub const SHELL: Tone = tone(109, 40, 217, 92);
    pub const PANEL_FG: Tone = tone(15, 23, 42, 16);
    pub const PANEL_BG: Tone = tone(246, 248, 250, 255);
    pub const TASK_PROMOTED: Tone = tone(29, 78, 216, 25);
    pub const TASK_DETACHED: Tone = tone(13, 148, 136, 30);
    pub const TASK_PULSE: Tone = tone(3, 105, 161, 24);
    pub const EVENT_COMPLETED: Tone = tone(21, 128, 61, 28);
    pub const EVENT_FAILED: Tone = tone(220, 38, 38, 160);
    pub const EVENT_WARNING: Tone = tone(180, 83, 9, 130);
    pub const EVENT_STOPPED: Tone = tone(100, 116, 139, 242);
    pub const EVENT_PULSE: Tone = tone(3, 105, 161, 24);
    pub const TOKEN_INPUT: Tone = tone(71, 85, 105, 240);
    pub const TOKEN_OUTPUT: Tone = tone(21, 128, 61, 28);
    pub const TOKEN_CACHED: Tone = tone(180, 83, 9, 130);
    pub const TOKEN_REASONING: Tone = tone(180, 83, 9, 130);
    pub const TOKEN_TOTAL: Tone = tone(15, 23, 42, 16);
}

fn selected_tone(role: Role) -> Option<(Tone, Tone)> {
    use Role::*;
    let pair = match role {
        Secondary => return None,
        Brand => (tones::BRAND, light_tones::BRAND),
        Mode => (tones::MODE, light_tones::MODE),
        Plan => (tones::PLAN, light_tones::PLAN),
        Shell => (tones::SHELL, light_tones::SHELL),
        Muted | AccentDim => (tones::MUTED, light_tones::MUTED),
        Hint => (tones::HINT, light_tones::HINT),
        Accent => (tones::ACCENT, light_tones::ACCENT),
        ThinkingHeader => (tones::THINKING_HEADER, light_tones::THINKING_HEADER),
        ThinkingBody => (tones::THINKING_BODY, light_tones::THINKING_BODY),
        Border => (tones::BORDER, light_tones::BORDER),
        Warning => (tones::WARNING, light_tones::WARNING),
        Error => (tones::ERROR, light_tones::ERROR),
        Success => (tones::SUCCESS, light_tones::SUCCESS),
        DiffAdd => (tones::DIFF_ADD, light_tones::DIFF_ADD),
        DiffRemove => (tones::DIFF_REMOVE, light_tones::DIFF_REMOVE),
        ToolName => (tones::TOOL_NAME, light_tones::TOOL_NAME),
        ToolSuccess => (tones::TOOL_SUCCESS, light_tones::TOOL_SUCCESS),
        ToolError => (tones::TOOL_ERROR, light_tones::TOOL_ERROR),
        PanelFg => (tones::PANEL_FG, light_tones::PANEL_FG),
        PanelBg => (tones::PANEL_BG, light_tones::PANEL_BG),
        InputBorder => (tones::INPUT_BORDER, light_tones::INPUT_BORDER),
        Surface => (tones::SURFACE, light_tones::SURFACE),
        SurfaceAlt => (tones::SURFACE_ALT, light_tones::SURFACE_ALT),
        BorderSubtle => (tones::SURFACE_BORDER, light_tones::SURFACE_BORDER),
        FoldBg => (tones::FOLD_BG, light_tones::FOLD_BG),
        FoldFg => (tones::FOLD_FG, light_tones::FOLD_FG),
        FoldFgStrong => (tones::FOLD_FG_STRONG, light_tones::FOLD_FG_STRONG),
        FoldMuted => (tones::FOLD_MUTED, light_tones::FOLD_MUTED),
        FoldRail => (tones::FOLD_RAIL, light_tones::FOLD_RAIL),
        ToolBatch => (tones::TOOL_BATCH, light_tones::TOOL_BATCH),
        ToolChild => (tones::TOOL_CHILD, light_tones::TOOL_CHILD),
        ProcessMeta => (tones::PROCESS_META, light_tones::PROCESS_META),
        TaskPromoted => (tones::TASK_PROMOTED, light_tones::TASK_PROMOTED),
        TaskDetached => (tones::TASK_DETACHED, light_tones::TASK_DETACHED),
        TaskPulse => (tones::TASK_PULSE, light_tones::TASK_PULSE),
        EventCompleted => (tones::EVENT_COMPLETED, light_tones::EVENT_COMPLETED),
        EventFailed => (tones::EVENT_FAILED, light_tones::EVENT_FAILED),
        EventWarning => (tones::EVENT_WARNING, light_tones::EVENT_WARNING),
        EventStopped => (tones::EVENT_STOPPED, light_tones::EVENT_STOPPED),
        EventPulse => (tones::EVENT_PULSE, light_tones::EVENT_PULSE),
        TokenInput => (tones::TOKEN_INPUT, light_tones::TOKEN_INPUT),
        TokenOutput => (tones::TOKEN_OUTPUT, light_tones::TOKEN_OUTPUT),
        TokenCached => (tones::TOKEN_CACHED, light_tones::TOKEN_CACHED),
        TokenReasoning => (tones::TOKEN_REASONING, light_tones::TOKEN_REASONING),
        TokenTotal => (tones::TOKEN_TOTAL, light_tones::TOKEN_TOTAL),
        Link => (tones::LINK, light_tones::LINK),
    };
    Some(pair)
}

/// Fallback constants retained for callers/tests that reason about the
/// portable 256-colour palette directly. Runtime rendering goes through
/// [`role`] and upgrades to the truecolor WebUI tokens when available.
pub struct Palette;

impl Palette {
    pub const BRAND: Color = tones::BRAND.fallback;
    pub const THINKING_DARK: Color = tones::THINKING_HEADER.fallback;
    pub const THINKING_LIGHT: Color = light_tones::THINKING_HEADER.fallback;
    pub const THINKING_BODY_DARK: Color = tones::THINKING_BODY.fallback;
    pub const THINKING_BODY_LIGHT: Color = light_tones::THINKING_BODY.fallback;
    pub const TOOL_NAME: Color = tones::TOOL_NAME.fallback;
    pub const TOOL_SUCCESS: Color = tones::TOOL_SUCCESS.fallback;
    pub const TOOL_ERROR: Color = tones::TOOL_ERROR.fallback;
    pub const MODE: Color = tones::MODE.fallback;
    pub const SHELL_DARK: Color = tones::SHELL.fallback;
    pub const SHELL_LIGHT: Color = light_tones::SHELL.fallback;
    pub const MUTED_LIGHT: Color = light_tones::MUTED.fallback;
    pub const MUTED_DARK: Color = tones::MUTED.fallback;
    pub const HINT_LIGHT: Color = light_tones::HINT.fallback;
    pub const HINT_DARK: Color = tones::HINT.fallback;
    pub const MUTED: Color = Self::MUTED_LIGHT;
    pub const ACCENT: Color = tones::ACCENT.fallback;
    pub const BORDER: Color = tones::BORDER.fallback;
    pub const WARNING_LIGHT: Color = light_tones::WARNING.fallback;
    pub const WARNING_DARK: Color = tones::WARNING.fallback;
    pub const WARNING: Color = Self::WARNING_DARK;
    pub const ERROR: Color = tones::ERROR.fallback;
    pub const DIFF_ADD: Color = tones::DIFF_ADD.fallback;
    pub const DIFF_REMOVE: Color = tones::DIFF_REMOVE.fallback;
    pub const DIFF_ADD_LIGHT: Color = light_tones::DIFF_ADD.fallback;
    pub const DIFF_ADD_DARK: Color = tones::DIFF_ADD.fallback;
    pub const DIFF_REMOVE_LIGHT: Color = light_tones::DIFF_REMOVE.fallback;
    pub const DIFF_REMOVE_DARK: Color = tones::DIFF_REMOVE.fallback;
    pub const CODE: Color = tones::TOOL_NAME.fallback;
    pub const PANEL_FG_LIGHT: Color = light_tones::PANEL_FG.fallback;
    pub const PANEL_FG_DARK: Color = tones::PANEL_FG.fallback;
    pub const PANEL_BG_LIGHT: Color = light_tones::PANEL_BG.fallback;
    pub const PANEL_BG_DARK: Color = tones::PANEL_BG.fallback;
    pub const PLAN: Color = tones::PLAN.fallback;
}

pub fn muted_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::MUTED
    } else {
        tones::MUTED
    })
}

pub fn warning_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::WARNING
    } else {
        tones::WARNING
    })
}

pub fn shell_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::SHELL
    } else {
        tones::SHELL
    })
}

pub fn diff_add_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::DIFF_ADD
    } else {
        tones::DIFF_ADD
    })
}

pub fn diff_remove_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::DIFF_REMOVE
    } else {
        tones::DIFF_REMOVE
    })
}

pub fn thinking_header_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::THINKING_HEADER
    } else {
        tones::THINKING_HEADER
    })
}

pub fn thinking_body_for_current_theme() -> Color {
    resolve(if md_theme::is_light_for_render() {
        light_tones::THINKING_BODY
    } else {
        tones::THINKING_BODY
    })
}

/// Semantic colour role → concrete Color, honouring NO_COLOR etc.
/// Returns None when colours are disabled OR when the role intentionally
/// uses the terminal's default foreground (so strong/tool-name text just
/// gets SGR bold without a fixed colour).
pub fn role(caps: TerminalCaps, role: Role) -> Option<Color> {
    if !caps.colors {
        return None;
    }
    let Some((dark, light)) = selected_tone(role) else {
        return None;
    };
    Some(resolve(if md_theme::is_light_for_render() {
        light
    } else {
        dark
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Brand,
    Mode,
    Plan,
    Shell,
    Muted,
    /// Explanatory/description text: readable, high-contrast cool slate-blue.
    Hint,
    Accent,
    AccentDim,
    ThinkingHeader,
    ThinkingBody,
    Secondary,
    Border,
    Warning,
    Error,
    Success,
    DiffAdd,
    DiffRemove,
    ToolName,
    ToolSuccess,
    ToolError,
    PanelFg,
    PanelBg,
    /// Active composer / panel border (WebUI brand blue).
    InputBorder,
    /// WebUI card/panel surface (`#1e1f20` dark / `#f6f8fa` light).
    Surface,
    /// Secondary surface / chip / selected row (`#282a2c`).
    SurfaceAlt,
    /// Subtle hairline border (`rgba(255,255,255,.08)` ≈ `#2a2c2f`).
    BorderSubtle,
    FoldBg,
    FoldFg,
    FoldFgStrong,
    FoldMuted,
    FoldRail,
    ToolBatch,
    ToolChild,
    ProcessMeta,
    TaskPromoted,
    TaskDetached,
    TaskPulse,
    EventCompleted,
    EventFailed,
    EventWarning,
    EventStopped,
    EventPulse,
    TokenInput,
    TokenOutput,
    TokenCached,
    TokenReasoning,
    TokenTotal,
    Link,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{EnvView, TerminalCaps};

    fn caps(colors: bool) -> TerminalCaps {
        TerminalCaps::from_env(EnvView {
            is_stdout_tty: true,
            no_color: !colors,
            term: Some("xterm".to_string()),
            colorterm: Some("truecolor".to_string()),
            lang: Some("en_US.UTF-8".to_string()),
            ..Default::default()
        })
    }

    #[test]
    fn role_returns_none_when_colors_disabled() {
        assert!(role(caps(false), Role::Brand).is_none());
    }

    #[test]
    fn role_returns_palette_when_colors_enabled() {
        assert_eq!(role(caps(true), Role::Brand), Some(Palette::BRAND));
    }

    #[test]
    fn muted_switches_with_theme() {
        let _theme = md_theme::test_lock();
        md_theme::set_theme_mode(false); // dark
        assert_eq!(
            role(caps(true), Role::Muted),
            Some(Palette::MUTED_DARK),
            "dark theme must use the slate muted fallback"
        );
        assert_eq!(role(caps(true), Role::AccentDim), Some(Palette::MUTED_DARK));

        md_theme::set_theme_mode(true); // light
        assert_eq!(
            role(caps(true), Role::Muted),
            Some(Palette::MUTED_LIGHT),
            "light theme must use the light muted fallback"
        );
        assert_eq!(
            role(caps(true), Role::AccentDim),
            Some(Palette::MUTED_LIGHT)
        );

        md_theme::set_theme_mode(false);
    }

    #[test]
    fn back_compat_muted_alias_is_light_variant() {
        assert_eq!(Palette::MUTED, Palette::MUTED_LIGHT);
    }

    #[test]
    fn hint_role_switches_with_theme_and_stays_high_contrast() {
        let _theme = md_theme::test_lock();
        md_theme::set_theme_mode(false);
        assert_eq!(role(caps(true), Role::Hint), Some(Palette::HINT_DARK));
        md_theme::set_theme_mode(true);
        assert_eq!(role(caps(true), Role::Hint), Some(Palette::HINT_LIGHT));
        assert_ne!(Palette::HINT_DARK, Palette::HINT_LIGHT);
        md_theme::set_theme_mode(false);
    }

    #[test]
    fn warning_switches_with_theme() {
        let _theme = md_theme::test_lock();
        use crate::highlight::theme as md_theme;
        md_theme::set_theme_mode(false);
        assert_eq!(role(caps(true), Role::Warning), Some(Palette::WARNING_DARK));
        md_theme::set_theme_mode(true);
        assert_eq!(
            role(caps(true), Role::Warning),
            Some(Palette::WARNING_LIGHT)
        );
        assert_ne!(Palette::WARNING_LIGHT, Palette::WARNING_DARK);
        md_theme::set_theme_mode(false);
    }

    #[test]
    fn shell_mode_uses_brand_purple_and_switches_with_theme() {
        let _theme = md_theme::test_lock();
        use crate::highlight::theme as md_theme;
        md_theme::set_theme_mode(false);
        assert_eq!(role(caps(true), Role::Shell), Some(Palette::SHELL_DARK));
        md_theme::set_theme_mode(true);
        assert_eq!(role(caps(true), Role::Shell), Some(Palette::SHELL_LIGHT));
        assert_ne!(Palette::SHELL_LIGHT, Palette::SHELL_DARK);
        assert_ne!(Palette::SHELL_DARK, Palette::BRAND);
        md_theme::set_theme_mode(false);
    }

    #[test]
    fn secondary_returns_none_toolname_is_blue() {
        assert!(role(caps(true), Role::Secondary).is_none());
        assert_eq!(role(caps(true), Role::ToolName), Some(Palette::TOOL_NAME));
        assert_ne!(Palette::TOOL_NAME, Color::Cyan);
    }

    #[test]
    fn panel_foreground_and_background_are_paired_for_both_themes() {
        let _theme = md_theme::test_lock();

        md_theme::set_theme_mode(false);
        assert_eq!(
            role(caps(true), Role::PanelFg),
            Some(Palette::PANEL_FG_DARK)
        );
        assert_eq!(
            role(caps(true), Role::PanelBg),
            Some(Palette::PANEL_BG_DARK)
        );

        md_theme::set_theme_mode(true);
        assert_eq!(
            role(caps(true), Role::PanelFg),
            Some(Palette::PANEL_FG_LIGHT)
        );
        assert_eq!(
            role(caps(true), Role::PanelBg),
            Some(Palette::PANEL_BG_LIGHT)
        );

        md_theme::set_theme_mode(false);
    }

    #[test]
    fn diff_colors_switch_with_theme() {
        let _theme = md_theme::test_lock();
        md_theme::set_theme_mode(true);
        assert_eq!(diff_add_for_current_theme(), Palette::DIFF_ADD_LIGHT);
        assert_eq!(diff_remove_for_current_theme(), Palette::DIFF_REMOVE_LIGHT);
        md_theme::set_theme_mode(false);
        assert_eq!(diff_add_for_current_theme(), Palette::DIFF_ADD_DARK);
        assert_eq!(diff_remove_for_current_theme(), Palette::DIFF_REMOVE_DARK);
    }

    #[test]
    fn webui_semantic_roles_have_distinct_colors() {
        let _theme = md_theme::test_lock();
        md_theme::set_theme_mode(false);
        let c = |r| role(caps(true), r).unwrap();
        assert_ne!(c(Role::ThinkingHeader), c(Role::ToolName));
        assert_ne!(c(Role::TaskPromoted), c(Role::TaskDetached));
        assert_eq!(c(Role::EventCompleted), c(Role::Success));
        assert_eq!(c(Role::EventFailed), c(Role::Error));
        assert_ne!(c(Role::Surface), c(Role::SurfaceAlt));
        md_theme::set_theme_mode(false);
    }
}
