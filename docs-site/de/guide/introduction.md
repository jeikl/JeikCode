# Was ist JeikCode?

Dieser Agent gehört dir.

JeikCode ist ein minimalistischer, auf Cache-Effizienz getrimmter KI-Coding-Agent, geschrieben in Rust. Jeder Prompt ist auf schlanken Kontext, aggressives Caching und klare Intention ausgelegt. Jedes Tool wurde vom Autor immer wieder verfeinert. Jede Interaktion und Designentscheidung entstand aus der Beobachtung nahezu jedes Agents auf dem Markt.

Er arbeitet sowohl mit tool-orientierten Modellen – von leichtgewichtigen Modellen bis hin zu Frontier-Modellen wie Claude, Grok, DeepSeek und Step – als auch mit terminal-orientierten Modellen wie GPT und Mimo.

## Plattformübergreifend & minimaler RAM

JeikCode unterstützt Windows, Linux, macOS, OpenWrt, iStoreOS und nahezu jede gängige Plattform. Ohne eingebundene MCP-Server startet das Backend kalt mit nur 20 MB RAM. Es läuft auf dem Desktop, als TUI und im Web – und sogar auf einem gewöhnlichen 256-MB-Router, Amlogic-Boxen, Raspberry Pi, NAS-Geräten sowie leistungsschwachen Servern. Der Fernzugriff unterstützt HTTP und HTTPS.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="JeikCode-Desktop-Arbeitsbereich mit Sitzungen, Code-Graph und Git-Steuerung"
  title="Desktop-Arbeitsbereich"
  description="Sitzungen, Code-Graphen, Git-Operationen und der Editor befinden sich gemeinsam in einem Arbeitsbereich."
/>

Native SSH-Unterstützung und ein leistungsstarker Bot-Team-Modus stehen auf der Roadmap.

## Minimalistisch

Ein KI-Agent wird nicht automatisch besser, nur weil er kleiner ist.

Wer ernsthaft Agents entwickelt hat, weiß, dass die eigentliche Arbeit darin besteht, Neuerfindungen des Rads, nutzlose Reasoning-Traces, Tool-Fehler, Formatfehler und Syntaxkompatibilitätsprobleme zu vermeiden, die Code selbst lösen kann. Das Modell soll sich auf das eigentliche Problem konzentrieren – denn das ist der teure Teil.

## Hohe Cache-Effizienz

Jede JeikCode-Anfrage folgt exakt dem Verhalten der vier großen KI-Protokolle. Die Cache-Trefferquote erreicht 99 % oder mehr, schützt die First-Token-Geschwindigkeit und hält die Kosten unter Kontrolle.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode-Panel für Token- und Cache-Nutzung"
  title="Cache-Treffer und Token-Verbrauch"
  description="Prüfe Kontext-, Eingabe-, Cache- und Ausgabeverbrauch direkt nach jeder Anfrage."
/>

## Geschwindigkeit

Wir haben uns von CodeGraph inspirieren lassen, dem Open-Source-Code-Graph-MCP, das enorm populär wurde. In der Produktion funktionierte es für uns jedoch nicht gut: Es bevorzugt Codesymbole gegenüber natürlicher Sprache.

Daher entwickelte der Autor CodeExplore, ein lokales vektorisiertes Code-Graph-Tool rund um diese Idee. Damit findest du zentralen Business-Code direkt über natürliche Sprache – mit einem äußerst sparsamen Tool-Kontext-Design.

## Volle Kontrolle

Wir bieten die Freiheit von Pi, jedoch mit mehr Zurückhaltung als Pis Minimalismus.

Du kannst jeden JeikCode-Prompt, jedes Tool, jeden MCP-Server, jedes Skill, jede globale Regel und jeden Projekt-Scope anpassen. Pi ist ein gutes Agent-Produkt, aber seine Reasoning-Erfahrung kann für Agents mühsam sein: Ein zu minimalistisches Tool-Design und Kontext-Setup machen aus einem einstufigen Befehl fünf Schritte voller unnötiger Wiederholungen, während irrelevante Quoting-Fehler weitere Zeit kosten.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode-Einstellungen für Prompts und Regeln',
      title: 'Prompts und Regeln',
      description: 'Konfiguriere Systemregeln, Ausführungsstrategien und Prompt-Wrapping global oder pro Arbeitsbereich.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode-Verwaltung für MCP-Server',
      title: 'MCP-Server',
      description: 'Verwalte externe Tools, Verbindungsstatus und Gültigkeitsbereich zentral an einem Ort.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode-Verwaltung für Skills',
      title: 'Skills',
      description: 'Verwandle Domänenwissen in wiederverwendbare Workflows, die bei Bedarf aktiviert werden.',
    },
  ]"
/>

## Interaktion

Jedes Tastenkürzel und jedes Designdetail stammt aus den eigenen Schmerzpunkten des Autors.

Du kannst Agent-Rückfragen mit Zifferntasten beantworten, mit Esc zurückgehen, mit Enter absenden und eine terminalähnliche Eingabehistorie mit Hoch/Runter nutzen. Der Editor unterstützt außerdem VS-Code-ähnliche Vorschau-Bearbeitung per Ctrl+Shift+V.

Sobald du dich an JeikCode gewöhnt hast, wirst du dich über die Tastenkürzel jedes anderen Agents beschweren.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode-Terminal-TUI-Sitzung"
  title="Terminal-TUI"
  description="Befehle, Tool-Ausführungen und Gesprächsverlauf bleiben in einem tastaturzentrierten Flow."
/>

## Modelle und Protokolle

JeikCode unterstützt nativ OpenAI Chat Completions, OpenAI Responses, Anthropic Messages und Google Gemini und verbindet sich über diese Protokolle mit Modellen wie Claude, GPT, DeepSeek, Grok, Step und Mimo.

## Roadmap

- Nativer SSH-Zugriff
- Leistungsstarker Bot-Team-Modus

## Nächste Schritte

- [JeikCode installieren](./installation)
- [Schnellstart](./getting-started)
- [Modelle konfigurieren](./configuration)
