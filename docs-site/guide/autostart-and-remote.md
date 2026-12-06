# Autostart & Remote Access

JeikCode can run as an always-on background service on a physical machine, cloud server, NAS, or router. You can manage it from the desktop app or the WebUI remote-access panel.

## Desktop Autostart

Open **System Settings** in the desktop app and enable **Launch at login**. Windows starts JeikCode silently in the tray after sign-in; macOS uses a `launchd` Launch Agent.

## CLI Background Service

When you start the server from an interactive terminal, JeikCode asks whether to register a native service:

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# Equivalent:
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# List installed JeikCode background services
jeikcode server list

# Stop and remove a service
jeikcode server uninstall <SERVICE_ID>
```

After confirmation, JeikCode configures the platform service automatically:

- **Linux**: a `systemd` unit;
- **OpenWrt / iStoreOS**: a `procd` service;
- **macOS**: a user-level `launchd` Agent;
- **Windows**: a logon task that starts JeikCode silently.

Non-interactive environments skip the setup wizard and keep the server in the foreground.

## WebUI Remote Access

Both the desktop app and WebUI include a **Remote Access** panel where you can configure:

- Listen address: `127.0.0.1` or `0.0.0.0`;
- Port, defaulting to `13457`;
- Access token;
- HTTP or HTTPS;
- HTTPS certificate mode: LAN self-signed, domain ACME, or custom PEM.

After remote access is enabled, the panel shows copyable LAN or public URLs. Non-loopback listening requires a token by default; tokenless access is allowed only when you explicitly disable authentication.
