# Preguntas interactivas y aprobaciones

Para evitar que los modelos realicen cambios destructivos arbitrarios o adivinen cuando existen múltiples rutas arquitectónicas, JeikCode integra **aclaración interactiva del usuario** y **puertas de aprobación de acciones**.

---

## Aclaración interactiva (`request_user_input`)

Cuando los requisitos de la tarea son ambiguos, existen varias alternativas viables o faltan secretos o credenciales específicos, JeikCode solicita activamente tu respuesta:

```text
? Selecciona la estrategia de migración:
  ❯ 1. Estrategia A: migración gradual con obsolescencia retrocompatible
    2. Estrategia B: refactorización con ruptura directa hacia la nueva arquitectura
    3. Estrategia C: enfoque personalizado del usuario
```

### Formatos de pregunta admitidos
1. **Selección única**: elige una opción entre alternativas arquitectónicas o de configuración mutuamente excluyentes;
2. **Selección múltiple**: marca varios componentes, indicadores o suites de pruebas a incluir;
3. **Entrada de texto**: solicita de forma segura tokens de API no configurados, números de puerto personalizados o rutas de archivos.

Usa las teclas de flecha, espacio y Enter en la terminal, o haz clic directamente en los botones de tarjetas interactivas en la WebUI.

---

## Puertas de aprobación de acciones

JeikCode clasifica las operaciones por nivel de riesgo para ofrecer límites de seguridad estrictos:

### 1. Acciones de lectura aprobadas automáticamente
- Inspeccionar archivos y estructuras de directorios (`read`), buscar patrones (`grep`), coincidencia de rutas (`glob`);
- Rastreo de símbolos mediante grafos de código AST (`code_explore`);
- Comandos de shell seguros de solo lectura (p. ej., `git status`, `cargo check`).

### 2. Acciones destructivas protegidas
- Eliminaciones de directorios a gran escala o reescrituras masivas de archivos;
- Invocaciones peligrosas de shell (`rm -rf`, finalización de procesos, elevación de privilegios);
- Solicitudes de red salientes que envían cargas útiles no verificadas a endpoints no confiables.

Cuando se activa una acción protegida, tanto la terminal como la WebUI resaltan el diff o el comando, pausando la ejecución hasta que otorgues tu aprobación explícita.