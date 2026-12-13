# Model Context Protocol

JeikCode admite de forma nativa **Model Context Protocol (MCP)**, permitiendo conectar al agente bases de datos externas, APIs de terceros, automatización de navegador, sistemas de archivos y otras herramientas.

## 1. Ubicaciones de configuración y alcance

La configuración MCP tiene dos capas:

- **Global**: `$JEIKCODE_HOME/mcp.json`, por defecto `~/.jeikcode/mcp.json`;
- **Espacio de trabajo**: `<workspace>/.jeikcode/mcp.json` cuando está presente; de lo contrario `<workspace>/.mcp.json`.

La configuración del espacio de trabajo es adecuada para compartir en Git; la configuración global es para herramientas y servicios personales. Una definición del espacio de trabajo sobrescribe una definición global con el mismo nombre, mientras que el estado deshabilitado se combina entre ambas capas.

Usa **Configuración del sistema → MCP y Skills** y cambia entre **Global / Espacio de trabajo** para gestionar cada capa. La vista global no mezcla las anulaciones del espacio de trabajo.

## 2. Gestión y estado en WebUI

**Configuración del sistema → MCP y Skills** proporciona:

- Cambio de alcance Global / Espacio de trabajo;
- Edición mediante formulario y JSON;
- Controles para habilitar, deshabilitar, confiar y reconectar;
- Inspección del estado de conexión y del catálogo de herramientas;
- Recarga en caliente tras guardar sin reiniciar JeikCode.

El panel **MCP** de la barra lateral resulta útil para comprobaciones rápidas de estado Running / Failed / Blocked. La configuración de proyecto procedente de un repositorio no confiable queda bloqueada; márcala como confiable en Configuración o ejecuta `/mcp trust` en la terminal.

## 3. Configuración rápida por CLI

```bash
# Añadir al espacio de trabajo actual: primero .jeikcode/mcp.json, si no .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# Añadir al archivo global ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# Apuntar a un espacio de trabajo específico
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# MCP remoto oficial de GitHub
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

Comandos comunes:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. Modos de ciclo de vida de `scope`

`scope` controla el límite de conexión y proceso:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (predeterminado)**: las sesiones en primer plano, las sesiones en segundo plano y las terminales de un mismo espacio de trabajo comparten conexiones mediante el pool del proyecto.
- **`session`**: cada sesión obtiene un transporte y un proceso independientes, adecuado para estados de inicio de sesión del navegador, diseñadores y otros servicios con estado.
- **`global`**: declarado en la configuración global y compartido entre espacios de trabajo, adecuado para herramientas públicas sin estado.

## 5. Ciclo de vida de procesos y concurrencia

Cuando una sesión permanece inactiva más allá de `[mcp.session] idle_ttl_secs` (600 segundos por defecto), JeikCode cierra los procesos MCP con alcance de sesión y los reinicia en la siguiente llamada. Eliminar una sesión o salir de JeikCode limpia todos los procesos MCP.

Cada servidor puede limitar las llamadas concurrentes con `maxConcurrentCalls`, cuyo valor predeterminado es `8` y acepta `1–64`. Usa `1` para servicios con estado y mantén el valor predeterminado para consultas sin estado.