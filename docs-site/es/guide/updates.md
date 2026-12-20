# Actualizaciones y desinstalación

La aplicación de escritorio, un navegador abierto desde otra máquina y una CLI headless admiten actualizaciones y reversiones entre múltiples versiones. Windows, macOS y Linux utilizan los mismos comandos. Los avisos siguen el idioma de la interfaz de JeikCode (chino simplificado, inglés y vietnamita).

## Escritorio y WebUI

Abre el panel de actualizaciones en la parte superior derecha, elige **Estable** o **Vista previa**, lee las notas de la versión e instala. La aplicación de escritorio también ofrece dos modos de actualización:

- **Actualización rápida en caliente del núcleo**: reemplaza únicamente el servicio central y la interfaz;
- **Actualización completa de escritorio**: descarga e instala el paquete completo de escritorio, actualizando tanto la carcasa como el núcleo.

Cuando finaliza la actualización, la página se recarga. Un teléfono, otro ordenador o cualquier otro navegador conectado al mismo servicio se actualiza y revierte de la misma manera.

### Fuente de descarga, persistencia de espejo y detención

- **Selección de fuente y prueba de latencia**: cambia entre **Global** y **China continental** directamente en el diálogo de actualización para medir la latencia de los espejos integrados (`https://g.blfrp.cn` preferido, `https://v4.gh-proxy.org`, `https://gh-proxy.org`, `https://v6.gh-proxy.org`) o añadir un espejo personalizado.
- **Enrutamiento unificado por espejo**: la comprobación de versiones, las notas e historial de versiones, las notificaciones, los manifiestos y las descargas de paquetes usan primero el espejo elegido y recurren automáticamente a GitHub si es necesario.
- **Detener actualización**: si una descarga se bloquea en 0% o va lenta, pulsa **Detener actualización** para abortar la transferencia de inmediato, limpiar archivos temporales incompletos y volver a habilitar la selección de fuente.
- **Persistencia automática al instalar**: instalar con `-Mirror`, `--mirror` o `JEIKCODE_MIRROR` guarda automáticamente `update_region`, `update_mirror` y `update_custom_mirrors` al inicio de `~/.jeikcode/config.toml`, compartidos entre WebUI, escritorio, TUI (`/update`) y CLI (`up`, `down`, `update`).

## Línea de comandos

Ejecuta estos comandos en un servidor headless. No se requiere ventana de escritorio. Añade `-y` para aplicar cambios de configuración sin confirmación interactiva.

### Listar versiones publicadas

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` y `list main` muestran los lanzamientos estables. `list beta` muestra los lanzamientos de vista previa. La fila más reciente aparece marcada como `latest`. La versión que estás ejecutando aparece marcada como `current`.

### Pasar a una versión más reciente

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update` y `upgrade` son el mismo comando. Sin canal, instala el último lanzamiento estable. `up main` instala el último lanzamiento estable; si se indica una versión detrás, instala ese lanzamiento estable. `up beta` instala la última vista previa; si se indica una versión detrás, instala esa vista previa. `--main` y `--beta` también funcionan después de `upgrade`.

Si el destino no es más reciente que la versión en ejecución, el comando te indica que uses `down`.

### Instalar una versión específica o anterior

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` y `downgrade` son el mismo comando. Se requieren tanto el canal como la versión.

### Volver al binario anterior en disco

```bash
jeikcode rollback
```

Esto intercambia el programa en ejecución por la copia de seguridad anterior conservada en disco. No vuelve a descargar. `jeikcode up rollback` hace lo mismo.

## Desinstalación

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` guía el proceso de eliminación y pregunta si se debe conservar la configuración del usuario. El programa y su entrada en `PATH` siempre se eliminan.
- `jeikcode uninstall simple` elimina únicamente el programa y su entrada en `PATH`, y conserva la configuración del usuario. No pregunta nada, por lo que scripts y agentes pueden ejecutarlo.
- `jeikcode uninstall all` elimina el programa, su entrada en `PATH` y toda la configuración del usuario. No pregunta nada, por lo que scripts y agentes pueden ejecutarlo.

La configuración del usuario reside en `.jeikcode` dentro del directorio personal (`~/.jeikcode` en Unix). Cuando `JEIKCODE_HOME` está definido, se utiliza ese directorio en su lugar. `simple` y `all` detienen otros procesos de JeikCode en ejecución antes de eliminar el programa.