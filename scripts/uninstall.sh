#!/bin/sh
# JeikCode uninstaller — curl | sh
#
#   curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/uninstall.sh | sh
#
# Flags:
#   --yes          skip prompts (use defaults: G1=yes, G2=no, G3=yes)
#   --purge        delete everything including ~/.jeikcode/
#   --keep-data    only delete binary + PATH edit
#   --dry-run      print plan, do nothing
#   --print-manifest  emit the path manifest used for parity tests, exit
#
# This is the fallback uninstaller. Prefer `jeikcode uninstall` if the
# binary is still working.
set -eu

# ---- manifest (must mirror crates/jeikcode-cli/src/uninstall/paths.rs) ----
JEIKCODE_GROUP2_FILES="auth.toml mcp_auth.toml mcp.json config.toml JEIKCODE.md"
JEIKCODE_GROUP3_FILES="history input_history.txt recent_dirs.txt codingplan_sync.json device_id config_teachs.md cli-install.json mcp_trust.json .last_seen_version"
JEIKCODE_GROUP3_DIRS="staged telemetry plugins commands skills prompts thesaurus teaches"
JEIKCODE_GROUP3_PREFIXES="notice."

# ---- emit-manifest mode (used by parity test) ----
if [ "${1:-}" = "--print-manifest" ]; then
    printf 'group2_files=%s\n' "$JEIKCODE_GROUP2_FILES"
    printf 'group3_files=%s\n' "$JEIKCODE_GROUP3_FILES"
    printf 'group3_dirs=%s\n' "$JEIKCODE_GROUP3_DIRS"
    printf 'group3_prefixes=%s\n' "$JEIKCODE_GROUP3_PREFIXES"
    exit 0
fi

# ---- parse flags ----
DO_YES=0; DO_PURGE=0; DO_KEEP=0; DO_DRY=0
for arg in "$@"; do
    case "$arg" in
        --yes) DO_YES=1 ;;
        --purge) DO_PURGE=1 ;;
        --keep-data) DO_KEEP=1 ;;
        --dry-run) DO_DRY=1 ;;
        *) echo "unknown flag: $arg" >&2; exit 2 ;;
    esac
done

if [ "$DO_PURGE" = 1 ] && [ "$DO_KEEP" = 1 ]; then
    echo "--purge and --keep-data conflict" >&2; exit 2
fi

# ---- detect binary ----
BIN=$(command -v jeikcode 2>/dev/null || true)
if [ -z "$BIN" ]; then
    # `.exe` variants cover a Windows-shell (MSYS/MinGW/Cygwin) install — install.sh drops
    # jeikcode.exe into ~/.local/bin there.
    for c in /usr/local/bin/jeikcode "$HOME/.local/bin/jeikcode" \
             /usr/local/bin/jeikcode.exe "$HOME/.local/bin/jeikcode.exe" \
             /usr/bin/jeikcode; do
        [ -e "$c" ] && BIN=$c && break
    done
fi
if [ -z "$BIN" ] && [ -n "${JEIKCODE_BIN:-}" ]; then
    BIN=$JEIKCODE_BIN
fi
if [ -z "$BIN" ]; then
    echo "jeikcode binary not found in PATH or default locations." >&2
    echo "If installed elsewhere, pass JEIKCODE_BIN=/path/to/jeikcode" >&2
fi

SYMLINK_BIN=""
if [ -n "$BIN" ] && [ -L "$BIN" ]; then
    SYMLINK_BIN="$BIN"
    REAL_TARGET=$(readlink "$BIN" 2>/dev/null || true)
    if [ -n "$REAL_TARGET" ]; then
        case "$REAL_TARGET" in
            /*) BIN="$REAL_TARGET" ;;
            *)  BIN="$(dirname "$SYMLINK_BIN")/$REAL_TARGET" ;;
        esac
    fi
fi

if [ -z "$SYMLINK_BIN" ] && [ -L /usr/bin/jeikcode ] && [ "/usr/bin/jeikcode" != "$BIN" ]; then
    LINK_DEST=$(readlink /usr/bin/jeikcode 2>/dev/null || true)
    if [ "$LINK_DEST" = "$BIN" ] || [ "$(readlink -f /usr/bin/jeikcode 2>/dev/null || true)" = "$(readlink -f "$BIN" 2>/dev/null || true)" ]; then
        SYMLINK_BIN="/usr/bin/jeikcode"
    fi
fi
BIN_DIR=$(dirname "$BIN" 2>/dev/null || echo "")

DATA="${JEIKCODE_HOME:-$HOME/.jeikcode}"

# ---- plan ----
echo "Will remove (Group 1):"
[ -n "$BIN" ] && echo "  $BIN"
[ -n "$SYMLINK_BIN" ] && echo "  $SYMLINK_BIN (symlink)"
if [ -n "$BIN_DIR" ]; then
    for f in jeikcode.bak .jeikcode.rolling .jeikcode.download .jeikcode.writable-probe; do
        [ -e "$BIN_DIR/$f" ] && echo "  $BIN_DIR/$f"
    done
fi
for rc in "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.profile" "/etc/profile"; do
    if [ -e "$rc" ] && grep -q "Added by JeikCode installer" "$rc" 2>/dev/null; then
        echo "  $rc (PATH line)"
    fi
done

echo
if [ "$DO_KEEP" = 0 ]; then
    echo "Will consider (Group 2 — credentials):"
    for f in $JEIKCODE_GROUP2_FILES; do [ -e "$DATA/$f" ] && echo "  $DATA/$f"; done
    echo
    echo "Will remove (Group 3 — state):"
    for f in $JEIKCODE_GROUP3_FILES; do [ -e "$DATA/$f" ] && echo "  $DATA/$f"; done
    for d in $JEIKCODE_GROUP3_DIRS;  do [ -e "$DATA/$d" ] && echo "  $DATA/$d"; done
    for p in $JEIKCODE_GROUP3_PREFIXES; do
        for entry in "$DATA/$p"*; do [ -e "$entry" ] && echo "  $entry"; done
    done
fi

[ "$DO_DRY" = 1 ] && exit 0

# ---- prompt ----
DO_G2=0; DO_G3=1
if [ "$DO_PURGE" = 1 ]; then
    DO_G2=1; DO_G3=1
elif [ "$DO_KEEP" = 1 ]; then
    DO_G2=0; DO_G3=0
elif [ "$DO_YES" = 0 ]; then
    if [ ! -t 0 ]; then
        echo "refusing to run interactively without a TTY; pass --yes / --purge / --keep-data / --dry-run" >&2
        exit 2
    fi
    printf "[Group 1] Remove binary and PATH edit? [Y/n]: "; read ans
    case "${ans:-Y}" in [Nn]*) echo "aborted"; exit 1 ;; esac
    printf "[Group 2] Remove credentials and global config? [y/N]: "; read ans
    case "${ans:-N}" in [Yy]*) DO_G2=1 ;; esac
    printf "[Group 3] Remove local state and extensions? [Y/n]: "; read ans
    case "${ans:-Y}" in [Nn]*) DO_G3=0 ;; esac
    printf "Continue? [y/N]: "; read ans
    case "${ans:-N}" in [Yy]*) ;; *) echo "aborted"; exit 1 ;; esac
fi

# ---- execute (state → credentials → rc → binary) ----
if [ "$DO_G3" = 1 ]; then
    for f in $JEIKCODE_GROUP3_FILES; do rm -f "$DATA/$f"; done
    for d in $JEIKCODE_GROUP3_DIRS;  do rm -rf "$DATA/$d"; done
    for p in $JEIKCODE_GROUP3_PREFIXES; do rm -f "$DATA/$p"*; done
fi
if [ "$DO_G2" = 1 ]; then
    for f in $JEIKCODE_GROUP2_FILES; do rm -f "$DATA/$f"; done
fi
rmdir "$DATA" 2>/dev/null || true

# rc cleanup
for rc in "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.profile" "/etc/profile"; do
    [ -e "$rc" ] || continue
    if grep -q "Added by JeikCode installer" "$rc"; then
        cp "$rc" "$rc.jeikcode-uninstall.bak"
        # Delete the comment line + the next non-blank line if it's an export PATH line.
        awk '
            /^# Added by JeikCode installer$/ { skip=1; next }
            skip == 1 && /^export PATH=/ { skip=0; next }
            skip == 1 && /^[[:space:]]*$/ { next }
            { skip=0; print }
        ' "$rc.jeikcode-uninstall.bak" > "$rc.tmp"
        if [ -w "$rc" ]; then
            mv "$rc.tmp" "$rc"
        elif command -v sudo >/dev/null 2>&1; then
            sudo mv "$rc.tmp" "$rc"
        else
            rm -f "$rc.tmp"
        fi
        echo "edited $rc (backup: $rc.jeikcode-uninstall.bak)"
    fi
done

# symlink
if [ -n "$SYMLINK_BIN" ] && [ -L "$SYMLINK_BIN" ]; then
    if [ -w "$SYMLINK_BIN" ] || [ -w "$(dirname "$SYMLINK_BIN")" ]; then
        rm -f "$SYMLINK_BIN"
    else
        sudo rm -f "$SYMLINK_BIN"
    fi
fi

# binary
if [ -n "$BIN" ] && [ -e "$BIN" ]; then
    BIN_DIR=$(dirname "$BIN")
    if [ -w "$BIN" ] && [ -w "$BIN_DIR" ]; then
        rm -f "$BIN" "$BIN_DIR/jeikcode.bak" \
              "$BIN_DIR/.jeikcode.rolling" \
              "$BIN_DIR/.jeikcode.download" \
              "$BIN_DIR/.jeikcode.writable-probe"
    else
        sudo rm -f "$BIN" "$BIN_DIR/jeikcode.bak" \
              "$BIN_DIR/.jeikcode.rolling" \
              "$BIN_DIR/.jeikcode.download" \
              "$BIN_DIR/.jeikcode.writable-probe"
    fi
fi

echo "uninstall complete."
