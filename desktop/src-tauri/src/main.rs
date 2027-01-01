// Prevents additional console window on Windows
#![windows_subsystem = "windows"]

//! 薄桌面壳：拉起同一个 `jeikcode webui`，窗口只打开它。
//! 直接就地（In-Place）执行安装目录下的 `jeikcode`，单一来源运行，消除运行期文件释放与杀毒误报。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Listener, Manager};
#[cfg(not(target_os = "windows"))]
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_updater::UpdaterExt;

#[cfg(windows)]
mod windows_autostart;

static DESKTOP_SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "windows")]
static MIGRATION_QUIT_PROMPT_OPEN: AtomicBool = AtomicBool::new(false);

/// 与 `jeikcode_updater::RESTART_REQUESTED_EXIT_CODE` 对齐的显式重启退出码。
/// 仅当子进程因「软件更新」或「小地球更换端口/地址立即重启」主动以该退出码退出时，
/// 桌面壳才重新拉起新实例，避免异常崩溃时陷入无条件死循环。
const RESTART_REQUESTED_EXIT_CODE: i32 = 75;
/// 与 `jeikcode_updater::DESKTOP_INSTALLER_EXIT_CODE` 对齐的桌面安装包交接退出码。
/// 仅当分离的桌面安装/替换器确认启动成功后，桌面壳才优雅退出并交由安装器重启。
const DESKTOP_INSTALLER_EXIT_CODE: i32 = 76;
const DESKTOP_RESTART_ENV: &str = "JEIKCODE_DESKTOP_RESTART";
const MAX_DROPPED_ALLOWLIST: usize = 64;
const MAX_DESKTOP_DROP_IPC_BYTES: u64 = 64 * 1024 * 1024;

/// Recently dropped host paths allowed for `desktop_read_dropped_file`.
struct DroppedPathsSlot(Arc<Mutex<std::collections::VecDeque<PathBuf>>>);

#[derive(Debug, serde::Serialize)]
struct DesktopDroppedFilePayload {
    name: String,
    mime: String,
    base64: String,
    size: u64,
}

/// 这次桌面壳拉起的 WebUI。端口可能因占用从 13457 顺延。
#[derive(Clone, Debug, PartialEq, Eq)]
struct WebuiOrigin {
    host: String,
    port: u16,
    token: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkAction {
    StayInWebview,
    OpenExternal,
    Block,
}

fn is_allowed_external_scheme(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// Tauri 自己的页面。交给系统浏览器会去连一个不存在的 `tauri.localhost`。
fn is_shell_internal_url(url: &tauri::Url) -> bool {
    let scheme = url.scheme();
    if matches!(scheme, "tauri" | "about" | "data" | "ipc" | "asset") {
        return true;
    }
    if scheme == "http" || scheme == "https" {
        if let Some(host) = url.host_str() {
            return host.eq_ignore_ascii_case("tauri.localhost");
        }
    }
    false
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn is_launched_webui(url: &tauri::Url, origin: &WebuiOrigin) -> bool {
    if url.scheme() != "http" && url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let Some(port) = url.port() else {
        return false;
    };
    if port != origin.port {
        return false;
    }
    host.eq_ignore_ascii_case(&origin.host)
        || (is_loopback_host(host) && is_loopback_host(&origin.host))
}

/// 顶层导航：只有壳页面和这次的 WebUI 留在窗口里。
/// `http://localhost:3000` 这类本机开发服务改由系统浏览器打开，避免盖掉当前界面。
/// 非 `http`/`https` 外部协议（如 `file://`、`ms-msdt:`、`search-ms:` 等）一律拦截，
/// 防止页面内链接触发系统任意程序或本地文件执行。
fn navigation_action(url: &tauri::Url, origin: Option<&WebuiOrigin>) -> LinkAction {
    if is_shell_internal_url(url) {
        return LinkAction::StayInWebview;
    }
    if origin.is_some_and(|origin| is_launched_webui(url, origin)) {
        return LinkAction::StayInWebview;
    }
    if is_allowed_external_scheme(url) {
        LinkAction::OpenExternal
    } else {
        LinkAction::Block
    }
}

/// Markdown 链接带 `target="_blank"`，走新窗口而不是顶层导航。
/// 除 Tauri 虚拟地址外，仅 `http`/`https` 允许交给系统浏览器，其余协议一律拦截。
fn new_window_action(url: &tauri::Url) -> LinkAction {
    if is_shell_internal_url(url) {
        LinkAction::StayInWebview
    } else if is_allowed_external_scheme(url) {
        LinkAction::OpenExternal
    } else {
        LinkAction::Block
    }
}

fn remember_webui_origin(slot: &Mutex<Option<WebuiOrigin>>, url: &str) {
    remember_webui_origin_with_lock(slot, url, false);
}

fn remember_webui_origin_with_lock(
    slot: &Mutex<Option<WebuiOrigin>>,
    url: &str,
    clear_token: bool,
) {
    let Ok(parsed) = url.parse::<tauri::Url>() else {
        return;
    };
    let (Some(host), Some(port)) = (parsed.host_str(), parsed.port()) else {
        return;
    };
    let token = if clear_token {
        None
    } else {
        parsed
            .query_pairs()
            .find(|(k, _)| k == "token")
            .map(|(_, v)| v.into_owned())
            .filter(|v| !v.is_empty())
    };
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let preserved_token = if clear_token {
        None
    } else {
        guard
            .as_ref()
            .filter(|prev| prev.port == port && prev.host.eq_ignore_ascii_case(host))
            .and_then(|prev| prev.token.clone())
    };
    *guard = Some(WebuiOrigin {
        host: host.to_string(),
        port,
        token: token.or(preserved_token),
    });
}

/// Quiet only while the native window is in front. Minimized stays away even
/// if the webview still reports itself focused.
fn host_window_away(minimized: bool, focused: bool) -> bool {
    minimized || !focused
}

fn read_host_away(window: &tauri::WebviewWindow) -> Option<bool> {
    let minimized = window.is_minimized().ok()?;
    let focused = window.is_focused().ok()?;
    Some(host_window_away(minimized, focused))
}

fn publish_host_away(window: &tauri::WebviewWindow, away: bool) {
    let _ = window.eval(format!(
        "window.__jeikcodeHostAway={away};window.dispatchEvent(new CustomEvent('jeikcode:host-away'));"
    ));
}

fn show_main_window(window: &tauri::WebviewWindow) {
    let was_minimized = window.is_minimized().unwrap_or(false);
    if was_minimized {
        let _ = window.unminimize();
    }
    let _ = window.show();
    let _ = window.set_focus();
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        #[link(name = "user32")]
        extern "system" {
            fn IsIconic(hWnd: *mut std::ffi::c_void) -> i32;
            fn ShowWindow(hWnd: *mut std::ffi::c_void, nCmdShow: i32) -> i32;
            fn GetForegroundWindow() -> *mut std::ffi::c_void;
            fn GetWindowThreadProcessId(
                hWnd: *mut std::ffi::c_void,
                lpdwProcessId: *mut u32,
            ) -> u32;
            fn AttachThreadInput(idAttach: u32, idAttachTo: u32, fAttach: i32) -> i32;
            fn BringWindowToTop(hWnd: *mut std::ffi::c_void) -> i32;
            fn SetForegroundWindow(hWnd: *mut std::ffi::c_void) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        unsafe {
            let h = hwnd.0 as *mut std::ffi::c_void;
            // 仅在真正最小化时使用 SW_RESTORE (9)，避免把原本最大化的窗口还原成小窗口。
            let cmd = if IsIconic(h) != 0 || was_minimized {
                9
            } else {
                5
            };
            ShowWindow(h, cmd);
            let fg = GetForegroundWindow();
            let fg_tid = if fg.is_null() {
                0
            } else {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            };
            let cur_tid = GetCurrentThreadId();
            let attached =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            BringWindowToTop(h);
            SetForegroundWindow(h);
            if attached {
                AttachThreadInput(cur_tid, fg_tid, 0);
            }
        }
    }
    publish_host_away(window, false);
}

fn hide_window_to_tray(window: &tauri::WebviewWindow) {
    let _ = window.hide();
    // 兜底直接调用 Win32 ShowWindow(SW_HIDE)：防止外部快捷方式曾直接操作 HWND 导致
    // tao 内部 WindowFlags::VISIBLE 标志位与真实窗口显隐状态失步而忽略 hide()。
    #[cfg(target_os = "windows")]
    if let Ok(hwnd) = window.hwnd() {
        #[link(name = "user32")]
        extern "system" {
            fn ShowWindow(hWnd: *mut std::ffi::c_void, nCmdShow: i32) -> i32;
        }
        unsafe {
            ShowWindow(hwnd.0 as *mut std::ffi::c_void, 0);
        }
    }
    publish_host_away(window, true);
}

/// Tray click / global shortcut: hide when already visible+focused, otherwise
/// warm-show the existing window (never rebuild the WebView).
fn toggle_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let is_visible = window.is_visible().unwrap_or(false);
    let is_minimized = window.is_minimized().unwrap_or(false);
    let is_focused = window.is_focused().unwrap_or(false);
    if is_visible && !is_minimized && is_focused {
        hide_window_to_tray(&window);
    } else {
        show_main_window(&window);
    }
}

fn send_desktop_shutdown(port: u16, token: Option<&str>) {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let auth_header = match token {
        Some(t) if !t.is_empty() => format!("Authorization: Bearer {t}\r\n"),
        _ => String::new(),
    };
    let req = format!(
        "POST /shutdown HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_header}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(req.as_bytes());
}

fn decode_chunked_http_body(raw: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    let mut out = Vec::new();
    loop {
        let rest = raw.get(pos..)?;
        let line_end = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&rest[..line_end]).ok()?;
        let size_hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_hex, 16).ok()?;
        pos += line_end + 2;
        if size == 0 {
            return Some(out);
        }
        let end = pos.checked_add(size)?;
        let chunk = raw.get(pos..end)?;
        out.extend_from_slice(chunk);
        pos = end;
        if raw.get(pos..pos + 2) != Some(b"\r\n") {
            return None;
        }
        pos += 2;
    }
}

fn extract_storage_busy_from_http_response(raw: &[u8]) -> bool {
    let Some(header_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]);
    let first_line = headers.lines().next().unwrap_or("");
    if !first_line.starts_with("HTTP/1.1 200") && !first_line.starts_with("HTTP/1.0 200") {
        return false;
    }
    let body_raw = &raw[header_end + 4..];
    let is_chunked = headers.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let owned;
    let body = if is_chunked {
        let Some(decoded) = decode_chunked_http_body(body_raw) else {
            return false;
        };
        owned = decoded;
        owned.as_slice()
    } else {
        body_raw
    };
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| {
            v.get("progress")
                .and_then(|p| p.get("busy"))
                .and_then(|b| b.as_bool())
        })
        .unwrap_or(false)
}

fn query_storage_migration_busy_http(port: u16, token: Option<&str>) -> bool {
    if port == 0 {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    let auth_header = match token {
        Some(t) if !t.is_empty() => format!("Authorization: Bearer {t}\r\n"),
        _ => String::new(),
    };
    let req = format!(
        "GET /api/system/storage-status HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_header}Connection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    const MAX_BYTES: usize = 64 * 1024;
    while buf.len() < MAX_BYTES {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
    }
    extract_storage_busy_from_http_response(&buf)
}

fn is_migration_busy_for_desktop(app: &tauri::AppHandle) -> bool {
    let marker_path = jeikcode_dir().join("data").join(".migration-busy");
    if let Ok(text) = std::fs::read_to_string(&marker_path) {
        if let Ok(marker_pid) = text.trim().parse::<u32>() {
            let child_pid = app.try_state::<ChildSlot>().and_then(|slot| {
                slot.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .map(std::process::Child::id)
            });
            if child_pid == Some(marker_pid) {
                return true;
            }
        }
    }
    let live_origin = app
        .try_state::<WebuiOriginSlot>()
        .and_then(|slot| slot.0.lock().unwrap_or_else(|e| e.into_inner()).clone());
    let (_host, cfg_port, cfg_token) = saved_webui_listen();
    let (port, token) = match live_origin {
        Some(origin) if origin.port > 0 => (origin.port, cfg_token.or(origin.token)),
        _ => (cfg_port, cfg_token),
    };
    query_storage_migration_busy_http(port, token.as_deref())
}

struct MigrationQuitTexts {
    title: &'static str,
    body: &'static str,
}

fn resolve_migration_quit_texts(lang_raw: &str) -> MigrationQuitTexts {
    let lang = lang_raw.trim().to_ascii_lowercase();
    if lang.starts_with("zh-tw")
        || lang.starts_with("zh-hk")
        || lang.starts_with("zh-mo")
        || lang.starts_with("zh-hant")
    {
        MigrationQuitTexts {
            title: "正在遷移工作階段，請勿退出",
            body: "目前正在遷移工作階段，如果退出可能會中斷升級或導致資料遺失。\n\n點擊「是」仍要退出，點擊「否」繼續在背景遷移。",
        }
    } else if lang.starts_with("zh") {
        MigrationQuitTexts {
            title: "正在迁移会话，请勿退出",
            body: "当前正在迁移会话，如果退出可能会中断升级或导致数据丢失。\n\n点击「是」仍要退出，点击「否」继续在后台迁移。",
        }
    } else if lang.starts_with("vi") {
        MigrationQuitTexts {
            title: "Đang di chuyển phiên, vui lòng không thoát",
            body: "Hiện đang di chuyển phiên. Nếu thoát ngay bây giờ có thể làm gián đoạn quá trình nâng cấp hoặc mất dữ liệu.\n\nChọn «Có» để vẫn thoát, hoặc «Không» để tiếp tục chạy nền.",
        }
    } else if lang.starts_with("ja") {
        MigrationQuitTexts {
            title: "セッション移行中です。終了しないでください",
            body: "現在セッションを移行しています。今終了するとアップグレードが中断されたり、データが失われたりする恐れがあります。\n\n「はい」で強制終了、「いいえ」で移行を続行します。",
        }
    } else if lang.starts_with("ko") {
        MigrationQuitTexts {
            title: "세션 마이그레이션 중입니다. 종료하지 마세요",
            body: "현재 세션을 마이그레이션하고 있습니다. 지금 종료하면 업그레이드가 중단되거나 데이터가 손실될 수 있습니다.\n\n「예」를 누르면 강제 종료하고, 「아니요」를 누르면 계속 진행합니다.",
        }
    } else if lang.starts_with("ru") {
        MigrationQuitTexts {
            title: "Выполняется перенос сессий, не выходите",
            body: "Сейчас выполняется перенос сессий. Выход может прервать обновление или привести к потере данных.\n\nНажмите «Да», чтобы выйти всё равно, или «Нет», чтобы продолжить перенос.",
        }
    } else if lang.starts_with("fr") {
        MigrationQuitTexts {
            title: "Migration des sessions en cours",
            body: "Une migration des sessions est en cours. Quitter maintenant risque d’interrompre la mise à niveau ou d’entraîner une perte de données.\n\nCliquez sur « Oui » pour quitter quand même, ou sur « Non » pour continuer.",
        }
    } else if lang.starts_with("es") {
        MigrationQuitTexts {
            title: "Migración de sesiones en curso",
            body: "Actualmente hay una migración de sesiones en curso. Salir ahora puede interrumpir la actualización o provocar pérdida de datos.\n\nHaz clic en «Sí» para salir de todos modos o en «No» para continuar.",
        }
    } else if lang.starts_with("de") {
        MigrationQuitTexts {
            title: "Sitzungsmigration läuft",
            body: "Eine Sitzungsmigration läuft derzeit. Ein Beenden kann das Upgrade unterbrechen oder zu Datenverlust führen.\n\nWählen Sie „Ja“, um trotzdem zu beenden, oder „Nein“, um fortzufahren.",
        }
    } else if lang.starts_with("ar") {
        MigrationQuitTexts {
            title: "جاري نقل الجلسات، يُرجى عدم الإغلاق",
            body: "يتم حالياً نقل الجلسات. قد يؤدي الإغلاق الآن إلى مقاطعة الترقية أو فقدان البيانات.\n\nاختر «نعم» للإغلاق على أي حال، أو «لا» لمواصلة النقل.",
        }
    } else {
        MigrationQuitTexts {
            title: "Session migration in progress",
            body: "A session migration is currently running. Quitting now may interrupt the upgrade or cause data loss.\n\nClick Yes to quit anyway, or No to keep migrating in the background.",
        }
    }
}

fn confirm_quit_during_migration(
    app: &tauri::AppHandle,
    window: Option<&tauri::WebviewWindow>,
    restart: bool,
) {
    #[cfg(target_os = "windows")]
    {
        let _ = window;
        if MIGRATION_QUIT_PROMPT_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let texts = resolve_migration_quit_texts(&detect_user_language());
        let app_clone = app.clone();
        std::thread::spawn(move || {
            use std::os::windows::ffi::OsStrExt;

            #[link(name = "user32")]
            extern "system" {
                fn MessageBoxW(
                    hWnd: *mut std::ffi::c_void,
                    lpText: *const u16,
                    lpCaption: *const u16,
                    uType: u32,
                ) -> i32;
            }

            const MB_YESNO: u32 = 0x0000_0004;
            const MB_ICONWARNING: u32 = 0x0000_0030;
            const MB_DEFBUTTON2: u32 = 0x0000_0100;
            const MB_SETFOREGROUND: u32 = 0x0001_0000;
            const MB_TOPMOST: u32 = 0x0004_0000;
            const IDYES: i32 = 6;

            let wide_body: Vec<u16> = std::ffi::OsStr::new(texts.body)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let wide_title: Vec<u16> = std::ffi::OsStr::new(texts.title)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let result = unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    wide_body.as_ptr(),
                    wide_title.as_ptr(),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST,
                )
            };
            MIGRATION_QUIT_PROMPT_OPEN.store(false, Ordering::Release);
            if result == IDYES {
                terminate_managed_child(&app_clone);
                if restart {
                    restart_desktop_process(&app_clone);
                } else {
                    app_clone.exit(0);
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = restart;
        let target = window.cloned().or_else(|| app.get_webview_window("main"));
        if let Some(win) = target {
            show_main_window(&win);
            let _ = win.eval(
                "window.dispatchEvent(new CustomEvent('jeikcode:desktop:close_prompt', { detail: { migrationBusy: true } }));",
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn cleanup_desktop_owned_children_windows() {
    #[allow(non_snake_case)]
    #[repr(C)]
    struct ProcessEntry32W {
        dwSize: u32,
        cntUsage: u32,
        th32ProcessID: u32,
        th32DefaultHeapID: usize,
        th32ModuleID: u32,
        cntThreads: u32,
        th32ParentProcessID: u32,
        pcPriClassBase: i32,
        dwFlags: u32,
        szExeFile: [u16; 260],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> *mut std::ffi::c_void;
        fn Process32FirstW(hSnapshot: *mut std::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(hSnapshot: *mut std::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(
            dwDesiredAccess: u32,
            bInheritHandle: i32,
            dwProcessId: u32,
        ) -> *mut std::ffi::c_void;
        fn TerminateProcess(hProcess: *mut std::ffi::c_void, uExitCode: u32) -> i32;
        fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
    }

    let my_pid = std::process::id();
    const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
    const PROCESS_TERMINATE: u32 = 0x0001;

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot.is_null() || snapshot == -1isize as *mut std::ffi::c_void {
        return;
    }

    let mut entry = ProcessEntry32W {
        dwSize: std::mem::size_of::<ProcessEntry32W>() as u32,
        cntUsage: 0,
        th32ProcessID: 0,
        th32DefaultHeapID: 0,
        th32ModuleID: 0,
        cntThreads: 0,
        th32ParentProcessID: 0,
        pcPriClassBase: 0,
        dwFlags: 0,
        szExeFile: [0; 260],
    };

    if unsafe { Process32FirstW(snapshot, &mut entry) } != 0 {
        loop {
            if entry.th32ParentProcessID == my_pid && entry.th32ProcessID != my_pid {
                let name = String::from_utf16_lossy(&entry.szExeFile)
                    .trim_matches('\0')
                    .to_ascii_lowercase();
                if name.starts_with("jeikcode") || name.starts_with("cli-bin") {
                    let h_proc = unsafe { OpenProcess(PROCESS_TERMINATE, 0, entry.th32ProcessID) };
                    if !h_proc.is_null() {
                        unsafe {
                            TerminateProcess(h_proc, 1);
                            CloseHandle(h_proc);
                        }
                    }
                }
            }
            if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snapshot);
    }
}

fn terminate_managed_child(app: &tauri::AppHandle) {
    DESKTOP_SHUTTING_DOWN.store(true, Ordering::SeqCst);
    if let Some(slot) = app.try_state::<ChildSlot>() {
        let taken = slot.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut child) = taken {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    // 兜底 1：优先使用运行中子进程的 WebuiOriginSlot（含真实端口与临时/运行期 token），
    // 若尚未记录再回退读取配置文件中的端口，向 /shutdown 发送优雅关停请求
    let live_origin = app
        .try_state::<WebuiOriginSlot>()
        .and_then(|slot| slot.0.lock().unwrap_or_else(|e| e.into_inner()).clone());
    let (_host, cfg_port, cfg_token) = saved_webui_listen();
    let (port, token) = match live_origin {
        Some(origin) if origin.port > 0 => (origin.port, cfg_token.or(origin.token)),
        _ => (cfg_port, cfg_token),
    };
    if port > 0 {
        send_desktop_shutdown(port, token.as_deref());
    }
    // 兜底 2：在 Windows 上，强力清理属于本桌面壳 PID 的后台子进程，彻底消除改参数重启后脱离的孤儿子进程
    #[cfg(target_os = "windows")]
    cleanup_desktop_owned_children_windows();
}

fn restart_desktop_process(app: &tauri::AppHandle) -> ! {
    // Tauri restart 会继承当前命令行。用环境变量让新进程等待旧实例释放互斥体，
    // 避免带 --minimized 启动的托盘实例被单实例检查当成重复启动后直接退出
    std::env::set_var(DESKTOP_RESTART_ENV, "1");
    app.restart();
}

fn restart_desktop_app(app: &tauri::AppHandle) {
    if is_migration_busy_for_desktop(app) {
        let window = app.get_webview_window("main");
        confirm_quit_during_migration(app, window.as_ref(), true);
    } else {
        terminate_managed_child(app);
        restart_desktop_process(app);
    }
}

fn handle_desktop_shell_action(url: &tauri::Url, app: &tauri::AppHandle) -> bool {
    match url.path() {
        "/__desktop_action/hide_to_tray" => {
            if let Some(window) = app.get_webview_window("main") {
                hide_window_to_tray(&window);
            }
            true
        }
        "/__desktop_action/quit_app" => {
            terminate_managed_child(app);
            app.exit(0);
            true
        }
        "/__desktop_action/set_close_action" => {
            let action = url
                .query_pairs()
                .find(|(k, _)| k == "action")
                .map(|(_, v)| v.to_string())
                .unwrap_or_else(|| "ask".to_string());
            save_close_action(&action);
            true
        }
        // The shortcut recorder must be able to capture the currently registered
        // combo (and combos that collide with it). Suspend globally while the
        // field is recording; resume from the persisted value afterwards.
        "/__desktop_action/suspend_shortcut" => {
            let _ = app.global_shortcut().unregister_all();
            true
        }
        "/__desktop_action/resume_shortcut" => {
            let settings = load_shell_settings();
            apply_toggle_shortcut(app, &settings.toggle_shortcut);
            true
        }
        _ => false,
    }
}

/// The page's document.hidden / hasFocus miss a minimized WebView. Push the
/// native state so a selected session still notifies after minimize.
fn watch_host_presence(window: tauri::WebviewWindow) {
    let listener = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::Focused(_)) {
            return;
        }
        if let Some(away) = read_host_away(&listener) {
            publish_host_away(&listener, away);
        }
    });

    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let Some(away) = read_host_away(&window) else {
                break;
            };
            if last != Some(away) {
                publish_host_away(&window, away);
                last = Some(away);
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    });
}

/// `0.0.0.0` / `::` 是监听地址，浏览器打不开。打开前改成回环。
fn external_browser_url(url: &tauri::Url) -> String {
    let bare = url
        .host_str()
        .unwrap_or("")
        .trim_matches(|c| c == '[' || c == ']');
    if bare == "0.0.0.0" || bare == "::" {
        let mut rewritten = url.clone();
        if rewritten.set_host(Some("127.0.0.1")).is_ok() {
            return rewritten.to_string();
        }
    }
    url.to_string()
}

fn sanitize_external_browser_url(raw: &str) -> Option<String> {
    let parsed = tauri::Url::parse(raw.trim()).ok()?;
    if !is_allowed_external_scheme(&parsed) || is_shell_internal_url(&parsed) {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() || host.eq_ignore_ascii_case("tauri.localhost") {
        return None;
    }
    Some(parsed.as_str().to_string())
}

fn open_in_external_browser(url: &str) {
    let Some(safe_url) = sanitize_external_browser_url(url) else {
        return;
    };
    let url = safe_url.as_str();
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                lpOperation: *const u16,
                lpFile: *const u16,
                lpParameters: *const u16,
                lpDirectory: *const u16,
                nShowCmd: i32,
            ) -> isize;
        }

        fn wide(s: &str) -> Vec<u16> {
            OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        }

        let verb = wide("open");
        let file = wide(url);
        // SW_SHOWNORMAL = 1
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if rc > 32 {
            return;
        }
        // Fallback
        let _ = Command::new("explorer").arg(url).spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(url).spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = url;
    }
}

#[cfg(target_os = "windows")]
fn ensure_single_instance_windows(silent_start: bool, restarting: bool) -> bool {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lpMutexAttributes: *mut std::ffi::c_void,
            bInitialOwner: i32,
            lpName: *const u16,
        ) -> *mut std::ffi::c_void;
        fn CreateEventW(
            lpEventAttributes: *mut std::ffi::c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u16,
        ) -> *mut std::ffi::c_void;
        fn SetEvent(hEvent: *mut std::ffi::c_void) -> i32;
        fn WaitForSingleObject(hHandle: *mut std::ffi::c_void, dwMilliseconds: u32) -> u32;
        fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(dwProcessId: u32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let mutex_name = wide("Local\\JeikCode_Desktop_SingleInstance_Mutex");
    let event_name = wide("Local\\JeikCode_Desktop_Activate_Event");
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_ABANDONED_0: u32 = 0x0000_0080;
    const RESTART_MUTEX_WAIT_MS: u32 = 15_000;
    const ASFW_ANY: u32 = 0xFFFF_FFFF;

    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 1, mutex_name.as_ptr()) };
    if !handle.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if restarting {
            // Tauri 会先启动新进程再退出旧进程。等待旧进程释放互斥体后，
            // 当前句柄即可取得所有权并继续正常启动
            let wait_result = unsafe { WaitForSingleObject(handle, RESTART_MUTEX_WAIT_MS) };
            if wait_result == WAIT_OBJECT_0 || wait_result == WAIT_ABANDONED_0 {
                let _ = handle;
                return false;
            }
        }
        if silent_start {
            unsafe {
                CloseHandle(handle);
            }
            return true;
        }
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            // 触发激活命名事件，由主实例主线程规范执行窗口还原与激活，
            // 绝不在外部进程跨进程直接调用 ShowWindow 篡改 HWND 导致 tao 内部 WindowFlags 失步。
            let ev = CreateEventW(std::ptr::null_mut(), 0, 0, event_name.as_ptr());
            if !ev.is_null() {
                SetEvent(ev);
                CloseHandle(ev);
            }
            CloseHandle(handle);
        }
        return true;
    }
    // 保持互斥体句柄存活至主实例进程退出，确保单实例锁持续有效。
    let _ = handle;
    false
}

#[cfg(target_os = "windows")]
fn spawn_single_instance_activation_listener(window: tauri::WebviewWindow) {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(
            lpEventAttributes: *mut std::ffi::c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u16,
        ) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(hHandle: *mut std::ffi::c_void, dwMilliseconds: u32) -> u32;
        fn CloseHandle(hObject: *mut std::ffi::c_void) -> i32;
    }

    let event_name: Vec<u16> = std::ffi::OsStr::new("Local\\JeikCode_Desktop_Activate_Event")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let ev = unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, event_name.as_ptr()) };
    if ev.is_null() {
        return;
    }
    let ev_addr = ev as usize;
    let window_for_thread = window.clone();
    std::thread::spawn(move || {
        let handle = ev_addr as *mut std::ffi::c_void;
        const WAIT_OBJECT_0: u32 = 0;
        loop {
            if DESKTOP_SHUTTING_DOWN.load(Ordering::SeqCst) {
                break;
            }
            let rc = unsafe { WaitForSingleObject(handle, 400) };
            if rc == WAIT_OBJECT_0 {
                // 必须调度到主事件循环线程执行还原与聚焦，确保 tao 内部 WindowFlags::VISIBLE 100% 同步恢复
                let win = window_for_thread.clone();
                let _ = window_for_thread.run_on_main_thread(move || {
                    show_main_window(&win);
                });
            }
        }
        unsafe {
            CloseHandle(handle);
        }
    });
}

fn desktop_settings_path() -> PathBuf {
    jeikcode_dir().join("desktop-settings.json")
}

/// 以读-改-写方式原子更新 `desktop-settings.json` 指定字段，避免覆盖 daemon 或其他写者持有的字段。
fn patch_desktop_settings(mutate: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) {
    let path = desktop_settings_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut root = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    mutate(&mut root);
    let body = serde_json::to_string_pretty(&serde_json::Value::Object(root))
        .unwrap_or_else(|_| "{}".to_string());
    // Atomic replace so the daemon never reads a half-written document.
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Persist ONE field without clobbering the rest of `desktop-settings.json`.
///
/// The daemon owns `agent_mode_policy` / `agent_global_mode` in the same file.
/// The old native handler rewrote the whole document with only `close_action`,
/// so choosing "remember my choice" on the close prompt silently erased the
/// global Agent mode policy — the setting then snapped back after a refresh or
/// restart. Read-modify-write keeps native and daemon writers convergent.
fn save_close_action(action: &str) {
    patch_desktop_settings(|root| {
        root.insert(
            "close_action".to_string(),
            serde_json::Value::String(action.to_string()),
        );
    });
}

fn load_close_action() -> String {
    let Ok(text) = std::fs::read_to_string(desktop_settings_path()) else {
        return "ask".to_string();
    };
    #[derive(serde::Deserialize)]
    struct Settings {
        #[serde(default)]
        close_action: Option<String>,
    }
    serde_json::from_str::<Settings>(&text)
        .ok()
        .and_then(|s| s.close_action)
        .unwrap_or_else(|| "ask".to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ShellSettings {
    autostart: bool,
    toggle_shortcut: String,
    hide_taskbar_icon: bool,
}

impl Default for ShellSettings {
    fn default() -> Self {
        Self {
            autostart: false,
            toggle_shortcut: "Ctrl+Alt+J".to_string(),
            hide_taskbar_icon: false,
        }
    }
}

/// Read the OS-level fields; a missing/blank shortcut means "disabled".
///
/// A missing file is a meaningful "defaults" state, but a transient read or
/// parse failure is not: the watcher must keep the last applied snapshot
/// instead of flapping autostart/shortcut/taskbar on one bad tick.
fn load_shell_settings_opt() -> Option<ShellSettings> {
    let text = match std::fs::read_to_string(desktop_settings_path()) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(ShellSettings::default());
        }
        Err(_) => return None,
    };
    let root = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    let defaults = ShellSettings::default();
    Some(ShellSettings {
        autostart: root
            .get("autostart")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.autostart),
        toggle_shortcut: root
            .get("toggle_shortcut")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or(defaults.toggle_shortcut.as_str())
            .to_string(),
        hide_taskbar_icon: root
            .get("hide_taskbar_icon")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(defaults.hide_taskbar_icon),
    })
}

fn load_shell_settings() -> ShellSettings {
    load_shell_settings_opt().unwrap_or_default()
}

/// 生成 Windows 注册表自启命令行：可执行文件路径加双引号并固定附带 `--minimized`。
fn windows_autostart_command_line(exe_path: &Path) -> String {
    let raw = exe_path.to_string_lossy();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    format!("\"{clean}\" --minimized")
}

#[cfg(target_os = "windows")]
fn apply_autostart_windows_registry(enabled: bool) -> Result<(), String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    const HKEY_CURRENT_USER: isize = -2147483647i32 as isize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hKey: isize,
            lpSubKey: *const u16,
            Reserved: u32,
            lpClass: *const u16,
            dwOptions: u32,
            samDesired: u32,
            lpSecurityAttributes: *const std::ffi::c_void,
            phkResult: *mut isize,
            lpdwDisposition: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            hKey: isize,
            lpSubKey: *const u16,
            ulOptions: u32,
            samDesired: u32,
            phkResult: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            hKey: isize,
            lpValueName: *const u16,
            lpReserved: *mut u32,
            lpType: *mut u32,
            lpData: *mut u8,
            lpcbData: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            hKey: isize,
            lpValueName: *const u16,
            Reserved: u32,
            dwType: u32,
            lpData: *const u8,
            cbData: u32,
        ) -> i32;
        fn RegDeleteValueW(hKey: isize, lpValueName: *const u16) -> i32;
        fn RegCloseKey(hKey: isize) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = wide("JeikCode Desktop");

    if !enabled {
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("RegOpenKeyExW failed ({rc})"));
        }
        let del_rc = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
        unsafe {
            RegCloseKey(hkey);
        }
        if del_rc != ERROR_SUCCESS && del_rc != ERROR_FILE_NOT_FOUND {
            return Err(format!("RegDeleteValueW failed ({del_rc})"));
        }
        return Ok(());
    }

    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let expected = windows_autostart_command_line(&exe);

    let mut hkey: isize = 0;
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyExW failed ({rc})"));
    }

    let mut reg_type: u32 = 0;
    let mut byte_len: u32 = 0;
    let q_rc = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    let already_matches = if q_rc == ERROR_SUCCESS && reg_type == REG_SZ && byte_len >= 2 {
        let mut buf = vec![0u8; byte_len as usize];
        let q2_rc = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr(),
                &mut byte_len,
            )
        };
        if q2_rc == ERROR_SUCCESS {
            let u16s: Vec<u16> = buf[..byte_len as usize]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&v| v != 0)
                .collect();
            let current = std::ffi::OsString::from_wide(&u16s)
                .to_string_lossy()
                .into_owned();
            current == expected
        } else {
            false
        }
    } else {
        false
    };

    if already_matches {
        unsafe {
            RegCloseKey(hkey);
        }
        return Ok(());
    }

    let data = wide(&expected);
    let data_bytes: Vec<u8> = data.iter().flat_map(|v| v.to_le_bytes()).collect();
    let s_rc = unsafe {
        RegSetValueExW(
            hkey,
            value_name.as_ptr(),
            0,
            REG_SZ,
            data_bytes.as_ptr(),
            data_bytes.len() as u32,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if s_rc != ERROR_SUCCESS {
        return Err(format!("RegSetValueExW failed ({s_rc})"));
    }
    Ok(())
}

fn apply_autostart(app: &tauri::AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let _ = app;
        let exe =
            std::env::current_exe().map_err(|error| format!("current_exe failed: {error}"))?;
        windows_autostart::apply(enabled, &exe, apply_autostart_windows_registry)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let autolaunch = app.autolaunch();
        let current = autolaunch.is_enabled().unwrap_or(false);
        if enabled && !current {
            autolaunch
                .enable()
                .map_err(|error| format!("autolaunch enable failed: {error}"))
        } else if !enabled && current {
            autolaunch
                .disable()
                .map_err(|error| format!("autolaunch disable failed: {error}"))
        } else {
            Ok(())
        }
    }
}

fn apply_toggle_shortcut(app: &tauri::AppHandle, accelerator: &str) {
    let manager = app.global_shortcut();
    let trimmed = accelerator.trim();
    if trimmed.is_empty() {
        let _ = manager.unregister_all();
        return;
    }
    match trimmed.parse::<Shortcut>() {
        Ok(shortcut) => {
            // Parse first: an invalid edit must not tear down the working shortcut.
            let _ = manager.unregister_all();
            if let Err(error) = manager.register(shortcut) {
                eprintln!("[desktop] global shortcut registration failed ({trimmed}): {error}");
            }
        }
        Err(error) => {
            eprintln!("[desktop] invalid global shortcut `{trimmed}`: {error}");
        }
    }
}

/// Poll the shared settings file (saved by ANY WebUI instance via the daemon)
/// and apply OS-level changes. Autostart on Windows spawns `schtasks.exe`, so it
/// executes on this background thread instead of blocking the WebView2 UI thread;
/// failures revert `autostart` and record `autostart_error` so System Settings
/// never reports a false success.
fn watch_desktop_shell_settings(app: tauri::AppHandle, mut applied: ShellSettings) {
    std::thread::spawn(move || {
        let path = desktop_settings_path();
        // Skip the JSON read unless the watcher actually saw a write. The
        // daemon replaces the file atomically, so a changed mtime is a
        // reliable trigger and an idle app stays off the disk.
        let mut last = std::fs::metadata(&path)
            .and_then(|meta| meta.modified())
            .ok();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let current = std::fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .ok();
            if current == last {
                continue;
            }
            last = current;
            let Some(mut settings) = load_shell_settings_opt() else {
                // Transient read/parse failure: keep the last applied snapshot.
                continue;
            };
            if settings == applied {
                continue;
            }
            let previous = applied.clone();
            if settings.autostart != previous.autostart {
                #[cfg(target_os = "windows")]
                let autostart_res = apply_autostart(&app, settings.autostart);
                #[cfg(not(target_os = "windows"))]
                let autostart_res = {
                    let (tx, rx) = std::sync::mpsc::sync_channel(1);
                    let handle = app.clone();
                    let next_enabled = settings.autostart;
                    if app
                        .run_on_main_thread(move || {
                            let _ = tx.send(apply_autostart(&handle, next_enabled));
                        })
                        .is_err()
                    {
                        Err("failed to dispatch autostart on main thread".to_string())
                    } else {
                        rx.recv()
                            .unwrap_or_else(|e| Err(format!("autostart channel failed: {e}")))
                    }
                };
                match autostart_res {
                    Ok(()) => {
                        patch_desktop_settings(|root| {
                            root.remove("autostart_error");
                        });
                    }
                    Err(error) => {
                        eprintln!("[desktop] autostart apply failed: {error}");
                        patch_desktop_settings(|root| {
                            root.insert(
                                "autostart".to_string(),
                                serde_json::Value::Bool(previous.autostart),
                            );
                            root.insert(
                                "autostart_error".to_string(),
                                serde_json::Value::String(error),
                            );
                        });
                        settings.autostart = previous.autostart;
                    }
                }
                // 更新 mtime，防止本次写回 `autostart_error` 或回滚标志被下一轮轮询重复触发。
                last = std::fs::metadata(&path)
                    .and_then(|meta| meta.modified())
                    .ok();
            }
            applied = settings.clone();
            if settings.toggle_shortcut != previous.toggle_shortcut
                || settings.hide_taskbar_icon != previous.hide_taskbar_icon
            {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if settings.toggle_shortcut != previous.toggle_shortcut {
                        apply_toggle_shortcut(&handle, &settings.toggle_shortcut);
                    }
                    if settings.hide_taskbar_icon != previous.hide_taskbar_icon {
                        if let Some(window) = handle.get_webview_window("main") {
                            if let Err(error) = window.set_skip_taskbar(settings.hide_taskbar_icon)
                            {
                                eprintln!("[desktop] skip taskbar update failed: {error}");
                            }
                        }
                    }
                });
            }
        }
    });
}

/// 判断命令行参数是否包含静默启动到系统托盘的标志。
fn is_silent_start(args: impl IntoIterator<Item = impl AsRef<str>>) -> bool {
    args.into_iter().any(|arg| arg.as_ref() == "--minimized")
}

/// 判断环境变量是否允许启动多个桌面端实例（未设置时默认保持单实例）。
#[cfg(target_os = "windows")]
fn allow_multi_instance() -> bool {
    matches!(
        std::env::var("JEIKCODE_ALLOW_MULTI_INSTANCE")
            .ok()
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1") | Some("true") | Some("on")
    )
}

fn main() {
    let silent_start = is_silent_start(std::env::args().skip(1));
    let restarting = std::env::var(DESKTOP_RESTART_ENV).ok().as_deref() == Some("1");
    if restarting {
        // 只消费本次桌面端重启标记，避免后续托管子进程继承无关状态
        std::env::remove_var(DESKTOP_RESTART_ENV);
    }
    #[cfg(target_os = "windows")]
    let multi_instance = allow_multi_instance();
    #[cfg(target_os = "windows")]
    if !multi_instance && ensure_single_instance_windows(silent_start, restarting) {
        return;
    }

    let child = Mutex::new(None);
    let webui_origin_slot = Arc::new(Mutex::new(None));
    let desktop_trust_slot = Arc::new(Mutex::new(DesktopTrustRuntime::default()));
    tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        toggle_main_window(app);
                    }
                })
                .build(),
        )
        .manage(ChildSlot(child))
        .manage(WebuiOriginSlot(Arc::clone(&webui_origin_slot)))
        .manage(DesktopTrustSlot(Arc::clone(&desktop_trust_slot)))
        .manage(DroppedPathsSlot(Arc::new(Mutex::new(
            std::collections::VecDeque::new(),
        ))))
        .manage(PendingDesktopUpdate(tokio::sync::Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![
            desktop_shell_info,
            desktop_get_trusted_token,
            desktop_prepare_token_trust,
            desktop_commit_token_trust,
            desktop_revert_token_trust,
            desktop_read_dropped_file,
            terminal_check_status,
            terminal_install_cli,
            terminal_uninstall_cli,
            start_desktop_shell_update,
            install_desktop_shell_update,
        ])
        .setup(move |app| {
            let settings = load_shell_settings();
            let webui_origin = Arc::clone(&webui_origin_slot);
            let nav_origin = Arc::clone(&webui_origin);
            let nav_app_handle = app.handle().clone();
            let new_win_app_handle = app.handle().clone();
            let window_builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("JeikCode Desktop")
            .initialization_script(r#"
                (() => {
                    const start = () => {
                        const root = document.documentElement;
                        if (!root) return;
                        let last;
                        const sync = () => {
                            // No persisted choice yet => follow the OS. An explicit
                            // light/dark/system preference always wins.
                            const preference = root.getAttribute('data-theme-preference');
                            const theme = ['light', 'dark', 'system'].includes(preference)
                                ? preference : 'system';
                            if (theme === last) return;
                            last = theme;
                            // The WebUI (webui/src/settings.tsx) owns the `data-theme-preference`
                            // contract. Use the built-in window command so the capability's
                            // `core:window:allow-set-theme` permission covers remote origins too.
                            const invoke = window.__TAURI__?.core?.invoke ?? window.__TAURI_INTERNALS__?.invoke;
                            if (!invoke) return;
                            invoke('plugin:window|set_theme', { value: theme === 'system' ? null : theme }).catch(() => {
                                if (last === theme) last = undefined;
                            });
                        };
                        new MutationObserver(sync).observe(root, { attributes: true, attributeFilter: ['data-theme-preference'] });
                        sync();
                    };
                    if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start, { once: true });
                    else start();
                })();
            "#)
            .inner_size(1280.0, 800.0)
            .resizable(true)
            .skip_taskbar(settings.hide_taskbar_icon)
            // Autostart must never flash: the window is created hidden and only
            // shown for a normal (non `--minimized`) launch or a tray/shortcut
            // warm-open. The WebView still loads in the background either way.
            .visible(false)
            .on_navigation(move |url| {
                if handle_desktop_shell_action(url, &nav_app_handle) {
                    return false;
                }
                let action = {
                    let guard = nav_origin.lock().unwrap_or_else(|e| e.into_inner());
                    navigation_action(url, guard.as_ref())
                };
                match action {
                    LinkAction::StayInWebview => true,
                    LinkAction::OpenExternal => {
                        open_in_external_browser(&external_browser_url(url));
                        false
                    }
                    LinkAction::Block => false,
                }
            })
            .on_new_window(move |url, _features| {
                if handle_desktop_shell_action(&url, &new_win_app_handle) {
                    return tauri::webview::NewWindowResponse::Deny;
                }
                if new_window_action(&url) == LinkAction::OpenExternal {
                    open_in_external_browser(&external_browser_url(&url));
                }
                tauri::webview::NewWindowResponse::Deny
            });
            // Windows 上有两套原生放置目标，都会把「不是系统文件」的拖放写成 DROPEFFECT_NONE，
            // 光标就是禁止。disable_drag_drop_handler / tauri.conf.json 的 dragDropEnabled
            // 只卸 WebView2 那一套；窗口自己的 FileDropHandler 还在，应用内拖文件树、标签照样被禁。
            // 两套都关掉，拖放才进页面里的 HTML5。
            #[cfg(target_os = "windows")]
            let window_builder = window_builder.disable_drag_drop_handler().drag_and_drop(false);
            let window = window_builder.build()?;
            if !silent_start {
                let _ = window.show();
            }

            #[cfg(target_os = "windows")]
            if !multi_instance {
                spawn_single_instance_activation_listener(window.clone());
            }

            watch_host_presence(window.clone());
            let drop_window = window.clone();
            let close_window = window.clone();
            let hide_window = window.clone();
            let app_handle_for_event = app.handle().clone();
            let app_handle_for_close = app.handle().clone();
            let app_handle_for_drop = app.handle().clone();

            let _ = window.listen("jeikcode:desktop:hide_to_tray", move |_| {
                hide_window_to_tray(&hide_window);
            });

            let _ = window.listen("jeikcode:desktop:quit_app", move |_| {
                terminate_managed_child(&app_handle_for_event);
                app_handle_for_event.exit(0);
            });

            let last_close_time = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10)));
            let last_close_for_event = Arc::clone(&last_close_time);

            // 窗口关闭拦截与 HTML5 拖放事件处理
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let action = load_close_action();
                    match action.as_str() {
                        "tray" => {
                            api.prevent_close();
                            hide_window_to_tray(&close_window);
                        }
                        "quit" => {
                            if is_migration_busy_for_desktop(&app_handle_for_close) {
                                api.prevent_close();
                                confirm_quit_during_migration(
                                    &app_handle_for_close,
                                    Some(&close_window),
                                    false,
                                );
                            } else {
                                terminate_managed_child(&app_handle_for_close);
                            }
                        }
                        _ => {
                            api.prevent_close();
                            // 连点容错兜底：若 1.2 秒内再次点击 X，说明弹窗未能正常捕获或用户强行关闭，立即最小化到托盘
                            let mut last = last_close_for_event
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            let now = Instant::now();
                            if now.duration_since(*last) < Duration::from_millis(1200) {
                                *last = now - Duration::from_secs(10);
                                hide_window_to_tray(&close_window);
                            } else {
                                *last = now;
                                let busy = is_migration_busy_for_desktop(&app_handle_for_close);
                                let _ = close_window.eval(format!(
                                    "window.dispatchEvent(new CustomEvent('jeikcode:desktop:close_prompt', {{ detail: {{ migrationBusy: {busy} }} }}));"
                                ));
                            }
                        }
                    }
                }
                if let tauri::WindowEvent::DragDrop(drop_event) = event {
                    if let tauri::DragDropEvent::Drop { paths, position } = drop_event {
                        let slot = app_handle_for_drop.state::<DroppedPathsSlot>();
                        record_dropped_paths(&slot.0, paths);
                        let scale = drop_window.scale_factor().unwrap_or(1.0).max(0.5);
                        let x = position.x / scale;
                        let y = position.y / scale;
                        let items: Vec<serde_json::Value> = paths
                            .iter()
                            .map(|path| {
                                let p_str = path.to_string_lossy().replace('\\', "/");
                                let name = path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| p_str.clone());
                                match std::fs::metadata(path) {
                                    Ok(meta) => serde_json::json!({
                                        "path": p_str,
                                        "name": name,
                                        "isDir": meta.is_dir(),
                                        "size": meta.len(),
                                        "permissionDenied": false,
                                    }),
                                    Err(e) => serde_json::json!({
                                        "path": p_str,
                                        "name": name,
                                        "isDir": false,
                                        "size": 0,
                                        "permissionDenied": e.kind() == std::io::ErrorKind::PermissionDenied,
                                    }),
                                }
                            })
                            .collect();
                        let detail = serde_json::json!({
                            "x": x,
                            "y": y,
                            "items": items,
                        });
                        if let Ok(detail_json) = serde_json::to_string(&detail) {
                            let script = format!(
                                "window.dispatchEvent(new CustomEvent('jeikcode:desktop:drop_paths', {{ detail: {detail_json} }}));"
                            );
                            let _ = drop_window.eval(&script);
                        }
                    }
                }
            });
            setup_system_tray(app).expect("初始化系统托盘图标失败");
            match apply_autostart(app.handle(), settings.autostart) {
                Ok(()) => {
                    patch_desktop_settings(|root| {
                        root.remove("autostart_error");
                    });
                }
                Err(error) => {
                    eprintln!("[desktop] autostart apply failed: {error}");
                    patch_desktop_settings(|root| {
                        root.insert(
                            "autostart_error".to_string(),
                            serde_json::Value::String(error),
                        );
                    });
                }
            }
            apply_toggle_shortcut(app.handle(), &settings.toggle_shortcut);
            watch_desktop_shell_settings(app.handle().clone(), settings);

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match start_webui(&handle) {
                    Ok((url, child, eof_rx, launch)) => {
                        if let Some(slot) = handle.try_state::<ChildSlot>() {
                            *slot.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                        }
                        // 必须先记下地址再导航，否则这次 WebUI 会被当成外链弹出浏览器。
                        // 若 Token 已被外部修改，则保留后台服务运行，但剥离 ?token= 强制停留在验证页。
                        let trust_path = desktop_trust_path();
                        let preparing = handle
                            .try_state::<DesktopTrustSlot>()
                            .and_then(|s| {
                                s.0.lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .preparing_sha256
                                    .clone()
                            });
                        let (launch_url, locked) =
                            resolve_desktop_launch_url(&url, &trust_path, preparing.as_deref());
                        remember_webui_origin_with_lock(&webui_origin, &launch_url, locked);
                        let _ = window.navigate(
                            launch_url
                                .parse()
                                .unwrap_or_else(|_| "about:blank".parse().expect("about:blank")),
                        );
                        supervise_webui(
                            handle.clone(),
                            window.clone(),
                            webui_origin.clone(),
                            eof_rx,
                            launch,
                        );
                    }
                    Err(err) => {
                        let text =
                            serde_json::to_string(&err).unwrap_or_else(|_| "\"启动失败\"".into());
                        let _ = window.eval(&format!(
                            "document.getElementById('status').textContent = {text}"
                        ));
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("启动 JeikCode Desktop 失败")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                terminate_managed_child(app);
            }
        });
}

struct TrayTexts {
    tooltip: &'static str,
    show_window: &'static str,
    restart: &'static str,
    quit: &'static str,
}

fn resolve_tray_texts() -> TrayTexts {
    let lang = detect_user_language();
    if lang.starts_with("zh") {
        TrayTexts {
            tooltip: "JeikCode",
            show_window: "显示主界面",
            restart: "重启",
            quit: "退出",
        }
    } else if lang.starts_with("vi") {
        TrayTexts {
            tooltip: "JeikCode",
            show_window: "Hiển thị giao diện",
            restart: "Khởi động lại",
            quit: "Thoát",
        }
    } else {
        TrayTexts {
            tooltip: "JeikCode",
            show_window: "Show Window",
            restart: "Restart",
            quit: "Quit",
        }
    }
}

fn detect_user_language() -> String {
    let config_path = jeikcode_dir().join("config.toml");
    if let Ok(content) = std::fs::read_to_string(&config_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("language") {
                let rest = rest.trim_start();
                if let Some(val) = rest.strip_prefix('=') {
                    let clean = val
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .trim()
                        .to_lowercase();
                    if !clean.is_empty() {
                        return clean;
                    }
                }
            }
        }
    }

    for var in ["JEIKCODE_LANGUAGE", "JEIKCODE_LANG", "LANG", "LC_ALL"] {
        if let Ok(val) = std::env::var(var) {
            let val = val.trim().to_lowercase();
            if !val.is_empty() {
                return val;
            }
        }
    }

    #[cfg(windows)]
    {
        if let Ok(hkcu) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
            .open_subkey("Control Panel\\International")
        {
            if let Ok(locale_name) = hkcu.get_value::<String, _>("LocaleName") {
                return locale_name.to_lowercase();
            }
        }
    }

    "en".to_string()
}

fn setup_system_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let texts = resolve_tray_texts();
    let show_item = MenuItemBuilder::with_id("show", texts.show_window).build(app)?;
    let restart_item = MenuItemBuilder::with_id("restart", texts.restart).build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", texts.quit).build(app)?;
    let menu = MenuBuilder::new(app)
        .item(&show_item)
        .item(&restart_item)
        .separator()
        .item(&quit_item)
        .build()?;

    let icon = app
        .default_window_icon()
        .cloned()
        .expect("未在 tauri.conf.json 中找到应用默认图标");

    let _tray = TrayIconBuilder::with_id("main-tray")
        .tooltip(texts.tooltip)
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    show_main_window(&window);
                }
            }
            "restart" => {
                restart_desktop_app(app);
            }
            "quit" => {
                if is_migration_busy_for_desktop(app) {
                    let win = app.get_webview_window("main");
                    confirm_quit_during_migration(app, win.as_ref(), false);
                } else {
                    terminate_managed_child(app);
                    app.exit(0);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                toggle_main_window(app);
            }
        })
        .build(app)?;

    Ok(())
}

struct ChildSlot(Mutex<Option<std::process::Child>>);

struct WebuiOriginSlot(Arc<Mutex<Option<WebuiOrigin>>>);

#[derive(Default)]
struct DesktopTrustRuntime {
    preparing_sha256: Option<String>,
}

struct DesktopTrustSlot(Arc<Mutex<DesktopTrustRuntime>>);

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct DesktopTokenTrust {
    #[serde(default)]
    trusted_token_sha256: Option<String>,
    #[serde(default)]
    pending_verify: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopTokenStatus {
    token: Option<String>,
    locked: bool,
    reason: Option<String>,
}

fn sha256_hex(input: &str) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = input.as_bytes().to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let off = i * 4;
            w[i] = u32::from_be_bytes([chunk[off], chunk[off + 1], chunk[off + 2], chunk[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

fn desktop_trust_path() -> PathBuf {
    jeikcode_dir()
        .join("runtime")
        .join("desktop-token-trust.json")
}

fn load_desktop_token_trust(path: &Path) -> Option<DesktopTokenTrust> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_desktop_token_trust_atomic(path: &Path, trust: &DesktopTokenTrust) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(body) = serde_json::to_string_pretty(trust) else {
        return;
    };
    let tmp = path.with_file_name(format!(".desktop-token-trust.{}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        use std::io::Write as _;
        file.write_all(body.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        file.sync_data()
    })();
    if write_res.is_ok() {
        #[cfg(windows)]
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::rename(&tmp, path);
        }
        #[cfg(not(windows))]
        let _ = std::fs::rename(&tmp, path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn is_token_trusted_against(
    trust: &DesktopTokenTrust,
    preparing_sha256: Option<&str>,
    candidate_token: &str,
) -> bool {
    let cand = sha256_hex(candidate_token.trim());
    if preparing_sha256 == Some(cand.as_str()) {
        return true;
    }
    if trust.pending_verify {
        return false;
    }
    trust.trusted_token_sha256.as_deref() == Some(cand.as_str())
}

fn strip_token_query_param(url: &str) -> String {
    let Ok(mut parsed) = url.parse::<tauri::Url>() else {
        return url.to_string();
    };
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != "token")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept.is_empty() {
        parsed.set_query(None);
    } else {
        let mut pairs = parsed.query_pairs_mut();
        pairs.clear();
        for (k, v) in kept {
            pairs.append_pair(&k, &v);
        }
    }
    parsed.to_string()
}

fn resolve_desktop_launch_url(
    url: &str,
    trust_path: &Path,
    preparing_sha256: Option<&str>,
) -> (String, bool) {
    let token = url
        .parse::<tauri::Url>()
        .ok()
        .and_then(|parsed| {
            parsed
                .query_pairs()
                .find(|(k, _)| k == "token")
                .map(|(_, v)| v.into_owned())
        })
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    let Some(token) = token else {
        return (url.to_string(), false);
    };
    match load_desktop_token_trust(trust_path) {
        None => {
            let trust = DesktopTokenTrust {
                trusted_token_sha256: Some(sha256_hex(&token)),
                pending_verify: false,
            };
            save_desktop_token_trust_atomic(trust_path, &trust);
            (url.to_string(), false)
        }
        Some(mut trust) => {
            if is_token_trusted_against(&trust, preparing_sha256, &token) {
                (url.to_string(), false)
            } else {
                trust.pending_verify = true;
                save_desktop_token_trust_atomic(trust_path, &trust);
                (strip_token_query_param(url), true)
            }
        }
    }
}

#[tauri::command]
fn desktop_get_trusted_token(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<DesktopTokenStatus, String> {
    ensure_authorized_webview(&webview, &app)?;
    let (_, _, saved_token) = saved_webui_listen();
    let origin_slot = app.state::<WebuiOriginSlot>();
    let fallback_token = origin_slot
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|o| o.token.clone());
    let active_token = saved_token.or(fallback_token);
    let Some(active_token) = active_token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
    else {
        return Ok(DesktopTokenStatus {
            token: None,
            locked: false,
            reason: None,
        });
    };
    let trust_path = desktop_trust_path();
    let preparing = app
        .state::<DesktopTrustSlot>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .preparing_sha256
        .clone();
    let mut trust = load_desktop_token_trust(&trust_path).unwrap_or_else(|| {
        let initial = DesktopTokenTrust {
            trusted_token_sha256: Some(sha256_hex(&active_token)),
            pending_verify: false,
        };
        save_desktop_token_trust_atomic(&trust_path, &initial);
        initial
    });
    if is_token_trusted_against(&trust, preparing.as_deref(), &active_token) {
        if let Some(ref mut origin) = *origin_slot.0.lock().unwrap_or_else(|e| e.into_inner()) {
            origin.token = Some(active_token.clone());
        }
        Ok(DesktopTokenStatus {
            token: Some(active_token),
            locked: false,
            reason: None,
        })
    } else {
        if !trust.pending_verify {
            trust.pending_verify = true;
            save_desktop_token_trust_atomic(&trust_path, &trust);
        }
        if let Some(ref mut origin) = *origin_slot.0.lock().unwrap_or_else(|e| e.into_inner()) {
            origin.token = None;
        }
        Ok(DesktopTokenStatus {
            token: None,
            locked: true,
            reason: Some("external_change".to_string()),
        })
    }
}

#[tauri::command]
fn desktop_prepare_token_trust(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    token: String,
) -> Result<(), String> {
    ensure_authorized_webview(&webview, &app)?;
    let clean = token.trim();
    if clean.is_empty() {
        return Err("token is empty".to_string());
    }
    let trust_path = desktop_trust_path();
    if load_desktop_token_trust(&trust_path).is_some_and(|t| t.pending_verify) {
        return Err("desktop token verification required".to_string());
    }
    let trust_slot = app.state::<DesktopTrustSlot>();
    let mut guard = trust_slot.0.lock().unwrap_or_else(|e| e.into_inner());
    guard.preparing_sha256 = Some(sha256_hex(clean));
    Ok(())
}

#[tauri::command]
fn desktop_commit_token_trust(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    token: String,
) -> Result<(), String> {
    ensure_authorized_webview(&webview, &app)?;
    let clean = token.trim();
    if clean.is_empty() {
        return Err("token is empty".to_string());
    }
    let cand_hash = sha256_hex(clean);
    let (_, _, saved_token) = saved_webui_listen();
    let matches_saved = saved_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .is_some_and(|t| sha256_hex(t) == cand_hash);
    let trust_slot = app.state::<DesktopTrustSlot>();
    let matches_preparing = {
        let mut guard = trust_slot.0.lock().unwrap_or_else(|e| e.into_inner());
        let ok = guard.preparing_sha256.as_deref() == Some(cand_hash.as_str());
        if ok || matches_saved {
            guard.preparing_sha256 = None;
        }
        ok
    };
    if !matches_saved && !matches_preparing {
        return Err("token does not match active desktop service".to_string());
    }
    let trust = DesktopTokenTrust {
        trusted_token_sha256: Some(cand_hash),
        pending_verify: false,
    };
    save_desktop_token_trust_atomic(&desktop_trust_path(), &trust);
    if let Some(ref mut origin) = *app
        .state::<WebuiOriginSlot>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        origin.token = Some(clean.to_string());
    }
    Ok(())
}

#[tauri::command]
fn desktop_revert_token_trust(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<(), String> {
    ensure_authorized_webview(&webview, &app)?;
    let trust_slot = app.state::<DesktopTrustSlot>();
    trust_slot
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .preparing_sha256 = None;
    Ok(())
}

struct PendingDesktopUpdate(tokio::sync::Mutex<Option<(tauri_plugin_updater::Update, Vec<u8>)>>);

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopShellInfo {
    shell_version: String,
    bundle_type: String,
    updater_supported: bool,
    signed_updater_ready: bool,
}

fn detect_bundle_type() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "nsis"
    }
    #[cfg(target_os = "macos")]
    {
        "app"
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("APPIMAGE").is_some() {
            "appimage"
        } else {
            "deb"
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        "unknown"
    }
}

fn configured_updater_pubkey(app: &tauri::AppHandle) -> Option<String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|v| v.get("pubkey"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn authorized_webview_url(url: &tauri::Url, origin: Option<&WebuiOrigin>) -> bool {
    is_shell_internal_url(url) || origin.is_some_and(|o| is_launched_webui(url, o))
}

fn normalize_drop_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let stripped = raw
        .strip_prefix("//?/")
        .unwrap_or(&raw)
        .trim_end_matches('/');
    if stripped.is_empty() {
        raw
    } else if cfg!(target_os = "windows") {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_string()
    }
}

fn push_allowlist_entry(queue: &mut std::collections::VecDeque<PathBuf>, path: PathBuf) {
    let key = normalize_drop_key(&path);
    queue.retain(|existing| normalize_drop_key(existing) != key);
    queue.push_back(path);
    while queue.len() > MAX_DROPPED_ALLOWLIST {
        queue.pop_front();
    }
}

fn record_dropped_paths(slot: &Mutex<std::collections::VecDeque<PathBuf>>, paths: &[PathBuf]) {
    let mut queue = slot.lock().unwrap_or_else(|e| e.into_inner());
    for path in paths {
        push_allowlist_entry(&mut queue, path.clone());
        if let Ok(canon) = path.canonicalize() {
            push_allowlist_entry(&mut queue, canon);
        }
    }
}

fn is_dropped_path_allowed(
    slot: &Mutex<std::collections::VecDeque<PathBuf>>,
    requested: &Path,
) -> bool {
    let req_key = normalize_drop_key(requested);
    let canon_key = requested
        .canonicalize()
        .ok()
        .map(|p| normalize_drop_key(&p));
    let queue = slot.lock().unwrap_or_else(|e| e.into_inner());
    queue.iter().any(|entry| {
        let entry_key = normalize_drop_key(entry);
        entry_key == req_key || canon_key.as_deref() == Some(entry_key.as_str())
    })
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn guess_mime_from_ext(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("bmp") => "image/bmp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("txt" | "md" | "log" | "csv") => "text/plain",
        Some("json") => "application/json",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

#[tauri::command]
fn desktop_read_dropped_file(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    path: String,
) -> Result<DesktopDroppedFilePayload, String> {
    ensure_authorized_webview(&webview, &app)?;
    let requested = PathBuf::from(&path);
    let slot = app.state::<DroppedPathsSlot>();
    if !is_dropped_path_allowed(&slot.0, &requested) {
        return Err("not_allowed: path was not dropped in this session".to_string());
    }
    let meta = std::fs::metadata(&requested).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("permission_denied: {e}"),
        std::io::ErrorKind::NotFound => format!("not_found: {e}"),
        _ => format!("io_error: {e}"),
    })?;
    if !meta.is_file() {
        return Err("not_a_file: path is not a regular file".to_string());
    }
    if meta.len() > MAX_DESKTOP_DROP_IPC_BYTES {
        return Err(format!(
            "too_large:{}",
            MAX_DESKTOP_DROP_IPC_BYTES / (1024 * 1024)
        ));
    }
    let bytes = std::fs::read(&requested).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => format!("permission_denied: {e}"),
        std::io::ErrorKind::NotFound => format!("not_found: {e}"),
        _ => format!("io_error: {e}"),
    })?;
    let name = requested
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("upload.bin")
        .to_string();
    Ok(DesktopDroppedFilePayload {
        mime: guess_mime_from_ext(&requested).to_string(),
        size: bytes.len() as u64,
        base64: encode_base64(&bytes),
        name,
    })
}

fn ensure_authorized_webview(
    webview: &tauri::Webview,
    app: &tauri::AppHandle,
) -> Result<(), String> {
    let url = webview
        .url()
        .map_err(|e| format!("无法获取当前窗口地址: {e}"))?;
    let slot = app.state::<WebuiOriginSlot>();
    let guard = slot.0.lock().unwrap_or_else(|e| e.into_inner());
    if authorized_webview_url(&url, guard.as_ref()) {
        Ok(())
    } else {
        Err("仅允许当前托管的本地 WebUI 窗口调用桌面更新命令".to_string())
    }
}

fn compare_shell_versions(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> (Vec<u64>, Option<Vec<String>>) {
        let clean = v.trim().trim_start_matches('v').trim_start_matches('V');
        if let Some((main_part, pre_part)) = clean.split_once('-') {
            let nums: Vec<u64> = main_part
                .split('.')
                .filter_map(|s| s.parse::<u64>().ok())
                .collect();
            let pre = pre_part
                .split('.')
                .map(|s| s.to_ascii_lowercase())
                .collect();
            (nums, Some(pre))
        } else {
            let nums: Vec<u64> = clean
                .split('.')
                .filter_map(|s| s.parse::<u64>().ok())
                .collect();
            (nums, None)
        }
    };
    let (l_nums, l_pre) = parse(latest);
    let (c_nums, c_pre) = parse(current);
    for i in 0..l_nums.len().max(c_nums.len()) {
        let l = l_nums.get(i).copied().unwrap_or(0);
        let c = c_nums.get(i).copied().unwrap_or(0);
        if l != c {
            return l > c;
        }
    }
    match (l_pre, c_pre) {
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => false,
        (Some(lp), Some(cp)) => {
            for i in 0..lp.len().max(cp.len()) {
                match (lp.get(i), cp.get(i)) {
                    (None, Some(_)) => return false,
                    (Some(_), None) => return true,
                    (Some(a), Some(b)) if a != b => {
                        return match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(na), Ok(nb)) => na > nb,
                            (Ok(_), Err(_)) => false,
                            (Err(_), Ok(_)) => true,
                            (Err(_), Err(_)) => a > b,
                        };
                    }
                    _ => {}
                }
            }
            false
        }
    }
}

fn resolve_proxy_url(explicit: Option<String>) -> Option<url::Url> {
    let candidate = explicit
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            for key in [
                "HTTPS_PROXY",
                "https_proxy",
                "ALL_PROXY",
                "all_proxy",
                "HTTP_PROXY",
                "http_proxy",
            ] {
                if let Ok(val) = std::env::var(key) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            None
        })?;
    let normalized = if candidate.contains("://") {
        candidate
    } else {
        format!("http://{candidate}")
    };
    url::Url::parse(&normalized).ok()
}

fn emit_desktop_update_event(app: &tauri::AppHandle, payload: serde_json::Value) {
    if let Some(window) = app.get_webview_window("main") {
        let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
        let _ = window.eval(format!(
            "window.dispatchEvent(new CustomEvent('jeikcode:desktop:update_progress', {{ detail: {json} }}));"
        ));
    }
}

#[tauri::command]
fn desktop_shell_info(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<DesktopShellInfo, String> {
    ensure_authorized_webview(&webview, &app)?;
    let bundle = detect_bundle_type();
    Ok(DesktopShellInfo {
        shell_version: env!("CARGO_PKG_VERSION").to_string(),
        bundle_type: bundle.to_string(),
        updater_supported: bundle != "deb" && bundle != "unknown",
        signed_updater_ready: configured_updater_pubkey(&app).is_some(),
    })
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalInstallOptions {
    #[serde(default)]
    replace: bool,
    #[serde(default = "default_true")]
    ensure_path: bool,
    #[serde(default)]
    path_only: bool,
}

fn default_true() -> bool {
    true
}

fn run_bundle_cli_json(cli: &Path, args: &[&str]) -> Result<serde_json::Value, String> {
    let mut cmd = Command::new(cli);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    suppress_console(&mut cmd);
    let output = cmd.output().map_err(|e| format!("无法运行内置 CLI: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
        return Ok(value);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "内置 CLI 返回异常（{}）：{}{}",
        output.status,
        stdout.trim(),
        stderr.trim()
    ))
}

#[tauri::command]
async fn terminal_check_status(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<serde_json::Value, String> {
    ensure_authorized_webview(&webview, &app)?;
    let cli = bundled_cli(&app).ok_or_else(|| "安装包中缺少内置 CLI".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut val = run_bundle_cli_json(&cli, &["self", "status", "--json"])?;
        if let Some(obj) = val.as_object_mut() {
            if let Ok(exe) = std::env::current_exe() {
                obj.insert(
                    "desktop_app".to_string(),
                    serde_json::json!({
                        "path": exe.display().to_string(),
                        "version": env!("CARGO_PKG_VERSION"),
                    }),
                );
            }
        }
        Ok(val)
    })
    .await
    .map_err(|e| format!("终端检查任务失败: {e}"))?
}

#[tauri::command]
async fn terminal_install_cli(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    options: TerminalInstallOptions,
) -> Result<serde_json::Value, String> {
    ensure_authorized_webview(&webview, &app)?;
    let cli = bundled_cli(&app).ok_or_else(|| "安装包中缺少内置 CLI".to_string())?;
    let mut args: Vec<&str> = vec!["self", "install-cli", "--json"];
    if options.replace {
        args.push("--replace");
    }
    if !options.ensure_path {
        args.push("--no-ensure-path");
    }
    if options.path_only {
        args.push("--path-only");
    }
    tauri::async_runtime::spawn_blocking(move || run_bundle_cli_json(&cli, &args))
        .await
        .map_err(|e| format!("终端安装任务失败: {e}"))?
}

#[tauri::command]
async fn terminal_uninstall_cli(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<serde_json::Value, String> {
    ensure_authorized_webview(&webview, &app)?;
    let cli = bundled_cli(&app).ok_or_else(|| "安装包中缺少内置 CLI".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        run_bundle_cli_json(&cli, &["self", "uninstall-cli", "--json"])
    })
    .await
    .map_err(|e| format!("终端卸载任务失败: {e}"))?
}

#[tauri::command]
async fn start_desktop_shell_update(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    endpoint: String,
    proxy: Option<String>,
) -> Result<String, String> {
    ensure_authorized_webview(&webview, &app)?;
    let Some(pubkey) = configured_updater_pubkey(&app) else {
        return Err("updater_unsigned".to_string());
    };
    let url = url::Url::parse(endpoint.trim())
        .map_err(|e| format!("无效的桌面更新清单地址 '{}': {e}", endpoint))?;

    let mut builder = webview
        .updater_builder()
        .pubkey(pubkey)
        .endpoints(vec![url])
        .map_err(|e| e.to_string())?;
    if let Some(proxy_url) = resolve_proxy_url(proxy) {
        builder = builder.proxy(proxy_url);
    }

    let app_for_exit = app.clone();
    builder = builder
        .version_comparator(|current, release| {
            compare_shell_versions(&release.version.to_string(), &current.to_string())
        })
        .on_before_exit(move || {
            // 安装器接管前优雅停掉托管的 jeikcode 子进程并释放端口，避免阻塞或误触发崩溃自愈
            terminate_managed_child(&app_for_exit);
            app_for_exit.cleanup_before_exit();
        });

    let updater = builder
        .build()
        .map_err(|e| format!("构建桌面更新器失败: {e}"))?;
    let Some(update) = updater
        .check()
        .await
        .map_err(|e| format!("检查桌面端更新失败: {e}"))?
    else {
        return Err("already_latest".to_string());
    };

    let target_version = update.version.clone();
    emit_desktop_update_event(
        &app,
        serde_json::json!({
            "status": "downloading",
            "progress": 0,
            "bytes": 0,
            "total": 0,
            "version": target_version,
        }),
    );

    let app_progress = app.clone();
    let app_finish = app.clone();
    let mut downloaded: u64 = 0;
    let mut last_pct: i32 = -1;
    let bytes = update
        .download(
            move |chunk_len, content_len| {
                downloaded = downloaded.saturating_add(chunk_len as u64);
                let total = content_len.unwrap_or(0);
                let pct = if total > 0 {
                    ((downloaded * 100) / total).min(100) as i32
                } else {
                    0
                };
                if pct != last_pct {
                    last_pct = pct;
                    emit_desktop_update_event(
                        &app_progress,
                        serde_json::json!({
                            "status": "downloading",
                            "progress": pct,
                            "bytes": downloaded,
                            "total": total,
                        }),
                    );
                }
            },
            move || {
                emit_desktop_update_event(
                    &app_finish,
                    serde_json::json!({
                        "status": "installing",
                        "progress": 100,
                    }),
                );
            },
        )
        .await
        .map_err(|e| {
            let msg = format!("下载或校验桌面端安装包失败: {e}");
            emit_desktop_update_event(
                &app,
                serde_json::json!({
                    "status": "error",
                    "progress": 0,
                    "error": msg,
                }),
            );
            msg
        })?;

    let pending = app.state::<PendingDesktopUpdate>();
    *pending.0.lock().await = Some((update, bytes));

    emit_desktop_update_event(
        &app,
        serde_json::json!({
            "status": "ready",
            "progress": 100,
            "version": target_version,
        }),
    );

    Ok(target_version)
}

#[tauri::command]
async fn install_desktop_shell_update(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<(), String> {
    ensure_authorized_webview(&webview, &app)?;
    let pending = app.state::<PendingDesktopUpdate>();
    let taken = pending.0.lock().await.take();
    let Some((update, bytes)) = taken else {
        return Err("没有已就绪的桌面端更新包".to_string());
    };

    // Windows NSIS 覆盖前需先释放托管子进程句柄；macOS/Linux 原生替换失败时应保留后端存活
    #[cfg(target_os = "windows")]
    terminate_managed_child(&app);

    update
        .install(&bytes)
        .map_err(|e| format!("安装桌面端更新失败: {e}"))?;

    #[cfg(not(target_os = "windows"))]
    terminate_managed_child(&app);

    // 统一走 restart_desktop_process，确保设置 JEIKCODE_DESKTOP_RESTART=1，
    // 避免带 --minimized 启动的托盘实例被单实例互斥体误判为重复启动
    restart_desktop_process(&app);
}

struct WebuiLaunch {
    bin: PathBuf,
    host: String,
    port: u16,
    token: String,
    home: PathBuf,
    bundled: Option<PathBuf>,
    signed_updater_ready: bool,
}

fn start_webui(
    app: &tauri::AppHandle,
) -> Result<
    (
        String,
        std::process::Child,
        std::sync::mpsc::Receiver<()>,
        WebuiLaunch,
    ),
    String,
> {
    let bundled = bundled_cli(app);
    let bin = resolve_desktop_cli(bundled.as_deref())?;
    let home = home_dir();
    let (host, port, saved_token) = saved_webui_listen();
    let token = saved_token.unwrap_or_else(|| mint_desktop_token(&host, port));
    let mut launch = WebuiLaunch {
        bin,
        host,
        port,
        token,
        home,
        bundled,
        signed_updater_ready: configured_updater_pubkey(app).is_some(),
    };
    let (url, child, eof_rx) = spawn_desktop_server(&launch, false, Duration::from_secs(90))?;
    let probe_port = url
        .parse::<tauri::Url>()
        .ok()
        .and_then(|parsed| parsed.port())
        .unwrap_or(launch.port);
    if probe_port != launch.port {
        launch.port = probe_port;
        let dir = jeikcode_dir();
        let _ = std::fs::create_dir_all(&dir);
        let body = format!(
            "{{\n  \"host\": \"{}\",\n  \"port\": {probe_port},\n  \"token\": \"{}\"\n}}\n",
            launch.host, launch.token
        );
        write_webui_listen_atomic(&dir, &body);
    }
    Ok((url, child, eof_rx, launch))
}

#[cfg(windows)]
fn assign_child_to_desktop_job(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(
            lpJobAttributes: *mut std::ffi::c_void,
            lpName: *const u16,
        ) -> *mut std::ffi::c_void;
        fn SetInformationJobObject(
            hJob: *mut std::ffi::c_void,
            JobObjectInfoClass: u32,
            lpJobObjectInfo: *const std::ffi::c_void,
            cbJobObjectInfoLength: u32,
        ) -> i32;
        fn AssignProcessToJobObject(
            hJob: *mut std::ffi::c_void,
            hProcess: *mut std::ffi::c_void,
        ) -> i32;
    }

    static JOB_HANDLE: OnceLock<usize> = OnceLock::new();
    let job_ptr = *JOB_HANDLE.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
        const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;

        let mut info = JobObjectExtendedLimitInformation::default();
        info.basic_limit_information.limit_flags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let _ = SetInformationJobObject(
            job,
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
        );
        job as usize
    });

    if job_ptr != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(
                job_ptr as *mut std::ffi::c_void,
                child.as_raw_handle() as *mut std::ffi::c_void,
            );
        }
    }
}

#[cfg(not(windows))]
fn assign_child_to_desktop_job(_child: &std::process::Child) {}

#[cfg(windows)]
fn system_session_shutting_down() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
    }
    const SM_SHUTTINGDOWN: i32 = 0x2000;
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

#[cfg(not(windows))]
fn system_session_shutting_down() -> bool {
    false
}

fn spawn_desktop_server(
    launch: &WebuiLaunch,
    exact_port: bool,
    url_timeout: Duration,
) -> Result<(String, std::process::Child, std::sync::mpsc::Receiver<()>), String> {
    // Windows 结束会话时后台进程可能先于桌面壳退出，此时不能触发自动恢复
    if DESKTOP_SHUTTING_DOWN.load(Ordering::SeqCst) || system_session_shutting_down() {
        return Err("桌面程序或系统会话正在关闭".into());
    }
    let mut cmd = Command::new(&launch.bin);
    cmd.arg("webui")
        .arg("--host")
        .arg(&launch.host)
        .arg("--port")
        .arg(launch.port.to_string())
        .arg("--no-open")
        .arg("--token")
        .arg(&launch.token);
    cmd.env("JEIKCODE_DESKTOP", "1");
    cmd.env("JEIKCODE_DESKTOP_MANAGED", "1");
    cmd.env("JEIKCODE_DESKTOP_PID", std::process::id().to_string());
    cmd.env("JEIKCODE_DESKTOP_VERSION", env!("CARGO_PKG_VERSION"));
    cmd.env("JEIKCODE_DESKTOP_BUNDLE", detect_bundle_type());
    cmd.env("JEIKCODE_DESKTOP_UPDATER", "1");
    cmd.env(
        "JEIKCODE_DESKTOP_UPDATER_SIGNED",
        if launch.signed_updater_ready {
            "1"
        } else {
            "0"
        },
    );
    if exact_port {
        // 与 jeikcode-updater 的同名变量一致：只绑定这个端口，不顺延，也不关闭别的进程。
        cmd.env("JEIKCODE_RESTART_EXACT_PORT", "1");
        cmd.env("JEIKCODE_RESTART_LISTEN_PORT", launch.port.to_string());
    }
    if let Some(ref bundled) = launch.bundled {
        cmd.env("JEIKCODE_DESKTOP_CLI_BIN", bundled);
    }
    // 开启 stdin 管道作为跨平台生命线（ChildSlot 持有 ChildStdin 写端；一旦桌面壳退出，
    // OS 内核立即关闭管道，子进程阻塞 read 瞬间收到 EOF 退出，0 轮询）。
    cmd.current_dir(&launch.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    suppress_console(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动 {}：{e}", launch.bin.display()))?;
    assign_child_to_desktop_job(&child);
    let stderr = child.stderr.take();
    let (url_result, eof_rx) = match stderr {
        Some(pipe) => read_url(pipe, url_timeout),
        None => {
            let (_tx, rx) = std::sync::mpsc::channel();
            (Ok(None), rx)
        }
    };
    let mut url = match url_result {
        Ok(Some(url)) => url,
        Ok(None) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("jeikcode webui 没有打印出地址".to_string());
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
    };
    if !url.contains("desktop=") {
        let separator = if url.contains('?') { "&" } else { "?" };
        url.push_str(&format!("{separator}desktop=1"));
    }
    // The process listens on 0.0.0.0. This window is on this computer, so it
    // opens 127.0.0.1. Other devices use the LAN addresses in the panel.
    url = window_url(&url);
    let probe_port = url
        .parse::<tauri::Url>()
        .ok()
        .and_then(|parsed| parsed.port())
        .unwrap_or(launch.port);
    let ready_deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < ready_deadline && !health_ready(probe_port) {
        std::thread::sleep(Duration::from_millis(40));
    }
    Ok((url, child, eof_rx))
}

/// 纯事件驱动的子进程监管（0 轮询、0 死循环）：
/// 线程平时完全阻塞在子进程 `stderr` 管道的内核 EOF 信号（`eof_rx.recv()`）上，0% CPU 占用；
/// 仅当子进程因「自更新升级」或「小地球修改端口/地址立即重启」以显式退出码 `75` 退出（或首次闪退自愈）时，
/// 才由桌面壳读取最新配置重新拉起并写回 `ChildSlot`，彻底消除状态失步与无限重启死循环。
fn supervise_webui(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    origin: Arc<Mutex<Option<WebuiOrigin>>>,
    mut eof_rx: std::sync::mpsc::Receiver<()>,
    mut launch: WebuiLaunch,
) {
    std::thread::spawn(move || {
        let mut crash_recovered = false;
        loop {
            // 阻塞等待当前子进程退出导致的管道 EOF 事件（0 轮询）
            let _ = eof_rx.recv();
            if DESKTOP_SHUTTING_DOWN.load(Ordering::SeqCst) || system_session_shutting_down() {
                return;
            }
            let Some(exit_code) = reap_exited_child(&app) else {
                return;
            };
            if DESKTOP_SHUTTING_DOWN.load(Ordering::SeqCst) || system_session_shutting_down() {
                return;
            }
            if exit_code == Some(DESKTOP_INSTALLER_EXIT_CODE) {
                DESKTOP_SHUTTING_DOWN.store(true, Ordering::SeqCst);
                terminate_managed_child(&app);
                app.exit(0);
                return;
            }

            let intentional_restart = exit_code == Some(RESTART_REQUESTED_EXIT_CODE);
            if !intentional_restart {
                // 非主动请求重启的异常退出：仅允许最多一次自愈拉起，绝不陷入死循环
                if crash_recovered {
                    return;
                }
                crash_recovered = true;
            } else {
                // 主动重启成功后重置自愈计数
                crash_recovered = false;
            }

            // 动态读取最新配置与二进制路径，由桌面壳直接重新拉起并存入 ChildSlot
            let (latest_host, latest_port, latest_token) = saved_webui_listen();
            let effective_port = if latest_port != 0 {
                latest_port
            } else {
                launch.port
            };
            let effective_token = latest_token.unwrap_or_else(|| launch.token.clone());
            match resolve_desktop_cli(launch.bundled.as_deref()) {
                Ok(bin) => launch.bin = bin,
                // 解析失败时保留上一次可用路径再试一次；真正失效会在 spawn 处报错并结束监管循环。
                Err(err) => eprintln!("[desktop] {err}"),
            }
            launch.host = latest_host;
            launch.port = effective_port;
            launch.token = effective_token;

            let spawned = if intentional_restart {
                // 原地重启交接：锁定原端口并支持退避重试，绝不随意误判漂移端口导致异地失联
                let mut res = spawn_desktop_server(&launch, true, Duration::from_secs(30));
                for _ in 0..3 {
                    if res.is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(400));
                    res = spawn_desktop_server(&launch, true, Duration::from_secs(30));
                }
                res
            } else {
                spawn_desktop_server(&launch, true, Duration::from_secs(30))
                    .or_else(|_| spawn_desktop_server(&launch, false, Duration::from_secs(30)))
            };

            match spawned {
                Ok((next_url, child, next_eof_rx)) => {
                    let probe_port = next_url
                        .parse::<tauri::Url>()
                        .ok()
                        .and_then(|parsed| parsed.port())
                        .unwrap_or(launch.port);
                    if probe_port != launch.port {
                        launch.port = probe_port;
                        let dir = jeikcode_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        let body = format!(
                            "{{\n  \"host\": \"{}\",\n  \"port\": {probe_port},\n  \"token\": \"{}\"\n}}\n",
                            launch.host,
                            launch.token
                        );
                        write_webui_listen_atomic(&dir, &body);
                    }
                    if let Some(slot) = app.try_state::<ChildSlot>() {
                        *slot.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                    }
                    eof_rx = next_eof_rx;
                    open_webui_in_shell(&app, &window, &origin, &next_url);
                }
                Err(err) => {
                    let text =
                        serde_json::to_string(&err).unwrap_or_else(|_| "\"重启失败\"".into());
                    let _ = window.eval(&format!(
                        "var status = document.getElementById('status'); if (status) status.textContent = {text};"
                    ));
                    return;
                }
            }
        }
    });
}

fn reap_exited_child(app: &tauri::AppHandle) -> Option<Option<i32>> {
    let slot = app.try_state::<ChildSlot>()?;
    let mut child = slot
        .0
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()?;
    match child.wait() {
        Ok(status) => Some(status.code()),
        Err(_) => Some(None),
    }
}

#[allow(dead_code)]
fn wait_until_health(port: u16, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if DESKTOP_SHUTTING_DOWN.load(Ordering::SeqCst) {
            return false;
        }
        if health_ready(port) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    false
}

fn open_webui_in_shell(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
    origin: &Mutex<Option<WebuiOrigin>>,
    url: &str,
) {
    let preparing = app.try_state::<DesktopTrustSlot>().and_then(|s| {
        s.0.lock()
            .unwrap_or_else(|e| e.into_inner())
            .preparing_sha256
            .clone()
    });
    let (launch_url, locked) =
        resolve_desktop_launch_url(url, &desktop_trust_path(), preparing.as_deref());
    remember_webui_origin_with_lock(origin, &launch_url, locked);
    if let Ok(parsed) = launch_url.parse() {
        let _ = window.navigate(parsed);
    }
}

/// Keep the printed launch address, but open this computer through loopback.
fn window_url(url: &str) -> String {
    let Ok(mut parsed) = url.parse::<tauri::Url>() else {
        return url.to_string();
    };
    let Some(host) = parsed.host_str() else {
        return url.to_string();
    };
    if is_loopback_host(host) {
        return parsed.to_string();
    }
    if parsed.set_host(Some("127.0.0.1")).is_ok() {
        parsed.to_string()
    } else {
        url.to_string()
    }
}

fn bundled_cli(app: &tauri::AppHandle) -> Option<PathBuf> {
    let exe_name = cli_file_name();
    // 1. app.path().resource_dir() 及其 resources 子目录
    if let Ok(dir) = app.path().resource_dir() {
        for candidate in [
            dir.join(exe_name),
            dir.join("resources").join(exe_name),
            dir.join("cli-bin"),
            dir.join("resources").join("cli-bin"),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // 2. 当前运行 exe (jeikcode-desktop.exe) 自身所在目录及其 resources 子目录
    if let Ok(current) = std::env::current_exe() {
        if let Some(parent) = current.parent() {
            for candidate in [
                parent.join(exe_name),
                parent.join("resources").join(exe_name),
                parent.join("cli-bin"),
                parent.join("resources").join("cli-bin"),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn read_url(
    pipe: impl std::io::Read + Send + 'static,
    timeout: Duration,
) -> (
    Result<Option<String>, String>,
    std::sync::mpsc::Receiver<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let (eof_tx, eof_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut pending = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    pending.push_str(&line);
                    if let Some(url) = extract_webui_url(&pending) {
                        let _ = tx.send(url);
                        // Dropping stderr here closes the pipe. A later write
                        // then panics twice and aborts the child, so the
                        // window sees connection refused. Drain until exit.
                        let mut extra = String::new();
                        loop {
                            extra.clear();
                            match reader.read_line(&mut extra) {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {}
                            }
                        }
                        break;
                    }
                }
            }
        }
        // 子进程已退出，stderr 管道关闭（EOF），立即事件通知 supervise_webui
        let _ = eof_tx.send(());
    });
    let res = match rx.recv_timeout(timeout) {
        Ok(url) => Ok(Some(url)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err("等待 WebUI 启动超时".into()),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(None),
    };
    (res, eof_rx)
}

pub fn extract_webui_url(text: &str) -> Option<String> {
    let mut offset = 0usize;
    while let Some(slice) = text.get(offset..) {
        let Some(rel_start) = [slice.find("http://"), slice.find("https://")]
            .into_iter()
            .flatten()
            .min()
        else {
            break;
        };
        let abs_start = offset + rel_start;
        let rest = &text[abs_start..];
        let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        let candidate =
            rest[..end].trim_end_matches(|c: char| matches!(c, ')' | '。' | '，' | '"' | '\''));
        if let Ok(parsed) = tauri::Url::parse(candidate) {
            if parsed
                .query_pairs()
                .any(|(k, v)| k == "token" && !v.is_empty())
            {
                return Some(candidate.to_string());
            }
        }
        offset = abs_start + 4;
    }
    None
}

fn health_ready(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
    if stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 80];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200")
}

fn write_webui_listen_atomic(dir: &Path, body: &str) {
    let runtime_dir = dir.join("runtime");
    let _ = std::fs::create_dir_all(&runtime_dir);
    let path = runtime_dir.join("webui-listen.json");
    let tmp = runtime_dir.join(format!(".webui-listen.{}.tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        use std::io::Write as _;
        file.write_all(body.as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        file.sync_data()
    })();
    if write_res.is_ok() {
        #[cfg(windows)]
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::rename(&tmp, &path);
        }
        #[cfg(not(windows))]
        let _ = std::fs::rename(&tmp, &path);
    }
    let _ = std::fs::remove_file(&tmp);
}

fn mint_desktop_token(host: &str, port: u16) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let token = format!("sk-{:x}-{:x}", std::process::id(), nanos);
    let dir = jeikcode_dir();
    let body =
        format!("{{\n  \"host\": \"{host}\",\n  \"port\": {port},\n  \"token\": \"{token}\"\n}}\n");
    write_webui_listen_atomic(&dir, &body);
    token
}

/// 只解析要启动的 CLI 路径，不做任何文件删除或 PATH 修改。
///
/// 安装位置的所有权归安装器所有：`~/.local/bin` 是 install.sh / install.ps1
/// 的官方目标，Desktop 无权把它当成“遗留目录”清理。
fn resolve_desktop_cli(bundled: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(src) = bundled {
        set_executable(src);
        return Ok(src.to_path_buf());
    }

    // 便携布局 / 开发环境：优先使用桌面壳自身目录内的 CLI，仍不触碰用户安装目录。
    let name = cli_file_name();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            for candidate in [
                parent.join(name),
                parent.join("resources").join(name),
                parent.join("cli-bin"),
                parent.join("resources").join("cli-bin"),
            ] {
                if candidate.is_file() {
                    set_executable(&candidate);
                    return Ok(candidate);
                }
            }
        }
    }

    // release 安装包必须带内置 CLI。静默落到 PATH 可能启动到用户旧版 CLI，
    // 造成版本错配（Desktop 传的新参数/环境变量旧 CLI 不认）；debug 构建保留 PATH 兜底便于开发。
    if cfg!(debug_assertions) {
        Ok(PathBuf::from(name))
    } else {
        Err(format!(
            "安装包中缺少内置 CLI（{name}），请重新安装 JeikCode Desktop"
        ))
    }
}

fn cli_file_name() -> &'static str {
    if cfg!(windows) {
        "jeikcode.exe"
    } else {
        "jeikcode"
    }
}

const DEFAULT_LISTEN_HOST: &str = "127.0.0.1";
const WEBUI_DEFAULT_PORT: u16 = 13457;

/// `~/.jeikcode/runtime/webui-listen.json` written by the remote-access panel
/// (with legacy fallback read from `~/.jeikcode/webui-listen.json`).
/// Defaults to 127.0.0.1 and port 13457; supports user customized host (e.g. 0.0.0.0).
fn saved_webui_listen() -> (String, u16, Option<String>) {
    let dir = jeikcode_dir();
    let runtime_path = dir.join("runtime").join("webui-listen.json");
    let text = std::fs::read_to_string(&runtime_path)
        .or_else(|_| std::fs::read_to_string(dir.join("webui-listen.json")));
    let Ok(text) = text else {
        return (DEFAULT_LISTEN_HOST.to_string(), WEBUI_DEFAULT_PORT, None);
    };
    parse_webui_listen(&text)
}

fn parse_webui_listen(text: &str) -> (String, u16, Option<String>) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return (DEFAULT_LISTEN_HOST.to_string(), WEBUI_DEFAULT_PORT, None);
    };
    let host = value
        .get("host")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| DEFAULT_LISTEN_HOST.to_string());
    let port = value
        .get("port")
        .and_then(|item| item.as_u64())
        .and_then(|item| u16::try_from(item).ok())
        .filter(|item| *item != 0)
        .unwrap_or(WEBUI_DEFAULT_PORT);
    let token = value
        .get("token")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string);
    (host, port, token)
}

fn jeikcode_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("JEIKCODE_HOME") {
        if !home.is_empty() {
            return PathBuf::from(home);
        }
    }
    home_dir().join(".jeikcode")
}

fn home_dir() -> PathBuf {
    #[cfg(unix)]
    if let Some(sudo_user) = std::env::var_os("SUDO_USER").filter(|u| !u.is_empty() && u != "root")
    {
        let user = sudo_user.to_string_lossy();
        #[cfg(target_os = "macos")]
        let candidate = PathBuf::from("/Users").join(user.as_ref());
        #[cfg(not(target_os = "macos"))]
        let candidate = PathBuf::from("/home").join(user.as_ref());
        if candidate.is_dir() {
            return candidate;
        }
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn set_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
    let _ = path;
}

#[cfg(windows)]
fn suppress_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn suppress_console(_cmd: &mut Command) {}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use super::{
        external_browser_url, extract_webui_url, host_window_away, is_silent_start,
        navigation_action, new_window_action, parse_webui_listen, remember_webui_origin,
        resolve_desktop_cli, window_url, windows_autostart_command_line, LinkAction, WebuiOrigin,
    };

    fn parse_url(raw: &str) -> tauri::Url {
        raw.parse().unwrap()
    }

    #[test]
    fn recognizes_silent_start_arguments() {
        assert!(is_silent_start(["--minimized"]));
        assert!(is_silent_start([
            "--verbose",
            "--minimized",
            "--port=13457"
        ]));
        // 模拟 std::env::args().skip(1) 跳过 argv[0]，避免路径本身含 "--minimized" 时误判。
        let argv_with_flag_like_exe = [r"C:\tools\--minimized\jeikcode-desktop.exe"];
        assert!(!is_silent_start(
            argv_with_flag_like_exe.into_iter().skip(1)
        ));
        assert!(!is_silent_start(["--autostart"]));
        assert!(!is_silent_start(std::iter::empty::<&str>()));
        assert!(!is_silent_start(["--other"]));
    }

    #[test]
    fn resolve_desktop_cli_prefers_bundled() {
        let dummy = std::path::Path::new("dummy-bundled-path");
        let resolved = resolve_desktop_cli(Some(dummy)).expect("bundled CLI should resolve");
        assert_eq!(resolved, dummy);
    }

    fn origin(host: &str, port: u16) -> WebuiOrigin {
        WebuiOrigin {
            host: host.to_string(),
            port,
            token: None,
        }
    }

    #[test]
    fn minimized_window_is_away_even_if_the_page_keeps_focus() {
        assert!(!host_window_away(false, true));
        assert!(host_window_away(true, true));
        assert!(host_window_away(true, false));
        assert!(host_window_away(false, false));
    }

    #[test]
    fn window_opens_loopback_when_the_launch_url_uses_a_lan_address() {
        assert_eq!(
            window_url("http://192.168.123.20:13457/?token=abc&desktop=1"),
            "http://127.0.0.1:13457/?token=abc&desktop=1"
        );
        assert_eq!(
            window_url("http://127.0.0.1:13457/?token=abc"),
            "http://127.0.0.1:13457/?token=abc"
        );
    }

    #[test]
    fn saved_listen_uses_the_port_and_token_and_ignores_a_blank_token() {
        assert_eq!(
            parse_webui_listen(r#"{"host":"0.0.0.0","port":4096,"token":"desk-token"}"#),
            ("0.0.0.0".to_string(), 4096, Some("desk-token".to_string()))
        );
        assert_eq!(
            parse_webui_listen(r#"{"port":0,"token":"  "}"#),
            ("127.0.0.1".to_string(), 13457, None)
        );
        assert_eq!(
            parse_webui_listen("not json"),
            ("127.0.0.1".to_string(), 13457, None)
        );
    }

    #[test]
    fn reads_token_url_from_webui_line() {
        let line = "webui 已启动：http://127.0.0.1:13457/?token=abc&sync=0\n";
        assert_eq!(
            extract_webui_url(line).as_deref(),
            Some("http://127.0.0.1:13457/?token=abc&sync=0")
        );
    }

    #[test]
    fn ignores_text_without_token() {
        assert!(extract_webui_url("listen http://127.0.0.1:13457/").is_none());
    }

    #[test]
    fn shell_pages_stay_in_the_window() {
        for raw in [
            "http://tauri.localhost/",
            "http://tauri.localhost/index.html",
            "https://tauri.localhost/index.html",
            "tauri://localhost",
            "about:blank",
        ] {
            let parsed = parse_url(raw);
            assert_eq!(
                navigation_action(&parsed, None),
                LinkAction::StayInWebview,
                "{raw}"
            );
            assert_eq!(
                new_window_action(&parsed),
                LinkAction::StayInWebview,
                "{raw}"
            );
        }
    }

    #[test]
    fn launched_webui_stays_in_the_window() {
        let launched = origin("127.0.0.1", 13457);
        assert_eq!(
            navigation_action(
                &parse_url("http://127.0.0.1:13457/?token=abc"),
                Some(&launched)
            ),
            LinkAction::StayInWebview
        );
        assert_eq!(
            navigation_action(
                &parse_url("http://localhost:13457/?token=abc&desktop=1"),
                Some(&launched)
            ),
            LinkAction::StayInWebview
        );
        let shifted = origin("127.0.0.1", 13458);
        assert_eq!(
            navigation_action(
                &parse_url("http://127.0.0.1:13458/?token=abc"),
                Some(&shifted)
            ),
            LinkAction::StayInWebview
        );
        // 地址还没记下来时不能把 WebUI 留在窗口里，调用方必须先 remember 再导航。
        assert_eq!(
            navigation_action(&parse_url("http://127.0.0.1:13457/?token=abc"), None),
            LinkAction::OpenExternal
        );
    }

    #[test]
    fn localhost_dev_servers_open_in_the_browser() {
        let launched = origin("127.0.0.1", 13457);
        for raw in [
            "http://localhost:3000/",
            "http://127.0.0.1:5173/",
            "http://[::1]:8080/",
            "http://0.0.0.0:3000/",
            "http://app.localhost:3000/",
            "https://github.com/jeikl/JeikCode",
            "https://google.com",
        ] {
            let parsed = parse_url(raw);
            assert_eq!(
                navigation_action(&parsed, Some(&launched)),
                LinkAction::OpenExternal,
                "{raw}"
            );
            assert_eq!(
                new_window_action(&parsed),
                LinkAction::OpenExternal,
                "{raw}"
            );
        }
        let webui = parse_url("http://127.0.0.1:13457/?token=abc");
        assert_eq!(new_window_action(&webui), LinkAction::OpenExternal);

        // Non-http(s) external URI schemes must be blocked (never ShellExecuteW / open / xdg-open).
        for dangerous in [
            "file:///C:/Windows/System32/calc.exe",
            "file://attacker/share/doc.pdf",
            "ms-msdt:/id%20PCWDiagnostic",
            "search-ms:query=secret",
            "javascript:alert(1)",
            "vbscript:msgbox(1)",
            "smb://10.0.0.1/share",
        ] {
            let parsed = parse_url(dangerous);
            assert_eq!(
                navigation_action(&parsed, Some(&launched)),
                LinkAction::Block,
                "navigation_action must block {dangerous}"
            );
            assert_eq!(
                new_window_action(&parsed),
                LinkAction::Block,
                "new_window_action must block {dangerous}"
            );
            assert_eq!(
                super::sanitize_external_browser_url(dangerous),
                None,
                "sanitize_external_browser_url must reject {dangerous}"
            );
        }
        assert_eq!(
            super::sanitize_external_browser_url("https://example.com/path?q=1").as_deref(),
            Some("https://example.com/path?q=1")
        );
        assert_eq!(
            super::sanitize_external_browser_url("https://evil.example/?ref=tauri.localhost")
                .as_deref(),
            Some("https://evil.example/?ref=tauri.localhost")
        );
        assert_eq!(
            super::sanitize_external_browser_url("http://tauri.localhost/index.html"),
            None
        );

        // Unlaunched loopback ports (even with ?desktop=1) must NOT stay in WebView.
        assert_eq!(
            navigation_action(
                &parse_url("http://127.0.0.1:13459/?desktop=1"),
                Some(&launched)
            ),
            LinkAction::OpenExternal
        );
    }

    #[test]
    fn extract_webui_url_skips_preceding_non_token_urls() {
        let log = "warning: proxy at https://proxy.example.local:8443/health\n\
                   notice: docs at http://127.0.0.1:8080/\n\
                   WebUI ready: http://127.0.0.1:13457/?token=desk-tok-123)\n";
        assert_eq!(
            super::extract_webui_url(log).as_deref(),
            Some("http://127.0.0.1:13457/?token=desk-tok-123")
        );
        assert_eq!(
            super::extract_webui_url("http://127.0.0.1:13457/?token="),
            None
        );
    }

    #[test]
    fn wildcard_bind_urls_open_on_loopback() {
        assert_eq!(
            external_browser_url(&parse_url("http://0.0.0.0:3000/")),
            "http://127.0.0.1:3000/"
        );
        assert_eq!(
            external_browser_url(&parse_url("http://[::]:8080/docs")),
            "http://127.0.0.1:8080/docs"
        );
        assert_eq!(
            external_browser_url(&parse_url("http://localhost:5173/")),
            "http://localhost:5173/"
        );
    }

    #[test]
    fn remembers_launched_origin() {
        let slot = Mutex::new(None);
        remember_webui_origin(&slot, "http://127.0.0.1:13480/?token=abc&desktop=1");
        let stored = slot.lock().unwrap().clone().unwrap();
        assert_eq!(stored.host, "127.0.0.1");
        assert_eq!(stored.port, 13480);
        assert_eq!(stored.token.as_deref(), Some("abc"));

        // Subsequent navigation on the same origin without ?token= preserves the active token.
        remember_webui_origin(&slot, "http://127.0.0.1:13480/session/123");
        let after_nav = slot.lock().unwrap().clone().unwrap();
        assert_eq!(after_nav.token.as_deref(), Some("abc"));
    }

    #[test]
    fn formats_quoted_windows_autostart_command_with_minimized_flag() {
        assert_eq!(
            windows_autostart_command_line(Path::new(
                r"\\?\D:\EngSofeware\JeikCode Desktop\jeikcode-desktop.exe"
            )),
            r#""D:\EngSofeware\JeikCode Desktop\jeikcode-desktop.exe" --minimized"#
        );
    }

    #[test]
    fn compare_shell_versions_handles_prerelease_ordinals() {
        use super::compare_shell_versions;
        assert!(compare_shell_versions("7.5.2-beta.10", "7.5.2-beta.2"));
        assert!(!compare_shell_versions("7.5.2-beta.2", "7.5.2-beta.10"));
        assert!(compare_shell_versions("7.5.2", "7.5.2-beta.10"));
        assert!(!compare_shell_versions("7.5.2-beta.10", "7.5.2"));
        assert!(!compare_shell_versions("7.5.2", "7.5.2"));
    }

    #[test]
    fn authorized_webview_url_restricts_to_shell_or_launched_origin() {
        use super::authorized_webview_url;
        let launched = origin("127.0.0.1", 13457);
        assert!(authorized_webview_url(
            &parse_url("http://127.0.0.1:13457/?token=abc&desktop=1"),
            Some(&launched)
        ));
        assert!(authorized_webview_url(
            &parse_url("http://tauri.localhost/"),
            Some(&launched)
        ));
        assert!(!authorized_webview_url(
            &parse_url("http://localhost:3000/"),
            Some(&launched)
        ));
    }

    #[test]
    fn sha256_hex_matches_fips_vectors() {
        use super::sha256_hex;
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn desktop_token_trust_locks_across_restart_until_verified() {
        use super::{
            is_token_trusted_against, load_desktop_token_trust, remember_webui_origin_with_lock,
            resolve_desktop_launch_url, strip_token_query_param, DesktopTokenTrust,
        };
        let path = std::env::temp_dir().join(format!(
            "jeikcode-desktop-trust-test-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        // 1. First launch seeds trust and keeps ?token=
        let (u1, locked1) =
            resolve_desktop_launch_url("http://127.0.0.1:13457/?token=tokA&desktop=1", &path, None);
        assert!(!locked1);
        assert_eq!(u1, "http://127.0.0.1:13457/?token=tokA&desktop=1");

        // 2. Same token stays trusted
        let (u2, locked2) =
            resolve_desktop_launch_url("http://127.0.0.1:13457/?token=tokA&desktop=1", &path, None);
        assert!(!locked2);
        assert_eq!(u2, "http://127.0.0.1:13457/?token=tokA&desktop=1");

        // 3. External change to tokB strips ?token= and persists pending_verify=true
        let (u3, locked3) =
            resolve_desktop_launch_url("http://127.0.0.1:13457/?token=tokB&desktop=1", &path, None);
        assert!(locked3);
        assert_eq!(u3, "http://127.0.0.1:13457/?desktop=1");
        assert!(load_desktop_token_trust(&path).unwrap().pending_verify);

        // 4. Restart stays locked even if token reverted to tokA
        let (u4, locked4) =
            resolve_desktop_launch_url("http://127.0.0.1:13457/?token=tokA&desktop=1", &path, None);
        assert!(locked4);
        assert_eq!(u4, "http://127.0.0.1:13457/?desktop=1");

        // 5. Locked navigation clears stale preserved token on WebuiOrigin
        let slot = std::sync::Mutex::new(Some(origin("127.0.0.1", 13457)));
        remember_webui_origin_with_lock(&slot, &u4, true);
        assert_eq!(slot.lock().unwrap().as_ref().unwrap().token, None);

        // 6. Preparing hash allows in-flight Desktop-initiated rotation
        let trust = DesktopTokenTrust {
            trusted_token_sha256: Some(super::sha256_hex("tokA")),
            pending_verify: false,
        };
        let prep = super::sha256_hex("tokC");
        assert!(is_token_trusted_against(&trust, Some(&prep), "tokC"));
        assert_eq!(
            strip_token_query_param("http://127.0.0.1:13457/?token=abc"),
            "http://127.0.0.1:13457/"
        );

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn extract_storage_busy_handles_plain_and_chunked_responses() {
        let busy_json = r#"{"mode":"legacy","progress":{"phase":"import","busy":true}}"#;
        let plain = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            busy_json.len(),
            busy_json
        );
        assert!(super::extract_storage_busy_from_http_response(
            plain.as_bytes()
        ));

        let idle_json = r#"{"mode":"sqlite","progress":{"phase":"idle","busy":false}}"#;
        let idle = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            idle_json.len(),
            idle_json
        );
        assert!(!super::extract_storage_busy_from_http_response(
            idle.as_bytes()
        ));

        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            busy_json.len(),
            busy_json
        );
        assert!(super::extract_storage_busy_from_http_response(
            chunked.as_bytes()
        ));

        assert!(!super::extract_storage_busy_from_http_response(
            b"HTTP/1.1 401 Unauthorized\r\n\r\n{\"progress\":{\"busy\":true}}"
        ));
    }

    #[test]
    fn migration_quit_texts_cover_all_locales() {
        for lang in [
            "zh", "zh-CN", "zh-TW", "vi", "ja", "ko", "ru", "fr", "es", "de", "ar", "en",
        ] {
            let texts = super::resolve_migration_quit_texts(lang);
            assert!(!texts.title.is_empty());
            assert!(!texts.body.is_empty());
        }
        assert!(super::resolve_migration_quit_texts("zh-CN")
            .title
            .contains("迁移"));
        assert!(super::resolve_migration_quit_texts("zh-TW")
            .title
            .contains("遷移"));
        assert!(super::resolve_migration_quit_texts("en")
            .title
            .contains("migration"));
    }

    #[test]
    fn encode_base64_matches_rfc4648_vectors() {
        assert_eq!(super::encode_base64(b""), "");
        assert_eq!(super::encode_base64(b"f"), "Zg==");
        assert_eq!(super::encode_base64(b"fo"), "Zm8=");
        assert_eq!(super::encode_base64(b"foo"), "Zm9v");
        assert_eq!(super::encode_base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn dropped_paths_allowlist_normalizes_slashes_and_evicts_old_entries() {
        let slot = std::sync::Mutex::new(std::collections::VecDeque::new());
        let p = std::path::PathBuf::from("E:\\tmp\\classes.dex");
        super::record_dropped_paths(&slot, &[p]);
        assert!(super::is_dropped_path_allowed(
            &slot,
            Path::new("E:/tmp/classes.dex")
        ));
        assert!(!super::is_dropped_path_allowed(
            &slot,
            Path::new("E:/tmp/other.dex")
        ));

        let overflow: Vec<std::path::PathBuf> = (0..(super::MAX_DROPPED_ALLOWLIST + 5))
            .map(|i| std::path::PathBuf::from(format!("/tmp/dropped_{i}.bin")))
            .collect();
        super::record_dropped_paths(&slot, &overflow);
        assert!(!super::is_dropped_path_allowed(
            &slot,
            Path::new("/tmp/dropped_0.bin")
        ));
        assert!(super::is_dropped_path_allowed(
            &slot,
            Path::new(&format!(
                "/tmp/dropped_{}.bin",
                super::MAX_DROPPED_ALLOWLIST + 4
            ))
        ));
    }
}
