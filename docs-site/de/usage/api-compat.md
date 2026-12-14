# API-Kompatibilitätsendpunkte (OpenAI, Anthropic)

Beim Start mit `jeikcode --host` oder `jeikcode serve` stellt JeikCode standardkonforme LLM-HTTP-Endpunkte auf demselben Port wie die WebUI bereit. Drittanbieter-Clients, IDE-Plugins, Übersetzungstools und Automatisierungs-Agents können sich mit ihren vorhandenen SDKs verbinden.

Diese Endpunkte sind **kein zustandsloser Proxy**. JeikCode ist ein zustandsbehaftetes Agent-Backend: Prompt, Verlauf, Tools, Checkliste, Compaction und Outline liegen vollständig auf dem Server. Eine Anfrage wird so behandelt, als würde ein Benutzer im WebUI-Eingabefeld eine Nachricht eingeben und auf Senden klicken. Nur die neueste Benutzernachricht wird übernommen; alles Weitere verwaltet das Backend.

---

## 1. Unterstützte Endpunkte

| Methode | Pfad | Protokoll & Beschreibung |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | **OpenAI Chat Completions**-kompatibles Protokoll (SSE-Streaming, Thinking-Blöcke, Tool-Aufrufe) |
| `POST` | `/v1/responses` | **OpenAI Responses**-kompatibles Protokoll |
| `POST` | `/v1/messages` | **Anthropic Claude Messages**-Protokoll |
| `GET` | `/v1/models` | Alle eingebundenen Modelle auflisten (IDs im Format `account/model`) |
| `GET` | `/v1/anthropic/models` | Modellliste im Anthropic-Format (dieselben `account/model`-IDs) |
| `GET` | `/v1/models/{id}` | Ein einzelnes Modell abrufen (Slash-sicher) |
| `GET` | `/v1/sessions` | JeikCode-Sitzungen auflisten; filterbar über `?user=<session-key>` |
| `GET` | `/v1/sessions/{id}` | Eine Sitzung per UUID, Präfix oder exaktem `user`-Schlüssel auslesen |

Die drei Chat-Endpunkte akzeptieren ihre nativen Wire-Formate und liefern ihre nativen Antwort-/SSE-Strukturen zurück. JeikCode-spezifische Metadaten werden additiv unter dem `jeikcode`-Objekt mitgeliefert, sodass Standard-SDK-Parser sie ignorieren können.

---

## 2. Authentifizierung

Übergib das beim Start konfigurierte Bearer-Token:

```http
Authorization: Bearer <your-token>
```

Lasse den Header nur dann weg, wenn der Daemon mit `--no-token` gestartet wurde.

---

## 3. Konversationssemantik

### 3.1 Nur die neueste Benutzernachricht wird übernommen

Das Backend verwaltet den Konversationsverlauf selbst. Für jede Anfrage gilt:

- Nur die **letzte Nachricht mit `role=user`** wird als neuer Turn verwendet.
- Frühere `user`- / `assistant`- / `tool`-Nachrichten, einschließlich eines abschließenden Assistant-Prefills, werden ignoriert.
- Sende die neue Benutzernachricht nach Möglichkeit als letzte Nachricht; eine nachgestellte Assistant-/Tool-Zeile wird ignoriert und nicht erneut abgespielt.
- Clientseitige `system`- / `developer`-Nachrichten sowie `instructions` aus OpenAI Responses werden ignoriert. Systemprompt des Backends, Projektregeln (`AGENTS.md`), Speicher, Skills, MCP-Tools und Glossar sind die einzigen Anweisungsquellen.
- Sende die neue Benutzernachricht als letzte Nachricht der Anfrage. Spiele nicht die gesamte Konversation erneut ab.

Das ist beabsichtigt: Es entspricht exakt dem Vertrag eines schlanken Frontends, das eine Nachricht an die WebUI sendet. Ebenso bedeutet es, dass ein clientseitiger Verlauf keine fehlende serverseitige Sitzung ersetzen kann — wenn du `user` weglässt, erzeugt jede Anfrage eine neue Sitzung.

### 3.2 `user` ist der Sitzungsschlüssel

`user` ist ein dauerhafter Sitzungsschlüssel, nicht bloß eine Kennung zur Missbrauchserkennung:

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analyze this repository" }]
}
```

- Gleicher `user`-Wert: setzt dieselbe JeikCode-Sitzung fort.
- Anderer `user`-Wert: legt eine andere Sitzung an.
- Weggelassenes oder leeres `user`: für diese Anfrage wird ein flüchtiger Schlüssel `api-<uuid>` erzeugt. Anonyme Anfragen teilen sich niemals eine globale Sitzung.

Der Server speichert den Schlüssel als unveränderlichen `protocol_key` neben der Sitzung, sodass das Umbenennen der Sitzung in der WebUI das Fortsetzen per API nicht unterbricht. Die Antwort enthält stets die aufgelöste Identität:

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

Clients, die `user` nicht setzen können, dürfen `jeikcode.session_id` für Diagnosen auslesen, der unterstützte Vertrag zum Fortsetzen bleibt jedoch der `user`-Schlüssel. Es sind weder benutzerdefinierte Header noch Zusatzfelder nötig.

### 3.3 Auto-Modus, keine Genehmigungsdialoge

Jeder `/v1/*`-Turn wird zwangsweise auf **Auto**-Genehmigung gesetzt:

- Keine `permission_request` und kein interaktives Genehmigungsmodal.
- Kein `user_input_request`-Modal.
- Der globale Modus-Umschalter der WebUI (Plan / Build / Accept Edits) beeinflusst API-Turns nicht.
- Wenn das Modell `request_user_input` aufruft, wird die Frage als endgültiger Text des Assistenten zurückgegeben und der Tool-Aufruf abgelehnt, sodass das Modell auf die nächste Benutzernachricht wartet. Der API-Client antwortet, indem er die nächste Benutzernachricht sendet.

Dies ist der Modus „Modell fragt in Klartext“. Eine Anfrage blockiert niemals durch eine Browser-Interaktion.

### 3.4 Eine zweite Anfrage während eines laufenden Turns verdrängt den aktuellen Turn

Diese Endpunkte verwenden Latest-Wins-Semantik:

- Eine zweite Anfrage mit demselben `user`, während der erste Turn noch läuft, stoppt den ersten Turn.
- Der Server wartet auf das Schreiben von Snapshot/Anzeige des ersten Turns und startet dann den neuen Turn.
- Dies entspricht dem **Stop + Send**-Pfad der WebUI (dem `promote`-Zweig von „Jetzt senden“ auf einer bereits eingereihten Steer-Karte), nicht `/chat/steer`.
- Die Wartezeit ist auf 60 Sekunden begrenzt. Kann der alte Turn nicht rechtzeitig freigegeben werden, liefert die Anfrage HTTP 409 `session_busy`.

Echtes Steering mitten im Turn ist eine zustandsbehaftete interaktive Funktion und lässt sich in einem Request/Response-Aufruf nach OpenAI-/Anthropic-Muster nicht abbilden. Clients, die zwei Nachrichten im selben Turn benötigen, sollten die WebUI oder einen künftigen expliziten Steer-Kanal nutzen.

### 3.5 Modell und Tools

- `model` wird bei jeder Anfrage neu aufgelöst. `account/model`-IDs aus `/v1/models` werden ebenso akzeptiert wie reine Wire-Modellnamen und ältere Katalogschlüssel. Antworten geben stets die kanonische `account/model`-ID zurück.
- Die Backend-Tools von JeikCode laufen auf dem Server; Tool-Aufrufe werden im nativen Format des jeweiligen Protokolls zurückgestreamt.
- Vom Client mitgesendete Tool-Definitionen und `role=tool`-Verläufe werden nicht verwendet. Wenn dein Agent clientseitige Tool-Schleifen erwartet, ist dieser Endpunkt kein zustandsloser Modellanbieter — verwende die WebUI oder eine dedizierte Agent-Integration.
- Bilder in der neuesten Benutzernachricht werden an das gewählte Modell weitergeleitet (oder an den konfigurierten Bild-Vorverarbeiter, wenn das Modell nur Text unterstützt).

### 3.6 Streaming und Non-Streaming

- `stream: true` liefert native SSE-Chunks (`/v1/chat/completions`, `/v1/responses`) oder Anthropic-SSE-Events.
- `stream: false` liefert eine einzelne JSON-Antwort. Der Non-Stream-Collector liefert die endgültige benutzerseitige Antwort, mit Todo-Guard-Fallback: Endet der Turn nach einer substanziellen Antwort mit einem Todo-Tool, wird die Antwort vor dem Tool statt einer kurzen Schlussbemerkung ausgewählt.
- Das Schließen der HTTP-Verbindung bricht den zugehörigen Turn ab, sodass ein Client-Timeout nicht weiter Tokens verbraucht.

---

## 4. Beispiele

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analyze the architecture of this codebase"}
    ],
    "stream": true
  }'
```

Setze dieselbe Konversation fort, indem du die nächste Nachricht mit demselben `user` und nur der neuen Benutzernachricht sendest:

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Now focus on the daemon session admission path"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "Summarize the likely failure modes of this change",
    "stream": true
  }'
```

`input` kann ein String oder ein Array aus `message`- / `input_text`-Einträgen sein; `input_image` wird für den neuesten Benutzer-Turn akzeptiert. `instructions` wird auf Wire-Ebene akzeptiert, aber ignoriert, da der Backend-Prompt maßgeblich ist.

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "Explain the session outline pipeline"}
    ],
    "stream": true
  }'
```

Das Anthropic-Feld `system` wird aus demselben Grund akzeptiert, aber ignoriert.

### 4.4 Modelle und Sitzungen auflisten

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. Kompatibilitätshinweise

| Verhalten | Vertrag |
| :--- | :--- |
| Wire-Formate | Native Strukturen von OpenAI Chat Completions, OpenAI Responses und Anthropic Messages |
| Konversationsverlauf | Server-verwaltet; Client-Verlauf wird ignoriert |
| Client-Systemprompts | Ignoriert |
| Client-Tools / Tool-Ergebnisse | Nicht verwendet; stattdessen laufen JeikCode-Backend-Tools |
| Sitzungsidentität | `user`-Schlüssel; gleicher Schlüssel setzt fort, anderer Schlüssel startet neue Sitzung |
| Fehlendes `user` | Flüchtiges `api-<uuid>`; keine gemeinsame globale Sitzung |
| Genehmigungsmodus | Erzwungener Auto-Modus; keine Berechtigungs- oder Eingabe-Modals |
| Zweite Anfrage während Laufzeit | Verdrängung (Stop + neuer Turn), kein Steer |
| Non-Stream-Endantwort | Letzte substanzielle Antwort, mit Todo-Guard-Fallback |
| Verbindungsabbruch | Bricht den zugehörigen Turn ab |

Wenn ein Client die Konversation scheinbar „vergisst“, prüfe, ob er bei jeder Anfrage denselben `user`-Schlüssel sendet und nicht erwartet, dass sein eigener `messages`-Verlauf erneut abgespielt wird. Wird `user` weggelassen, ist jede Anfrage absichtlich eine neue Sitzung.

---

## 6. Fehlerbehebung

- **Die Antwort ignoriert den Systemprompt des Clients.** Erwartetes Verhalten: Allein der Backend-Prompt ist maßgeblich.
- **Das Modell sieht frühere Client-Nachrichten nicht.** Erwartetes Verhalten: Nur die neueste Benutzernachricht wird übernommen. Setze fort, indem du `user` wiederverwendest.
- **Die WebUI zeigt eine andere Sitzung als erwartet.** Prüfe `jeikcode.session_id` und `user` in der Antwort; die Sitzung wurde möglicherweise unter einem `api-<uuid>`-Schlüssel angelegt, weil `user` weggelassen wurde.
- **Eine Anfrage liefert 409 `session_busy`.** Der vorherige Turn konnte nicht innerhalb von 60 Sekunden freigegeben werden. Stoppe ihn über die WebUI oder versuche es erneut, sobald der laufende Turn abgeschlossen ist.
- **Eine clientseitige Tool-Schleife hängt.** Der Endpunkt akzeptiert keine clientseitigen Tool-Ergebnisse. Nutze serverseitige Tools oder einen dedizierten Agent-Client.
