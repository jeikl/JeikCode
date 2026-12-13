# Schnellstart

Dieses Tutorial führt dich von Grund auf durch den zentralen Workflow von JeikCode.

---

## 1. JeikCode installieren

Lies vor dem Start bitte die [Installationsanleitung](/de/guide/installation), um JeikCode zu installieren.

---

## 2. Vier Wege zum Starten von JeikCode

JeikCode unterstützt vier Startmodi, passend zu deiner Entwicklungsweise und Netzwerkumgebung:

### Methode 1: Desktop-Anwendung (Empfohlen)

Wenn du eine native GUI-Anwendung bevorzugst, starte JeikCode direkt vom Desktop oder über den Anwendungsstarter:

- **Sofort einsatzbereite GUI**: Startet direkt mit einem nativen Desktop-Fenster, ohne manuelle Befehle;
- **Netzwerkweite Bindung mit Auto-Token**: Der Desktop-Hintergrundserver bindet standardmäßig an `0.0.0.0` und erzeugt ein kryptografisch sicheres zufälliges Zugriffstoken;
- **Nahtlose geräteübergreifende Zusammenarbeit**: Neben der direkten lokalen Nutzung kannst du die angezeigte URL samt Token auf deinem Smartphone, Tablet oder einem anderen Laptop im selben Netzwerk öffnen und nahtlos zusammenarbeiten.

---

### Methode 2: Interaktives Terminal-CLI (TUI)

Wenn du die Befehlszeile bevorzugst, öffne ein Terminal in deinem Projektverzeichnis, gib `jeikcode` ein und drücke Enter:

```bash
jeikcode
```

Beim ersten Start führt dich JeikCode durch die grundlegende Modellkonfiguration. Du kannst auch direkt einen Projektpfad oder eine einzelne einmalige Aufgabe übergeben:

```bash
# Interaktive TUI in einem bestimmten Verzeichnis starten
jeikcode /path/to/my-project

# Nicht-interaktive Headless-Ausführung einer einzelnen Aufgabe
jeikcode run "Analyze dependencies in this project and generate a security report"
```

---

### Methode 3: WebUI aus dem Terminal starten

Wenn du im interaktiven Terminal bist und zur Browser-Webansicht wechseln möchtest, gib einfach den Slash-Befehl in das Eingabefeld ein:

```text
/webui
```

JeikCode startet einen lokalen HTTP-Dienst und öffnet automatisch deinen Browser. Die Browser-Oberfläche und das Terminal bleiben in **bidirektionaler Echtzeit-Synchronisierung (Live Sync)**. Um den Dienst zu beenden, gib `/webui stop` ein.

---

### Methode 4: Persistenter Hintergrund-Daemon & Fernverwaltung

Wenn du JeikCode als dauerhaft laufenden Hintergrund-Daemon oder auf einem entfernten Server/Gateway betreiben möchtest, führe einen einzigen Befehl im Terminal aus:

```bash
# Hintergrunddienst starten und dem Assistenten zum Aktivieren des Autostarts folgen
jeikcode --host 0.0.0.0 --port 13457 --token sk-your-secret-token
```

Das CLI erkennt automatisch deine Betriebssystemumgebung (Linux, macOS, Windows, OpenWrt), richtet den passenden Autostart-Hintergrund-Daemon ein und gibt die URL für die WebUI-Fernverwaltung aus.

> 💡 **Detaillierter Autostart & Multi-Device-Sync**: Ausführliche Details zur CLI-Autostart-Mechanik und zu integrierten Desktop-Listenern findest du im Leitfaden [Autostart & Fernzugriff](/de/guide/autostart-and-remote).

---

## 3. CodeExplore & Semantische Suche

> 💡 **Eigenes Kapitel**: Tiefere Details zu zweisprachigen Thesauri, AST-Topologien und Sprachunterstützung findest du auf der eigenen Seite [CodeExplore](/de/usage/codegraph).

CodeExplore liefert tiefgehende Architektur- und Codefluss-Intelligenz und gibt dem Agenten einen strukturellen Überblick über das gesamte Repository.

Im Normalfall musst du bei der Entwicklung in einem regulären Projekt-Repository keine Code-Indizes manuell erstellen. Der Agent wird automatisch angeleitet, Indizes zum richtigen Zeitpunkt aufzubauen und in Echtzeit aktuell zu halten. **Wenn du dich jedoch in einem Multi-Repo-Wurzelverzeichnis befindest und diese Repositories nicht zu demselben Projekt gehören, wird dringend empfohlen, Indizes manuell zu erstellen (gehe bevorzugt in jedes einzelne Unter-Repository, um getrennte Indizes aufzubauen und übermäßiges projektübergreifendes Rauschen sowie Symbolverwirrung zu vermeiden; es sei denn, dein Multi-Repo-Setup ist ein eng gekoppeltes Frontend + Backend desselben Projekts, bei dem eine gemeinsame Indexierung sinnvoll ist)**.

Die Befehle zur manuellen Indexerstellung lauten wie folgt:

### Manueller Indexaufbau

Führe den `init`-Befehl im Wurzelverzeichnis deines Ziel-Repositories aus, um die Codebasis in Sekunden zu parsen und den Cache aufzubauen:

```bash
# Erstmaliger oder inkrementeller Indexaufbau
jeikcode init

# Vollständige saubere Neuindexierung des Repositories erzwingen
jeikcode init --force
```

---

### Kernfunktionen

1. **Breite Unterstützung vieler Sprachen**:
   - Angetrieben von Tree-Sitter-Syntax-Engines mit Unterstützung für **Rust, TypeScript, JavaScript, Python, Go, Java, C, C++, C#, Vue, PHP, Ruby** und mehr;
2. **Extrem geringer Overhead & berührungslose inkrementelle Patches**:
   - Sehr geringer Speicherbedarf ohne CPU-Last im Leerlauf;
   - Dateiänderungsüberwachung in Echtzeit mit inkrementellen Einzeldatei-Patch-Updates in 1–3 ms — **danach völlig wartungsfrei durch automatische Überwachung von Dateiänderungen**;
3. **Jenseits klassischer Werkzeuge: Suche in natürlicher Sprache & Fachbegriffen**:
   - Herkömmliche Codesuchwerkzeuge verlassen sich strikt auf exakte Symbol- und AST-Namensübereinstimmungen;
   - JeikCode CodeExplore kombiniert zweisprachige Domänen-Thesauri (`thesaurus`) mit Aufruf-Topologie. **Vor allem unterstützt es Anfragen in reiner natürlicher Sprache oder Fachbegriffen** (z. B. „wie funktioniert die Stornierung einer Bestellung bei Timeout?“ oder „wo greift der Authentifizierungs-Interceptor?“), und der Agent lokalisiert präzise die relevanten Implementierungen sowie vor- und nachgelagerte Aufrufketten.

---

## 4. Interaktives Terminal (TUI)

Nach dem Start der Terminal-Umgebung siehst du das Rich-Text-Terminal von JeikCode:

```text
┌────────────────────────────────────────────────────────┐
│ JeikCode v7.1.x                [Model: claude-3-7-sonnet]│
├────────────────────────────────────────────────────────┤
│ > Hello! I'm JeikCode. Ready to help with your code.   │
│                                                        │
├────────────────────────────────────────────────────────┤
│ Type your prompt and press Enter. Type / for commands. │
└────────────────────────────────────────────────────────┘
```

- **Unteres Eingabefeld**: Gib Aufgaben in natürlicher Sprache ein (z. B. „Refactor authentication from JWT to Session cookies“).
- **Slash-Befehle**: Gib `/` ein, um das Schnellbefehlsmenü zu öffnen (`/help`, `/webui`, `/model`, `/clear` usw.).
- **Live-Tool-Karten**: Tool-Ausführungen (Lesen/Schreiben von Dateien, Shell-Befehle, Suchen) zeigen erweiterbare Echtzeitkarten mit Ausführungsstatus an.

---

## 5. Nächste Schritte

- Aktualisieren, zurückrollen oder deinstallieren: [Updates & Deinstallation](/de/guide/updates)
- CodeGraph und semantische Suche entdecken: [CodeExplore](/de/usage/codegraph)
- Kernkonfiguration und Auto-Setup kennenlernen: [KI-Schnellkonfiguration](/de/guide/configuration)
- Modelle und Anbieterkonten einrichten: [Modellkonfiguration](/de/guide/login)
- Befehle und Tastenkürzel nachschlagen: [Slash-Befehle & Tastenkürzel](/de/usage/slash-commands)
- WebUI und Remote-Zusammenarbeit erkunden: [WebUI & Fernzugriff](/de/usage/webui)
