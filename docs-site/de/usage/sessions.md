# Tastenkürzel & Sitzungen

JeikCode kombiniert einen dauerhaften Sitzungsspeicher, Checkpoint-basiertes Zurückspulen und Terminal-Tastenkürzel, damit langlaufende Arbeit Neustarts und fehlgeschlagene Turns übersteht.

---

## Terminal-Tastenkürzel

| Tastenkürzel | Beschreibung |
| :--- | :--- |
| <kbd>Enter</kbd> | Aktuellen Prompt absenden |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> oder <kbd>Alt</kbd> + <kbd>Enter</kbd> | Neue Zeile einfügen |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Streaming unterbrechen oder laufendes Tool abbrechen |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Sitzung beenden, wenn das Eingabefeld leer ist |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Bildschirm leeren, Gesprächsverlauf behalten |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Durch den Prompt-Verlauf blättern |
| <kbd>Tab</kbd> | Slash-Befehle und Dateipfade automatisch vervollständigen |

---

## Lebenszyklus & Verwaltung von Sitzungen

### 1. Sitzungsbefehle

- **`/sessions`** (Aliase `/resume`, `/continue`): öffnet die interaktive Sitzungsauswahl und wechselt zu jeder gespeicherten Sitzung inklusive Nachrichten, Arbeitsverzeichnis und Modell;
- **`/new`**: startet eine saubere Konversation im aktuellen Verzeichnis;
- **`/rename <name>`**: benennt die aktuelle Sitzung in der Auswahl und in der WebUI-Seitenleiste um;
- **`/cd <path>`**: wechselt das Arbeitsverzeichnis und startet dort eine neue Sitzung.

### 2. Automatisches Speichern & Fortsetzen

Jeder Turn, Tool-Aufruf und jede Entscheidung wird lokal persistiert. Nach einem Absturz, versehentlichem Beenden oder Neustart führst du einfach `jeikcode` im selben Verzeichnis aus (oder nutzt `/sessions`) und machst ab dem letzten gesicherten Stand weiter.

---

## KV-Cache-Schutz (Sacred Floor)

Um das Prompt-Caching der Anbieter zu maximieren:

- ist das Konversationspräfix append-only und byte-stabil;
- werden Umgebungsfakten und Projektanweisungen (wie `AGENTS.md`) einmalig beim Sitzungsstart konsolidiert;
- werden über `/remember` und `memory.md` geschriebene Speichereinträge durch `sacred_floor` geschützt, sodass die Kontext-Compaction sie niemals verdrängt.

---

## Rückgängig machen, Zurückspulen & Checkpoints

### 1. Konversationsbezogenes `/undo`

`/undo` (oder `/undo N`) rollt den Konversationsspeicher um einen oder N Turns zurück und stellt den Prompt dieses Turns wieder im Eingabefeld her. **Es verändert niemals Dateien auf der Festplatte** — nutze `/rewind`, wenn auch Code zurückgesetzt werden soll.

### 2. Terminal-`/rewind`-Auswahl

`/rewind` (oder zweimal <kbd>Esc</kbd> bei leerem/inaktivem Eingabefeld) öffnet die Checkpoint-Auswahl:

- durchsuche die pro Turn aufgezeichneten Snapshots;
- **die Wiederherstellung der Konversation ist heute verfügbar**;
- die Code-Wiederherstellung wird mit einem ausdrücklichen Hinweis als nicht verfügbar angezeigt — der sitzungsspezifische Shadow-Store hat noch keine begrenzte GC/Quota, sodass eine Aktivierung die Festplatte erschöpfen könnte. Das Zurückspulen der Konversation ist davon nicht betroffen.

### 3. Visuelles Zurückspulen in der WebUI

Jede Assistant-Turn-Karte in der WebUI besitzt eine Zurückspul-Aktion. Sie kürzt die Konversation und den Branch-Zustand bis zu diesem Punkt, sodass du den Prompt überarbeiten und fortfahren kannst. Die Code-Wiederherstellung unterliegt derselben Sperre wie die Terminal-Auswahl (derzeit nicht verfügbar).
