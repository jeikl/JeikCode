# Atajos de teclado y comandos comunes

En la terminal interactiva (TUI), puedes navegar y editar de forma eficiente usando atajos de teclado. Escribe `/` para abrir el menú de comandos slash con autocompletado difuso en tiempo real. La mayoría de los comandos de inspección de solo lectura (como `/diff`, `/cost`, `/context` y `/status`) pueden ejecutarse de forma concurrente mientras se transmiten tokens, sin interrumpir la generación activa.

---

## 1. Referencia de atajos de teclado de la terminal

| Atajo | Descripción |
| :--- | :--- |
| <kbd>Enter</kbd> | Enviar el prompt actual en el campo de entrada |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | **Insertar salto de línea** (secuencia estándar de salto de línea ASCII LF, universal en todas las terminales, evita la interceptación de la terminal) |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> / <kbd>Alt</kbd> + <kbd>Enter</kbd> | Insertar salto de línea (también admite `\` al final seguido de Enter) |
| <kbd>Alt</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | **Pegar imagen adjunta** (pegar captura de pantalla desde el portapapeles, atajo alternativo para Windows Terminal) |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>C</kbd> | Copiar la selección de texto hecha con el ratón en la terminal al portapapeles del sistema |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Interrumpir la generación en streaming activa o cancelar el comando de herramienta en ejecución |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Salir de la sesión cuando el campo de entrada está vacío |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Limpiar la pantalla de la terminal (conserva el contexto de la conversación) |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Recorrer el historial de prompts |
| <kbd>Ctrl</kbd> + <kbd>R</kbd> | Búsqueda difusa inversa en el historial de prompts y relleno en el campo de entrada |
| <kbd>Tab</kbd> | Autocompletar comandos slash y rutas de archivos |
| <kbd>Esc</kbd> | Limpiar el prompt de entrada o descartar la tarjeta superpuesta de estado en streaming |

---

## 2. Referencia de comandos slash principales

### 1. Sesiones y reversiones

| Comando | Argumentos / Alias | Descripción |
| :--- | :--- | :--- |
| `/sessions` | - | Listar todas las sesiones históricas y cambiar de forma interactiva |
| `/new` | - | Iniciar una nueva sesión limpia (limpia la memoria de conversación activa) |
| `/rename` | `<new-name>` | Renombrar la sesión activa (actualiza el título en `/sessions` y en la barra lateral de la WebUI) |
| `/undo` | `[N]` | Revertir la memoria del último turno (o de N turnos) y restaurar el prompt en el campo de entrada (deja intactos los archivos en disco) |
| `/rewind` | - | Abrir el selector de puntos de control de viaje en el tiempo: revertir memoria conversacional, cambios de archivos de código o ambos |
| `/clear` | `/cls` | Limpiar la visualización de la terminal sin iniciar una nueva sesión (conserva el contexto) |
| `/cd` | `<path>` | Cambiar el directorio de trabajo y abrir una sesión nueva (o escribe `cd /path` directamente) |

### 2. Revisión de código y utilidades Git

| Comando | Argumentos / Alias | Descripción |
| :--- | :--- | :--- |
| `/diff` | - | Ver cambios `git diff` sin confirmar con resaltado de sintaxis y paginación directamente en la terminal |
| `/review` | `staged`, `<base>` | Lanzar revisiones automatizadas de arquitectura y calidad de código sobre cambios de trabajo, diffs preparados o una rama base |
| `/commit` | - | Analizar automáticamente los archivos modificados, redactar un mensaje de Conventional Commit y confirmar de forma segura |
| `/worktree` | `create`, `list`, `done` | Gestionar Git Worktrees aislados para grandes refactorizaciones en paralelo, con fusión squash en un clic de vuelta a main |

### 3. Extracción de contenido y utilidades

| Comando | Argumentos / Alias | Descripción |
| :--- | :--- | :--- |
| `/view` | `[path]` | Visor de archivos integrado de solo lectura. Abre un selector difuso de todo el proyecto cuando se ejecuta sin argumentos |
| `/copy` | `[N]`, `all`, `msg` | Copiar bloques de código o el texto completo de la respuesta en Markdown al portapapeles del sistema |
| `/save` | `[filename]` | Exportar la transcripción completa de la conversación y los cambios de código como un documento Markdown independiente |
| `/todo` | `add <task>`, `clear` | Inspeccionar y gestionar la lista estructurada de tareas derivada de la sesión activa |
| `/paste` | - | Pegar imágenes adjuntas del portapapeles (alternativa cuando los atajos de terminal son interceptados por el sistema operativo) |

### 4. Contexto, costo y configuración del sistema

| Comando | Argumentos / Alias | Descripción |
| :--- | :--- | :--- |
| `/compact` | `[focus]` | Activar manualmente el resumen inteligente de contexto para reducir el uso de tokens conservando decisiones clave de código |
| `/context` | - | Inspeccionar el desglose del presupuesto de la ventana de contexto (prompt del sistema, definiciones de herramientas, estado de compactación, uso de ventana) |
| `/cost` | - | Consumo local de tokens en tiempo real y estimación de costos (calculado con precisión incluso para modelos autoalojados) |
| `/model` | `/m` | Inspeccionar el modelo activo o cambiar de forma interactiva los modelos y proveedores predeterminados |
| `/provider`| `/p` | Gestionar cuentas de proveedor, URLs base, claves API y parámetros de ventana de contexto |
| `/reload` | - | Recarga en caliente instantánea de `config.toml`, `mcp.json` y Skills desde el disco sin reiniciar el proceso |
| `/webui` | `stop` | Iniciar el cliente de navegador WebUI local con sincronización en vivo (o terminar el daemon en segundo plano) |
| `/upgrade`| - | Comprobar si hay actualizaciones y actualizar JeikCode sin problemas a la última versión estable |
| `/exit` | `/quit`, `/q` | Salir de la sesión interactiva de terminal |