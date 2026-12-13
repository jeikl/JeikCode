# WebUI & Fernzugriff

Zusätzlich zur interaktiven Terminal-Umgebung (TUI) verfügt JeikCode über eine integrierte webbasierte grafische Benutzeroberfläche. Sie bietet nicht nur eine visuelle Arbeitsfläche für mehrstufige Konversationen und Arbeitsbereichsverwaltung im Browser, sondern teilt sich auch exakt denselben Live-Sitzungskontext in Echtzeit mit deinem Terminal und unterstützt flexiblen Fernzugriff im lokalen Netzwerk sowie über das öffentliche Internet.

---

## Wege zum Starten der WebUI

### Methode 1: Desktop-Anwendung (Empfohlen)

Installiere die offizielle Desktop-Anwendung (Windows / macOS / Linux) und starte sie direkt:

- **Sofortige native GUI**: Doppelklicke auf das Symbol, um ein natives Fenster mit vollständigem Chat und Arbeitsbereichsfunktionen zu öffnen;
- **Automatische netzwerkweite Bindung & Token**: Der Desktop-Hintergrundserver bindet standardmäßig an `0.0.0.0` und erzeugt ein kryptografisch sicheres zufälliges Zugriffstoken;
- **Nahtlose lokale & geräteübergreifende Zusammenarbeit**: Das lokale Fenster öffnet automatisch mit eingefügtem Token. Andere Geräte im selben lokalen Netzwerk (Smartphones, Tablets, Laptops) können im Browser direkt `http://<your-ip>:13457/?token=<random-token>` aufrufen und nahtlos zusammenarbeiten.

---

### Methode 2: Ein-Klick-Start aus dem interaktiven Terminal

Gib in einer beliebigen aktiven JeikCode-Terminalsitzung einfach den Slash-Befehl ein:

```text
/webui
```

Dadurch geschieht automatisch Folgendes:
1. Ein leichtgewichtiger HTTP- / WebSocket-Server wird lokal gestartet (Standard: `127.0.0.1:13457`);
2. Dein Standard-Webbrowser öffnet `http://127.0.0.1:13457/?token=<security-token>`;
3. Deine aktive Terminalsitzung wird in Echtzeit mit der Browser-Oberfläche synchronisiert.

Um den WebUI-Dienst zu beenden, gib im Terminal ein:

```text
/webui stop
```

---

### Methode 3: Direktstart über CLI-Befehl

In Headless-Serverumgebungen oder wenn du die Terminal-TUI umgehen möchtest, übergib Parameter direkt über die Befehlszeile:

```bash
# Auf allen Schnittstellen mit Authentifizierungstoken lauschen (Sicherheit: Token ist für öffentlichen Zugriff ERFORDERLICH)
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# Oder den gleichwertigen Unterbefehl serve / daemon verwenden
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# Modus ohne Token (Nur in vollständig vertrauenswürdigen und isolierten privaten Netzwerken zulässig)
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **Sicherheitsanforderung**: Beim Binden an eine Nicht-Loopback-Adresse (außer `127.0.0.1` oder `localhost`) **erzwingt der Server strikt ein Zugriffstoken über `--token` oder die Umgebungsvariable `JEIKCODE_SERVER_TOKEN`**. Ein Start ohne Token auf externen Schnittstellen bricht sicher ab, um unbefugte Befehlsausführung oder Dateisystem-Manipulation zu verhindern.

---

## Leitfaden für sicheren Fern- & Mobilzugriff

::: danger Sicherheit zuerst: Zwingende Authentifizierung für öffentlichen Zugriff
JeikCode besitzt Berechtigungen zum Ausführen beliebiger Shell-Befehle und zum Bearbeiten lokaler Codedateien. **Öffentliche Freigaben erfordern ein Zugriffstoken, und unauthentifizierte öffentliche Ports werden strikt abgelehnt.**
:::

### Option 1: Privates Overlay-Netzwerk (EasyTier / Tailscale / WireGuard / P2P-VPN)
1. Installiere EasyTier, Tailscale oder WireGuard auf deinem Entwicklungsrechner und deinem Mobilgerät/Laptop;
2. Binde den Server an deine VPN-Adresse:
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. Verbinde dich über deinen mobilen Browser mit der verschlüsselten VPN-IP ohne jedes Risiko einer öffentlichen Freigabe.

### Option 2: SSH-Portweiterleitungstunnel (SSH-Tunnel)
Bei der Entwicklung auf einem entfernten Cloud-Server:

```bash
# Portweiterleitung auf deiner lokalen Arbeitsstation ausführen
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

Öffne `http://127.0.0.1:13457/?token=...` in deinem lokalen Browser, um sicher auf die entfernte Sitzung zuzugreifen.

### Option 3: Nginx Reverse Proxy + HTTPS + HTTP Basic Auth
Wenn ein gemeinsamer Zugriff über eine eigene Domain bereitgestellt wird, erzwinge SSL-Verschlüsselung und Passwort-Authentifizierung:

```nginx
location / {
    # Einfache HTTP-Authentifizierung erzwingen
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # An lokalen Daemon weiterleiten
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # Zwingende WebSocket-Header für Live Sync
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### Option 4: Öffentliches IPv6 + DDNS + Token-Zugriff (Ultraschnell & Empfohlen)
Beim Start mit standardmäßigem `--host 0.0.0.0` versucht JeikCode automatisch ohne komplexe Konfiguration einen Dual-Stack-Betrieb für IPv4 und IPv6 (`[::]`). Die meisten privaten Breitbandanschlüsse und Mobilfunknetze verfügen heute über native öffentliche IPv6-Adressen:
1. **Serverstart (standardmäßig Dual-Stack)**:
   ```bash
   # --host 0.0.0.0 versucht automatisch Dual-Stack-Lauschen (IPv4 + IPv6) mit sicherem Token
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **Kombination mit Dynamischem DNS (DDNS)**: Wenn du eine Domain besitzt, nutze ein DDNS-Tool (wie DDNS-Go, Cloudflare DDNS oder DNS deines Cloud-Anbieters), um die dynamische IPv6-Adresse deines Hosts automatisch auf eine Subdomain abzubilden (z. B. `jeik.yourdomain.com`);
3. **Ultraschneller Direktzugriff**: Greife direkt vom Smartphone oder entfernten Laptop über `http://jeik.yourdomain.com:13457/?token=your-secret-token` (oder `http://[your-ipv6-address]:13457/?token=...`) ohne VPN-Overhead von Drittanbietern zu — geschützt durch dein geheimes Token.
