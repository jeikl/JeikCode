# Configuración rápida con IA

JeikCode ofrece un completo conjunto de configuraciones personalizables, incluyendo endpoints de modelos, servicios MCP, bibliotecas de Agent Skills, tiempos de espera de herramientas y políticas de seguridad. El sistema proporciona dos formas flexibles de configurar:

- **Método 1: Configuración automática con IA (Muy recomendado)**: tras la configuración inicial, no necesitas memorizar una sintaxis TOML compleja. Simplemente pide a JeikCode en lenguaje natural lo que quieres configurar (p. ej., «Configura mi clave API de DeepSeek como sk-xxx y establécelo como modelo predeterminado» o «Monta el servidor MCP de Chrome DevTools»). La IA integrada actualizará automáticamente los archivos de configuración y activará una recarga en caliente instantánea, aplicando los cambios sin reiniciar.
- **Método 2: Configuración manual**: si prefieres un control manual granular, los archivos de configuración principales y los datos persistentes de JeikCode se encuentran de forma predeterminada en `~/.jeikcode`.

---

## 1. Configuración principal y rutas de almacenamiento (`~/.jeikcode`)

Los archivos de configuración y los recursos persistentes de JeikCode residen en el directorio personal de tu usuario:
- **Linux / macOS**: `~/.jeikcode/config.toml` (o `$JEIKCODE_HOME/config.toml`)
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

Recursos clave dentro de `~/.jeikcode`:
- `config.toml`: archivo de configuración principal (credenciales de modelos, parámetros globales, tiempos de espera)
- `mcp.json`: registro global de servidores MCP (Model Context Protocol)
- `skills/`: directorio del catálogo personalizado de Agent Skills
- `teaches/`: base de conocimiento modular integrada del sistema (para referencia de la IA y autorreparación)

---

## 2. Configuraciones globales predeterminadas

```toml
# =============================================================================
# Valores predeterminados globales de nivel superior (deben ir al principio del archivo)
# =============================================================================
default_model = "deepseek/flash"                 # Modelo predeterminado cargado al iniciar
language = "zh-CN"                             # Idioma de la interfaz e interacción
auto_update = false                            # Actualización automática (deshabilitada por defecto)
auto_commit = false                            # Confirmar cambios automáticamente tras cada turno
keep_interrupted_context = true                # Conservar el contexto parcial del turno al usar Ctrl-C / interrupción
```

---

## 3. Tiempos de espera y lista blanca de comandos de larga duración (`[timeouts]`)

Para evitar que subshells bloqueados o solicitudes interactivas no deseadas detengan los turnos:

```toml
[timeouts]
# Tiempo máximo de inactividad para comandos cortos antes de preguntar o pasar a segundo plano (segundos)
command_idle_secs = 30

# Lista blanca de comandos lentos de compilación/pruebas para evitar tiempos de espera prematuros
long_running_keywords = ["cargo", "npm", "pnpm", "mvn", "gradle", "docker", "make"]
```

---

## 4. Política de seguridad de red (`[security.network]`)

Para el control por parte de usuarios y administradores sobre el SSRF saliente y el acceso a la intranet, configura `[security.network]` en `config.toml` o mediante **Configuración del sistema**:

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (predeterminado) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (predeterminado, admite Ollama/vLLM) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| Modo | Loopback | Privada (RFC1918 / ULA) | Link-Local | CGNAT sin metadatos | Metadatos en la nube |
| --- | --- | --- | --- | --- | --- |
| `strict` | Bloqueado | Bloqueado | Bloqueado | Bloqueado | Siempre bloqueado |
| `local` | Permitido | Permitido | Bloqueado | Permitido | Siempre bloqueado |
| `custom` | Según indicador | Según indicador | Según indicador | Según indicador | Siempre bloqueado |

> Los endpoints de metadatos en la nube (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), el aislamiento de credenciales, la fijación de DNS y los controles de redirección permanecen aplicados independientemente del modo.

---

## 5. Guías de configuración dedicadas

JeikCode modulariza capacidades específicas en páginas de documentación dedicadas:

- **[Configuración de modelos](/es/guide/login)**: configura cuentas de proveedores (`provider_accounts`), perfiles de modelos (`models`), presupuestos de razonamiento y preprocesadores de visión;
- **[MCP (Model Context Protocol)](/es/advanced/mcp)**: conecta bases de datos externas, automatización de navegador y servidores de herramientas locales;
- **[Ecosistema de Skills](/es/advanced/skills)**: crea y gestiona flujos de trabajo de dominio personalizados y plantillas de prompts.