# Schnellinstallation (Einzeiler, Desktop, Einzeldatei)

JeikCode bietet zwei Varianten auf Basis desselben Rust-Kerns:

- **Headless / TUI** — ein eigenständiges `jeikcode`-Binary mit integrierter WebUI, HTTP-API, Systemdienst-Registrierung und Auto-Updater. Optimal für Server, NAS, OpenWrt-Router, Boxen und CI.
- **Desktop** — eine Tauri-Oberfläche für Systeme mit GUI, die dieselbe WebUI öffnet und `jeikcode` zum `PATH` hinzufügt.

## Einzeiler-Installation (Empfohlen: Desktop + TUI automatisch)

Das Installationsskript erkennt Betriebssystem und CPU-Architektur automatisch, prüft SHA256 sowie Dateigröße und führt Sie je nach Plattform durch die Installation von Desktop oder TUI. Wählen Sie das native GitHub-Skript oder einen eigenen Mirror:

### 1. Natives GitHub-Installationsskript

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**Nicht-interaktive Installation (für Agent / CI)**

```bash
# Linux / macOS / OpenWrt: -y übernimmt Plattformstandard, -n installiert nur TUI
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y installiert Desktop, -n installiert nur TUI
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. Eigener Mirror oder GitHub-Proxy

Eine einzige Variable `JEIKCODE_MIRROR` unterstützt GitHub-Proxy-Präfixe, `{url}`-Vorlagen und Releases-Mirrors:

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# Mit GitHub-Proxy-Präfix (z. B. v4.gh-proxy.org)
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# Oder mit eigenem Releases-Mirror
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# Mit GitHub-Proxy-Präfix (z. B. v4.gh-proxy.org)
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# Oder mit eigenem Releases-Mirror
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### Empfohlene Spiegelserver für Festlandchina

<InstallMirrorPresets>

| Spiegelserver-URL | Hinweis |
|---|---|
| `https://v4.gh-proxy.org` | Bevorzugt |
| `https://gh-proxy.org` | Alternativer Spiegelserver |
| `https://v6.gh-proxy.org` | Alternativer Spiegelserver |
| `https://g.blfrp.cn` | Alternativer Spiegelserver |

</InstallMirrorPresets>

## Desktop manuell installieren

Wenn Sie das grafische Installationspaket für **Windows, macOS oder Linux** manuell herunterladen möchten, finden Sie es unter GitHub Releases:

[JeikCode Desktop manuell herunterladen](https://github.com/jeikl/JeikCode/releases/latest)

> macOS-Hinweis beim Browser-Download: Falls macOS meldet, dass *„JeikCode Desktop.app beschädigt ist“*, ziehen Sie die App in `/Applications` und führen Sie `xattr -cr "/Applications/JeikCode Desktop.app"` aus. Der Einzeiler erledigt dies automatisch.

## Eigenständiges Binary & Build aus dem Quellcode

Release-Assets sind **eine ausführbare Datei pro Zielsystem** (`.exe` unter Windows, ohne Archiv). Von [GitHub Releases](https://github.com/jeikl/JeikCode/releases) herunterladen, ausführbar machen und in den `PATH` legen.

Aus dem Quellcode kompilieren (Rust 1.93+, über `rust-toolchain.toml` fixiert):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
