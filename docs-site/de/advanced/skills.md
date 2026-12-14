# Agent-Skills-Ökosystem

JeikCode unterstützt modulare Agent Skills. Ein Skill bündelt Domänenregeln, Workflows, API-Konventionen und Prompt-Vorlagen in einer wiederverwendbaren Einheit, die das Modell bei Bedarf laden oder der Benutzer explizit einfügen kann.

## 1. Was ist ein Agent Skill?

Ein Skill ist ein eigenständiges Verzeichnis mit **Auslösespezifikationen, Nutzungshinweisen und Workflow-Vorlagen**. Das Modell ordnet Skills passend zur Aufgabe zu, während Benutzer sie über das Eingabefeld oder das Slash-Befehlsmenü aufrufen können.

## 2. Skill-Verzeichnisse & Priorität

JeikCode durchsucht diese Verzeichnisse von niedriger nach hoher Priorität:

### Global

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (oder das durch `JEIKCODE_HOME` konfigurierte Verzeichnis)

### Arbeitsbereich

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

Spätere Skills mit demselben Namen überschreiben frühere, sodass `.jeikcode/skills` im Arbeitsbereich die höchste Priorität besitzt. Die Einstiegsdatei darf `SKILL.md` oder `skill.md` heißen (ohne Beachtung der Groß-/Kleinschreibung).

Benutzerdefinierte Slash-Befehle sind keine Skills. Dateien unter `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/` und `.agents/commands/` sind ausschließlich vom Benutzer aufrufbare Vorlagen.

## 3. Visuelle Verwaltung in der WebUI

Öffne **Systemeinstellungen → MCP & Skills → Skills**, um:

- zwischen Gültigkeitsbereich Global und Arbeitsbereich zu wechseln;
- lokale Skills zu erstellen, zu bearbeiten, zu importieren und zu löschen;
- Quelle und Beschreibung eines Skills einzusehen;
- Skills zu aktivieren oder zu deaktivieren;
- Änderungen unmittelbar nach dem Speichern per Hot-Reload zu übernehmen.

Das **Skills**-Panel in der Seitenleiste bietet schnelles Durchsuchen und Umschalten. Das `+`-Menü im Eingabefeld fügt `/<skill-name>` ein. Nutze im Terminal `/skills`, um aktive Skills aufzulisten, oder `/reload`, um sie neu zu laden.

## 4. Deaktivierungsstatus

Die Deaktivierung von Skills wird gespeichert in:

- **Global**: `$JEIKCODE_HOME/skills/disabled.json`
- **Projekt**: `<workspace>/.jeikcode/skills/disabled.json`

Ein gleichnamiges Skill ist nicht verfügbar, sobald einer der beiden Gültigkeitsbereiche es deaktiviert. Entferne den Eintrag, um es wieder zu aktivieren.

## 5. `SKILL.md`-Format

Jedes Skill ist ein eigenständiges Verzeichnis mit YAML-Frontmatter am Anfang seiner Einstiegsdatei:

```markdown
---
name: code-review-expert
description: Tiefgehendes Sicherheits- und Performance-Audit auf Null-Pointer, Nebenläufigkeits-Races und Ressourcenlecks.
---

# Code-Review-Expertenleitfaden

Handle als Principal Engineer und prüfe den bereitgestellten Code:

1. Nebenläufigkeit: Lock-Granularität, Deadlocks und gemeinsamer Zustand;
2. Ressourcen-Lebenszyklus: Dateien, Verbindungen und Streams;
3. Sicherheit: SQL-Injection, Deserialisierung und Klartext-Zugangsdaten;
4. Performance: wiederholtes Klonen und versehentliche O(N²)-Schleifen.

## Ausgabeanforderungen
- Beginne mit den schwerwiegendsten Befunden;
- Füge Zeilennummern, Korrekturen und Vorher/Nachher-Diffs bei.
```

## 6. Progressive Struktur & Sofortiges Neuladen

Komplexe Skills sollten Referenzen und Skripte in Unterverzeichnisse auslagern, um beim Kaltstart nicht übermäßig viel Kontext zu laden:

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Skill-Inhalte werden wörtlich über `use_skill` geladen; `$ARGUMENTS`, `$N`, `${SKILL_DIR}` und `` !`cmd` `` werden auf der Skill-Ebene nicht expandiert. Benutzerdefinierte Befehls-Vorlagen expandieren diese Platzhalter vor dem Senden.

Beim Speichern eines Skills wird es über die WebUI-Einstellungsseite oder `/reload` sofort neu geladen. Das Skill steht ab dem nächsten Turn ohne Prozessneustart zur Verfügung.
