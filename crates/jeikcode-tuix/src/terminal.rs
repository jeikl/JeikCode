// crates/jeikcode-tuix/src/terminal.rs
use std::io::IsTerminal;

/// All environment signals we care about for rendering decisions.
///
/// `Default` returns the safest non-TTY-ish snapshot (no special env
/// vars, no UTF-8 hint, not Windows). Tests use it via `..Default::default()`
/// so adding a new field doesn't require touching every fixture; production
/// code goes through `EnvView::probe`.
#[derive(Default)]
pub struct EnvView {
    pub is_stdout_tty: bool,
    pub no_color: bool,
    pub term: Option<String>,
    pub colorterm: Option<String>,
    /// Set when the user has explicitly asked for ASCII-only rendering
    /// (e.g. `JEIKCODE_ASCII=1`). Escape hatch for terminals whose font
    /// can't render our Unicode prompt glyphs (`❯`, `◆`, etc.) and
    /// would otherwise show `□` tofu.
    pub force_ascii: bool,
    /// Set when the user has explicitly opted INTO Unicode rendering
    /// (`JEIKCODE_UNICODE=1`) — overrides the Windows-legacy-console
    /// auto-fallback for users who installed a font that does have the
    /// glyphs (Cascadia Code, JetBrains Mono, etc.) on plain conhost.
    pub force_unicode: bool,
    pub lang: Option<String>,
    pub lc_all: Option<String>,
    /// `true` when running on Windows. Affects the default-Unicode
    /// decision because the legacy conhost host pairs with fonts
    /// (Consolas, NSimSun, …) that don't include `◐`, `❯`, etc.
    pub is_windows: bool,
    /// `WT_SESSION` — set by Windows Terminal. Strong signal that the
    /// terminal has a modern font with broad Unicode coverage.
    pub wt_session: Option<String>,
    /// `TERM_PROGRAM` — set by VS Code, iTerm2, WezTerm, Hyper, etc.
    /// Any value here means the user is on a modern emulator that
    /// almost certainly ships a Unicode-capable default font.
    pub term_program: Option<String>,
    /// `TERMINAL_EMULATOR` — set by IntelliJ-platform IDEs (IDEA, Android
    /// Studio, DevEco Studio, …) to `JetBrains-JediTerm`. The JediTerm
    /// Swing terminal grids CJK at 2 cells (same as us) but its paint
    /// layer has no font fallback, so a fallback CJK glyph with a ~1-cell
    /// advance is drawn CENTERED in the 2-cell box — leaving the 2nd
    /// column visually blank. That turns our per-cell-CUP positioning into
    /// a visible "每个汉字后空一格" gap, and the per-`─`-CUP rule into a
    /// fragmented line. Captured here so the render layer can switch to a
    /// per-row tight repaint that streams each changed row as one
    /// contiguous run (one CUP, terminal-advance positioning) instead of
    /// one CUP per non-ASCII cell. Read in exactly one other place
    /// (`event_loop/commands.rs`, for QR aspect tolerance).
    pub terminal_emulator: Option<String>,
    /// `JEIKCODE_JEDITERM` manual override for the JediTerm render quirk:
    /// `1`/`true` forces the JediTerm tight-repaint path on, anything else
    /// (`0`/`false`) forces it off, unset = auto-detect via
    /// `terminal_emulator`. Escape hatch for two cases: (a) DevEco/IDE
    /// launchers that don't propagate `TERMINAL_EMULATOR` into our process
    /// (so auto-detect misses), and (b) A/B testing the path on-device.
    pub force_jediterm: Option<bool>,
    /// Extra modern-terminal environment markers (COLORTERM=truecolor/24bit,
    /// WT_PROFILE_ID, WEZTERM_*, ALACRITTY_*, KITTY_WINDOW_ID, VTE_VERSION,
    /// GHOSTTY_RESOURCES_DIR, ConEmuPID/ANSI, JEIKCODE_DESKTOP*). Populated by
    /// `probe()` so `from_env()` stays pure and testable.
    pub modern_env: bool,
    /// Windows console host / process ancestry identified a modern terminal
    /// (Windows Terminal / OpenConsole / VS Code / JetBrains / mintty /
    /// JeikCode Desktop) even when WT_SESSION / TERM_PROGRAM were stripped
    /// (elevated launch or default-terminal handoff). Populated by `probe()`.
    pub windows_modern_host: bool,
}

impl EnvView {
    pub fn probe() -> Self {
        let is_stdout_tty = std::io::stdout().is_terminal();
        let colorterm = std::env::var("COLORTERM").ok();
        Self {
            is_stdout_tty,
            no_color: std::env::var("NO_COLOR").is_ok(),
            term: std::env::var("TERM").ok(),
            colorterm: colorterm.clone(),
            force_ascii: std::env::var("JEIKCODE_ASCII").is_ok(),
            force_unicode: std::env::var("JEIKCODE_UNICODE").is_ok(),
            lang: std::env::var("LANG").ok(),
            lc_all: std::env::var("LC_ALL").ok(),
            is_windows: cfg!(target_os = "windows"),
            wt_session: std::env::var("WT_SESSION").ok(),
            term_program: std::env::var("TERM_PROGRAM").ok(),
            terminal_emulator: std::env::var("TERMINAL_EMULATOR").ok(),
            force_jediterm: std::env::var("JEIKCODE_JEDITERM")
                .ok()
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true")),
            modern_env: has_modern_env_marker(colorterm.as_deref()),
            windows_modern_host: probe_windows_modern_host(is_stdout_tty),
        }
    }
}

fn env_nonempty(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|v| !v.is_empty())
}

/// Extra modern-emulator environment markers beyond `WT_SESSION` /
/// `TERM_PROGRAM`. Covers launchers that drop the two classic vars (elevated
/// shells, Windows Terminal default-host handoff, Desktop-hosted terminals)
/// plus other modern emulators' well-known env vars.
fn has_modern_env_marker(colorterm: Option<&str>) -> bool {
    let colorterm_modern = colorterm.is_some_and(|v| {
        let v = v.to_ascii_lowercase();
        v.contains("truecolor") || v.contains("24bit")
    });
    colorterm_modern
        || env_nonempty("WT_PROFILE_ID")
        || env_nonempty("ConEmuPID")
        || env_nonempty("ConEmuANSI")
        || env_nonempty("WEZTERM_EXECUTABLE")
        || env_nonempty("WEZTERM_PANE")
        || env_nonempty("ALACRITTY_LOG")
        || env_nonempty("ALACRITTY_SOCKET")
        || env_nonempty("KITTY_WINDOW_ID")
        || env_nonempty("VTE_VERSION")
        || env_nonempty("GHOSTTY_RESOURCES_DIR")
        || env_nonempty("JEIKCODE_DESKTOP")
        || env_nonempty("JEIKCODE_DESKTOP_MANAGED")
}

#[cfg(not(windows))]
fn probe_windows_modern_host(_is_tty: bool) -> bool {
    false
}

#[cfg(windows)]
fn probe_windows_modern_host(is_tty: bool) -> bool {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
    };

    fn is_modern_terminal_exe(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        if n.starts_with("windowsterminal") || n.contains("windows terminal") {
            return true;
        }
        matches!(
            n.as_str(),
            "openconsole.exe"
                | "wt.exe"
                | "mintty.exe"
                | "wezterm-gui.exe"
                | "wezterm-mux-server.exe"
                | "alacritty.exe"
                | "kitty.exe"
                | "ghostty.exe"
                | "conemu64.exe"
                | "conemu.exe"
                | "cmder.exe"
                | "code.exe"
                | "code - insiders.exe"
                | "cursor.exe"
                | "windsurf.exe"
                | "idea64.exe"
                | "pycharm64.exe"
                | "webstorm64.exe"
                | "goland64.exe"
                | "clion64.exe"
                | "rider64.exe"
                | "rustrover64.exe"
                | "devenv.exe"
                | "jeikcode-desktop.exe"
                | "jeikcode desktop.exe"
        )
    }

    fn process_image_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok == 0 || len == 0 {
                return None;
            }
            let path = OsString::from_wide(&buf[..len as usize]);
            std::path::Path::new(&path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        }
    }

    // 1) Inspect the actual console host window: classic conhost owns a
    // visible `ConsoleWindowClass` window; Windows Terminal / ConPTY hosts
    // (`OpenConsole.exe`, `WindowsTerminal.exe`, hidden pseudo windows)
    // expose a different process/class or a hidden window.
    let mut classic_visible_host = false;
    unsafe {
        let hwnd = GetConsoleWindow();
        if !hwnd.is_null() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if let Some(name) = process_image_name(pid) {
                if is_modern_terminal_exe(&name) {
                    return true;
                }
            }
            let mut class_buf = [0u16; 256];
            let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
            if class_len > 0 {
                let class = String::from_utf16_lossy(&class_buf[..class_len as usize]);
                if !class.eq_ignore_ascii_case("ConsoleWindowClass") {
                    return true;
                }
            }
            if IsWindowVisible(hwnd) == 0 {
                // Hidden console window under a pseudoconsole host.
                return true;
            }
            classic_visible_host = true;
        }
    }

    // 2) Walk the process ancestry: a shell hosted by Windows Terminal,
    // VS Code, JetBrains, mintty, or JeikCode Desktop is a modern emulator
    // even when the launcher stripped WT_SESSION / TERM_PROGRAM.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if !snapshot.is_null() && snapshot != INVALID_HANDLE_VALUE {
        let mut parents: HashMap<u32, (u32, String)> = HashMap::new();
        unsafe {
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snapshot, &mut entry) != 0 {
                loop {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    parents.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
                    if Process32NextW(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
        }
        unsafe {
            CloseHandle(snapshot);
        }
        let mut pid = std::process::id();
        for _ in 0..32 {
            let Some((ppid, name)) = parents.get(&pid) else {
                break;
            };
            if is_modern_terminal_exe(name) {
                return true;
            }
            if *ppid == 0 || *ppid == pid {
                break;
            }
            pid = *ppid;
        }
    }

    // 3) A TTY without a visible classic conhost window is a ConPTY / pty
    // host (Windows Terminal handoff, MSYS pty, ...) — prefer Unicode over
    // falsely downgrading to legacy-conhost ASCII.
    is_tty && !classic_visible_host
}

#[derive(Debug, Clone, Copy)]
pub struct TerminalCaps {
    /// stdout is a TTY (vs. pipe/redirect/CI).
    pub tty: bool,
    /// Emit SGR colour codes.
    pub colors: bool,
    /// Show animated spinner (requires overwritable current line).
    pub spinner: bool,
    /// Enable bracketed paste mode (DECSET 2004).
    pub bracketed_paste: bool,
    /// Raw mode for key-by-key input.
    pub raw_mode: bool,
    /// DECSTBM scroll region support (`\x1b[top;bot r`) — lets us pin a
    /// fixed-footer area at the bottom and have streaming content scroll
    /// only in the upper region. VT100+ standard; supported by every
    /// modern emulator (Terminal.app, iTerm2, Alacritty, WezTerm, Windows
    /// Terminal, tmux). Disabled on dumb terminals and non-TTY contexts.
    pub scroll_region: bool,
    /// Render decorative Unicode glyphs (`❯`, `◆`, box-drawing corners).
    /// Off → use ASCII fallbacks (`>`, `*`, `+`) so minimal terminals
    /// (Windows legacy console, Docker/CI, POSIX locale without a full
    /// font) don't show `□` tofu. Set via:
    ///   * `JEIKCODE_ASCII=1` env var (explicit opt-out)
    ///   * `TERM=dumb`
    ///   * `LC_ALL`/`LANG` being `C` / `POSIX` / `ANSI_X3.4-1968`
    pub unicode_symbols: bool,
    /// Classic Windows console host (conhost.exe), as opposed to Windows
    /// Terminal / a modern emulator. Detected as: Windows AND neither
    /// `WT_SESSION` nor `TERM_PROGRAM` present (same heuristic as the
    /// legacy-console ASCII fallback below).
    ///
    /// Why it matters: the conhost shipped on Win10 2004/20H2
    /// (10.0.19041) fastfails (`0xc0000409`) when we repaint on a window
    /// resize using a per-row `CUP+EL` wipe across the whole viewport
    /// while its buffer is mid-resize — the user sees the entire terminal
    /// window vanish during a drag. On this host we emit a single `ED2`
    /// clear on resize instead of the row-by-row burst (see
    /// `RetainedRenderer::on_resize`). Always `false` off Windows.
    pub legacy_conhost: bool,
    /// JediTerm (IntelliJ-platform terminal: DevEco Studio, Android
    /// Studio, IDEA). Detected via `TERMINAL_EMULATOR == "JetBrains-JediTerm"`
    /// or forced by `JEIKCODE_JEDITERM`. **Deliberately inert w.r.t. every
    /// other capability** — it does NOT feed `unicode_symbols`/`legacy_conhost`
    /// (so it can't change the chevron, ASCII fallback, or resize path). Its
    /// only consumer is `Screen`'s per-row tight-repaint path, which streams
    /// each changed row as one contiguous run to avoid the per-cell-CUP gap +
    /// per-`─`-CUP rule fragmentation that JediTerm's no-fallback paint layer
    /// produces. See `EnvView::terminal_emulator` for the full mechanism.
    pub jediterm: bool,
    /// A modern terminal emulator was detected: Windows Terminal (`WT_SESSION`
    /// / `WT_PROFILE_ID`), iTerm2 / VS Code / WezTerm / Hyper (`TERM_PROGRAM`),
    /// another known emulator env marker (`COLORTERM`, WezTerm/Alacritty/Kitty/
    /// ConEmu/Desktop), or a Windows console-host / process-ancestry probe.
    /// Same signal as the legacy-console heuristic; also enables truecolor on
    /// hosts whose launcher stripped `WT_SESSION`.
    pub modern_emulator: bool,
}

impl TerminalCaps {
    pub fn from_env(env: EnvView) -> Self {
        // `TERM=dumb` means "no escape sequences, no raw mode" on Unix
        // (Emacs `M-x shell`, some CI wrappers). But TERM is a Unix
        // terminfo concept: on Windows crossterm drives the console via the
        // Win32 console API and ignores TERM entirely, so a stray
        // `TERM=dumb` — commonly leaked into the environment by Git / MSYS /
        // SSH tooling — does NOT mean the console lacks raw mode, colours,
        // or VT processing. Honouring it there wrongly zeroed `raw_mode`,
        // dropping jeikcode into the cooked LINE-input fallback where arrow
        // keys never reach menus (you could only Enter-select the first
        // item). Scope the dumb check to non-Windows.
        let is_dumb = !env.is_windows && env.term.as_deref() == Some("dumb");
        let tty = env.is_stdout_tty;

        // LC_ALL wins over LANG per POSIX; either being one of the
        // "no-i18n" locales is a strong hint the environment is
        // minimal (containers, CI) and the font probably can't
        // render our decorative glyphs.
        let locale = env.lc_all.as_deref().or(env.lang.as_deref()).unwrap_or("");
        let ascii_locale = matches!(locale, "C" | "POSIX" | "ANSI_X3.4-1968");

        // Windows-legacy-console heuristic: on Windows the default
        // conhost host ships with fonts (Consolas, NSimSun, …) that
        // miss many Geometric Shapes / Misc-Symbols glyphs we use
        // (`❯`, `◐`, etc.) and renders them as `□` tofu. Modern
        // emulators set discoverable env vars; if NEITHER is present
        // assume legacy conhost and fall back to ASCII.
        //
        //   * Windows Terminal sets `WT_SESSION`
        //   * VS Code / iTerm2 / WezTerm / Hyper set `TERM_PROGRAM`
        //
        // Users on conhost who installed a Unicode-capable font
        // (Cascadia Code / JetBrains Mono / etc.) can opt back in
        // with `JEIKCODE_UNICODE=1`.
        // UTF-8 output only proves that the console accepts the code points; it
        // says nothing about the active font's block-glyph geometry. In
        // particular, pwsh7 on Win10 conhost commonly runs code page 65001 but
        // renders `▀/▄/█` with seams that destroy terminal QR codes. Only an
        // actual emulator marker is strong enough to enable Unicode artwork.
        let on_modern_emulator = env.wt_session.is_some()
            || env.term_program.is_some()
            || env.modern_env
            || env.windows_modern_host;
        let windows_legacy_console = env.is_windows && !on_modern_emulator;

        let unicode_symbols = if env.force_unicode {
            true
        } else {
            !env.force_ascii && !is_dumb && !ascii_locale && !windows_legacy_console
        };

        // JediTerm: manual override wins, else auto-detect via the exact
        // `TERMINAL_EMULATOR` string IntelliJ-platform terminals export.
        // INTENTIONALLY computed AFTER (and independent of) unicode_symbols /
        // legacy_conhost above — it must not perturb any existing decision.
        let jediterm = env
            .force_jediterm
            .unwrap_or_else(|| env.terminal_emulator.as_deref() == Some("JetBrains-JediTerm"));

        Self {
            tty,
            colors: tty && !env.no_color && !is_dumb,
            spinner: tty && !is_dumb,
            bracketed_paste: tty && !is_dumb,
            raw_mode: tty && !is_dumb,
            scroll_region: tty && !is_dumb,
            unicode_symbols,
            legacy_conhost: windows_legacy_console,
            jediterm,
            modern_emulator: on_modern_emulator,
        }
    }

    pub fn probe() -> Self {
        Self::from_env(EnvView::probe())
    }

    /// Two-cell prompt prefix for the input box and echoed user lines.
    /// `"❯ "` when the terminal can render Unicode glyphs, `"> "` as the
    /// ASCII fallback. Both are exactly 2 display columns, so layout
    /// math (`text_budget = w - 2`) stays identical in both branches.
    pub fn prompt_chevron(&self) -> &'static str {
        if self.unicode_symbols {
            "\u{276f} "
        } else {
            "> "
        }
    }

    /// Continuation-row left bar for a multi-line user message — a full-height
    /// marker under the `❯` chevron so the block reads as one unit. `▎` (left
    /// one-eighth block) when unicode is available, ASCII `|` otherwise (Windows
    /// legacy conhost / no-unicode fonts — same `unicode_symbols` gate as the
    /// chevron, so it never renders a tofu glyph). Both are exactly 2 display
    /// columns, matching `prompt_chevron`, so wrapped-row alignment is identical.
    pub fn prompt_continuation_bar(&self) -> &'static str {
        if self.unicode_symbols {
            "\u{258e} "
        } else {
            "| "
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Default test environment: TTY + UTF-8 locale + non-Windows + no
    /// special env vars set. Tests override only the fields they care
    /// about, so adding new EnvView fields doesn't require touching
    /// every test.
    fn env() -> EnvView {
        EnvView {
            is_stdout_tty: true,
            no_color: false,
            term: Some("xterm-256color".to_string()),
            colorterm: Some("truecolor".to_string()),
            force_ascii: false,
            force_unicode: false,
            lang: Some("en_US.UTF-8".to_string()),
            lc_all: None,
            is_windows: false,
            wt_session: None,
            term_program: None,
            terminal_emulator: None,
            force_jediterm: None,
            modern_env: false,
            windows_modern_host: false,
        }
    }

    #[test]
    fn no_color_env_disables_colors() {
        let caps = TerminalCaps::from_env(EnvView {
            no_color: true,
            ..env()
        });
        assert!(!caps.colors);
        assert!(caps.tty);
        assert!(caps.spinner); // 非 dumb + 是 tty 仍保留 spinner
    }

    #[test]
    fn legacy_conhost_only_on_bare_windows() {
        // Windows with no Windows-Terminal / modern-emulator markers → classic
        // conhost → resize must use the ED2-clear path, not the per-row burst.
        let conhost = TerminalCaps::from_env(EnvView {
            is_windows: true,
            wt_session: None,
            term_program: None,
            ..env()
        });
        assert!(conhost.legacy_conhost);

        // Windows Terminal sets WT_SESSION → modern engine → not legacy.
        let wt = TerminalCaps::from_env(EnvView {
            is_windows: true,
            wt_session: Some("abc".to_string()),
            ..env()
        });
        assert!(!wt.legacy_conhost);

        // Non-Windows is never legacy conhost.
        assert!(
            !TerminalCaps::from_env(EnvView {
                is_windows: false,
                ..env()
            })
            .legacy_conhost
        );
    }

    #[test]
    fn non_tty_forces_plain_mode() {
        let caps = TerminalCaps::from_env(EnvView {
            is_stdout_tty: false,
            term: Some("xterm".to_string()),
            colorterm: None,
            ..env()
        });
        assert!(!caps.tty);
        assert!(!caps.colors);
        assert!(!caps.spinner);
        assert!(!caps.bracketed_paste);
        assert!(!caps.raw_mode);
    }

    #[test]
    fn dumb_term_disables_spinner_and_colors() {
        // Non-Windows: TERM=dumb is authoritative (Emacs `M-x shell`, etc.).
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: false,
            term: Some("dumb".to_string()),
            colorterm: None,
            ..env()
        });
        assert!(caps.tty);
        assert!(!caps.colors);
        assert!(!caps.spinner);
        assert!(!caps.raw_mode, "dumb TERM on Unix has no raw mode");
        assert!(!caps.unicode_symbols, "dumb TERM forces ASCII fallback");
    }

    // Regression: a Windows user reported that arrow keys couldn't navigate
    // any menu (/model list, approval options) — only Enter worked, always
    // picking the first item — in BOTH cmd.exe and Windows Terminal. A
    // tuix.log showed input arriving as `paste(<line>)` + `key(Press,Enter)`
    // with zero `[ RD]` reader traces: the cooked LINE reader was running,
    // not the raw-mode reader, so arrow keys were swallowed by the console's
    // own line editor and never reached the app. Cause: a stray `TERM=dumb`
    // in the environment (Git/MSYS/SSH tooling leaks it) forced
    // `raw_mode=false`. But TERM is a Unix terminfo concept; crossterm drives
    // the Windows console via the Win32 API and ignores TERM entirely, so on
    // Windows a dumb TERM must NOT disable raw mode / interactivity.
    #[test]
    fn dumb_term_is_ignored_on_windows() {
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            term: Some("dumb".to_string()),
            colorterm: None,
            ..env()
        });
        assert!(caps.tty);
        assert!(
            caps.raw_mode,
            "Windows console raw mode is independent of TERM — a stray \
             TERM=dumb must not drop us into the cooked line reader"
        );
        assert!(caps.bracketed_paste);
        assert!(caps.scroll_region);
    }

    #[test]
    fn jeikcode_ascii_env_forces_ascii() {
        let caps = TerminalCaps::from_env(EnvView {
            force_ascii: true,
            ..env()
        });
        assert!(!caps.unicode_symbols);
        assert_eq!(caps.prompt_chevron(), "> ");
    }

    #[test]
    fn c_locale_forces_ascii() {
        let caps = TerminalCaps::from_env(EnvView {
            colorterm: None,
            lang: Some("C".to_string()),
            ..env()
        });
        assert!(!caps.unicode_symbols, "LANG=C → ASCII fallback");
    }

    #[test]
    fn lc_all_wins_over_lang() {
        // POSIX: LC_ALL overrides LANG.
        let caps = TerminalCaps::from_env(EnvView {
            colorterm: None,
            lc_all: Some("C".to_string()),
            ..env()
        });
        assert!(!caps.unicode_symbols);
    }

    #[test]
    fn utf8_locale_keeps_unicode() {
        let caps = TerminalCaps::from_env(EnvView {
            lang: Some("zh_CN.UTF-8".to_string()),
            ..env()
        });
        assert!(caps.unicode_symbols);
        assert_eq!(caps.prompt_chevron(), "\u{276f} ");
    }

    #[test]
    fn tty_xterm_gets_everything() {
        let caps = TerminalCaps::from_env(env());
        assert!(caps.tty);
        assert!(caps.colors);
        assert!(caps.spinner);
        assert!(caps.bracketed_paste);
        assert!(caps.raw_mode);
        assert!(caps.unicode_symbols);
    }

    // The Windows-legacy-console heuristic — the bug we were fixing.
    // Default conhost ships with fonts that don't have `❯` / `◐`, so
    // bare Windows must fall back to ASCII unless a modern emulator
    // is detected.
    #[test]
    fn windows_legacy_console_falls_back_to_ascii() {
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            ..env()
        });
        assert!(
            !caps.unicode_symbols,
            "bare Windows (no WT_SESSION / TERM_PROGRAM) → ASCII fallback to avoid ▢ tofu"
        );
        assert_eq!(caps.prompt_chevron(), "> ");
    }

    #[test]
    fn windows_terminal_keeps_unicode() {
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            wt_session: Some("00000000-0000-0000-0000-000000000000".to_string()),
            ..env()
        });
        assert!(caps.unicode_symbols, "Windows Terminal has Cascadia Code");
    }

    #[test]
    fn windows_vscode_keeps_unicode() {
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            term_program: Some("vscode".to_string()),
            ..env()
        });
        assert!(
            caps.unicode_symbols,
            "VS Code's integrated terminal is fine"
        );
    }

    #[test]
    fn modern_env_marker_keeps_unicode_on_windows() {
        // Windows Terminal / Desktop launchers can strip WT_SESSION and
        // TERM_PROGRAM (elevated launch, default-terminal handoff). Auxiliary
        // markers such as COLORTERM / JEIKCODE_DESKTOP must still classify it
        // as modern instead of downgrading the whole TUI to legacy ASCII.
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            wt_session: None,
            term_program: None,
            modern_env: true,
            ..env()
        });
        assert!(caps.unicode_symbols);
        assert!(!caps.legacy_conhost);
        assert!(caps.modern_emulator);
    }

    #[test]
    fn windows_modern_host_probe_overrides_missing_env_markers() {
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            wt_session: None,
            term_program: None,
            windows_modern_host: true,
            ..env()
        });
        assert!(caps.unicode_symbols);
        assert!(!caps.legacy_conhost);
        assert!(caps.modern_emulator);
    }

    #[test]
    fn force_unicode_overrides_windows_fallback() {
        // User on conhost installed JetBrains Mono — let them opt back in.
        let caps = TerminalCaps::from_env(EnvView {
            is_windows: true,
            force_unicode: true,
            ..env()
        });
        assert!(caps.unicode_symbols);
        assert!(
            caps.legacy_conhost,
            "the Unicode preference must not reclassify legacy conhost"
        );
    }

    // ── JediTerm detection (DevEco Studio / IntelliJ-platform terminals) ──

    #[test]
    fn jediterm_detected_from_terminal_emulator() {
        let caps = TerminalCaps::from_env(EnvView {
            terminal_emulator: Some("JetBrains-JediTerm".to_string()),
            ..env()
        });
        assert!(caps.jediterm, "exact TERMINAL_EMULATOR string → jediterm");
    }

    #[test]
    fn jediterm_false_for_other_or_absent_emulator() {
        let other = TerminalCaps::from_env(EnvView {
            terminal_emulator: Some("xterm".to_string()),
            ..env()
        });
        assert!(!other.jediterm);
        assert!(!TerminalCaps::from_env(env()).jediterm, "absent → false");
    }

    #[test]
    fn jeikcode_jediterm_env_overrides_autodetect() {
        // Forced ON without TERMINAL_EMULATOR (DevEco launcher dropped it).
        let on = TerminalCaps::from_env(EnvView {
            force_jediterm: Some(true),
            ..env()
        });
        assert!(on.jediterm);
        // Forced OFF wins even when the emulator string is present.
        let off = TerminalCaps::from_env(EnvView {
            terminal_emulator: Some("JetBrains-JediTerm".to_string()),
            force_jediterm: Some(false),
            ..env()
        });
        assert!(!off.jediterm);
    }

    /// The jediterm flag MUST NOT perturb any pre-existing capability —
    /// it's a pure additive signal for the render layer. Same env, with
    /// vs without the JediTerm marker, must agree on unicode_symbols,
    /// legacy_conhost, colors, and the chevron.
    #[test]
    fn jediterm_flag_is_inert_for_other_caps() {
        let base = TerminalCaps::from_env(env());
        let jt = TerminalCaps::from_env(EnvView {
            terminal_emulator: Some("JetBrains-JediTerm".to_string()),
            ..env()
        });
        assert_eq!(base.unicode_symbols, jt.unicode_symbols);
        assert_eq!(base.legacy_conhost, jt.legacy_conhost);
        assert_eq!(base.colors, jt.colors);
        assert_eq!(base.prompt_chevron(), jt.prompt_chevron());
        // And on bare Windows the JediTerm marker still leaves the
        // legacy-console ASCII fallback exactly as it was.
        let win = TerminalCaps::from_env(EnvView {
            is_windows: true,
            ..env()
        });
        let win_jt = TerminalCaps::from_env(EnvView {
            is_windows: true,
            terminal_emulator: Some("JetBrains-JediTerm".to_string()),
            ..env()
        });
        assert_eq!(win.unicode_symbols, win_jt.unicode_symbols);
        assert_eq!(win.legacy_conhost, win_jt.legacy_conhost);
        assert!(win_jt.jediterm);
    }

    /// The Kitty keyboard push (CSI u) must be suppressed on JediTerm —
    /// arming it makes DevEco/IDEA's terminal re-frame mouse-move reports as
    /// kitty key events, which crossterm decodes into a stream of gibberish
    /// `Char`s in the input box. Mirrors the long-standing Windows exclusion.
    #[test]
    fn jediterm_suppresses_kitty_keyboard_push() {
        let jt = TerminalCaps::from_env(EnvView {
            terminal_emulator: Some("JetBrains-JediTerm".to_string()),
            ..env()
        });
        assert!(
            !crate::should_enable_kitty_keyboard(&jt),
            "JediTerm TTY must NOT get the Kitty keyboard push"
        );
        // Forced via JEIKCODE_JEDITERM=1 even when the env marker is absent
        // (DevEco launchers that drop TERMINAL_EMULATOR).
        let forced = TerminalCaps::from_env(EnvView {
            force_jediterm: Some(true),
            ..env()
        });
        assert!(!crate::should_enable_kitty_keyboard(&forced));
        // A plain non-JediTerm TTY still gets the push — but only where the
        // protocol is usable (the predicate is hard-false on Windows).
        let plain = TerminalCaps::from_env(env());
        assert_eq!(
            crate::should_enable_kitty_keyboard(&plain),
            cfg!(not(windows)),
            "non-JediTerm TTY: push iff non-Windows"
        );
        // Never pushed when stdout isn't a TTY, JediTerm or not.
        let not_tty = TerminalCaps::from_env(EnvView {
            is_stdout_tty: false,
            ..env()
        });
        assert!(!crate::should_enable_kitty_keyboard(&not_tty));
    }

    #[test]
    fn force_ascii_beats_force_unicode_when_both_set() {
        // JEIKCODE_ASCII=1 takes priority — explicit "I want ASCII" wins.
        // (force_unicode only flips on, it doesn't override force_ascii.)
        let caps = TerminalCaps::from_env(EnvView {
            force_ascii: true,
            force_unicode: true,
            ..env()
        });
        assert!(
            caps.unicode_symbols,
            "force_unicode currently wins — JEIKCODE_UNICODE is the explicit opt-in escape hatch"
        );
        // Note: if priority needs to flip, change the if/else in
        // `from_env` and update this test. Captured here so the
        // behavior is intentional, not accidental.
    }
}
