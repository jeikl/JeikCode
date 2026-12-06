# Quick Installation (Terminal, Desktop, Standalone)

JeikCode ships two product lines from the same Rust core:

- **Headless** — one self-contained `jeikcode` binary with the embedded WebUI, HTTP API, host-service registration, and self-updater. This is the right choice for boxes, NAS, servers, and CI.
- **Desktop** — a Tauri shell for GUI machines. It opens the same WebUI and adds the CLI to `PATH`.

## Desktop Download

The desktop app supports **Windows, macOS, and Linux**.

[Download the JeikCode desktop installer](https://github.com/jeikl/JeikCode/releases/latest)

> macOS “app is damaged” fix: drag the app into `/Applications`, then run `xattr -cr "/Applications/JeikCode Desktop.app"`.

## Terminal Command-Line (Terminal / TUI)

The core engine is written in Rust and supports Linux, macOS, Windows, and OpenWrt on x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

The installer detects your OS and CPU architecture, reads the release manifest, verifies SHA256 and file size, and installs a single binary.

## Standalone Binary & Source Build

Release assets are **one executable per target** (`.exe` on Windows, no archive). Download from [GitHub Releases](https://github.com/jeikl/JeikCode/releases), make it executable, and place it on `PATH`.

To build from source (Rust 1.93+, pinned by `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
