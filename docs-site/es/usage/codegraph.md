# CodeExplore

CodeExplore es una innovación central que distingue a JeikCode de los asistentes de programación con IA convencionales. JeikCode incorpora un motor de grafo de código ponderado, consciente de los cambios y de sobrecarga ultrabaja, con recuperación semántica nativa en lenguaje natural en chino e inglés.

Tanto si rastrea llamadas a funciones y definiciones de tipos entre archivos, como si navega requisitos difusos descritos en lenguaje natural combinado con terminología de negocio, CodeExplore guía con precisión al agente hacia los puntos exactos de implementación.

---

## Soporte de lenguajes y ecosistemas

JeikCode admite de forma nativa el análisis AST y la extracción topológica para los principales lenguajes de programación:

| Lenguaje / Framework | Analizador | Características compatibles |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | Structs, enums, implementaciones de traits, contextos de expansión de macros, jerarquía de módulos |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | Clases, funciones, funciones flecha, interfaces, exportaciones e importaciones JSX/TSX |
| **Python** | Tree-Sitter Python | Clases, funciones, decoradores, módulos, referencias dinámicas |
| **Go** | Tree-Sitter Go | Structs, interfaces, funciones, métodos de paquete, receptores |
| **Java** | Tree-Sitter Java | Clases, métodos, anotaciones, cadenas de herencia, implementaciones de interfaces |
| **C / C++** | Tree-Sitter C/CPP | Prototipos de funciones, referencias de cabeceras, clases, espacios de nombres |
| **C#** | Tree-Sitter C# | Clases, espacios de nombres, propiedades, métodos asíncronos, coincidencia de patrones |
| **Vue** | Tree-Sitter Vue | Composition API `<script setup>`, enlaces de plantilla, dependencias de componentes |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | Estructuras OOP, funciones, redes de herencia de clases |

---

## Guía de construcción y configuración del índice

### 1. Indexación automática y supervisión de cambios en tiempo real
En circunstancias normales dentro de un espacio de trabajo de proyecto, **no se requiere indexación manual**. El agente inicializa automáticamente el índice bajo demanda; durante el desarrollo diario, el motor supervisa los eventos de guardado de archivos y aplica parches diferenciales incrementales de un solo archivo (actualizaciones de 1~3 ms) sin requerir reconstrucciones manuales.

### 2. Mejores prácticas para multirepositorios
Si JeikCode se inicia desde un directorio padre que contiene múltiples repositorios independientes:
- **Se recomienda encarecidamente iniciar o construir el índice dentro de cada directorio de proyecto individual**;
- Esto evita colisiones de símbolos entre proyectos y ruido innecesario en la indexación;
- *Excepción*: monorepositorios que comparten una arquitectura full-stack unificada (p. ej., `web/` y `server/` dentro del mismo repositorio).

### 3. Construcción manual

Escribe `/init` directamente en el compositor de la WebUI para construir el grafo de código del espacio de trabajo actual sin cambiar a una terminal.

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="Escribiendo /init en la WebUI para construir el grafo de código"
  title="Construir desde la WebUI"
  description="Elige /init en el compositor para generar el grafo de código del proyecto actual."
/>

También puedes ejecutar el comando de la CLI desde la raíz del proyecto:

```bash
# Construcción inicial o incremental del índice
jeikcode init

# Forzar el reescaneo y la reconstrucción completa (limpia la caché anterior)
jeikcode init --force
```

### 4. Integración con la herramienta `code_explore`
Durante la ejecución de tareas, el modelo consulta el grafo de código mediante la herramienta integrada `code_explore`:

```text
Usuario: «Explica cómo funcionan la autenticación JWT de inicio de sesión de usuario y los interceptores de middleware.»
↓
El agente invoca: code_explore(path="src", query="user login JWT auth middleware")
↓
Grafo de código:
1. Expande la consulta mediante el tesauro hacia TokenValidator, verify_token, AuthMiddleware
2. Resuelve la topología de llamadas y extrae fragmentos de código de contexto
3. Agrega canalizaciones de interceptores ascendentes y manejadores de rutas descendentes
↓
El agente devuelve la línea de ejecución exacta y las referencias de archivo y línea
```

Puedes formular preguntas de negocio o arquitectura de alto nivel sin conocer de antemano los nombres exactos de archivo ni las firmas de símbolos.

---

## Sistema de exclusión del grafo de código: .gitignore y .codegraphignore

Para garantizar que el índice del grafo de código mantenga la máxima relación señal-ruido y velocidades de recuperación inferiores al milisegundo, el motor de indexación opera con mecanismos estrictos de exclusión y filtrado, admitiendo **alineación automática con .gitignore**, **desacoplamiento personalizado independiente** y **valores predeterminados integrados**.

### 1. Vinculación predeterminada a `.gitignore`
En repositorios Git estándar, el rastreador del grafo de código (impulsado por una canalización `git ls-files` de alto rendimiento) **respeta estrictamente las reglas `.gitignore` del repositorio de forma predeterminada**. Las dependencias externas (`node_modules/`, `target/`), las salidas de compilación, las cachés temporales y los archivos de configuración local se omiten automáticamente y nunca contaminan el grafo.

### 2. Desacoplamiento profundo: `.codegraphignore` dedicado
En bases de código empresariales y flujos de trabajo en equipo, los desarrolladores suelen encontrarse con escenarios en los que **ciertos archivos deben confirmarse y rastrearse en Git, pero nunca deben ser analizados ni indexados por el grafo de código**:
- Conjuntos masivos de datos de prueba (JSON simulados, fixtures de base de datos, scripts masivos de carga inicial SQL);
- Dependencias vendor incluidas en el árbol y paquetes UMD minificados (p. ej., bibliotecas de interfaz empaquetadas);
- Stubs de protocolo autogenerados (salidas de Protobuf, mapeos masivos de entidades ORM);
- Recursos binarios estáticos empaquetados o archivos de plantilla.

Añadirlos a `.gitignore` impediría que Git rastreara código necesario. **JeikCode desacopla limpiamente la indexación del grafo de código de las reglas de exclusión de Git mediante `.codegraphignore`**:
- **Mecanismo central**: **Cualquier archivo o patrón declarado en `.codegraphignore` será omitido por el indexador del grafo de código, incluso si está activamente rastreado y confirmado en Git.**
- **Estándares de sintaxis**: totalmente compatible con la sintaxis estándar Glob y GitIgnore (admite comodines `*`, anclajes de directorio `/` y patrones negativos `!`).

#### Ubicaciones de configuración
Puedes colocar `.codegraphignore` en cualquiera de las siguientes ubicaciones (con cascada automática desde el proyecto local hasta el alcance global):
1. **Raíz del espacio de trabajo (Recomendado)**: `<workspace>/.codegraphignore` (se aplica al proyecto actual)
2. **Subcarpeta oculta del proyecto**: `<workspace>/.jeikcode/.codegraphignore`
3. **Configuración global del usuario**: `~/.jeikcode/.codegraphignore` (se aplica globalmente a todos los proyectos locales)

#### Plantilla de ejemplo
Crea o edita `.codegraphignore` y especifica los patrones a excluir del análisis del grafo de código:

```sh
# ==============================================================================
# .codegraphignore — Reglas de exclusión del grafo de código e índice de símbolos
# ==============================================================================
# Independientemente de si los archivos están rastreados en Git, las entradas coincidentes se excluyen de CodeGraph.

# 1. Recursos generados y minificados
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. Dependencias frontend y cachés de compilación
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Entornos virtuales y bytecode de Python
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Artefactos de compilación de Java / JVM
.gradle/
*.class
*.jar
*.war

# 5. Objetivos de compilación de Rust
target/
*.rlib

# 6. Binarios nativos y volcados de símbolos de C / C++
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. Salidas de C# / .NET (solo directorios de configuración MSBuild; un directorio llamado bin puede ser código fuente)
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Directorios vendor dentro del árbol de Go / PHP
vendor/

# 9. IDEs y metadatos del sistema operativo
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **Recarga en caliente**: los cambios en `.codegraphignore` entran en vigor inmediatamente en la siguiente reconstrucción del índice (o cuando el guardado de archivos active la supervisión incremental, o mediante `jeikcode init --force`).

### 3. Salvaguardas integradas de fábrica
Incluso en proyectos que carecen de `.gitignore` o `.codegraphignore`, el motor de JeikCode aplica filtros defensivos integrados:
- **Lista de omisión de directorios (`SKIP_DIR_NAMES`)**: poda automáticamente `node_modules`, `target`, `obj`, `dist`, `build`, `.venv`, `vendor`, `coverage` y otras carpetas de compilación o dependencias. Un directorio llamado `bin` se conserva (`src/bin` de Rust, `bin/` de Ruby y npm son código fuente); `bin/Debug` y `bin/Release` sí se podan;
- **Detección de archivos generados (`is_generated_source`)**: omite `*.designer.cs`, `*.g.cs`, `*.AssemblyAttributes.cs`, `*.min.js`, `*.bundle.js`, `*.map` y archivos generados o minificados similares. El archivo escrito a mano `Properties/AssemblyInfo.cs` permanece en el índice;
- **Interceptor de paquetes web minificados (`is_minified_web_bundle`)**: detecta archivos JS/CSS densos (>32 KB con <4 saltos de línea en los primeros 4 KB) para evitar explosiones del AST de Tree-Sitter;
- **Límites de tamaño por archivo (`max_index_file_bytes`)**: techo de 256 KB para scripts/estilos web y 768 KB para código fuente general.