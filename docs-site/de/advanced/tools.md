# Katalog der eingebauten Tools

JeikCode ist mit einer industrietauglichen Suite nativer Tools ausgestattet, die das Lesen/Schreiben von Dateien, chirurgische Code-Bearbeitung, Shell-Ausführung, semantische Code-Graph-Traversierung und Systemintrospektion abdeckt.

---

## Tool-Referenz

| Tool | Zweck | Zentrale Eigenschaften & Sicherheit |
| :--- | :--- | :--- |
| `read` | Dateiinhalte lesen, Bilder inspizieren oder Verzeichnisbäume anzeigen | Kanonisches `read` (Alias `read_file`); zeilennummeriert, unterstützt Offset-/Limit-Seitenumbruch und Schlüsselwort-Anker |
| `edit` | Chirurgische exakte String-Ersetzungen im Code | Kanonisches `edit` (Alias `edit_file`); präziser String-Abgleich verhindert ungewollte Komplettüberschreibungen |
| `write` | Vollständige Dateierstellung oder komplette Ersetzung | Kanonisches `write` (Alias `write_file`); legt übergeordnete Verzeichnisse automatisch rekursiv an |
| `glob` | Dateien finden, die Wildcard-Mustern über Ordner hinweg entsprechen | Schneller plattformübergreifender Abgleich von Dateipfadmustern |
| `grep` | Regex- (oder wörtliche) Inhaltssuche über Dateien hinweg | Intelligente Groß-/Kleinschreibung, glob-Filter, Ausgabemodi, offset-Seitennavigation, Ausschluss sensibler Pfade; umgebenden Kontext mit `read` lesen |
| `run_command` | Shell-Befehle im nativen Terminal ausführen | Kanonisches `run_command` (Alias `bash`); Leerlauf-Schutzmechanismen, residente Hintergrundjobs liefern PID und Port zurück |
| `code_explore` | Semantische Code-Graph- & Symbolerkundung | Zweisprachiger Thesaurus-Abgleich für tiefgehende Symboldefinitionen und Auflösung von Aufrufgraphen |
| `todo_write` | Strukturierte mehrstufige Aufgaben-Checklisten pflegen | Kanonisches `todo_write` (Alias `todo`); plant, verfolgt und führt Aktionspakete zusammen |
| `request_user_input` | Interaktive Benutzerklärung und Rückfragen | Einzel-/Mehrfachauswahl sowie Texteingabe für Architekturentscheidungen oder fehlende Tokens |
| `jeikcode_config` | Globale & Arbeitsbereichs-Konfigurationsverwaltung | Modulleitfäden abfragen (`guide`) oder Konfigurationen in aktiven Sitzungen per Hot-Reload neu laden (`reload`) |
| `task` | Parallele Subagents starten | Schreibgeschützte `explore`- und pfadbegrenzte `worker`-Subagents |

---

## Semantischer Code-Graph & Zweisprachiger Thesaurus (`code_explore`)

In Unternehmens-Codebasen erzeugen einfache `grep`-Abfragen oft überwältigendes Rauschen und Fehlalarme. JeikCode bietet semantische, AST-gestützte Code-Intelligenz:

### 1. Zweisprachiger Thesaurus-Abgleich
JeikCode integriert einen zweisprachigen Synonym-Thesaurus. Bei Abfragen mit Fachbegriffen (z. B. „wie wird die Authentifizierung validiert?“) gleicht die Engine englische Codesymbole (z. B. `AuthClaims`, `verify_token`) ab und bildet Aufrufhierarchien präzise ab.

### 2. Präzise Referenz- & Aufrufgraph-Auflösung
Mithilfe von Parsing auf AST-Ebene isoliert `code_explore`:
- Symbol-**Definitionen**;
- Exakte **Lese- und Schreib-Aufrufstellen**;
- Vollständige **vor- und nachgelagerte Aufrufgraphen**.
