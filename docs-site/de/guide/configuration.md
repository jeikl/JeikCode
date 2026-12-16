# KI-Schnellkonfiguration

JeikCode unterstützt eine umfangreiche Palette anpassbarer Konfigurationen, darunter Modell-Endpunkte, MCP-Dienste, Agent-Skills-Bibliotheken, Tool-Timeouts und Sicherheitsrichtlinien. Das System bietet zwei flexible Konfigurationswege:

- **Methode 1: KI-Autokonfiguration (Dringend empfohlen)**: Nach der Ersteinrichtung musst du dir keine komplexe TOML-Syntax merken. Bitte JeikCode einfach in natürlicher Sprache um die gewünschte Änderung (z. B. „Konfiguriere meinen DeepSeek-API-Schlüssel als sk-xxx und setze ihn als Standardmodell“ oder „Binde den Chrome-DevTools-MCP-Server ein“). Die integrierte KI aktualisiert die Konfigurationsdateien automatisch und löst ein sofortiges Hot-Reload aus, sodass Änderungen ohne Neustart greifen!
- **Methode 2: Manuelle Konfiguration**: Wenn du feingranulare manuelle Kontrolle bevorzugst, liegen die zentralen Konfigurationsdateien und persistenten Daten von JeikCode standardmäßig unter `~/.jeikcode`.

---

## 1. Zentrale Konfigurations- & Speicherpfade (`~/.jeikcode`)

Die Konfigurationsdateien und persistenten Assets von JeikCode liegen in deinem Benutzer-Home-Verzeichnis:
- **Linux / macOS**: `~/.jeikcode/config.toml` (oder `$JEIKCODE_HOME/config.toml`)
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

Wichtige Dateien und Ordner in `~/.jeikcode`:
- `config.toml`: Zentrale Konfigurationsdatei (Modell-Zugangsdaten, globale Parameter, Timeouts)
- `mcp.json`: Globale Registrierung für MCP-Server (Model Context Protocol)
- `skills/`: Verzeichnis für eigene Agent-Skills
- `teaches/`: Eingebaute modulare System-Wissensbasis (für KI-Referenz und Selbstheilung)

---

## 2. Globale Standardkonfigurationen

```toml
# =============================================================================
# Globale Top-Level-Standards (müssen ganz oben in der Datei stehen)
# =============================================================================
default_model = "deepseek/flash"                 # Beim Start geladenes Standardmodell
language = "zh-CN"                             # Sprache der Benutzeroberfläche & Interaktion
auto_update = false                            # Auto-Update (standardmäßig deaktiviert)
keep_interrupted_context = true                # Teilweisen Turn-Kontext bei Ctrl-C / Unterbrechung behalten
```

---

## 3. Befehls- & Tool-Timeouts (`[tools.bash]` & `[tools.timeouts]`)

Begrenzt die Laufzeit gestarteter Kindprozesse sowie die Zeitbudgets interner Tool-Aufrufe:

```toml
[tools.bash]
default_timeout_secs = 120                     # Standard-Timeout für interaktive !cmd-Aufrufe (Sekunden)
max_timeout_secs = 3600                        # Harte Obergrenze für gestartete Kindprozesse (Sekunden)

[tools.timeouts]
search_secs = 20                               # Timeout für grep-/glob-Suchen (Sekunden)
web_request_secs = 72                          # Timeout für web_fetch-/web_search-Anfragen (Sekunden)
mcp_secs = 180                                 # Timeout für einzelne MCP-Tool-Aufrufe (Sekunden)
```

---

## 4. Netzwerksicherheitsrichtlinie (`[security.network]`)

Für Benutzer- und Administratorkontrolle über ausgehenden SSRF-Schutz und Intranet-Zugriffe konfiguriere `[security.network]` in `config.toml` oder über die **Systemeinstellungen**:

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (Standard) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (Standard, unterstützt Ollama/vLLM) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| Modus | Loopback | Privat (RFC1918 / ULA) | Link-Local | Nicht-Metadaten-CGNAT | Cloud-Metadaten |
| --- | --- | --- | --- | --- | --- |
| `strict` | Blockiert | Blockiert | Blockiert | Blockiert | Immer blockiert |
| `local` | Erlaubt | Erlaubt | Blockiert | Erlaubt | Immer blockiert |
| `custom` | Pro Flag | Pro Flag | Pro Flag | Pro Flag | Immer blockiert |

> Cloud-Metadaten-Endpunkte (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), Zugangsdaten-Isolation, DNS-Pinning und Weiterleitungsprüfungen bleiben unabhängig vom Modus immer aktiv.

---

## 5. Spezifische Konfigurationsleitfäden

JeikCode gliedert einzelne Funktionsbereiche in eigene Dokumentationsseiten:

- **[Modellkonfiguration](/de/guide/login)**: Anbieterkonten (`provider_accounts`), Modellprofile (`models`), Reasoning-Budgets und Bild-Vorverarbeiter einrichten;
- **[MCP (Model Context Protocol)](/de/advanced/mcp)**: Externe Datenbanken, Browser-Automatisierung und lokale Tool-Server anbinden;
- **[Skills-Ökosystem](/de/advanced/skills)**: Eigene Domänen-Workflows und Prompt-Vorlagen erstellen und verwalten.
