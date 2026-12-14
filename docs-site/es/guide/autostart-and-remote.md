# Inicio automático y acceso remoto

JeikCode puede ejecutarse como un servicio en segundo plano siempre activo en una máquina física, servidor en la nube, NAS o router. Puedes gestionarlo desde la aplicación de escritorio o el panel de acceso remoto de la WebUI.

## Inicio automático en escritorio

Abre **Configuración del sistema** en la aplicación de escritorio y activa **Iniciar al iniciar sesión**. Windows inicia JeikCode silenciosamente en la bandeja tras iniciar sesión; macOS utiliza un Launch Agent de `launchd`.

## Servicio en segundo plano de la CLI

Cuando inicias el servidor desde una terminal interactiva, JeikCode pregunta si deseas registrar un servicio nativo:

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# Equivalente:
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# Listar servicios en segundo plano de JeikCode instalados
jeikcode server list

# Detener y eliminar un servicio
jeikcode server uninstall <SERVICE_ID>
```

Tras la confirmación, JeikCode configura el servicio de la plataforma automáticamente:

- **Linux**: una unidad `systemd`;
- **OpenWrt / iStoreOS**: un servicio `procd`;
- **macOS**: un `launchd` Agent a nivel de usuario;
- **Windows**: una tarea de inicio de sesión que inicia JeikCode silenciosamente.

Los entornos no interactivos omiten el asistente de configuración y mantienen el servidor en primer plano.

## Acceso remoto desde la WebUI

Tanto la aplicación de escritorio como la WebUI incluyen un panel de **Acceso remoto** donde puedes configurar:

- Dirección de escucha: `127.0.0.1` o `0.0.0.0`;
- Puerto, por defecto `13457`;
- Token de acceso;
- HTTP o HTTPS;
- Modo de certificado HTTPS: autofirmado para LAN, ACME de dominio o PEM personalizado.

Una vez habilitado el acceso remoto, el panel muestra URLs copiables de LAN o públicas. La escucha fuera de loopback requiere un token de forma predeterminada; el acceso sin token solo se permite cuando desactivas explícitamente la autenticación.