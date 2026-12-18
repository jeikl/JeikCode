# Catálogo de herramientas integradas

JeikCode viene equipado con una suite de nivel industrial de herramientas nativas que cubren lectura/escritura de archivos, edición quirúrgica de código, ejecución de shell, recorrido semántico del grafo de código e introspección del sistema.

---

## Referencia de herramientas

| Herramienta | Propósito | Atributos clave y seguridad |
| :--- | :--- | :--- |
| `read` | Leer contenidos de archivos, inspeccionar imágenes o ver árboles de directorios | Canónica `read` (alias `read_file`); numeración de líneas, admite paginación por offset/limit y anclas de palabras clave |
| `edit` | Reemplazos quirúrgicos exactos de cadenas en código | Canónica `edit` (alias `edit_file`); la coincidencia exacta de cadenas evita derivas por reescritura completa del archivo |
| `write` | Creación completa de archivos o reemplazo total | Canónica `write` (alias `write_file`); crea automáticamente directorios padre de forma recursiva |
| `glob` | Buscar archivos que coincidan con patrones comodín en carpetas | Coincidencia rápida y multiplataforma de patrones de rutas de archivos |
| `grep` | Búsqueda de contenido por expresión regular (o literal) en archivos | Sensibilidad a mayúsculas inteligente, filtro glob, modos de salida, paginación offset, exclusión de rutas sensibles; use `read` para el contexto circundante |
| `run_command` | Ejecutar comandos de shell en terminal nativa | Canónica `run_command` (alias `bash`); protecciones ante inactividad, los trabajos residentes en segundo plano devuelven PID y puerto |
| `code_explore` | Grafo semántico de código y exploración de símbolos | Coincidencia por tesauro bilingüe para definiciones profundas de símbolos y resolución de grafos de llamadas |
| `todo_write` | Mantener listas estructuradas de tareas multipaso | Canónica `todo_write` (alias `todo`); planifica, rastrea y combina lotes de acciones |
| `request_user_input` | Aclaración y preguntas interactivas al usuario | Selección única/múltiple y recogida de texto para decisiones arquitectónicas o tokens faltantes |
| `jeikcode_config` | Gestión de configuración global y del espacio de trabajo | Consulta guías de módulos (`guide`) o recarga configuraciones en caliente en sesiones activas (`reload`) |
| `task` | Despachar subagentes en paralelo | Subagentes `explore` de solo lectura y `worker` acotados por ruta |

---

## Grafo semántico de código y tesauro bilingüe (`code_explore`)

En bases de código empresariales, las consultas básicas con `grep` suelen generar ruido abrumador y falsos positivos. JeikCode incorpora inteligencia de código semántica impulsada por AST:

### 1. Alineación de tesauro bilingüe
JeikCode integra un tesauro de sinónimos bilingüe. Al consultar con conceptos de dominio (p. ej., «¿cómo se valida la autenticación?»), el motor cruza referencias con símbolos de código en inglés (p. ej., `AuthClaims`, `verify_token`) y mapea con precisión las jerarquías de llamadas.

### 2. Resolución precisa de referencias y grafos de llamadas
Mediante análisis a nivel de AST, `code_explore` aísla:
- **Definiciones** de símbolos;
- **Puntos exactos de llamada de lectura y escritura**;
- **Grafos completos de llamadas ascendentes y descendentes**.