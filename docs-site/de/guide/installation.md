# Schnellinstallation (Terminal, Desktop, Eigenständig)

JeikCode liefert zwei Produktlinien auf Basis desselben Rust-Kerns aus:

- **Headless** — eine eigenständige `jeikcode`-Binary mit eingebetteter WebUI, HTTP-API, Registrierung als Host-Dienst und Selbst-Updater. Dies ist die richtige Wahl für TV-Boxen, NAS, Server und CI.
- **Desktop** — eine Tauri-Shell für GUI-Systeme. Sie öffnet dieselbe WebUI und fügt das CLI zu `PATH` hinzu.

## Desktop-Download

Die Desktop-App unterstützt **Windows, macOS und Linux**.

[JeikCode-Desktop-Installer herunterladen](https://github.com/jeikl/JeikCode/releases/latest)

> macOS-Fix für „App ist beschädigt“: Ziehe die App in `/Applications` und führe dann `xattr -cr "/Applications/JeikCode Desktop.app"` aus.

## Terminal-Befehlszeile (Terminal / TUI)

Die Core-Engine ist in Rust geschrieben und unterstützt Linux, macOS, Windows und OpenWrt auf x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Der Installer erkennt dein Betriebssystem und deine CPU-Architektur, liest das Release-Manifest, prüft SHA256 sowie Dateigröße und installiert eine einzelne Binary.

## Eigenständige Binary & Build aus dem Quellcode

Release-Assets sind **eine ausführbare Datei pro Zielplattform** (`.exe` unter Windows, kein Archiv). Lade sie von [GitHub Releases](https://github.com/jeikl/JeikCode/releases) herunter, mache sie ausführbar und lege sie in deinem `PATH` ab.

So baust du aus dem Quellcode (Rust 1.93+, festgelegt durch `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
