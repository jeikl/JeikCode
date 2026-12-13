# Interaktive Rückfragen & Genehmigungen

Um zu verhindern, dass Modelle eigenmächtig destruktive Änderungen vornehmen oder bei mehreren architektonischen Wegen raten, integriert JeikCode **interaktive Benutzerklärung** und **Aktions-Genehmigungsschranken**.

---

## Interaktive Klärung (`request_user_input`)

Wenn Aufgabenanforderungen mehrdeutig sind, mehrere tragfähige Alternativen bestehen oder bestimmte Geheimnisse/Zugangsdaten fehlen, fragt JeikCode aktiv nach einer Eingabe:

```text
? Please select the migration strategy:
  ❯ 1. Strategy A: Smooth migration with backward-compatible deprecation
    2. Strategy B: Breaking refactor directly to the new architecture
    3. Strategy C: Custom user approach
```

### Unterstützte Frageformate
1. **Einzelauswahl**: Wähle eine Option aus sich gegenseitig ausschließenden Architektur- oder Konfigurationsalternativen;
2. **Mehrfachauswahl**: Hake mehrere Komponenten, Flags oder Testsuiten an, die einbezogen werden sollen;
3. **Texteingabe**: Sichere Abfrage nicht konfigurierter API-Tokens, eigener Portnummern oder Dateipfade.

Nutze im Terminal die Pfeiltasten, Leertaste und Enter, oder klicke in der WebUI direkt auf die interaktiven Karten-Schaltflächen.

---

## Aktions-Genehmigungsschranken

JeikCode kategorisiert Operationen nach Risikostufe, um strenge Sicherheitsgrenzen zu gewährleisten:

### 1. Automatisch genehmigte Leseaktionen
- Inspizieren von Dateien und Verzeichnisstrukturen (`read`), Mustersuche (`grep`), Pfadabgleich (`glob`);
- Symbolverfolgung über AST-Code-Graphen (`code_explore`);
- Sichere reine Lese-Shell-Befehle (z. B. `git status`, `cargo check`).

### 2. Geschützte destruktive Aktionen
- Großflächige Verzeichnislöschungen oder umfangreiche Dateiumschreibungen;
- Gefährliche Shell-Aufrufe (`rm -rf`, Beenden von Prozessen, Rechteausweitungen);
- Ausgehende Netzwerkanfragen, die ungeprüfte Payloads an nicht vertrauenswürdige Endpunkte senden.

Wird eine geschützte Aktion ausgelöst, heben sowohl das Terminal als auch die WebUI das Diff oder den Befehl hervor und pausieren die Ausführung, bis du ausdrücklich zustimmst.
