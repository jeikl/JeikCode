## Großes Vorab-Release: JeikCode v7.8.0-beta.0

Dieses Meilenstein-Release sorgt für **schnellere Reaktionszeiten und geringeren Ressourcenverbrauch** und bringt tiefgreifende Verbesserungen bei **Speicherarchitektur, RAM-Nutzung, Anbieter-Ökosystem, Zuverlässigkeit und Sicherheit** — die zentralen Optimierungen wirken **plattformübergreifend unter Windows, macOS und Linux**.

### 1. Massive Speicherersparnis: Kerndienst bei nur 20,8 MB

![Gemessener Speicherverbrauch von JeikCode v7.8.0-beta.0](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-8-0-beta-0-memory.png)

| Zustand | Gemessen / typischer Bereich |
| :--- | :--- |
| Kaltstart Kerndienst (`jeikcode.exe`) | **`20,8 MB`** |
| Kaltstart Desktop-Shell (`jeikcode-desktop.exe`) | **`24,9 MB`** |
| Leerlauf im Hintergrund | **ca. `16–50 MB`** |
| Aktives Gespräch | **ca. `170 MB`** |

- **Plattformübergreifend**: Abruf des `models.dev`-Katalogs nach Bedarf aus SQLite, abgeflachte Code-Graphen und kompakte Symbole, gestufte Leerlauf-Bereinigung für Caches, schlankere SQLite-Seiten-Caches, segmentiertes IndexedDB und verzögertes Syntax-Highlighting sorgen für deutlich bessere Kompatibilität auf Geräten mit wenig RAM.
- **OS-spezifische Feinabstimmung**: Alle Plattformen nutzen standardmäßig den nativen `System`-Allocator des Betriebssystems (Windows wechselt auf `HeapAlloc`, um Segment-Retention zu vermeiden, und behält `JEIKCODE_ALLOCATOR=mimalloc` optional bei); macOS und Linux aktivieren `mmap` für SQLite automatisch ab 1,5 GiB verfügbarem Arbeitsspeicher.

### 2. Speicherumbau: Geshardetes SQLite & 12-mal schnellere Migration

- Umstellung von verteilten JSON-Dateien auf eine **geshardete SQLite-Architektur** (`1 | 4 | 8` Shards automatisch nach RAM, bis zu `16` über `JEIKCODE_SQLITE_SHARDS`), ergänzt durch einen global deduplizierten Medienpool und einheitliches `telemetry.db`.
- Vollständige Sicherung und Indizierung von Komprimierungs-, Wiederholungs-, Fehler-, Warnungs-, Kürzungs-, Limit- und Timeout-Ereignissen sowie Tool-Ausgaben, inklusive `.tar.zst`-Archivierung und verlustfreiem Ein-Klick-Rollback.
- Die parallele Batch-Migration verkürzt 1.092 Sitzungen (2,28 GB) von **ca. 13 Minuten auf etwa 1 Minute** — mit sofortigem Dialog, Hintergrund-Scan, linearem Live-Fortschritt und Beendigungswarnung (Minimieren in den Infobereich lässt die Migration sicher weiterlaufen).

### 3. Neu gestaltete Modellkonfiguration: 337 integrierte Anbieter

- Neue, entkoppelte Oberfläche für Anbieter / Protokoll / Konto / Endpunkt mit Ein-Klick-Einrichtung, durchsuchbaren Auswahlfeldern, Wiederverwendung und Klonen von Zugangsdaten, multimodalen Kennzeichnungen, intelligenter Sortierung und `None`-Anzeige bei deaktiviertem Reasoning.

### 4. Zuverlässigere Vorkomprimierung & mehr Sicherheit

- Komprimierungszusammenfassungen verwenden nun `ToolChoice::Auto` mit automatischem Fallback auf werkzeugfreie Klartext-Transkripte bei deterministischen 400-Fehlern oder wiederholten Tool-Aufrufen, plus Budgetprüfung, HTTP-413-Wiederholung und modellübergreifendem Downshift-Compacting.
- Der Fernzugriff bietet jetzt CIDR-Regeln, Token-TTL, atomare Rotation und auslastungsbewusste Neustarts; die vertrauenswürdige Desktop-Shell ist von ihrem eigenen TTL-Ablauf ausgenommen und sperrt bei externer Token-Änderung automatisch.

### 5. Streaming, Werkzeuge & Feinschliff

- `#137` wurde über den einheitlichen `(message_id, part_id, part_rev)`-Vertrag behoben, sodass verlorene Wiederholungszeichen, Satzzeichen, Zeilenumbrüche und backendbedingte Canvas-Darstellungsfehler beseitigt sind.
- Verbesserungen bei `code_explore`, `edit`, PTY-Stabilität, Konsistenzregeln in `System Rules.md` und kompatiblen APIs; der Infobereich-Tooltip wurde auf `JeikCode` gekürzt.

Wechsle unter Einstellungen → Software-Update auf den Kanal **Beta**, um `v7.8.0-beta.0` zu testen. Bitte beende das Programm während der Migration älterer Sitzungen nicht erzwungen (Minimieren in den Infobereich ist sicher). Vielen Dank für deine Unterstützung!
