## Willkommen beim neuesten JeikCode

Für das beste Erlebnis **empfehlen wir dringend ein Upgrade auf v7.7.0 oder höher**.

Wichtige Verbesserungen dieser Version:

- **Deutlich höhere Stabilität**: Zahlreiche Fehler in WebUI, TUI und der Vorab-Komprimierung wurden behoben.
- **Gemeinsame Kontrolle über interaktive Terminals**: Beidseitige Übergabe der Eingabe zwischen Modell und Benutzer sorgt für reibungslose manuelle Eingaben und Freigaben.
- **Konsistenz über den gesamten Lebenszyklus**: Sitzungen, Aufgaben und mehrere Ansichten bleiben einheitlich synchronisiert, was Automatisierung, Langzeitaufgaben und Parallelität deutlich verbessert.

### Praxistest über fast drei Stunden

In einem realen Test mit **DeepSeek-V4.1-flash-1214** lief eine durchgehende Aufgabe über nahezu **3 Stunden** mit starken Ergebnissen und flüssiger Steuerung:

- Pausen zwischen Werkzeugaufrufen wurden gezielt genutzt, um unabhängige Aufgaben parallel voranzubringen;
- auch nach mehreren Komprimierungsrunden blieb die Kontinuität des Arbeitsflusses stabil erhalten.

### Empfohlene Einstellungen

#### 1. Werkzeuge & Zeitlimits

![Empfohlene Einstellungen für Werkzeuge und Zeitlimits](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-timeouts.png)

| Einstellung | Empfohlener Wert |
| :--- | :--- |
| Bash-Aufweckstufen | `60 s → 120 s → 240 s` |
| Prüfintervall für interaktive Terminals | `30 s` |
| Zeitlimit für Antwort-Header | `240 s` |
| Zeitlimit bis zum ersten Token | `240 s` |
| Maximales Zeitlimit für Phasenwechsel | `360 s` |

#### 2. Kontext & Komprimierung

![Empfohlene Einstellungen für Kontext und Komprimierung](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-compaction.jpg)

| Einstellung | Empfohlener Wert | 1M-Vorschau (980K nutzbare Eingabe) |
| :--- | :--- | :--- |
| Standard-Komprimierungsschwelle | `88%` | `862.4K` |
| Vorlauf für Vorab-Komprimierung | Automatisch | `-48K` (Start bei `814.4K`) |
| Maximalschwelle während der Vorab-Komprimierung | `95%` | `931K` |
| Wartezeit nach Überschreiten der Maximalschwelle | `10 s` | — |
| Gesamtzeitlimit für Komprimierungszusammenfassung | `600 s` | — |
| Mindestanteil für frischen Gesprächsverlauf | `13%` | `≥ 127.4K` |

Vielen Dank für eure Unterstützung und euer Feedback.
