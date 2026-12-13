# Configuration des modèles

JeikCode dissocie les **Comptes fournisseurs (`provider_accounts`)** des **Profils de modèles (`models`)**, en prenant en charge les API officielles des principaux fournisseurs de LLM, les passerelles proxy et les moteurs d'inférence locaux compatibles OpenAI (tels que vLLM et LM Studio).

---

## 1. Protocoles de fournisseurs pris en charge

JeikCode prend nativement en charge les protocoles de communication LLM en amont suivants :

- `chat-completions` : API compatible OpenAI Chat Completions et passerelles proxy
- `responses` : protocole de streaming natif OpenAI Responses
- `anthropic` : protocole natif Anthropic Claude Messages
- `gemini` : protocole natif Google Gemini

---

## 2. Modèle TOML principal de configuration des modèles

Configurez vos comptes fournisseurs et vos modèles dans `~/.jeikcode/config.toml` :

```toml
# =============================================================================
# 1. Comptes fournisseurs [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Préréglages intégrés : deepseek, openai, anthropic, zhipu, etc.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # Les points de terminaison prédéfinis sont intégrés ; surchargez ici si nécessaire

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # Protocole OpenAI Chat Completions
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Profils de modèles [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # ID réel du modèle en amont
context_window = 1000000                   # Limite de jetons de la fenêtre de contexte (DeepSeek V4 supporte 1M)
max_tokens = 384000                        # Nombre maximal de jetons générés
reasoning_model = true                     # Déclarer comme modèle de raisonnement / réflexion
reasoning_history = "include"              # Stratégie de relecture de la réflexion : "include" | "exclude"
reasoning_effort = "max"                   # Budget de réflexion par défaut : "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Niveaux cyclables rapidement via Ctrl+T dans le terminal
image_input = true                         # Activer la saisie directe d'images multimodales
```

---

## 3. Gestion par commandes dans le terminal interactif

Dans le terminal interactif, vous n'avez pas besoin d'éditer les fichiers manuellement à chaque fois ; gérez vos modèles et identifiants via les commandes slash :

### Changer de modèle actif (`/model`)

```text
/model
```

Ouvre un menu interactif affichant les modèles configurés et votre modèle principal actuellement actif. Utilisez les touches fléchées pour basculer rapidement d'un modèle à l'autre.

### Configurer les fournisseurs et clés API (`/provider`)

```text
/provider
```

Ajoutez ou modifiez de manière interactive vos comptes fournisseurs (DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter, etc.) et saisissez votre clé API pour l'enregistrer dans votre configuration.

---

## 4. Variables d'environnement

Vous pouvez également exporter vos clés API via des variables d'environnement. JeikCode les lit au démarrage :

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI ou passerelle compatible
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# Session de terminal actuelle
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# Variable d'environnement utilisateur permanente
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. Repli de préprocesseur de vision (`vision_preprocessor_provider`)

Si votre modèle principal actif est un modèle de codage purement textuel mais que vous devez joindre des captures d'écran ou des maquettes :

```toml
# Profil de modèle utilisé pour prétraiter et analyser les pièces jointes image
vision_preprocessor_provider = "custom/claude-sonnet"
```

L'agent achemine d'abord automatiquement les images jointes vers ce modèle doté de vision, en transcrivant les mises en page d'interface et les traces d'exécution en descriptions structurées avant d'interroger le modèle principal.