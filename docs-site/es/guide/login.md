# Configuración de modelos

JeikCode desacopla las **cuentas de proveedor (`provider_accounts`)** de los **perfiles de modelo (`models`)**, admitiendo APIs oficiales de los principales proveedores de LLM, pasarelas proxy y entornos de inferencia locales compatibles con OpenAI (como vLLM y LM Studio).

---

## 1. Protocolos de proveedor compatibles

JeikCode admite de forma nativa los siguientes protocolos de comunicación LLM ascendentes:

- `chat-completions`: API compatible con OpenAI Chat Completions y pasarelas proxy
- `responses`: protocolo de streaming nativo de OpenAI Responses
- `anthropic`: protocolo nativo Anthropic Claude Messages
- `gemini`: protocolo nativo de Google Gemini

---

## 2. Plantilla principal de configuración de modelos en TOML

Configura tus cuentas de proveedor y modelos en `~/.jeikcode/config.toml`:

```toml
# =============================================================================
# 1. Cuentas de proveedor [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Preajustes integrados: deepseek, openai, anthropic, zhipu, etc.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # Los endpoints preajustados están integrados; sobrescríbelos aquí si hace falta

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # Protocolo OpenAI Chat Completions
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Perfiles de modelo [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # ID real del modelo ascendente
context_window = 1000000                   # Límite de tokens de la ventana de contexto (DeepSeek V4 admite 1M)
max_tokens = 384000                        # Máximo de tokens de completado
reasoning_model = true                     # Declarar como modelo de razonamiento/pensamiento
reasoning_history = "include"              # Estrategia de reproducción de pensamiento: "include" | "exclude"
reasoning_effort = "max"                   # Presupuesto de pensamiento predeterminado: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Niveles de cambio rápido mediante Ctrl+T en la terminal
image_input = true                         # Habilitar entrada multimodal directa de imágenes
```

---

## 3. Gestión por comandos en la terminal interactiva

En la terminal interactiva, no necesitas editar archivos manualmente cada vez; gestiona modelos y credenciales mediante comandos slash:

### Cambiar el modelo activo (`/model`)

```text
/model
```

Abre un menú interactivo que muestra los modelos configurados y tu modelo principal activo actualmente. Usa las teclas de flecha para cambiar rápidamente entre modelos.

### Configurar proveedores y claves API (`/provider`)

```text
/provider
```

Añade o edita de forma interactiva cuentas de proveedor (DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter, etc.) e introduce tu clave API para guardarla en tu configuración.

---

## 4. Variables de entorno

También puedes exportar las claves API mediante variables de entorno. JeikCode las lee al iniciar:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI o pasarela compatible
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# Sesión actual de terminal
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# Variable de entorno permanente de usuario
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. Respaldo del preprocesador de visión (`vision_preprocessor_provider`)

Si tu modelo principal activo es un modelo de programación solo de texto, pero necesitas adjuntar capturas de pantalla o recursos de diseño:

```toml
# Perfil de modelo utilizado para preprocesar y analizar archivos adjuntos de imagen
vision_preprocessor_provider = "custom/claude-sonnet"
```

El agente enruta automáticamente las imágenes adjuntas primero a este modelo con capacidad de visión, transcribiendo diseños de interfaz y trazas de pila en descripciones estructuradas antes de enviárselas al modelo principal.