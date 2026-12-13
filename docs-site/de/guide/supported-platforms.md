# Unterstützte Plattformen

JeikCode liefert zwei Produktlinien auf Basis desselben Rust-Kerns aus:

- **Headless** — eine eigenständige `jeikcode`-Binary. Sie enthält eingebettet die WebUI, die HTTP-API, den Host-Dienst-Installer (`systemd` / `procd` / `launchd` / Windows-Anmeldeaufgabe) und den Selbst-Updater. Es sind weder Node.js noch WebView oder eine Desktop-Runtime erforderlich.
- **Desktop** — eine schlanke Tauri-Shell, die dieselbe eingebettete WebUI öffnet und dasselbe CLI in deinen `PATH` kopiert.

Diese Seite ist die zentrale Referenz dafür, was die Release-Pipeline tatsächlich veröffentlicht. Die folgenden Tabellen werden aus [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) generiert und in der CI geprüft.

---

## Support-Richtlinie

- **Nur 64-Bit-Userland.** Die veröffentlichten Binaries zielen auf `x86_64` und `aarch64`. Ein 32-Bit-Userland auf 64-Bit-Hardware (`armv8l`) wird von den aktuellen Artefakten nicht unterstützt.
- **Speicherplatz:** mindestens **256 MB frei** für die Binary, den eingebetteten Seeds-Cache, den SQLite-Code-Index und Sitzungsdateien.
- **Arbeitsspeicher:** Die Binary selbst ist klein; 512 MB RAM reichen für TUI/Daemon bei kleinen Projekten. CodeGraph hält den Symbol-Graphen des Arbeitsbereichs im Arbeitsspeicher, sodass mittelgroße Repositories von 1 GB+ profitieren und von Agents gestartete Builds/Tests eigenen Spielraum benötigen.
- **Verifizierung statt bloßer Kompilierung.** Jedes Release-Artefakt wird auf den korrekten Maschinentyp geprüft; Linux-Artefakte müssen statisch und seitengrößenkompatibel sein; Linux-Artefakte werden vor Veröffentlichung des Releases nativ oder unter QEMU per Smoke-Test (`--version` + `--host` + `GET /health`) geprüft.

---

## Headless-CLI

<!-- >>> platforms:cli -->
| Headless-Binary | OS | Architektur | Hinweise |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Mach-O-Binary |
| `darwin-x64` | macOS | x64 | Mach-O-Binary |
| `linux-arm64` | Linux | ARM64 | Statisches musl-Binary |
| `linux-x64` | Linux | x64 | Statisches musl-Binary |
| `windows-arm64` | Windows | ARM64 | `.exe`-Binary |
| `windows-x64` | Windows | x64 | `.exe`-Binary |
<!-- <<< platforms:cli -->

Installation mit dem offiziellen Einzeiler:

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Einen Headless-Server starten (die Desktop-Shell ist nicht erforderlich):

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# oder gleichwertig:
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

Öffne anschließend `http://<host>:4096/?token=sk-your-secret-token`.

---

## Desktop

<!-- >>> platforms:desktop -->
| Desktop-Paket | OS | Architektur | Formate |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

Desktop-Installer sind für GUI-Rechner gedacht. Headless-Geräte (TV-Boxen, NAS, Router, CI-Runner) sollten stattdessen die CLI-Binary verwenden — die Tauri-Shell bringt eine System-WebView-Abhängigkeit mit, bietet aber keine zusätzlichen Headless-Funktionen.

---

## Bewusst nicht veröffentlicht

| Plattform | Status | Grund |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | Nicht unterstützt | Die Unterstützung wurde aus der Release-Pipeline, dem Installer, dem Updater und dem npm-Wrapper entfernt. |
| 32-Bit-ARM (`armv7l` / `armv8l`) | Noch nicht veröffentlicht | Als zukünftiges **eingeschränktes** Ziel vorgemerkt: statisches musl-`armv7` ist baubar, aber nicht Teil des aktuellen Release-Manifests. Der Installer bricht mit einer klaren 64-Bit-Meldung ab, statt eine falsche Binary herunterzuladen. |
| 32-Bit-x86 (`i386` / `i686`) | Nicht unterstützt | Keine nennenswerte Gerätebasis außerhalb von Low-End-Systemen für diesen Agent. |
| MIPS / MIPSEL | Nicht unterstützt | Rust-Tier-3-Ziel ohne vorgebautes `std`; im Release-Budget nicht tragfähig. |
| 32-Bit-Android / Termux | Nicht unterstützt | Es wird kein Android-Artefakt gebaut; verwende stattdessen einen 64-Bit-Linux-Host. |

Sowohl der Installer als auch `jeikcode upgrade` brechen auf diesen Plattformen sicher („fail closed“) mit einer verständlichen Fehlermeldung ab — sie weichen niemals auf die Binary einer anderen Architektur aus.

---

## Was CI pro Plattform verifiziert

| Artefakt | Architekturprüfung | Laufzeit-Smoke-Test |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`, kein `PT_INTERP`, statisch | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`, statisch, `PT_LOAD`-Alignment ≥ 16 KiB | `--version` + `--host` + `/health` unter `qemu-aarch64` |
| `windows-x64` / `windows-arm64` | PE-Maschine `0x8664` / `0xAA64` | Nativ `--version` auf `windows-latest` (x64) |
| `darwin-x64` / `darwin-arm64` | Mach-O-CPU-Typ | Nativ `--version` auf macOS-Runnern |
| Headless arm64 (Quellcode) | Nativer `ubuntu-24.04-arm`-Build | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| Installer (arm64) | Nativer `linux-arm64`-Manifest-Fixture | `scripts/test_installers.py` nativ auf arm64 |

> Der Headless-Smoke-Test ist das Abnahmekriterium: Ein Build, der nur kompiliert, gilt nicht als unterstützte Plattform.
