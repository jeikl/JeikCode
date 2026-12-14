# Atajos de teclado y sesiones

JeikCode combina un almacén de sesiones persistente, retroceso basado en puntos de control y atajos de terminal para que el trabajo prolongado sobreviva a reinicios y malos turnos.

---

## Atajos de teclado de la terminal

| Atajo | Descripción |
| :--- | :--- |
| <kbd>Enter</kbd> | Enviar el prompt actual |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> o <kbd>Alt</kbd> + <kbd>Enter</kbd> | Insertar una nueva línea |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Interrumpir la transmisión o cancelar la herramienta en ejecución |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Salir de la sesión cuando el campo de entrada está vacío |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Limpiar la pantalla manteniendo la conversación |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Recorrer el historial de prompts |
| <kbd>Tab</kbd> | Autocompletar comandos slash y rutas de archivos |

---

## Ciclo de vida y gestión de sesiones

### 1. Comandos de sesión

- **`/sessions`** (alias `/resume`, `/continue`): abre el selector interactivo de sesiones y cambia a cualquier sesión guardada, incluidos sus mensajes, directorio de trabajo y modelo;
- **`/new`**: inicia una conversación limpia en el directorio actual;
- **`/rename <name>`**: renombra la sesión actual en el selector y en la barra lateral de la WebUI;
- **`/cd <path>`**: cambia el directorio de trabajo e inicia allí una nueva sesión.

### 2. Guardado y reanudación automáticos

Cada turno, llamada a herramienta y decisión se persiste localmente. Tras un fallo, una salida accidental o un reinicio, ejecuta `jeikcode` en el mismo directorio (o usa `/sessions`) y continúa desde el último estado confirmado.

---

## Protección de caché KV (Sacred Floor)

Para maximizar el almacenamiento en caché de prompts del proveedor:

- el prefijo de la conversación es de solo anexado y estable a nivel de bytes;
- los hechos del entorno y las instrucciones del proyecto (como `AGENTS.md`) se consolidan una sola vez al iniciar la sesión;
- las entradas de memoria escritas mediante `/remember` y `memory.md` están protegidas por `sacred_floor`, de modo que la compactación de contexto nunca las expulsa.

---

## Deshacer, rebobinar y puntos de control

### 1. `/undo` solo para la conversación

`/undo` (o `/undo N`) retrocede la memoria de conversación uno o N turnos y restaura el prompt de ese turno en el campo de entrada. **Nunca modifica archivos en disco** — usa `/rewind` cuando también deba retroceder el código.

### 2. Selector `/rewind` en terminal

`/rewind` (o doble <kbd>Esc</kbd> mientras la entrada está inactiva) abre el selector de puntos de control:

- explora las instantáneas registradas por turno;
- **la restauración de la conversación está disponible hoy**;
- la restauración de código aparece como no disponible con un motivo explícito: el almacén sombra por sesión aún no tiene GC/cuota acotada, por lo que habilitarlo podría agotar el disco. El rebobinado de la conversación no se ve afectado.

### 3. Rebobinado visual en la WebUI

Cada tarjeta de turno del asistente en la WebUI tiene una acción de rebobinar. Trunca la conversación y el estado de la rama hasta ese punto para que puedas revisar el prompt y continuar. La restauración de código sigue la misma restricción que el selector de terminal (actualmente no disponible).