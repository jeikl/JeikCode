## Te damos la bienvenida a la última versión de JeikCode

Para obtener la mejor experiencia, **recomendamos encarecidamente actualizar a la versión v7.7.0 o superior**.

Mejoras destacadas de esta versión:

- **Mayor estabilidad**: se corrigieron numerosos errores en WebUI, TUI y precompresión de contexto.
- **Control compartido del terminal interactivo**: se añadió el traspaso bidireccional de la entrada entre el modelo y el usuario para agilizar las solicitudes y autorizaciones manuales.
- **Coherencia en todo el ciclo de vida**: la sincronización de sesiones, tareas y múltiples vistas ahora comparte un estado único, impulsando la automatización, las tareas prolongadas y la concurrencia.

### Prueba real de larga duración

En una prueba real con **DeepSeek-V4.1-flash-1214**, JeikCode ejecutó una tarea continua de casi **3 horas** con resultados sobresalientes y una planificación muy fluida:

- aprovechó los huecos entre ejecuciones de herramientas para avanzar tareas independientes en paralelo;
- mantuvo una excelente continuidad de la tarea tras varias rondas de compresión de contexto.

### Configuración recomendada

#### 1. Herramientas y tiempos de espera

![Configuración recomendada de herramientas y tiempos de espera](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-timeouts.png)

| Parámetro | Valor recomendado |
| :--- | :--- |
| Escalera de reactivación de procesos Bash | `60 s → 120 s → 240 s` |
| Intervalo de revisión del terminal interactivo | `30 s` |
| Tiempo de espera de encabezados de respuesta | `240 s` |
| Tiempo de espera del primer token | `240 s` |
| Tiempo máximo de transición de fase | `360 s` |

#### 2. Contexto y compresión

![Configuración recomendada de contexto y compresión](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-compaction.jpg)

| Parámetro | Valor recomendado | Vista previa 1M (entrada útil 980K) |
| :--- | :--- | :--- |
| Umbral estándar de compresión | `88%` | `862.4K` |
| Anticipación de precompresión | Automático | `-48K` (inicia en `814.4K`) |
| Umbral máximo durante la precompresión | `95%` | `931K` |
| Espera máxima tras superar el umbral | `10 s` | — |
| Tiempo total del resumen de compresión | `600 s` | — |
| Proporción mínima de conversación reciente | `13%` | `≥ 127.4K` |

Gracias por tu apoyo y tus comentarios.
