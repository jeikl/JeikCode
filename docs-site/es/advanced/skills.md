# Ecosistema de Agent Skills

JeikCode admite Agent Skills modulares. Una skill empaqueta reglas de dominio, flujos de trabajo, convenciones de API y plantillas de prompts en una unidad reutilizable que el modelo puede cargar bajo demanda o el usuario puede insertar explícitamente.

## 1. ¿Qué es una Agent Skill?

Una Skill es un directorio independiente que contiene **especificaciones de activación, guía de uso y plantillas de flujo de trabajo**. El modelo empareja las skills con la tarea, mientras que los usuarios pueden invocarlas desde el compositor o el menú de comandos slash.

## 2. Directorios de Skills y prioridad

JeikCode escanea estos directorios de menor a mayor prioridad:

### Global

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (o el directorio configurado por `JEIKCODE_HOME`)

### Espacio de trabajo

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

Las skills posteriores con el mismo nombre sobrescriben a las anteriores, por lo que `.jeikcode/skills` del espacio de trabajo tiene la prioridad más alta. El archivo de entrada puede llamarse `SKILL.md` o `skill.md`, sin distinguir mayúsculas y minúsculas.

Los comandos slash personalizados no son Skills. Los archivos en `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/` y `.agents/commands/` son únicamente plantillas invocadas por el usuario.

## 3. Gestión visual en WebUI

Abre **Configuración del sistema → MCP y Skills → Skills** para:

- Alternar entre alcance Global y Espacio de trabajo;
- Crear, editar, importar y eliminar skills locales;
- Inspeccionar la fuente y descripción de la skill;
- Habilitar o deshabilitar skills;
- Recargar cambios en caliente inmediatamente después de guardar.

El panel **Skills** de la barra lateral ofrece exploración rápida e interruptores. El menú `+` del compositor inserta `/<skill-name>`. En la terminal, usa `/skills` para listar las skills activas o `/reload` para recargarlas.

## 4. Estado deshabilitado

La deshabilitación de skills se almacena en:

- **Global**: `$JEIKCODE_HOME/skills/disabled.json`
- **Proyecto**: `<workspace>/.jeikcode/skills/disabled.json`

Una skill con el mismo nombre no estará disponible si cualquiera de los dos alcances la deshabilita. Elimina la entrada para volver a habilitarla.

## 5. Formato de `SKILL.md`

Cada skill es un directorio autónomo con YAML Frontmatter al inicio de su archivo de entrada:

```markdown
---
name: code-review-expert
description: Auditoría profunda de seguridad y rendimiento para punteros nulos, carreras de concurrencia y fugas de recursos.
---

# Guía de experto en revisión de código

Actúa como ingeniero principal y revisa el código proporcionado:

1. Concurrencia: granularidad de bloqueos, interbloqueos y estado compartido;
2. Ciclo de vida de recursos: archivos, conexiones y flujos;
3. Seguridad: inyección SQL, deserialización y credenciales en texto plano;
4. Rendimiento: clonación repetida y bucles accidentales O(N²).

## Requisitos de salida
- Encabeza con los hallazgos de mayor severidad;
- Incluye números de línea, correcciones y diffs antes/después.
```

## 6. Estructura progresiva y recarga instantánea

Las skills complejas deben dividir las referencias y scripts en subdirectorios para evitar cargar contexto excesivo en el arranque en frío:

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Los cuerpos de las skills se cargan literalmente mediante `use_skill`; `$ARGUMENTS`, `$N`, `${SKILL_DIR}` y `` !`cmd` `` no se expanden en la capa de skills. Las plantillas de comandos personalizados expanden estos marcadores antes de enviarse.

Al guardar una skill, se recarga inmediatamente a través de la página de configuración de la WebUI o `/reload`. La skill pasa a estar disponible en el siguiente turno sin reiniciar el proceso.