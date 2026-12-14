<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Nativer Code-Graph · Extremer KV-Cache · Plattformübergreifender All-in-One-Agent (TUI / WebUI / Desktop)</h1>
  <p><strong>Nativer Code-Graph · 98–99% KV-Cache-Schutz · Plattformübergreifender Agent (TUI, WebUI, Desktop) · Schnelle Selbstheilung</strong></p>
  <p>
    <em>Autonomer KI-Programmieragent der nächsten Generation, speziell für komplexe Softwareentwicklung in der Produktion entwickelt — eliminiert Kontextüberlastung, Tool-Fehlerschleifen und Cache-Verlust.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <strong>Deutsch</strong> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>Offizielle Website & Dokumentation</strong></a></p>
</div>

---

## ✨ Kernfunktionen

JeikCode ist ein auf Rust basierender KI-Coding-Agent für echte Repositories. Er verbindet natürliche Code-Graphen-Suche, stabile Prompt-Caches und ein anpassbares Werkzeugsystem für Terminal, Desktop und WebUI.

- **CodeExplore**: Symbole, Aufrufketten und Abhängigkeiten in natürlicher Sprache finden.
- **Stabiler Cache**: Prompt-Präfixe stabil halten, um Latenz und Token-Kosten zu senken.
- **Schlanke Tools**: Wiederholungen und vermeidbare Werkzeugfehler reduzieren.
- **Plattformübergreifende Kontrolle**: Denselben Agenten in TUI, WebUI, Desktop und Headless-Servern nutzen und Prompts, Tools, MCP sowie Skills anpassen.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode Desktop-Arbeitsbereich" />
</p>

## 🚀 Installation und Schnellstart

[👉 **Nutzer auf dem chinesischen Festland: Hier zum Download klicken (Offizielle Website & Spiegel)**](https://jeikcode.top)

### 1. Einzeiler-Installation & KI-gestütztes Setup (empfohlen)

**Von KI installieren lassen (Prompt an deinen KI-Assistenten senden)**

```text
Hilf dem Benutzer bei der Installation von JeikCode. Prüfe im Zweifel Betriebssystem und Architektur, frage nach Desktop + TUI oder nur TUI und gib eine Empfehlung: https://jeikcode.top/de/guide/installation.html
```

**Einzeiler-Installation (Desktop + TUI automatisch)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Headless-Geräte (Boxen, NAS, Soft-Router) benötigen nur das CLI-Binary. Siehe [Installationsoptionen](https://jeikcode.top/de/guide/installation).

### 2. Manuelle Installation der Desktop-Anwendung

Sofort einsatzbereite plattformübergreifende Desktop-App mit integrierter WebUI und automatischer `jeikcode`-CLI-Integration in den PATH:

| OS / Architektur | Installer | Beschreibung |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Windows-Installer (.exe) herunterladen**](https://github.com/jeikl/JeikCode/releases/latest) | Grafischer Setup-Assistent |
| **macOS** (Apple Silicon / Intel) | [🍏 **macOS-Installer (.dmg) herunterladen**](https://github.com/jeikl/JeikCode/releases/latest) | Unterstützt Apple Mac |
| **Linux** (x64: Debian / Ubuntu / universell) | [🐧 **Linux-Paket (.deb / .AppImage) herunterladen**](https://github.com/jeikl/JeikCode/releases/latest) | Eigenständiges Paket |

> 🍎 **macOS: „App ist beschädigt und kann nicht geöffnet werden“ beheben**:
> Ziehe die App nach `/Applications` und führe im Terminal aus:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Produktvorschau

### CodeExplore

Code-Graphen direkt aus der WebUI mit `/init` erstellen.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Code-Graphen aus der WebUI erstellen" />
</p>

### Cache-Effizienz

Token- und Cache-Verbrauch nach jeder Anfrage prüfen.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode Cache-Trefferstatistik" />
</p>

---

## 💡 Schnellstart

Wechsle in ein beliebiges Code-Repository und starte:

```bash
cd /path/to/your/project
jeikcode
```

Häufige CLI-Optionen:
```bash
# In einem bestimmten Verzeichnis starten
jeikcode -C /path/to/project

# WebUI im Browser öffnen
jeikcode webui

# Vorherige Sitzung fortsetzen
jeikcode -c

# Headless-Aufgabe ausführen (CI/CD und Skripte)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# Mit einem Klick auf die neueste Version aktualisieren
jeikcode update
```

---

## 📝 Änderungsprotokoll (Changelog)

> Vollständige Historie in [CHANGELOG.md](./CHANGELOG.md) und [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Support und Sponsoring

Wenn JeikCode deinen Workflow verbessert, unterstütze gerne die weitere Entwicklung und Open-Source-Pflege!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 Lizenz

Dieses Projekt verwendet die **JeikCode Commercial Authorization License**. Nichtkommerzielle Nutzung, Veränderung und Verbreitung sind frei erlaubt. Jede kommerzielle Nutzung erfordert die vorherige schriftliche Genehmigung des Autors. Siehe [LICENSE](./LICENSE).
