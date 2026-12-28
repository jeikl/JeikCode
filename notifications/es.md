## Gran lanzamiento preliminar: JeikCode v7.8.0-beta.0

Esta versión preliminar clave ofrece **mayor velocidad de respuesta y menor consumo de recursos** y renueva en profundidad **la arquitectura de almacenamiento, la memoria, el ecosistema de proveedores, la fiabilidad y la seguridad**, con mejoras principales **compartidas en Windows, macOS y Linux**.

### 1. Reducción extrema de memoria: servicio principal en 20,8 MB

![Captura real del consumo de memoria de JeikCode v7.8.0-beta.0](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-8-0-beta-0-memory.png)

| Estado | Medición real / habitual |
| :--- | :--- |
| Arranque en frío del servicio principal (`jeikcode.exe`) | **`20,8 MB`** |
| Arranque en frío de la interfaz de escritorio (`jeikcode-desktop.exe`) | **`24,9 MB`** |
| En reposo en segundo plano | **aprox. `16–50 MB`** |
| Conversación activa | **aprox. `170 MB`** |

- **Mejoras multiplataforma**: consultas bajo demanda a `models.dev` en SQLite, grafos de código aplanados y símbolos compactos, suspensión y desalojo escalonado de cachés inactivas, cachés de páginas SQLite más ligeras, IndexedDB en bloques y resaltado diferido, mejorando notablemente la compatibilidad en equipos con poca RAM.
- **Ajustes por sistema operativo**: todas las plataformas usan por defecto el asignador nativo `System` del sistema (Windows cambia a `HeapAlloc` para evitar la retención de segmentos y mantiene `JEIKCODE_ALLOCATOR=mimalloc` como opción); macOS y Linux activan automáticamente `mmap` para SQLite con ≥ 1,5 GiB de RAM disponible.

### 2. Renovación del almacenamiento: SQLite fragmentado y migración 12 veces más rápida

- Migración de archivos JSON sueltos a una **arquitectura SQLite fragmentada** (`1 | 4 | 8` fragmentos automáticos según memoria, hasta `16` con `JEIKCODE_SQLITE_SHARDS`), junto con un depósito global de medios sin duplicados y `telemetry.db` unificado.
- Conserva e indexa completamente eventos de compactación, reintentos, errores, advertencias, truncamientos, límites de tasa y tiempos de espera junto con las salidas de herramientas, con copia de seguridad `.tar.zst` y reversión en un clic sin pérdidas.
- La migración paralela por lotes reduce 1.092 sesiones (2,28 GB) de **~13 minutos a ~1 minuto**, con ventana instantánea, escaneo en segundo plano, progreso lineal en streaming y advertencia al intentar salir (minimizar a la bandeja mantiene el proceso seguro).

### 3. Configuración de modelos rediseñada: 337 proveedores integrados

- Nueva interfaz desacoplada de Proveedor / Protocolo / Cuenta / Endpoint con configuración en un clic, listas desplegables con búsqueda, reutilización y clonación de credenciales, indicadores multimodales, ordenación inteligente y visualización `None` cuando el razonamiento está desactivado.

### 4. Fiabilidad de precompactación y seguridad reforzada

- Los resúmenes de compactación pasan a `ToolChoice::Auto` con cambio automático a transcripción de texto sin herramientas ante errores 400 deterministas o llamadas repetidas, además de control de presupuesto, reintento HTTP 413 y compactación degradada al cambiar de modelo.
- El acceso remoto incorpora reglas CIDR, TTL de tokens, rotación atómica y reinicio consciente de actividad; la aplicación de escritorio queda exenta de su propia caducidad TTL y se bloquea automáticamente si el token cambia externamente.

### 5. Streaming, herramientas y mejoras de experiencia

- Resuelto `#137` mediante el contrato unificado `(message_id, part_id, part_rev)`, corrigiendo la pérdida de texto, signos y saltos de línea repetidos y los fallos de renderizado del lienzo originados en el backend.
- Mejoras en `code_explore`, `edit`, estabilidad PTY, reglas de consistencia en `System Rules.md` y API compatibles; el texto emergente de la bandeja se simplifica a `JeikCode`.

Cambia al canal **Beta** en Ajustes → Actualización de software para probar `v7.8.0-beta.0`. Evita cerrar a la fuerza durante la migración del historial antiguo (puedes minimizar a la bandeja con total seguridad). ¡Gracias por tu apoyo!
