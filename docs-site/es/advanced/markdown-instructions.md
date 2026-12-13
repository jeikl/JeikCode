# Instrucciones de proyecto y plantillas de prompts

JeikCode gestiona los prompts del sistema, las reglas del proyecto, las preferencias del usuario y la memoria persistente en capas separadas. La configuración global reside en `~/.jeikcode/`; la configuración del proyecto reside en la raíz del espacio de trabajo o en `.jeikcode/`. Los cambios se recargan en caliente automáticamente.

## 1. Bloques de prompt y alcance

Los prompts del sistema son módulos Markdown puros cargados desde dos alcances:

- **Global**: `~/.jeikcode/prompts/*.md`
- **Espacio de trabajo**: `<workspace>/.jeikcode/prompts/*.md`
- **Orden y activación**: `order.json` en cada directorio registra el orden de los módulos, su estado habilitado, su rol y el comportamiento en la primera consulta del usuario.

Los módulos predeterminados incluyen `System Rules.md`, `Command Execution.md` y `Explore Strategy.md`, además del recurso integrado del área de usuario `Toolcall Batch.md` inyectado antes del primer mensaje real del usuario. `Environment` es información de tiempo de ejecución integrada de solo lectura y no tiene archivo en disco.

En **Configuración del sistema → Prompts**, puedes alternar entre Global y Espacio de trabajo, editar módulos, arrastrar para reordenar, habilitar o deshabilitar bloques y previsualizar `user-wrap` y la primera entrada del usuario.

## 2. Instrucciones de proyecto y preferencias globales

### Instrucciones de proyecto

JeikCode selecciona el primer archivo no vacío desde la raíz del espacio de trabajo en este orden, coincidiendo sin distinguir mayúsculas y minúsculas:

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

Las instrucciones del proyecto se inyectan como `<project_instructions>` y definen el estilo de código, reglas de ramas, restricciones arquitectónicas y requisitos de pruebas. Las reglas del proyecto prevalecen sobre las preferencias personales globales y las reglas predeterminadas del sistema.

### Preferencias personales globales

Las preferencias personales entre proyectos residen en:

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

Los archivos heredados de nivel raíz migran automáticamente a `preferences/`. Las preferencias globales se inyectan como `<user_preferences>` y se aplican únicamente cuando no entran en conflicto con las reglas del proyecto.

### Estabilidad de la caché

Las instrucciones del proyecto, las preferencias globales y los paquetes de conocimiento permanecen estables a lo largo de una sesión. La compactación no los descarta, preservando los prefijos de Prompt Caching.

## 3. Envoltorio de prompt de usuario (`user-wrap.md`)

`user-wrap.md` envuelve automáticamente cada entrada enviada por el usuario. El orden de resolución es:

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

La plantilla debe incluir el marcador <span v-pre><code>{{input}}</code></span>:

::: v-pre
```markdown
Propón una implementación para la siguiente solicitud:

{{input}}

Requisitos:
1. Mantener la retrocompatibilidad;
2. Ejecutar las pruebas relevantes tras los cambios;
3. Explicar el resultado en español.
```
:::

Los cambios guardados se aplican a la siguiente entrada del usuario sin reiniciar.

## 4. Memoria persistente (`memory.md`)

La memoria almacena hechos técnicos, registros privados y preferencias personales entre sesiones:

- **Global**: `~/.jeikcode/preferences/memory.md`
- **Proyecto**: `<workspace>/.jeikcode/preferences/memory.md`

Registro rápido desde la terminal:

```text
/remember Todas las respuestas de API en este servicio deben envolverse en ApiResponse<T>
/remember -g Usar Conventional Commits para cada commit
```

La memoria se inyecta como un mensaje `synthetic User` bajo protección `sacred_floor` y permanece disponible tras múltiples turnos y `/compact`.

## 5. Gestión visual en WebUI

**Configuración del sistema → Prompts** ofrece:

- Cambio de alcance Global / Espacio de trabajo;
- Edición, ordenación y activación de módulos Markdown;
- Vistas previas de `user-wrap` y de la primera entrada del usuario;
- Avisos de cambios sin guardar y guardado con `Ctrl+S` / `Cmd+S`;
- Un interruptor para la especificación de coautoría en GitHub.

Aún puedes usar `/init` en la terminal para generar un `AGENTS.md` de proyecto, o editar los archivos Markdown directamente.