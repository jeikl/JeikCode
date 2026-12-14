# Inicio rápido

Este tutorial te guía paso a paso por el flujo de trabajo principal de JeikCode desde cero.

---

## 1. Instalar JeikCode

Antes de empezar, consulta la [Guía de instalación](/es/guide/installation) para instalar JeikCode.

---

## 2. Cuatro formas de iniciar JeikCode

JeikCode admite cuatro modos de inicio adaptados a tu preferencia de desarrollo y entorno de red:

### Método 1: Aplicación de escritorio (Recomendado)

Si prefieres una aplicación gráfica nativa, inicia JeikCode directamente desde tu escritorio o lanzador de aplicaciones:

- **GUI lista para usar**: se inicia al instante con una ventana de escritorio nativa, sin comandos manuales;
- **Vinculación en toda la red con token automático**: el servidor en segundo plano de escritorio escucha en `0.0.0.0` de forma predeterminada y genera un token de acceso aleatorio criptográficamente seguro;
- **Colaboración fluida entre dispositivos**: además del uso local instantáneo, abre la URL mostrada con el token en tu teléfono, tableta u otro portátil dentro de la misma red para colaborar sin fricciones.

---

### Método 2: CLI interactiva en terminal (TUI)

Si prefieres la línea de comandos, abre una terminal en el directorio de tu proyecto, escribe `jeikcode` y pulsa Enter:

```bash
jeikcode
```

En la primera ejecución, JeikCode te guía por la configuración básica del modelo. También puedes pasar directamente una ruta de proyecto o una tarea puntual única:

```bash
# Iniciar la TUI interactiva en un directorio específico
jeikcode /path/to/my-project

# Ejecución headless no interactiva de una sola tarea
jeikcode run "Analiza las dependencias de este proyecto y genera un informe de seguridad"
```

---

### Método 3: Iniciar WebUI desde la terminal

Una vez dentro de la terminal interactiva, si quieres cambiar a la vista web del navegador, simplemente escribe el comando slash en el campo de entrada:

```text
/webui
```

JeikCode inicia un servicio HTTP local y abre tu navegador automáticamente. La interfaz del navegador y la terminal permanecen en **sincronización bidireccional en tiempo real (Live Sync)**. Para detener el servicio, escribe `/webui stop`.

---

### Método 4: Daemon persistente en segundo plano y gestión remota

Si deseas ejecutar JeikCode como un servicio daemon siempre activo en segundo plano o desplegarlo en un servidor o pasarela remota, ejecuta un único comando en tu terminal:

```bash
# Inicia el servicio en segundo plano y sigue el asistente para habilitar el inicio automático
jeikcode --host 0.0.0.0 --port 13457 --token sk-your-secret-token
```

La CLI detecta automáticamente el entorno de tu sistema operativo (Linux, macOS, Windows, OpenWrt) para configurar el daemon en segundo plano de inicio automático adecuado e imprime la URL de gestión remota de WebUI.

> 💡 **Inicio automático detallado y sincronización multidispositivo**: para profundizar en los mecanismos de inicio automático de la CLI y los oyentes integrados de escritorio, consulta la guía dedicada de [Inicio automático y acceso remoto](/es/guide/autostart-and-remote).

---

## 3. CodeExplore y recuperación semántica

> 💡 **Capítulo dedicado**: para más detalles sobre tesauros bilingües, topologías AST y soporte de lenguajes, consulta la página dedicada de [CodeExplore](/es/usage/codegraph).

CodeExplore ofrece inteligencia profunda de arquitectura y flujo de código, proporcionando al agente una visión estructural de todo el repositorio.

En circunstancias normales, si desarrollas en un repositorio de proyecto estándar, por lo general no necesitas construir índices de código manualmente. El agente recibe indicaciones automáticas para construir los índices en el momento adecuado y mantenerlos actualizados en tiempo real. **Sin embargo, si trabajas en una carpeta raíz multirepositorio y estos repositorios no pertenecen al mismo proyecto, se recomienda encarecidamente crear los índices manualmente (es preferible entrar en cada subrepositorio específico para construir índices individuales, evitando ruido excesivo entre proyectos y confusión de símbolos; salvo que tu configuración multirepositorio sea un frontend + backend estrechamente acoplados del mismo proyecto, en cuyo caso tiene sentido la indexación conjunta)**.

Los comandos manuales de creación de índices son los siguientes:

### Construcción manual del índice

Ejecuta el comando `init` en la raíz del repositorio objetivo para analizar la base de código y construir la caché en segundos:

```bash
# Construcción inicial o incremental del índice
jeikcode init

# Forzar la reindexación limpia completa del repositorio
jeikcode init --force
```

---

### Capacidades clave

1. **Amplio soporte multilenguaje**:
   - Impulsado por motores de sintaxis Tree-Sitter, compatible con **Rust, TypeScript, JavaScript, Python, Go, Java, C, C++, C#, Vue, PHP, Ruby** y más;
2. **Sobrecarga ultrabaja y parcheo incremental sin intervención**:
   - Huella de memoria extremadamente baja sin consumo ocioso de CPU;
   - Supervisión de cambios de archivos en tiempo real con actualizaciones incrementales de un solo archivo de 1~3 ms — **sin mantenimiento manual a partir de entonces, supervisando cambios de archivos automáticamente**;
3. **Más allá de las herramientas tradicionales: recuperación en lenguaje natural y de negocio**:
   - Las herramientas tradicionales de búsqueda de código dependen estrictamente de la coincidencia exacta de símbolos y nombres AST;
   - CodeExplore de JeikCode integra tesauros de dominio bilingües (`thesaurus`) con la topología de llamadas. **Lo más importante es que admite formular preguntas en puro lenguaje natural o terminología de negocio** (p. ej., «¿cómo funciona la cancelación de pedidos al vencer el tiempo de espera?», «¿dónde entra en vigor el interceptor de autenticación?»), y el agente localiza con precisión las implementaciones relevantes y las cadenas de llamadas ascendentes y descendentes.

---

## 4. Terminal interactiva (TUI)

Al entrar en el entorno de terminal, verás la terminal de texto enriquecido de JeikCode:

```text
┌────────────────────────────────────────────────────────┐
│ JeikCode v7.1.x                [Model: claude-3-7-sonnet]│
├────────────────────────────────────────────────────────┤
│ > Hello! I'm JeikCode. Ready to help with your code.   │
│                                                        │
├────────────────────────────────────────────────────────┤
│ Type your prompt and press Enter. Type / for commands. │
└────────────────────────────────────────────────────────┘
```

- **Campo de entrada inferior**: introduce tareas en lenguaje natural (p. ej., «Refactoriza la autenticación de JWT a cookies de sesión»).
- **Comandos slash**: escribe `/` para abrir el menú rápido de comandos (`/help`, `/webui`, `/model`, `/clear`, etc.).
- **Tarjetas de herramientas en vivo**: las ejecuciones de herramientas (lectura/escritura de archivos, comandos de shell, búsquedas) muestran tarjetas expandibles en tiempo real con el estado de ejecución.

---

## 5. Próximos pasos

- Actualizar, revertir o desinstalar: [Actualizaciones y desinstalación](/es/guide/updates)
- Explorar CodeGraph y la recuperación semántica: [CodeExplore](/es/usage/codegraph)
- Aprender la configuración principal y el ajuste automático: [Configuración rápida con IA](/es/guide/configuration)
- Aprender a configurar modelos y cuentas de proveedores: [Configuración de modelos](/es/guide/login)
- Explorar comandos y atajos de teclado: [Comandos slash y atajos de teclado](/es/usage/slash-commands)
- Explorar WebUI y colaboración remota: [WebUI y acceso remoto](/es/usage/webui)