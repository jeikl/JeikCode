# CodeExplore

CodeExplore ist eine zentrale Innovation, die JeikCode von herkömmlichen KI-Coding-Assistenten unterscheidet. JeikCode integriert eine äußerst ressourcenschonende, änderungsbewusste gewichtete Code-Graph-Engine mit nativer chinesischer und englischer semantischer Suche in natürlicher Sprache.

Ob beim Verfolgen dateiübergreifender Funktionsaufrufe und Typdefinitionen oder beim Navigieren durch unscharfe Anforderungen in gemischter natürlicher Sprache und Fachbegriffen — CodeExplore führt den Agenten zielsicher zu den exakten Implementierungsstellen.

---

## Sprach- & Ökosystem-Unterstützung

JeikCode unterstützt nativ AST-Parsing und Topologie-Extraktion für gängige Programmiersprachen:

| Sprache / Framework | Parser | Unterstützte Funktionen |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | Structs, Enums, Trait-Impls, Makro-Expansionskontexte, Modulhierarchie |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | Klassen, Funktionen, Arrow Functions, Interfaces, JSX/TSX-Exporte und -Importe |
| **Python** | Tree-Sitter Python | Klassen, Funktionen, Dekoratoren, Module, dynamische Referenzen |
| **Go** | Tree-Sitter Go | Structs, Interfaces, Funktionen, Paketmethoden, Receiver |
| **Java** | Tree-Sitter Java | Klassen, Methoden, Annotationen, Vererbungsketten, Interface-Impls |
| **C / C++** | Tree-Sitter C/CPP | Funktionsprototypen, Header-Referenzen, Klassen, Namespaces |
| **C#** | Tree-Sitter C# | Klassen, Namespaces, Properties, Async-Methoden, Pattern Matching |
| **Vue** | Tree-Sitter Vue | `<script setup>` Composition API, Template-Bindings, Komponentenabhängigkeiten |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | OOP-Strukturen, Funktionen, Klassenvererbungsnetze |

---

## Leitfaden für Indexaufbau & Konfiguration

### 1. Automatische Indexierung & Echtzeit-Änderungsüberwachung
Im Normalfall innerhalb eines Projektarbeitsbereichs ist **keine manuelle Indexierung nötig**. Der Agent initialisiert den Index automatisch bei Bedarf; während der täglichen Entwicklung überwacht die Engine Dateispeicher-Ereignisse und wendet inkrementelle Einzeldatei-Diff-Patches an (Updates in 1–3 ms), ohne dass manuelle Neuaufbauten erforderlich sind.

### 2. Best Practices für Multi-Repositories
Wenn JeikCode aus einem übergeordneten Verzeichnis gestartet wird, das mehrere unabhängige Repositories enthält:
- **Es wird dringend empfohlen, den Index jeweils innerhalb jedes einzelnen Projektverzeichnisses zu starten oder aufzubauen**;
- Dies verhindert projektübergreifende Symbolkollisionen und unnötiges Indexierungsrauschen;
- *Ausnahme*: Monorepos mit einer einheitlichen Full-Stack-Architektur (z. B. `web/` und `server/` im selben Repository).

### 3. Manuelle Erstellung

Gib `/init` direkt im WebUI-Eingabefeld ein, um den Code-Graphen für den aktuellen Arbeitsbereich zu erstellen, ohne in ein Terminal wechseln zu müssen.

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="Eingabe von /init in der WebUI zum Aufbau des Code-Graphen"
  title="Aus der WebUI erstellen"
  description="Wähle /init im Eingabefeld, um den Code-Graphen für das aktuelle Projekt zu erzeugen."
/>

Du kannst den CLI-Befehl auch im Projektwurzelverzeichnis ausführen:

```bash
# Erstmaliger oder inkrementeller Indexaufbau
jeikcode init

# Vollständigen Neuscan und Neuaufbau erzwingen (leert vorherigen Cache)
jeikcode init --force
```

### 4. Integration mit dem Tool `code_explore`
Während der Aufgabenausführung fragt das Modell den Code-Graphen über das eingebaute Tool `code_explore` ab:

```text
User: "Explain how user login JWT authentication and middleware interceptors work."
↓
Agent invokes: code_explore(path="src", query="user login JWT auth middleware")
↓
Code Graph:
1. Expands query via thesaurus to TokenValidator, verify_token, AuthMiddleware
2. Resolves call topology and extracts context code chunks
3. Aggregates upstream interceptor pipelines and downstream route handlers
↓
Agent returns exact execution timeline and file line references
```

Du kannst übergeordnete fachliche oder architektonische Fragen stellen, ohne vorab exakte Dateinamen oder Symbolsignaturen zu kennen.

---

## Code-Graph-Ignoriersystem: .gitignore und .codegraphignore

Damit der Code-Graph-Index ein maximales Signal-Rausch-Verhältnis und Abrufzeiten unter einer Millisekunde beibehält, arbeitet die Indexierungs-Engine mit strikten Ignorier- und Filtermechanismen und unterstützt **automatischen `.gitignore`-Abgleich**, **eigenständige Entkopplung** sowie **hartcodierte Standardregeln**.

### 1. Standardmäßige Bindung an `.gitignore`
In regulären Git-Repositories hält sich der Code-Graph-Crawler (angetrieben von einer durchsatzstarken `git ls-files`-Pipeline) **standardmäßig strikt an die `.gitignore`-Regeln des Repositories**. Externe Abhängigkeiten (`node_modules/`, `target/`), Build-Ausgaben, temporäre Caches und lokale Konfigurationsdateien werden automatisch übersprungen und verschmutzen den Graphen nie.

### 2. Tiefe Entkopplung: Eigenes `.codegraphignore`
In Unternehmens-Codebasen und Team-Workflows kommt es häufig vor, dass **bestimmte Dateien in Git eingecheckt und verfolgt werden müssen, aber niemals vom Code-Graphen geparst oder indexiert werden sollen**:
- Riesige Testdatensätze (Mock-JSON, Datenbank-Fixtures, große SQL-Seed-Skripte);
- Eingebundene Vendor-Abhängigkeiten und minifizierte UMD-Bundles (z. B. mitgelieferte UI-Bibliotheken);
- Automatisch generierte Protokoll-Stubs (Protobuf-Ausgaben, umfangreiche ORM-Entity-Mappings);
- Eingebundene statische Binär-Assets oder Vorlagendateien.

Würde man diese zu `.gitignore` hinzufügen, könnte Git notwendigen Code nicht mehr verfolgen. **JeikCode entkoppelt die Code-Graph-Indexierung sauber über `.codegraphignore` von den Git-Ignorierregeln**:
- **Kernmechanismus**: **Jede in `.codegraphignore` deklarierte Datei oder jedes Muster wird vom Code-Graph-Indexer übersprungen, selbst wenn die Datei aktiv in Git verfolgt und committet ist!**
- **Syntaxstandards**: Vollständig kompatibel mit gängiger Glob- und GitIgnore-Syntax (unterstützt Wildcards `*`, Verzeichnisanker `/` und Negativmuster `!`).

#### Konfigurationsorte
Du kannst `.codegraphignore` an jedem der folgenden Orte ablegen (automatisch kaskadierend vom lokalen Projekt bis zum globalen Gültigkeitsbereich):
1. **Arbeitsbereichs-Wurzelverzeichnis (Empfohlen)**: `<workspace>/.codegraphignore` (gilt für das aktuelle Projekt)
2. **Projekt-Punktordner**: `<workspace>/.jeikcode/.codegraphignore`
3. **Globale Benutzerkonfiguration**: `~/.jeikcode/.codegraphignore` (gilt global für alle lokalen Projekte)

#### Beispielvorlage
Erstelle oder bearbeite `.codegraphignore` und gib Muster an, die vom Code-Graph-Parsing ausgeschlossen werden sollen:

```sh
# ==============================================================================
# .codegraphignore — Ignorierregeln für Code-Graph & Symbolindex
# ==============================================================================
# Unabhängig davon, ob Dateien in Git verfolgt werden, werden passende Einträge aus CodeGraph ausgeschlossen.

# 1. Generierte & minifizierte Assets
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. Frontend-Abhängigkeiten & Build-Caches
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Python Virtual Environments & Bytecode
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Java- / JVM-Build-Artefakte
.gradle/
*.class
*.jar
*.war

# 5. Rust-Build-Targets
target/
*.rlib

# 6. C / C++ / Native Binaries & Symbol-Dumps
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. C#- / .NET-Ausgaben (nur MSBuild-Konfigurationsordner; ein Ordner namens bin kann Quellcode sein)
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Go- / PHP-In-Tree-Vendors
vendor/

# 9. IDEs & OS-Metadaten
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **Hot Reload**: Änderungen an `.codegraphignore` werden sofort beim nächsten Index-Neuaufbau wirksam (oder sobald das Speichern einer Datei die inkrementelle Überwachung auslöst bzw. über `jeikcode init --force`).

### 3. Eingebaute hartcodierte Schutzmechanismen
Selbst in Projekten ohne `.gitignore` oder `.codegraphignore` wendet die JeikCode-Engine eingebaute Schutzfilter an:
- **Verzeichnis-Ausschlussliste (`SKIP_DIR_NAMES`)**: Überspringt automatisch `node_modules`, `target`, `obj`, `dist`, `build`, `.venv`, `vendor`, `coverage` und andere Build-/Abhängigkeitsordner. Ein Verzeichnis namens `bin` bleibt erhalten (Rust `src/bin`, Ruby- und npm-`bin/` sind Quellcode); `bin/Debug` und `bin/Release` werden weiterhin ausgefiltert;
- **Erkennung generierter Dateien (`is_generated_source`)**: Überspringt `*.designer.cs`, `*.g.cs`, `*.AssemblyAttributes.cs`, `*.min.js`, `*.bundle.js`, `*.map` und ähnliche generierte oder minifizierte Dateien. Manuell geschriebene `Properties/AssemblyInfo.cs` bleiben im Index;
- **Abfangfilter für minifizierte Web-Bundles (`is_minified_web_bundle`)**: Erkennt dichte JS-/CSS-Dateien (>32 KB mit <4 Zeilenumbrüchen in den ersten 4 KB), um AST-Aufblähungen in Tree-Sitter zu verhindern;
- **Größenlimits pro Datei (`max_index_file_bytes`)**: Obergrenze von 256 KB für Web-Skripte/-Styles und 768 KB für allgemeinen Quellcode.
