# Modellkonfiguration

JeikCode trennt **Anbieterkonten (`provider_accounts`)** von **Modellprofilen (`models`)** und unterstützt offizielle APIs großer LLM-Anbieter, Proxy-Gateways sowie OpenAI-kompatible lokale Inferenz-Runtimes (wie vLLM und LM Studio).

---

## 1. Unterstützte Anbieterprotokolle

JeikCode unterstützt nativ die folgenden Upstream-LLM-Kommunikationsprotokolle:

- `chat-completions`: OpenAI-Chat-Completions-kompatible API und Proxy-Gateways
- `responses`: Natives OpenAI-Responses-Streamingprotokoll
- `anthropic`: Natives Anthropic-Claude-Messages-Protokoll
- `gemini`: Natives Google-Gemini-Protokoll

---

## 2. Zentrale TOML-Vorlage für die Modellkonfiguration

Konfiguriere deine Anbieterkonten und Modelle in `~/.jeikcode/config.toml`:

```toml
# =============================================================================
# 1. Anbieterkonten [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Eingebaute Voreinstellungen: deepseek, openai, anthropic, zhipu usw.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # Standard-Endpunkte sind eingebaut; bei Bedarf hier überschreiben

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # OpenAI-Chat-Completions-Protokoll
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Modellprofile [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # Tatsächliche Upstream-Modell-ID
context_window = 1000000                   # Token-Limit des Kontextfensters (DeepSeek V4 unterstützt 1M)
max_tokens = 384000                        # Maximale Ausgabe-Tokens
reasoning_model = true                     # Als Reasoning-/Thinking-Modell deklarieren
reasoning_history = "include"              # Strategie zur Thinking-Wiedergabe: "include" | "exclude"
reasoning_effort = "max"                   # Standard-Thinking-Budget: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Stufen zum schnellen Durchschalten per Ctrl+T im Terminal
image_input = true                         # Direkte multimodale Bildeingabe aktivieren
```

---

## 3. Verwaltung per interaktivem Terminalbefehl

Im interaktiven Terminal musst du Dateien nicht jedes Mal manuell bearbeiten; verwalte Modelle und Zugangsdaten bequem über Slash-Befehle:

### Aktives Modell wechseln (`/model`)

```text
/model
```

Öffnet ein interaktives Menü mit den konfigurierten Modellen und deinem aktuell aktiven Primärmodell. Nutze die Pfeiltasten, um schnell zwischen Modellen zu wechseln.

### Anbieter & API-Schlüssel konfigurieren (`/provider`)

```text
/provider
```

Fügt interaktiv Anbieterkonten hinzu oder bearbeitet sie (DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter usw.) und speichert deinen API-Schlüssel direkt in deiner Konfiguration.

---

## 4. Umgebungsvariablen

Du kannst API-Schlüssel auch über Umgebungsvariablen exportieren. JeikCode liest sie beim Start ein:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI oder kompatibles Gateway
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# Aktuelle Terminalsitzung
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# Dauerhafte Benutzer-Umgebungsvariable
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. Fallback für Bild-Vorverarbeitung (`vision_preprocessor_provider`)

Falls dein aktives Primärmodell ein reines Text-Coding-Modell ist, du aber Screenshots oder Design-Assets anhängen musst:

```toml
# Modellprofil zur Vorverarbeitung und Analyse von Bildanhängen
vision_preprocessor_provider = "custom/claude-sonnet"
```

Der Agent leitet angehängte Bilder automatisch zuerst an dieses bildfähige Modell weiter und überführt UI-Layouts sowie Stacktraces in strukturierte Beschreibungen, bevor das Primärmodell angesprochen wird.
