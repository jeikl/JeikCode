# Autostart & Fernzugriff

JeikCode kann als dauerhaft aktiver Hintergrunddienst auf einem physischen Rechner, Cloud-Server, NAS oder Router laufen. Du kannst ihn über die Desktop-App oder das WebUI-Panel für den Fernzugriff verwalten.

## Desktop-Autostart

Öffne in der Desktop-App die **Systemeinstellungen** und aktiviere **Bei Anmeldung starten**. Unter Windows startet JeikCode nach der Anmeldung unauffällig im Infobereich; macOS verwendet einen `launchd`-Launch-Agent.

## CLI-Hintergrunddienst

Wenn du den Server aus einem interaktiven Terminal startest, fragt JeikCode, ob ein nativer Dienst registriert werden soll:

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# Gleichwertig:
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# Installierte JeikCode-Hintergrunddienste auflisten
jeikcode server list

# Dienst stoppen und entfernen
jeikcode server uninstall <SERVICE_ID>
```

Nach der Bestätigung richtet JeikCode den Plattformdienst automatisch ein:

- **Linux**: eine `systemd`-Unit;
- **OpenWrt / iStoreOS**: ein `procd`-Dienst;
- **macOS**: ein benutzerspezifischer `launchd`-Agent;
- **Windows**: eine Anmeldeaufgabe, die JeikCode im Hintergrund startet.

Nicht-interaktive Umgebungen überspringen den Einrichtungsassistenten und belassen den Server im Vordergrund.

## WebUI-Fernzugriff

Sowohl die Desktop-App als auch die WebUI enthalten ein Panel für den **Fernzugriff**, in dem du Folgendes konfigurieren kannst:

- Listen-Adresse: `127.0.0.1` oder `0.0.0.0`;
- Port, standardmäßig `13457`;
- Zugriffstoken;
- HTTP oder HTTPS;
- HTTPS-Zertifikatsmodus: selbstsigniert im LAN, Domain-ACME oder eigenes PEM.

Nach Aktivierung des Fernzugriffs zeigt das Panel kopierbare LAN- oder öffentliche URLs an. Für das Lauschen auf Nicht-Loopback-Adressen ist standardmäßig ein Token erforderlich; zugriffsloser Betrieb ohne Token ist nur zulässig, wenn du die Authentifizierung ausdrücklich deaktivierst.
