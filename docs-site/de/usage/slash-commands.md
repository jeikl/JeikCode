# Häufige Tastenkürzel & Befehle

Im interaktiven Terminal (TUI) kannst du mithilfe von Tastenkürzeln effizient navigieren und bearbeiten. Gib `/` ein, um das Slash-Befehlsmenü mit Echtzeit-Fuzzy-Autovervollständigung zu öffnen. Die meisten schreibgeschützten Inspektionsbefehle (wie `/diff`, `/cost`, `/context` und `/status`) lassen sich gleichzeitig während des Token-Streamings ausführen, ohne die laufende Generierung zu unterbrechen.

---

## 1. Referenz der Terminal-Tastenkürzel

| Tastenkürzel | Beschreibung |
| :--- | :--- |
| <kbd>Enter</kbd> | Aktuellen Prompt im Eingabefeld absenden |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | **Zeilenumbruch einfügen** (Standard-ASCII-LF-Tastenkombination, terminalübergreifend nutzbar, umgeht Terminal-Abfangen) |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> / <kbd>Alt</kbd> + <kbd>Enter</kbd> | Zeilenumbruch einfügen (unterstützt auch abschließendes `\` gefolgt von Enter) |
| <kbd>Alt</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | **Bildanhang einfügen** (Screenshot aus der Zwischenablage einfügen, alternative Kombination für Windows Terminal) |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>C</kbd> | Im Terminal per Maus markierten Text in die System-Zwischenablage kopieren |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Laufende Streaming-Generierung unterbrechen oder laufenden Tool-Befehl abbrechen |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Sitzung beenden, wenn das Eingabefeld leer ist |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Terminal-Bildschirm leeren (behält Konversationskontext) |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Durch den Prompt-Verlauf blättern |
| <kbd>Ctrl</kbd> + <kbd>R</kbd> | Rückwärtige Fuzzy-Suche im Prompt-Verlauf mit Übernahme ins Eingabefeld |
| <kbd>Tab</kbd> | Slash-Befehle und Dateipfade automatisch vervollständigen |
| <kbd>Esc</kbd> | Eingabe-Prompt leeren oder Streaming-Status-Overlay-Karte ausblenden |

---

## 2. Referenz der zentralen Slash-Befehle

### 1. Sitzungen & Rollbacks

| Befehl | Argumente / Aliase | Beschreibung |
| :--- | :--- | :--- |
| `/sessions` | - | Alle historischen Sitzungen auflisten und interaktiv wechseln |
| `/new` | - | Eine frische, saubere Sitzung starten (leert aktiven Gesprächsspeicher) |
| `/rename` | `<new-name>` | Aktive Sitzung umbenennen (aktualisiert Titel in `/sessions` und der WebUI-Seitenleiste) |
| `/undo` | `[N]` | Speicher vom letzten Turn (oder N Turns) zurückrollen und Prompt ins Eingabefeld zurückholen (lässt Dateien auf der Festplatte unberührt) |
| `/rewind` | - | Zeitreise-Checkpoint-Auswahl öffnen: Gesprächsspeicher, Code-Dateiänderungen oder beides zurückrollen |
| `/clear` | `/cls` | Terminal-Anzeige leeren, ohne eine neue Sitzung zu starten (behält Kontext) |
| `/cd` | `<path>` | Arbeitsverzeichnis wechseln und eine frische Sitzung starten (oder direkt `cd /path` eingeben) |

### 2. Code-Review & Git-Werkzeuge

| Befehl | Argumente / Aliase | Beschreibung |
| :--- | :--- | :--- |
| `/diff` | - | Nicht committete `git diff`-Änderungen mit Syntax-Highlighting und Seitenumbruch direkt im Terminal anzeigen |
| `/review` | `staged`, `<base>` | Automatisierte Architektur- und Code-Qualitätsprüfungen für Arbeitsänderungen, gestagte Diffs oder einen Ziel-Branch starten |
| `/commit` | - | Geänderte Dateien automatisch analysieren, eine Conventional-Commit-Nachricht formulieren und sicher committen |
| `/worktree` | `create`, `list`, `done` | Isolierte Git Worktrees für große parallele Refactorings verwalten, mit Ein-Klick-Squash zurück nach main |

### 3. Inhaltsextraktion & Hilfsmittel

| Befehl | Argumente / Aliase | Beschreibung |
| :--- | :--- | :--- |
| `/view` | `[path]` | Eingebauter schreibgeschützter Dateibetrachter. Öffnet ohne Argumente eine projektweite Fuzzy-Dateiauswahl |
| `/copy` | `[N]`, `all`, `msg` | Codeblöcke oder vollständigen Markdown-Antworttext in die System-Zwischenablage kopieren |
| `/save` | `[filename]` | Gesamten Konversationsverlauf samt Code-Änderungen als eigenständiges Markdown-Dokument exportieren |
| `/todo` | `add <task>`, `clear` | Strukturierte Aufgabenliste der aktiven Sitzung einsehen und verwalten |
| `/paste` | - | Bildanhänge aus der Zwischenablage einfügen (Fallback, wenn Terminal-Tastenkürzel vom Betriebssystem abgefangen werden) |

### 4. Kontext, Kosten & Systemkonfiguration

| Befehl | Argumente / Aliase | Beschreibung |
| :--- | :--- | :--- |
| `/compact` | `[focus]` | Intelligente Kontext-Zusammenfassung manuell auslösen, um Token-Verbrauch zu senken und zentrale Code-Entscheidungen zu bewahren |
| `/context` | - | Aufteilung des Kontextfenster-Budgets prüfen (Systemprompt, Tool-Definitionen, Compaction-Status, Fensternutzung) |
| `/cost` | - | Lokale Echtzeit-Token-Nutzung und Kostenschätzung (auch für selbst gehostete Modelle präzise berechnet) |
| `/model` | `/m` | Aktives Modell inspizieren oder interaktiv Standardmodelle und Anbieter wechseln |
| `/provider`| `/p` | Anbieterkonten, Basis-URLs, API-Schlüssel und Kontextfenster-Parameter verwalten |
| `/reload` | - | Sofortiges Hot-Reload von `config.toml`, `mcp.json` und Skills von der Festplatte ohne Prozessneustart |
| `/webui` | `stop` | Lokalen WebUI-Browser-Client mit Live-Sync starten (oder Hintergrund-Daemon beenden) |
| `/upgrade`| - | Auf das neueste stabile Release von JeikCode prüfen und nahtlos aktualisieren |
| `/exit` | `/quit`, `/q` | Interaktive Terminalsitzung beenden |
