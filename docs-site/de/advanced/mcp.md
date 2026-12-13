# Model Context Protocol

JeikCode unterstützt nativ das **Model Context Protocol (MCP)**, sodass externe Datenbanken, Drittanbieter-APIs, Browser-Automatisierung, Dateisysteme und weitere Tools an den Agenten angebunden werden können.

## 1. Konfigurationsorte & Gültigkeitsbereich

Die MCP-Konfiguration besitzt zwei Ebenen:

- **Global**: `$JEIKCODE_HOME/mcp.json`, standardmäßig `~/.jeikcode/mcp.json`;
- **Arbeitsbereich**: `<workspace>/.jeikcode/mcp.json` sofern vorhanden, sonst `<workspace>/.mcp.json`.

Die Arbeitsbereichs-Konfiguration eignet sich für das Teilen über Git; die globale Konfiguration ist für persönliche Tools und Dienste gedacht. Eine Arbeitsbereichs-Definition überschreibt eine gleichnamige globale Definition, während der Deaktivierungsstatus über beide Ebenen zusammengeführt wird.

Öffne **Systemeinstellungen → MCP & Skills** und wechsle zwischen **Global / Arbeitsbereich**, um jede Ebene getrennt zu verwalten. Die globale Ansicht mischt keine Überschreibungen des Arbeitsbereichs ein.

## 2. Verwaltung & Status in der WebUI

**Systemeinstellungen → MCP & Skills** bietet:

- Umschalten zwischen Gültigkeitsbereich Global / Arbeitsbereich;
- Formular- und JSON-Bearbeitung;
- Steuerungen zum Aktivieren, Deaktivieren, Vertrauen und Neuverbinden;
- Prüfung des Verbindungsstatus und des Tool-Katalogs;
- Hot-Reload nach dem Speichern ohne Neustart von JeikCode.

Das **MCP**-Panel in der Seitenleiste eignet sich für schnelle Statusprüfungen (Running / Failed / Blocked). Projektkonfigurationen aus einem nicht vertrauenswürdigen Repository werden blockiert; vertraue ihnen in den Einstellungen oder führe `/mcp trust` im Terminal aus.

## 3. Schnelleinrichtung über CLI

```bash
# Zum aktuellen Arbeitsbereich hinzufügen: zuerst .jeikcode/mcp.json, sonst .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# Zur globalen ~/.jeikcode/mcp.json hinzufügen
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# Auf einen bestimmten Arbeitsbereich zielen
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# Offizieller GitHub-Remote-MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

Häufige Befehle:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope`-Lebenszyklusmodi

`scope` steuert die Verbindungs- und Prozessgrenze:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (Standard)**: Vordergrund-Sitzungen, Hintergrund-Sitzungen und Terminals in einem Arbeitsbereich teilen sich Verbindungen über den Projekt-Pool.
- **`session`**: Jede Sitzung erhält einen eigenen Transport und Prozess — geeignet für Browser-Anmeldezustände, Designer und andere zustandsbehaftete Dienste.
- **`global`**: In der globalen Konfiguration deklariert und arbeitsbereichsübergreifend geteilt — geeignet für zustandslose öffentliche Tools.

## 5. Prozess-Lebenszyklus & Nebenläufigkeit

Bleibt eine Sitzung länger als `[mcp.session] idle_ttl_secs` (standardmäßig 600 Sekunden) inaktiv, beendet JeikCode sitzungsbezogene MCP-Prozesse und startet sie beim nächsten Aufruf neu. Das Löschen einer Sitzung oder das Beenden von JeikCode räumt alle MCP-Prozesse auf.

Jeder Server kann gleichzeitige Aufrufe mit `maxConcurrentCalls` begrenzen (Standard `8`, zulässig `1–64`). Verwende `1` für zustandsbehaftete Dienste und belasse den Standardwert für zustandslose Abfragen.
