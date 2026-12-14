#!/bin/sh
# JeikCode installer — curl | sh
#
#   curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y   # non-interactive (platform default)
#   curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n   # non-interactive (TUI only)
#
# Flags:
#   -y, --yes                    non-interactive; accept platform default without prompting
#   -n, --no, --tui, --cli       non-interactive; install TUI/CLI only (skip desktop)
#   --desktop                    non-interactive; install desktop only
#   --both                       non-interactive; install both TUI and desktop
#   --mirror <url>               set download mirror and persist China update source config
#   -h, --help                   show usage and exit
#
# Env overrides:
#   JEIKCODE_NONINTERACTIVE=1    never prompt (use platform default or JEIKCODE_INSTALL_MODE)
#   JEIKCODE_VERSION             release tag to install (default: latest release asset latest.json)
#   JEIKCODE_PREFIX              CLI/TUI install dir (default: /usr/local/bin if writable, else ~/.local/bin)
#   JEIKCODE_MIRROR              unified mirror for manifests, CLI/TUI binaries, and desktop installers.
#                                Supports:
#                                  1) GitHub proxy prefix: https://v4.gh-proxy.org
#                                  2) URL template:        https://v4.gh-proxy.org/{url}
#                                  3) Releases root:       https://mirror.example.cn/jeikcode/releases
#   JEIKCODE_INSTALL_MODE        auto (default) | tui | cli | desktop | both
#   JEIKCODE_INSTALL_DESKTOP     1/0 boolean override when JEIKCODE_INSTALL_MODE is unset
#   JEIKCODE_LINUX_DESKTOP_FORMAT deb | appimage (optional override on Linux x64)
#   JEIKCODE_DESKTOP_APP_DIR     override macOS .app dir or Linux .AppImage install dir
#   JEIKCODE_INSTALL_FONTS       1 = also install a CJK font package on a Linux desktop
#                                that lacks one; 0 = never mention fonts.
#                                Default: print an install hint only (non-blocking).
#
# IMPORTANT: when changing install paths, the PATH-rc edit format, or filenames here,
# also update scripts/uninstall.sh AND
# crates/jeikcode-cli/src/uninstall/paths.rs.
set -eu

NONINTERACTIVE_YES=0
NONINTERACTIVE_FLAG="${JEIKCODE_NONINTERACTIVE:-${NONINTERACTIVE:-}}"
while [ "$#" -gt 0 ]; do
    case "$1" in
        -y|--yes)
            NONINTERACTIVE_YES=1
            NONINTERACTIVE_FLAG=1
            ;;
        -n|--no|--tui|--cli)
            JEIKCODE_INSTALL_MODE=tui
            NONINTERACTIVE_FLAG=1
            ;;
        --desktop)
            JEIKCODE_INSTALL_MODE=desktop
            NONINTERACTIVE_FLAG=1
            ;;
        --both)
            JEIKCODE_INSTALL_MODE=both
            NONINTERACTIVE_FLAG=1
            ;;
        --mirror)
            shift
            if [ "$#" -eq 0 ] || [ -z "$1" ]; then
                echo "Error: --mirror requires a URL argument." >&2
                exit 1
            fi
            JEIKCODE_MIRROR="$1"
            ;;
        --mirror=*)
            JEIKCODE_MIRROR="${1#*=}"
            ;;
        -h|--help)
            cat <<'EOF'
Usage: install.sh [OPTIONS]
  -y, --yes                 Non-interactive; accept platform default (Desktop on macOS/Windows, TUI on Linux/OpenWrt)
  -n, --no, --tui, --cli    Non-interactive; install TUI/CLI only
  --desktop                 Non-interactive; install Desktop only
  --both                    Non-interactive; install both TUI and Desktop
  --mirror <url>            Use download mirror and configure China update source
  -h, --help                Show this help and exit
EOF
            exit 0
            ;;
        --)
            shift
            break
            ;;
        *)
            echo "Error: unknown option '$1' (use --help for usage)." >&2
            exit 1
            ;;
    esac
    shift
done

OFFICIAL_RELEASES_BASE="https://github.com/jeikl/JeikCode/releases"

apply_mirror_url() {
    _raw_url="$1"
    if [ -n "${JEIKCODE_MIRROR:-}" ]; then
        _mirror="${JEIKCODE_MIRROR%/}"
        case "$_mirror" in
            *'{url}'*)
                _pre=${_mirror%%\{url\}*}
                _post=${_mirror#*\{url\}}
                printf '%s%s%s' "$_pre" "$_raw_url" "$_post"
                ;;
            */releases|*/releases/*)
                _rel="${_raw_url#"$OFFICIAL_RELEASES_BASE"}"
                if [ "$_rel" != "$_raw_url" ]; then
                    printf '%s%s' "$_mirror" "$_rel"
                else
                    printf '%s/%s' "$_mirror" "$_raw_url"
                fi
                ;;
            *)
                printf '%s/%s' "$_mirror" "$_raw_url"
                ;;
        esac
    else
        printf '%s' "$_raw_url"
    fi
}

if [ -n "${JEIKCODE_DOWNLOAD_BASE:-}" ]; then
    REPO_BASE="${JEIKCODE_DOWNLOAD_BASE%/}"
else
    REPO_BASE=$(apply_mirror_url "${OFFICIAL_RELEASES_BASE}/download")
fi

REQUESTED_TAG=""
if [ -n "${JEIKCODE_VERSION:-}" ]; then
    case "$JEIKCODE_VERSION" in
        v*) REQUESTED_TAG="$JEIKCODE_VERSION" ;;
        *)  REQUESTED_TAG="v$JEIKCODE_VERSION" ;;
    esac
fi

if [ -n "${JEIKCODE_MANIFEST_URL:-}" ]; then
    MANIFEST_URL="${JEIKCODE_MANIFEST_URL}"
    case "$MANIFEST_URL" in
        *.json) ;;
        *) MANIFEST_URL="${MANIFEST_URL%/}/latest.json" ;;
    esac
elif [ -n "$REQUESTED_TAG" ]; then
    MANIFEST_URL="${REPO_BASE}/${REQUESTED_TAG}/latest.json"
else
    MANIFEST_URL=$(apply_mirror_url "${OFFICIAL_RELEASES_BASE}/latest/download/latest.json")
fi

resolve_desktop_manifest_url() {
    _tag="$1"
    if [ -n "${JEIKCODE_MANIFEST_URL:-}" ]; then
        printf '%s/desktop-updater.json' "${MANIFEST_URL%/*}"
    else
        printf '%s/%s/desktop-updater.json' "$REPO_BASE" "$_tag"
    fi
}

# --- detect platform ---
# Test-only overrides so the arch/OS mapping can be exercised on any CI runner.
# They are not a supported user knob and are not documented.
uname_s="${JEIKCODE_TEST_UNAME_S:-$(uname -s)}"
uname_m="${JEIKCODE_TEST_UNAME_M:-$(uname -m)}"
ext=""  # binary filename suffix; ".exe" on Windows shells (set below)

# >>> platforms:os
case "$uname_s" in
    Darwin) os="darwin" ;;
    Linux) os="linux" ;;
    MSYS*|MINGW*|CYGWIN*) os="windows"; ext=".exe" ;;
    *) echo "Unsupported OS: $uname_s (Windows users: download the release binary)" >&2; exit 1 ;;
esac
# <<< platforms:os

# Detect OpenWrt and its derivatives (ImmortalWrt, iStoreOS, Kwrt, LEDE, etc.)
is_openwrt=0
if [ "$os" = "linux" ]; then
    if [ "${JEIKCODE_TEST_OPENWRT:-}" = "1" ]; then
        is_openwrt=1
    elif [ "${JEIKCODE_TEST_OPENWRT:-}" = "0" ]; then
        is_openwrt=0
    elif [ -f /etc/openwrt_release ] || [ -f /etc/openwrt_version ] || [ -x /sbin/procd ] || [ -d /etc/config -a -x /sbin/uci ]; then
        is_openwrt=1
    elif [ -f /etc/os-release ] && grep -Eqi 'openwrt|immortalwrt|istoreos|kwrt|lede' /etc/os-release 2>/dev/null; then
        is_openwrt=1
    fi
fi

# >>> platforms:arch
case "$uname_m" in
    arm64|aarch64) arch="arm64" ;;
    x86_64|amd64) arch="x64" ;;
    armv7l|armv8l|armv6l)
        echo "Error: $uname_m: 32-bit ARM userland is not supported; use a 64-bit aarch64 system." >&2
        exit 1
        ;;
    i386|i486|i586|i686)
        echo "Error: $uname_m: 32-bit x86 is not supported; use an x86_64 system." >&2
        exit 1
        ;;
    mips|mipsel|mips64|mips64el)
        echo "Error: $uname_m: MIPS is not supported; use an x86_64 or aarch64 system." >&2
        exit 1
        ;;
    *) echo "Unsupported architecture: $uname_m (supported: x86_64, aarch64)" >&2; exit 1 ;;
esac
# <<< platforms:arch

# >>> platforms:desktop
has_desktop_package=0
case "${os}-${arch}" in
    windows-x64|darwin-arm64|darwin-x64|linux-x64) has_desktop_package=1 ;;
esac
# <<< platforms:desktop

if [ "$is_openwrt" = "1" ]; then
    has_desktop_package=0
fi

# --- decide install mode (Desktop vs TUI) ---
is_interactive() {
    if [ "${JEIKCODE_TEST_PROMPT_ANSWER+set}" = "set" ]; then
        return 0
    fi
    if [ -n "${NONINTERACTIVE_FLAG:-}" ] && [ "${NONINTERACTIVE_FLAG}" != "0" ]; then
        return 1
    fi
    if [ -n "${CI:-}" ]; then
        return 1
    fi
    if [ -t 0 ]; then
        return 0
    fi
    if [ -t 1 ] && [ -r /dev/tty ] && ( : < /dev/tty ) 2>/dev/null; then
        return 0
    fi
    return 1
}

read_prompt_answer() {
    _prompt_msg="$1"
    printf '%s' "$_prompt_msg"
    if [ "${JEIKCODE_TEST_PROMPT_ANSWER+set}" = "set" ]; then
        if [ "$JEIKCODE_TEST_PROMPT_ANSWER" = "<enter>" ]; then
            PROMPT_ANS=""
        else
            PROMPT_ANS="$JEIKCODE_TEST_PROMPT_ANSWER"
        fi
        printf '%s\n' "$PROMPT_ANS"
        return 0
    fi
    if [ -t 0 ]; then
        if ! IFS= read -r PROMPT_ANS; then
            PROMPT_ANS=""
        fi
    else
        if ! IFS= read -r PROMPT_ANS < /dev/tty; then
            PROMPT_ANS=""
        fi
    fi
    return 0
}

INSTALL_TUI=1
INSTALL_DESKTOP=0
DESKTOP_EXPLICIT=0

RAW_MODE=$(printf '%s' "${JEIKCODE_INSTALL_MODE:-}" | tr 'A-Z' 'a-z')
RAW_DESKTOP_FLAG=$(printf '%s' "${JEIKCODE_INSTALL_DESKTOP:-}" | tr 'A-Z' 'a-z')

case "$RAW_MODE" in
    tui|cli)
        INSTALL_TUI=1
        INSTALL_DESKTOP=0
        ;;
    desktop)
        if [ "$is_openwrt" = "1" ] || [ "$has_desktop_package" != "1" ]; then
            _ow_note=""
            [ "$is_openwrt" = "1" ] && _ow_note=" (OpenWrt)"
            echo "Error: desktop installer is not available for ${os}-${arch}${_ow_note}." >&2
            exit 1
        fi
        INSTALL_TUI=0
        INSTALL_DESKTOP=1
        DESKTOP_EXPLICIT=1
        ;;
    both)
        if [ "$is_openwrt" = "1" ] || [ "$has_desktop_package" != "1" ]; then
            _ow_note=""
            [ "$is_openwrt" = "1" ] && _ow_note=" (OpenWrt)"
            echo "Error: desktop installer is not available for ${os}-${arch}${_ow_note}." >&2
            exit 1
        fi
        INSTALL_TUI=1
        INSTALL_DESKTOP=1
        DESKTOP_EXPLICIT=1
        ;;
    ""|auto)
        if [ -n "$RAW_DESKTOP_FLAG" ]; then
            case "$RAW_DESKTOP_FLAG" in
                1|true|yes|y)
                    if [ "$is_openwrt" = "1" ] || [ "$has_desktop_package" != "1" ]; then
                        _ow_note=""
                        [ "$is_openwrt" = "1" ] && _ow_note=" (OpenWrt)"
                        echo "Error: desktop installer is not available for ${os}-${arch}${_ow_note}." >&2
                        exit 1
                    fi
                    DESKTOP_EXPLICIT=1
                    INSTALL_DESKTOP=1
                    if [ "$os" = "linux" ]; then
                        INSTALL_TUI=1
                    else
                        INSTALL_TUI=0
                    fi
                    ;;
                0|false|no|n)
                    INSTALL_TUI=1
                    INSTALL_DESKTOP=0
                    ;;
                *)
                    echo "Error: invalid JEIKCODE_INSTALL_DESKTOP='$JEIKCODE_INSTALL_DESKTOP' (use 1 or 0)." >&2
                    exit 1
                    ;;
            esac
        elif [ "$is_openwrt" = "1" ]; then
            echo "==> Detected OpenWrt; installing TUI only."
            INSTALL_TUI=1
            INSTALL_DESKTOP=0
        elif [ "$has_desktop_package" != "1" ]; then
            INSTALL_TUI=1
            INSTALL_DESKTOP=0
        elif is_interactive; then
            if [ "$os" = "darwin" ] || [ "$os" = "windows" ]; then
                if [ "$os" = "darwin" ]; then
                    OS_DISPLAY="macOS"
                else
                    OS_DISPLAY="Windows"
                fi
                read_prompt_answer "Detected ${OS_DISPLAY}. Desktop app (includes TUI) is recommended. Install it? [Y/n] (default: y; choose n for TUI only): "
                case "$PROMPT_ANS" in
                    [Nn]|[Nn][Oo])
                        INSTALL_TUI=1
                        INSTALL_DESKTOP=0
                        ;;
                    ""|[Yy]|[Yy][Ee][Ss])
                        INSTALL_TUI=0
                        INSTALL_DESKTOP=1
                        ;;
                    *)
                        INSTALL_TUI=0
                        INSTALL_DESKTOP=1
                        ;;
                esac
            else
                read_prompt_answer "Detected Linux. TUI (accessible remotely) is recommended. Also install Desktop app? [y/N] (default: n): "
                case "$PROMPT_ANS" in
                    [Yy]|[Yy][Ee][Ss])
                        INSTALL_TUI=1
                        INSTALL_DESKTOP=1
                        ;;
                    *)
                        INSTALL_TUI=1
                        INSTALL_DESKTOP=0
                        ;;
                esac
            fi
        else
            if [ "$NONINTERACTIVE_YES" = "1" ] && { [ "$os" = "darwin" ] || [ "$os" = "windows" ]; }; then
                INSTALL_TUI=0
                INSTALL_DESKTOP=1
            else
                INSTALL_TUI=1
                INSTALL_DESKTOP=0
            fi
        fi
        ;;
    *)
        echo "Error: invalid JEIKCODE_INSTALL_MODE='$JEIKCODE_INSTALL_MODE' (use auto, tui, desktop, or both)." >&2
        exit 1
        ;;
esac

# --- pick install dir ---
if [ -n "${JEIKCODE_PREFIX:-}" ]; then
    PREFIX="$JEIKCODE_PREFIX"
elif [ "$os" = "windows" ]; then
    PREFIX="$HOME/.local/bin"
elif [ -w /usr/local/bin ] 2>/dev/null; then
    PREFIX="/usr/local/bin"
elif [ "$(id -u)" -eq 0 ]; then
    PREFIX="/usr/local/bin"
else
    PREFIX="$HOME/.local/bin"
fi
mkdir -p "$PREFIX"

# --- download tools ---
if command -v curl >/dev/null 2>&1; then
    _fetch="curl -sL --connect-timeout 5 --max-time 10"
    _down="curl -fL --progress-bar -o"
elif command -v wget >/dev/null 2>&1; then
    _fetch="wget -qO- --timeout=10 --tries=1"
    _down="wget --show-progress -O"
else
    echo "Error: need curl or wget." >&2
    exit 1
fi

verify_download() {
    _v_dest="$1"
    _v_expected_size="$2"
    _v_expected_sha="$3"
    _v_label="$4"
    _v_url="$5"

    # Sanity check: must be a real artifact, not an HTML 404/proxy error page.
    # Avoid matching bare '<' in the first 4 bytes because `.deb` starts with `!<arch>`.
    if head -c 64 "$_v_dest" | grep -Eiq '^[[:space:]]*(<!doctype[[:space:]]+html|<html|<head|<body)' 2>/dev/null; then
        echo "Error: download looks like an HTML page, not a release artifact." >&2
        echo "       The release may not exist for your platform, or the URL is wrong." >&2
        echo "       URL: $_v_url" >&2
        exit 1
    fi

    _v_actual_size=$(wc -c < "$_v_dest" | tr -d '[:space:]')
    if [ "$_v_actual_size" != "$_v_expected_size" ]; then
        echo "Error: downloaded artifact size mismatch for $_v_label (expected $_v_expected_size, got $_v_actual_size)." >&2
        exit 1
    fi

    if command -v sha256sum >/dev/null 2>&1; then
        _v_actual_sha=$(sha256sum "$_v_dest" | awk '{print $1}')
    elif command -v shasum >/dev/null 2>&1; then
        _v_actual_sha=$(shasum -a 256 "$_v_dest" | awk '{print $1}')
    elif command -v openssl >/dev/null 2>&1; then
        _v_actual_sha=$(openssl dgst -sha256 "$_v_dest" | awk '{print $NF}')
    else
        echo "Error: need sha256sum, shasum, or openssl to verify the download." >&2
        exit 1
    fi

    if [ "$(printf '%s' "$_v_actual_sha" | tr 'A-F' 'a-f')" != "$(printf '%s' "$_v_expected_sha" | tr 'A-F' 'a-f')" ]; then
        echo "Error: downloaded artifact SHA256 mismatch for $_v_label; refusing installation." >&2
        exit 1
    fi
    echo "==> Verified SHA256 and size for $_v_label"
}

# --- fetch and validate release manifest ---
TMP=$(mktemp -d)
MOUNT_DIR=""
cleanup() {
    if [ -n "${MOUNT_DIR:-}" ] && command -v hdiutil >/dev/null 2>&1; then
        hdiutil detach "$MOUNT_DIR" -quiet 2>/dev/null || true
    fi
    rm -rf "$TMP"
}
trap cleanup EXIT

MANIFEST_FILE="$TMP/latest.json"
echo "==> Reading release manifest (${MANIFEST_URL})"
if ! $_down "$MANIFEST_FILE" "$MANIFEST_URL"; then
    echo "Error: could not download release manifest; refusing an unverified install." >&2
    exit 1
fi

MANIFEST_COMPACT=$(tr -d '\r\n' < "$MANIFEST_FILE")
VERSION=$(printf '%s' "$MANIFEST_COMPACT" | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1)
[ -n "$VERSION" ] || {
    echo "Error: release manifest is missing a version." >&2
    exit 1
}
case "$VERSION" in
    v*) MANIFEST_TAG="$VERSION" ;;
    *)  MANIFEST_TAG="v$VERSION" ;;
esac
if [ -n "$REQUESTED_TAG" ] && [ "$MANIFEST_TAG" != "$REQUESTED_TAG" ]; then
    echo "Error: requested $REQUESTED_TAG but manifest reports $MANIFEST_TAG." >&2
    exit 1
fi

# Prefer jeikcode-* asset with v-prefix (e.g. v7.0.0); fall back to non-v tag (legacy).
case "$VERSION" in
    v*) PRIMARY_TAG="$VERSION"; SECONDARY_TAG="${VERSION#v}" ;;
    *)  PRIMARY_TAG="v$VERSION"; SECONDARY_TAG="$VERSION" ;;
esac

# --- CJK font support (Linux desktops only) ---
#
# The TUI ships 11 UI locales, but it can only PAINT CJK when the terminal
# font has the glyphs; without them Chinese/Japanese/Korean rows show up as
# `♦`/`□` tofu. Two hard limits shape what this block may claim:
#
#   * Only the SYSTEM font set is probeable (fontconfig `fc-list`). Which font
#     the terminal is configured to use cannot be queried from a shell, and a
#     running terminal never adopts a newly installed font on its own.
#   * Fonts only matter where the pixels are painted. An SSH session renders on
#     the CLIENT (server fonts are irrelevant), a kernel VT console has no CJK
#     glyphs no matter what is installed, and containers/CI inherit the host
#     terminal. All three are skipped.
#
# Default is a non-blocking hint; the language picker itself stays usable
# because every row leads with an ASCII English name. JEIKCODE_INSTALL_FONTS=1
# additionally installs the distro package (sudo prompts on the controlling
# terminal); =0 silences the block entirely.
font_hint() {
    echo ""
    echo "Note: no CJK font was found on this system, so Chinese / Japanese /"
    echo "      Korean UI text may render as boxes (tofu) in your terminal."
    echo "      Install a CJK font and restart the terminal:"
    echo "        Debian/Ubuntu: sudo apt install fonts-noto-cjk"
    echo "        Fedora:        sudo dnf install google-noto-sans-cjk-fonts"
    echo "        Arch:          sudo pacman -S noto-fonts-cjk"
    echo "        openSUSE:      sudo zypper install noto-sans-cjk-fonts"
    echo "      xterm on a bitmap font additionally needs a wide-char font (-fw)"
    echo "      or an Xft font (-fa); terminals with fontconfig fallback (GNOME"
    echo "      Terminal, konsole, kitty, wezterm, alacritty) work as-is."
}

has_cjk_font() {
    for _font_lang in zh ja ko; do
        if [ -n "$(fc-list -f '%{family}\n' ":lang=${_font_lang}" 2>/dev/null | head -n 1)" ]; then
            return 0
        fi
    done
    return 1
}

install_cjk_font() {
    if command -v apt-get >/dev/null 2>&1; then
        _font_install="DEBIAN_FRONTEND=noninteractive apt-get install -y fonts-noto-cjk"
    elif command -v dnf >/dev/null 2>&1; then
        _font_install="dnf install -y google-noto-sans-cjk-fonts"
    elif command -v yum >/dev/null 2>&1; then
        _font_install="yum install -y google-noto-sans-cjk-ttc-fonts"
    elif command -v pacman >/dev/null 2>&1; then
        _font_install="pacman -S --noconfirm noto-fonts-cjk"
    elif command -v zypper >/dev/null 2>&1; then
        _font_install="zypper --non-interactive install noto-sans-cjk-fonts"
    elif command -v apk >/dev/null 2>&1; then
        _font_install="apk add font-noto-cjk"
    else
        return 1
    fi
    # `curl | sh` feeds the SCRIPT on stdin, so the sudo prompt (and any
    # package-manager question) must read from the controlling terminal.
    if [ ! -r /dev/tty ]; then
        return 1
    fi
    echo "==> Installing CJK font: $_font_install"
    if [ "$(id -u)" -eq 0 ]; then
        sh -c "$_font_install" < /dev/tty || return 1
    elif command -v sudo >/dev/null 2>&1; then
        sudo sh -c "$_font_install" < /dev/tty || return 1
    else
        return 1
    fi
    # Rebuild the per-user fontconfig cache so the next terminal start sees it.
    fc-cache -f >/dev/null 2>&1 || true
    return 0
}

post_install_cli() {
    _installed_target="$1"

    echo ""
    echo "Installed: $_installed_target"
    "$_installed_target" --version 2>/dev/null || true

    # --- OpenWrt compatibility: automatically link to /usr/bin if needed ---
    OPENWRT_LINKED=0
    if [ "$is_openwrt" = 1 ] && [ "$_installed_target" != "/usr/bin/jeikcode${ext}" ] && [ -d /usr/bin ]; then
        if [ -w /usr/bin ]; then
            ln -sf "$_installed_target" "/usr/bin/jeikcode${ext}"
            OPENWRT_LINKED=1
            echo "==> [OpenWrt] Created symlink: /usr/bin/jeikcode -> $_installed_target"
        elif command -v sudo >/dev/null 2>&1; then
            sudo ln -sf "$_installed_target" "/usr/bin/jeikcode${ext}"
            OPENWRT_LINKED=1
            echo "==> [OpenWrt] Created symlink: /usr/bin/jeikcode -> $_installed_target (sudo)"
        fi
    fi

    # --- check & sync config if ~/.jeikcode exists ---
    JEIKCODE_HOME="${JEIKCODE_HOME:-$HOME/.jeikcode}"
    if [ -d "$JEIKCODE_HOME" ]; then
        echo ""
        echo "==> Existing config directory detected ($JEIKCODE_HOME); checking built-in config updates..."
        if [ -t 0 ]; then
            "$_installed_target" __sync_config || true
        elif [ -e /dev/tty ] && [ -r /dev/tty ]; then
            "$_installed_target" __sync_config < /dev/tty || true
        else
            echo "    (Non-interactive terminal; config updates will be prompted on first launch of WebUI or Desktop.)"
        fi
    fi

    if [ "$os" = "linux" ] && [ "$is_openwrt" != 1 ]; then
        case "${JEIKCODE_INSTALL_FONTS:-}" in
            0|false|no) ;;
            *)
                if [ -n "${SSH_CONNECTION:-}" ] || [ -n "${SSH_TTY:-}" ]; then
                    : # rendered by the client terminal
                elif [ -n "${WSL_DISTRO_NAME:-}" ] || [ -n "${WSL_INTEROP:-}" ]; then
                    : # WSL: Windows Terminal paints with the Windows font stack
                elif [ -f /.dockerenv ] || [ -f /run/.containerenv ] || [ -n "${CI:-}" ]; then
                    : # container / CI — the host terminal owns rendering
                elif [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
                    : # kernel VT console: installed fonts add no glyphs
                elif ! command -v fc-list >/dev/null 2>&1; then
                    : # no fontconfig — nothing to verify against
                elif has_cjk_font; then
                    : # already covered
                else
                    font_hint
                    case "${JEIKCODE_INSTALL_FONTS:-}" in
                        1|true|yes)
                            if install_cjk_font; then
                                echo "==> CJK font installed. Restart your terminal to pick it up."
                                echo "    (xterm on a bitmap font also needs -fw/-fa, as noted above.)"
                            else
                                echo "    (automatic install failed — run one of the commands above)"
                            fi
                            ;;
                    esac
                fi
                ;;
        esac
    fi

    if [ "$os" = "windows" ]; then
        echo ""
        echo "Note: installed for this Unix shell (MSYS/MinGW/Git-Bash/Cygwin)."
        echo "      For a system-wide Windows install (cmd / PowerShell PATH), use instead:"
        echo "      powershell -c \"irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex\""
    fi

    if [ "${JEIKCODE_NO_PATH_UPDATE:-0}" != "1" ]; then
        case ":$PATH:" in
            *":$PREFIX:"*) ;;
            *)
                LINE="export PATH=\"$PREFIX:\$PATH\""
                RC=""
                if [ -n "${ZSH_VERSION:-}" ] || [ "$(basename "${SHELL:-}")" = "zsh" ]; then
                    RC="$HOME/.zshrc"
                elif [ -n "${BASH_VERSION:-}" ] || [ "$(basename "${SHELL:-}")" = "bash" ]; then
                    RC="$HOME/.bashrc"
                elif [ "$is_openwrt" = 1 ] && [ -w /etc/profile ]; then
                    RC="/etc/profile"
                elif [ -f "$HOME/.profile" ] || [ "$is_openwrt" = 1 ]; then
                    RC="$HOME/.profile"
                fi

                if [ -n "$RC" ]; then
                    if [ -f "$RC" ] && grep -qxF "$LINE" "$RC" 2>/dev/null; then
                        :
                    else
                        echo "" >> "$RC"
                        echo "# Added by JeikCode installer" >> "$RC"
                        echo "$LINE" >> "$RC"
                        echo ""
                        echo "Added $PREFIX to PATH in $RC"
                    fi
                    if [ "$OPENWRT_LINKED" != 1 ]; then
                        echo ""
                        echo "To start using jeikcode right now, run:"
                        echo ""
                        echo "    source $RC"
                        echo ""
                    fi
                else
                    if [ "$OPENWRT_LINKED" != 1 ]; then
                        echo ""
                        echo "Note: $PREFIX is not in your PATH. Add this line to your shell rc:"
                        echo "    $LINE"
                    fi
                fi
                ;;
        esac
    fi

    if [ "$OPENWRT_LINKED" = 1 ]; then
        echo ""
        echo "To start using jeikcode right now, run:"
        echo ""
        echo "    jeikcode --version"
        echo ""
    fi
}

install_cli_binary() {
    TARGET_KEY="${os}-${arch}"
    TARGET_JSON=$(printf '%s' "$MANIFEST_COMPACT" | sed -n "s/.*\"${TARGET_KEY}\"[[:space:]]*:[[:space:]]*{\([^}]*\)}.*/\1/p")
    [ -n "$TARGET_JSON" ] || {
        echo "Error: release manifest has no binary entry for $TARGET_KEY." >&2
        exit 1
    }
    EXPECTED_SHA=$(printf '%s' "$TARGET_JSON" | sed -n 's/.*"sha256"[[:space:]]*:[[:space:]]*"\([0-9A-Fa-f]*\)".*/\1/p')
    EXPECTED_SIZE=$(printf '%s' "$TARGET_JSON" | sed -n 's/.*"size"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p')
    printf '%s\n' "$EXPECTED_SHA" | grep -Eq '^[0-9A-Fa-f]{64}$' || {
        echo "Error: release manifest has an invalid SHA256 for $TARGET_KEY." >&2
        exit 1
    }
    printf '%s\n' "$EXPECTED_SIZE" | grep -Eq '^[1-9][0-9]*$' || {
        echo "Error: release manifest has an invalid size for $TARGET_KEY." >&2
        exit 1
    }

    DEST="$TMP/jeikcode${ext}"
    BIN_NAME="jeikcode-${PRIMARY_TAG}-${os}-${arch}${ext}"
    URL="${REPO_BASE}/${PRIMARY_TAG}/${BIN_NAME}"

    echo "==> Downloading $BIN_NAME"
    echo "    from $URL"
    if ! $_down "$DEST" "$URL"; then
        ALT_NAME="jeikcode-${SECONDARY_TAG}-${os}-${arch}${ext}"
        ALT_URL="${REPO_BASE}/${SECONDARY_TAG}/${ALT_NAME}"
        echo "==> Retrying with $ALT_NAME"
        echo "    from $ALT_URL"
        $_down "$DEST" "$ALT_URL"
    fi

    verify_download "$DEST" "$EXPECTED_SIZE" "$EXPECTED_SHA" "$TARGET_KEY" "$URL"
    chmod +x "$DEST"

    TARGET="$PREFIX/jeikcode${ext}"
    if [ "$os" = "windows" ]; then
        echo "==> Installing to $TARGET"
        if ! mv "$DEST" "$TARGET"; then
            echo "Error: could not write $TARGET." >&2
            echo "       If jeikcode is already running, close it and re-run this installer." >&2
            exit 1
        fi
    elif [ -e "$TARGET" ] && [ ! -w "$TARGET" ]; then
        echo "==> Installing to $TARGET (sudo required)"
        sudo mv "$DEST" "$TARGET"
    elif [ ! -w "$PREFIX" ]; then
        echo "==> Installing to $TARGET (sudo required)"
        sudo mv "$DEST" "$TARGET"
    else
        echo "==> Installing to $TARGET"
        mv "$DEST" "$TARGET"
    fi

    post_install_cli "$TARGET"
}

install_desktop_package() {
    DESKTOP_MANIFEST_URL=$(resolve_desktop_manifest_url "$PRIMARY_TAG")
    DESKTOP_MANIFEST_FILE="$TMP/desktop-updater.json"

    echo "==> Reading desktop release manifest (${DESKTOP_MANIFEST_URL})"
    if ! $_down "$DESKTOP_MANIFEST_FILE" "$DESKTOP_MANIFEST_URL"; then
        if [ "$DESKTOP_EXPLICIT" = "1" ] || [ "$INSTALL_TUI" = "1" ]; then
            echo "Error: could not download desktop manifest ($DESKTOP_MANIFEST_URL); refusing an unverified desktop install." >&2
            exit 1
        fi
        echo "Warning: Desktop release manifest is temporarily unavailable; falling back to TUI install."
        install_cli_binary
        return 0
    fi

    DESKTOP_COMPACT=$(tr -d '\r\n' < "$DESKTOP_MANIFEST_FILE")
    DESKTOP_VER=$(printf '%s' "$DESKTOP_COMPACT" | sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -1)
    [ -n "$DESKTOP_VER" ] || {
        echo "Error: desktop manifest is missing a version." >&2
        exit 1
    }
    case "$DESKTOP_VER" in
        v*) DESKTOP_TAG="$DESKTOP_VER" ;;
        *)  DESKTOP_TAG="v$DESKTOP_VER" ;;
    esac
    if [ "$DESKTOP_TAG" != "$MANIFEST_TAG" ]; then
        echo "Error: desktop manifest reports $DESKTOP_TAG, expected $MANIFEST_TAG." >&2
        exit 1
    fi

    DESKTOP_KEY=""
    case "${os}-${arch}" in
        windows-x64)
            DESKTOP_KEY="windows-x64"
            ;;
        darwin-arm64)
            DESKTOP_KEY="darwin-arm64-dmg"
            ;;
        darwin-x64)
            DESKTOP_KEY="darwin-x64-dmg"
            ;;
        linux-x64)
            RAW_FMT=$(printf '%s' "${JEIKCODE_LINUX_DESKTOP_FORMAT:-}" | tr 'A-Z' 'a-z')
            case "$RAW_FMT" in
                deb) DESKTOP_KEY="linux-x64-deb" ;;
                appimage) DESKTOP_KEY="linux-x64-appimage" ;;
                "")
                    if command -v dpkg >/dev/null 2>&1 && printf '%s' "$DESKTOP_COMPACT" | grep -q '"linux-x64-deb"'; then
                        DESKTOP_KEY="linux-x64-deb"
                    else
                        DESKTOP_KEY="linux-x64-appimage"
                    fi
                    ;;
                *)
                    echo "Error: invalid JEIKCODE_LINUX_DESKTOP_FORMAT='$JEIKCODE_LINUX_DESKTOP_FORMAT' (use deb or appimage)." >&2
                    exit 1
                    ;;
            esac
            ;;
        *)
            echo "Error: desktop installer is not supported on ${os}-${arch}." >&2
            exit 1
            ;;
    esac

    DESKTOP_ENTRY_JSON=$(printf '%s' "$DESKTOP_COMPACT" | sed -n "s/.*\"${DESKTOP_KEY}\"[[:space:]]*:[[:space:]]*{\([^}]*\)}.*/\1/p")
    if [ -z "$DESKTOP_ENTRY_JSON" ]; then
        if [ "$DESKTOP_EXPLICIT" = "0" ] && [ "$INSTALL_TUI" = "0" ]; then
            echo "Warning: No desktop installer for ${DESKTOP_KEY} in this release; falling back to TUI install."
            install_cli_binary
            return 0
        fi
        echo "Error: desktop manifest has no installer entry for $DESKTOP_KEY." >&2
        exit 1
    fi

    DESKTOP_FILENAME=$(printf '%s' "$DESKTOP_ENTRY_JSON" | sed -n 's/.*"filename"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p')
    DESKTOP_SHA=$(printf '%s' "$DESKTOP_ENTRY_JSON" | sed -n 's/.*"sha256"[[:space:]]*:[[:space:]]*"\([0-9A-Fa-f]*\)".*/\1/p')
    DESKTOP_SIZE=$(printf '%s' "$DESKTOP_ENTRY_JSON" | sed -n 's/.*"size"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p')

    printf '%s\n' "$DESKTOP_FILENAME" | grep -Eq '^[A-Za-z0-9._-]+$' || {
        echo "Error: desktop manifest has an invalid filename for $DESKTOP_KEY." >&2
        exit 1
    }
    case "$DESKTOP_FILENAME" in
        *..*)
            echo "Error: desktop manifest filename contains unsafe path traversal for $DESKTOP_KEY." >&2
            exit 1
            ;;
    esac
    printf '%s\n' "$DESKTOP_SHA" | grep -Eq '^[0-9A-Fa-f]{64}$' || {
        echo "Error: desktop manifest has an invalid SHA256 for $DESKTOP_KEY." >&2
        exit 1
    }
    printf '%s\n' "$DESKTOP_SIZE" | grep -Eq '^[1-9][0-9]*$' || {
        echo "Error: desktop manifest has an invalid size for $DESKTOP_KEY." >&2
        exit 1
    }

    DESKTOP_DEST="$TMP/$DESKTOP_FILENAME"
    DESKTOP_URL="${REPO_BASE}/${PRIMARY_TAG}/${DESKTOP_FILENAME}"

    echo "==> Downloading desktop installer $DESKTOP_FILENAME"
    echo "    from $DESKTOP_URL"
    if ! $_down "$DESKTOP_DEST" "$DESKTOP_URL"; then
        ALT_DESKTOP_URL="${REPO_BASE}/${SECONDARY_TAG}/${DESKTOP_FILENAME}"
        echo "==> Retrying with $ALT_DESKTOP_URL"
        $_down "$DESKTOP_DEST" "$ALT_DESKTOP_URL"
    fi

    verify_download "$DESKTOP_DEST" "$DESKTOP_SIZE" "$DESKTOP_SHA" "$DESKTOP_KEY" "$DESKTOP_URL"

    if [ "${JEIKCODE_TEST_SKIP_DESKTOP_EXEC:-0}" = "1" ]; then
        echo "==> [test] Verified desktop installer: $DESKTOP_FILENAME"
        return 0
    fi

    case "$os" in
        darwin)
            MOUNT_DIR="$TMP/dmg-mount"
            mkdir -p "$MOUNT_DIR"
            echo "==> Mounting $DESKTOP_FILENAME"
            hdiutil attach -nobrowse -readonly -mountpoint "$MOUNT_DIR" "$DESKTOP_DEST" >/dev/null

            SRC_APP=""
            if [ -d "$MOUNT_DIR/JeikCode Desktop.app" ]; then
                SRC_APP="$MOUNT_DIR/JeikCode Desktop.app"
            else
                for _cand in "$MOUNT_DIR"/*.app; do
                    if [ -d "$_cand" ]; then
                        SRC_APP="$_cand"
                        break
                    fi
                done
            fi
            [ -n "$SRC_APP" ] || {
                echo "Error: could not find .app bundle inside $DESKTOP_FILENAME." >&2
                exit 1
            }

            APP_BASE_NAME=$(basename "$SRC_APP")
            APP_DIR="${JEIKCODE_DESKTOP_APP_DIR:-/Applications}"
            if [ ! -d "$APP_DIR" ]; then
                mkdir -p "$APP_DIR" 2>/dev/null || true
            fi
            DEST_APP="${APP_DIR}/${APP_BASE_NAME}"

            if [ -w "$APP_DIR" ] 2>/dev/null; then
                echo "==> Installing $APP_BASE_NAME to $APP_DIR"
                rm -rf "$DEST_APP"
                ditto "$SRC_APP" "$DEST_APP"
                xattr -cr "$DEST_APP" >/dev/null 2>&1 || true
            elif command -v sudo >/dev/null 2>&1; then
                echo "==> Installing $APP_BASE_NAME to $APP_DIR (sudo required)"
                sudo rm -rf "$DEST_APP"
                sudo ditto "$SRC_APP" "$DEST_APP"
                sudo xattr -cr "$DEST_APP" >/dev/null 2>&1 || true
            else
                APP_DIR="$HOME/Applications"
                mkdir -p "$APP_DIR"
                DEST_APP="${APP_DIR}/${APP_BASE_NAME}"
                echo "==> Installing $APP_BASE_NAME to $APP_DIR"
                rm -rf "$DEST_APP"
                ditto "$SRC_APP" "$DEST_APP"
                xattr -cr "$DEST_APP" >/dev/null 2>&1 || true
            fi

            hdiutil detach "$MOUNT_DIR" -quiet || true
            MOUNT_DIR=""
            echo "Installed Desktop App: $DEST_APP"

            BUNDLED_CLI=""
            for _cli_cand in \
                "$DEST_APP/Contents/Resources/resources/jeikcode" \
                "$DEST_APP/Contents/Resources/jeikcode"; do
                if [ -f "$_cli_cand" ]; then
                    BUNDLED_CLI="$_cli_cand"
                    break
                fi
            done
            if [ -n "$BUNDLED_CLI" ]; then
                TARGET="$PREFIX/jeikcode"
                if [ -e "$TARGET" ] && [ ! -w "$TARGET" ]; then
                    sudo cp "$BUNDLED_CLI" "$TARGET"
                    sudo chmod +x "$TARGET"
                elif [ ! -w "$PREFIX" ]; then
                    sudo cp "$BUNDLED_CLI" "$TARGET"
                    sudo chmod +x "$TARGET"
                else
                    cp "$BUNDLED_CLI" "$TARGET"
                    chmod +x "$TARGET"
                fi
                post_install_cli "$TARGET"
            else
                echo "Note: Bundled CLI was not found inside the desktop app; installing standalone TUI binary..."
                install_cli_binary
            fi
            ;;
        windows)
            echo "==> Launching Windows desktop installer $DESKTOP_FILENAME"
            if command -v cygpath >/dev/null 2>&1; then
                WIN_DEST=$(cygpath -w "$DESKTOP_DEST")
                cmd.exe /c start /wait "" "$WIN_DEST"
            else
                "$DESKTOP_DEST"
            fi
            echo "Installed Desktop App via $DESKTOP_FILENAME (includes jeikcode CLI/TUI in PATH)."
            ;;
        linux)
            case "$DESKTOP_KEY" in
                linux-x64-deb)
                    echo "==> Installing desktop .deb package ($DESKTOP_FILENAME)"
                    if [ "$(id -u)" -eq 0 ]; then
                        if command -v apt-get >/dev/null 2>&1; then
                            DEBIAN_FRONTEND=noninteractive apt-get install -y "$DESKTOP_DEST"
                        else
                            dpkg -i "$DESKTOP_DEST"
                        fi
                    elif command -v sudo >/dev/null 2>&1; then
                        if command -v apt-get >/dev/null 2>&1; then
                            if [ -r /dev/tty ]; then
                                sudo DEBIAN_FRONTEND=noninteractive apt-get install -y "$DESKTOP_DEST" < /dev/tty
                            else
                                sudo DEBIAN_FRONTEND=noninteractive apt-get install -y "$DESKTOP_DEST"
                            fi
                        else
                            if [ -r /dev/tty ]; then
                                sudo dpkg -i "$DESKTOP_DEST" < /dev/tty
                            else
                                sudo dpkg -i "$DESKTOP_DEST"
                            fi
                        fi
                    else
                        echo "Error: need root or sudo to install .deb package ($DESKTOP_DEST)." >&2
                        exit 1
                    fi
                    echo "Installed Desktop package: $DESKTOP_FILENAME"
                    ;;
                linux-x64-appimage)
                    APPIMAGE_DIR="${JEIKCODE_DESKTOP_APP_DIR:-$HOME/.local/bin}"
                    mkdir -p "$APPIMAGE_DIR"
                    APPIMAGE_TARGET="${APPIMAGE_DIR}/JeikCode-Desktop.AppImage"
                    chmod +x "$DESKTOP_DEST"
                    if [ -w "$APPIMAGE_DIR" ] 2>/dev/null; then
                        mv "$DESKTOP_DEST" "$APPIMAGE_TARGET"
                    else
                        sudo mv "$DESKTOP_DEST" "$APPIMAGE_TARGET"
                    fi
                    echo "Installed Desktop AppImage: $APPIMAGE_TARGET"
                    echo "Run: \"$APPIMAGE_TARGET\""
                    ;;
            esac
            ;;
    esac
}

normalize_detected_mirror() {
    _raw="${1:-}"
    case "$_raw" in
        *'{url}'*) _raw=${_raw%%\{url\}*} ;;
    esac
    _trimmed=$(printf '%s' "$_raw" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//;s:/*$::')
    case "$_trimmed" in
        http://*|https://*) ;;
        *) return 1 ;;
    esac
    _lower=$(printf '%s' "$_trimmed" | tr '[:upper:]' '[:lower:]')
    case "$_lower" in
        "https://v4.gh-proxy.org") printf 'https://v4.gh-proxy.org\n' ;;
        "https://gh-proxy.org")    printf 'https://gh-proxy.org\n' ;;
        "https://v6.gh-proxy.org") printf 'https://v6.gh-proxy.org\n' ;;
        "https://g.blfrp.cn")      printf 'https://g.blfrp.cn\n' ;;
        *)                         printf '%s\n' "$_trimmed" ;;
    esac
}

detect_used_mirror() {
    if [ -n "${JEIKCODE_MIRROR:-}" ]; then
        if _norm=$(normalize_detected_mirror "$JEIKCODE_MIRROR"); then
            printf '%s\n' "$_norm"
            return 0
        fi
    fi
    _marker="/https://github.com/jeikl/JeikCode/releases"
    for _cand in "${REPO_BASE:-}" "${MANIFEST_URL:-}"; do
        case "$_cand" in
            *"$_marker"*)
                _prefix=${_cand%%"$_marker"*}
                if [ -n "$_prefix" ] && _norm=$(normalize_detected_mirror "$_prefix"); then
                    printf '%s\n' "$_norm"
                    return 0
                fi
                ;;
        esac
    done
    return 1
}

resolve_jeikcode_home_dir() {
    if [ -n "${JEIKCODE_HOME:-}" ]; then
        printf '%s\n' "${JEIKCODE_HOME%/}"
        return 0
    fi
    _home="${HOME:-}"
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ]; then
        _sudo_home=$(eval "printf '%s' ~$SUDO_USER" 2>/dev/null || true)
        if [ -n "$_sudo_home" ] && [ -d "$_sudo_home" ]; then
            _home="$_sudo_home"
        fi
    fi
    printf '%s/.jeikcode\n' "${_home%/}"
}

persist_detected_mirror_config() {
    _mirror="$1"
    _cfg_dir=$(resolve_jeikcode_home_dir)
    _cfg_path="${_cfg_dir}/config.toml"
    mkdir -p "$_cfg_dir"
    _tmp_cfg="${_cfg_path}.tmp.$$"
    _src_cfg="$_cfg_path"
    if [ ! -f "$_src_cfg" ]; then
        _src_cfg="/dev/null"
    fi

    awk -v mirror="$_mirror" '
    function trim_url(u) {
        gsub(/^[ \t\r]+|[ \t\r]+$/, "", u)
        sub(/\/+$/, "", u)
        return u
    }
    function escape_toml(s,    r) {
        r = s
        gsub(/\\/, "\\\\", r)
        gsub(/"/, "\\\"", r)
        return r
    }
    function canonical_builtin(u,    lo) {
        lo = tolower(u)
        if (lo == "https://v4.gh-proxy.org") return "https://v4.gh-proxy.org"
        if (lo == "https://gh-proxy.org")    return "https://gh-proxy.org"
        if (lo == "https://v6.gh-proxy.org") return "https://v6.gh-proxy.org"
        if (lo == "https://g.blfrp.cn")      return "https://g.blfrp.cn"
        return ""
    }
    function add_custom(u,    lo, i) {
        u = trim_url(u)
        if (u == "" || canonical_builtin(u) != "") return
        if (u !~ /^https?:\/\/[^\/\t ]+/) return
        lo = tolower(u)
        for (i = 1; i <= custom_count; i++) {
            if (tolower(custom_items[i]) == lo) return
        }
        custom_items[++custom_count] = u
    }
    function extract_quoted(line,    rest, start, q, ch, esc) {
        rest = line
        while ((start = index(rest, "\"")) > 0) {
            rest = substr(rest, start + 1)
            q = ""
            esc = 0
            while (length(rest) > 0) {
                ch = substr(rest, 1, 1)
                rest = substr(rest, 2)
                if (esc) {
                    q = q ch
                    esc = 0
                } else if (ch == "\\") {
                    esc = 1
                } else if (ch == "\"") {
                    add_custom(q)
                    break
                } else {
                    q = q ch
                }
            }
        }
    }
    BEGIN {
        in_tail = 0
        in_custom = 0
        root_count = 0
        tail_count = 0
        custom_count = 0
    }
    {
        sub(/\r$/, "")
        if (!in_tail && $0 ~ /^[ \t]*\[/) {
            in_tail = 1
            in_custom = 0
        }
        if (in_tail) {
            tail_lines[++tail_count] = $0
            next
        }
        if (in_custom) {
            extract_quoted($0)
            if (index($0, "]") > 0) in_custom = 0
            next
        }
        if ($0 ~ /^[ \t]*update_region[ \t]*=/) next
        if ($0 ~ /^[ \t]*update_mirror[ \t]*=/) next
        if ($0 ~ /^[ \t]*update_custom_mirrors[ \t]*=/) {
            rhs = $0
            sub(/^[ \t]*update_custom_mirrors[ \t]*=[ \t]*/, "", rhs)
            extract_quoted(rhs)
            if (index(rhs, "[") > 0 && index(rhs, "]") == 0) in_custom = 1
            next
        }
        root_lines[++root_count] = $0
    }
    END {
        add_custom(mirror)
        printf "update_region = \"china\"\n"
        printf "update_mirror = \"%s\"\n", escape_toml(mirror)
        if (custom_count > 0) {
            printf "update_custom_mirrors = ["
            for (i = 1; i <= custom_count; i++) {
                if (i > 1) printf ", "
                printf "\"%s\"", escape_toml(custom_items[i])
            }
            printf "]\n"
        }
        r_start = 1
        while (r_start <= root_count && root_lines[r_start] ~ /^[ \t]*$/) r_start++
        r_end = root_count
        while (r_end >= r_start && root_lines[r_end] ~ /^[ \t]*$/) r_end--
        for (i = r_start; i <= r_end; i++) {
            print root_lines[i]
        }
        if (tail_count > 0) {
            printf "\n"
            for (i = 1; i <= tail_count; i++) {
                print tail_lines[i]
            }
        }
    }
    ' "$_src_cfg" > "$_tmp_cfg"
    mv "$_tmp_cfg" "$_cfg_path"
    if [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != "root" ] && [ "$(id -u)" -eq 0 ] 2>/dev/null; then
        chown "$SUDO_USER" "$_cfg_dir" "$_cfg_path" 2>/dev/null || true
    fi
    echo "==> Saved China mirror source ($_mirror) to $_cfg_path"
}

if [ "$INSTALL_TUI" = "1" ]; then
    install_cli_binary
fi

if [ "$INSTALL_DESKTOP" = "1" ]; then
    install_desktop_package
fi

DETECTED_MIRROR=""
if DETECTED_MIRROR=$(detect_used_mirror); then
    persist_detected_mirror_config "$DETECTED_MIRROR"
fi

echo ""
if [ -n "$DETECTED_MIRROR" ]; then
    echo "==> JeikCode configured China mirror updates ($DETECTED_MIRROR). To enable auto-update, add to ~/.jeikcode/config.toml:"
else
    echo "==> JeikCode uses the official release update channel. To enable auto-update, add to ~/.jeikcode/config.toml:"
fi
echo "    auto_update = true"
