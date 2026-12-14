# Projektanweisungen & Prompt-Vorlagen

JeikCode verwaltet Systemprompts, Projektregeln, Benutzereinstellungen und persistenten Speicher in getrennten Schichten. Die globale Konfiguration liegt unter `~/.jeikcode/`; die Projektkonfiguration liegt im Wurzelverzeichnis des Arbeitsbereichs oder in `.jeikcode/`. Änderungen werden automatisch per Hot-Reload übernommen.

## 1. Prompt-Blöcke & Gültigkeitsbereich

Systemprompts sind reine Markdown-Module, die aus zwei Gültigkeitsbereichen geladen werden:

- **Global**: `~/.jeikcode/prompts/*.md`
- **Arbeitsbereich**: `<workspace>/.jeikcode/prompts/*.md`
- **Reihenfolge und Umschalter**: `order.json` in jedem Verzeichnis speichert Modulreihenfolge, Aktivierungsstatus, Rolle und das Verhalten bei der ersten Benutzeranfrage.

Standardmodule umfassen `System Rules.md`, `Command Execution.md` und `Explore Strategy.md` sowie das eingebaute Benutzerbereich-Asset `Toolcall Batch.md`, das vor der ersten echten Benutzernachricht injiziert wird. `Environment` besteht aus eingebauten schreibgeschützten Laufzeitinformationen und besitzt keine Datei auf der Festplatte.

Unter **Systemeinstellungen → Prompts** kannst du zwischen Global und Arbeitsbereich wechseln, Module bearbeiten, per Drag-and-Drop neu anordnen, Blöcke aktivieren oder deaktivieren sowie `user-wrap` und die erste Benutzereingabe in der Vorschau prüfen.

## 2. Projektanweisungen & Globale Einstellungen

### Projektanweisungen

JeikCode wählt die erste nicht-leere Datei aus dem Wurzelverzeichnis des Arbeitsbereichs in dieser Reihenfolge (ohne Beachtung der Groß-/Kleinschreibung):

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

Projektanweisungen werden als `<project_instructions>` injiziert und definieren Coding-Stil, Branch-Regeln, Architekturvorgaben und Testanforderungen. Projektregeln haben Vorrang vor globalen persönlichen Einstellungen und den Standard-Systemregeln.

### Globale persönliche Einstellungen

Projektübergreifende persönliche Präferenzen liegen in:

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

Ältere Dateien auf Wurzelebene werden automatisch nach `preferences/` migriert. Globale Präferenzen werden als `<user_preferences>` injiziert und greifen nur dann, wenn sie nicht im Widerspruch zu Projektregeln stehen.

### Cache-Stabilität

Projektanweisungen, globale Präferenzen und Wissenspakete bleiben über eine gesamte Sitzung hinweg stabil. Compaction verwirft sie nicht, sodass Prompt-Caching-Präfixe erhalten bleiben.

## 3. Benutzer-Prompt-Wrapper (`user-wrap.md`)

`user-wrap.md` umschließt automatisch jede abgesendete Benutzereingabe. Die Auflösungsreihenfolge lautet:

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

Die Vorlage muss den Platzhalter <span v-pre><code>{{input}}</code></span> enthalten:

::: v-pre
```markdown
Schlage eine Implementierung für folgende Anfrage vor:

{{input}}

Anforderungen:
1. Rückwärtskompatibilität wahren;
2. Nach Änderungen relevante Tests ausführen;
3. Das Ergebnis auf Deutsch erklären.
```
:::

Gespeicherte Änderungen gelten ab der nächsten Benutzereingabe ohne Neustart.

## 4. Persistenter Speicher (`memory.md`)

Memory speichert technische Fakten, private Registries und persönliche Präferenzen sitzungsübergreifend:

- **Global**: `~/.jeikcode/preferences/memory.md`
- **Projekt**: `<workspace>/.jeikcode/preferences/memory.md`

Schnelles Speichern aus dem Terminal:

```text
/remember All API responses in this service must wrap in ApiResponse<T>
/remember -g Use Conventional Commits for every commit
```

Memory wird als `synthetic User`-Nachricht unter `sacred_floor`-Schutz injiziert und bleibt auch nach vielen Turns und `/compact` verfügbar.

## 5. Visuelle Verwaltung in der WebUI

**Systemeinstellungen → Prompts** bietet:

- Umschalten zwischen Gültigkeitsbereich Global / Arbeitsbereich;
- Bearbeiten, Sortieren und Umschalten von Markdown-Modulen;
- Vorschauen für `user-wrap` und die erste Benutzereingabe;
- Warnungen bei ungespeicherten Änderungen sowie Speichern per `Ctrl+S` / `Cmd+S`;
- Einen Umschalter für die GitHub-Co-Autorschafts-Angabe.

Du kannst weiterhin `/init` im Terminal nutzen, um eine Projekt-`AGENTS.md` zu erzeugen, oder die Markdown-Dateien direkt bearbeiten.
