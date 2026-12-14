# WebUI y acceso remoto

Además del entorno interactivo de terminal (TUI), JeikCode incluye una interfaz gráfica de usuario web integrada. No solo proporciona un lienzo visual para conversaciones de múltiples turnos y gestión del espacio de trabajo en tu navegador, sino que también comparte exactamente el mismo contexto de sesión en vivo con tu terminal en tiempo real, admitiendo un acceso remoto flexible en redes locales e internet público.

---

## Formas de iniciar WebUI

### Método 1: Aplicación de escritorio (Recomendado)

Instala la aplicación oficial de escritorio (Windows / macOS / Linux) e iníciala directamente:

- **GUI nativa instantánea**: haz doble clic en el icono para abrir una ventana nativa con funciones completas de chat y espacio de trabajo;
- **Vinculación automática en toda la red y token**: el servidor en segundo plano de escritorio escucha en `0.0.0.0` de forma predeterminada y genera un token de acceso aleatorio criptográficamente seguro;
- **Colaboración fluida local y multidispositivo**: la ventana local se abre automáticamente con el token inyectado. Otros dispositivos en la misma red local (teléfonos, tabletas, portátiles) pueden acceder directamente a `http://<your-ip>:13457/?token=<random-token>` en sus navegadores para colaborar sin fricciones.

---

### Método 2: Inicio en un clic desde la terminal interactiva

En cualquier sesión activa de terminal de JeikCode, escribe simplemente el comando slash:

```text
/webui
```

Esto realizará automáticamente lo siguiente:
1. Iniciará un servidor HTTP / WebSocket ligero en tu máquina local (predeterminado: `127.0.0.1:13457`);
2. Abrirá tu navegador web predeterminado en `http://127.0.0.1:13457/?token=<security-token>`;
3. Sincronizará en tiempo real tu sesión activa de terminal con la interfaz del navegador.

Para detener el servicio de WebUI, escribe en tu terminal:

```text
/webui stop
```

---

### Método 3: Iniciar directamente mediante comando CLI

En entornos de servidor headless, o cuando desees omitir la TUI de terminal, pasa los argumentos directamente desde la línea de comandos:

```bash
# Escuchar en todas las interfaces con un token de autenticación (Seguridad: el token es OBLIGATORIO para exposición pública)
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# O usar el subcomando equivalente serve / daemon
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# Modo sin token (permitido únicamente en redes privadas completamente confiables y aisladas)
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **Requisito de seguridad**: al vincular a cualquier dirección que no sea loopback (distinta de `127.0.0.1` o `localhost`), **el servidor exige estrictamente un token de acceso mediante `--token` o la variable de entorno `JEIKCODE_SERVER_TOKEN`**. Iniciar sin token en interfaces externas fallará de forma segura (fail-closed) para evitar la ejecución no autorizada de comandos o la manipulación del sistema de archivos.

---

## Guía de acceso remoto y móvil seguro

::: danger La seguridad primero: autenticación obligatoria para exposición pública
JeikCode posee privilegios para ejecutar comandos de shell arbitrarios y editar archivos de código locales. **La exposición pública requiere un token de acceso, y los puertos públicos sin autenticación se rechazan estrictamente.**
:::

### Opción 1: Red privada superpuesta (EasyTier / Tailscale / WireGuard / VPN P2P)
1. Instala EasyTier, Tailscale o WireGuard en tu máquina de desarrollo y en tu dispositivo móvil o portátil;
2. Vincula el servidor a tu dirección VPN:
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. Conéctate desde el navegador de tu móvil usando la IP cifrada de la VPN sin riesgo de exposición pública.

### Opción 2: Túnel de reenvío de puertos SSH (SSH Tunnel)
Al desarrollar en un servidor remoto en la nube:

```bash
# Ejecuta el reenvío de puertos en tu estación de trabajo local
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

Abre `http://127.0.0.1:13457/?token=...` en tu navegador local para acceder de forma segura a la sesión remota.

### Opción 3: Proxy inverso Nginx + HTTPS + HTTP Basic Auth
Al ofrecer acceso compartido mediante un dominio personalizado, exige cifrado SSL y autenticación por contraseña:

```nginx
location / {
    # Exigir autenticación HTTP básica
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # Proxy hacia el daemon local
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # Cabeceras WebSocket obligatorias para Live Sync
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### Opción 4: IPv6 público + DDNS + acceso con token (ultrarrápido y recomendado)
Al iniciarse con el estándar `--host 0.0.0.0`, JeikCode intenta automáticamente de forma predeterminada la escucha de doble pila tanto para IPv4 como para IPv6 (`[::]`), sin requerir configuraciones complejas. La mayoría de las conexiones residenciales de banda ancha y redes móviles ya disponen de direcciones IPv6 públicas nativas:
1. **Inicio del servidor (doble pila por defecto)**:
   ```bash
   # --host 0.0.0.0 intenta automáticamente escucha en doble pila (IPv4 + IPv6) con un token seguro
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **Combinar con DNS dinámico (DDNS)**: si posees un dominio, usa una herramienta DDNS (como DDNS-Go, Cloudflare DDNS o el DNS de tu proveedor en la nube) para mapear automáticamente la IPv6 dinámica de tu host a un subdominio (p. ej., `jeik.yourdomain.com`);
3. **Acceso directo ultrarrápido**: accede directamente desde tu teléfono o portátil remoto mediante `http://jeik.yourdomain.com:13457/?token=your-secret-token` (o `http://[your-ipv6-address]:13457/?token=...`) sin sobrecarga de VPN de terceros, protegido por tu token secreto.