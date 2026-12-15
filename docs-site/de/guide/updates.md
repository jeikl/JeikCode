# Updates und Deinstallation

Die Desktop-App, ein von einem anderen Rechner aus geöffneter Browser und ein Headless-CLI unterstützen allesamt Multi-Version-Updates und Rollbacks. Windows, macOS und Linux nutzen dieselben Befehle. Rückfragen folgen der JeikCode-Oberflächensprache (Vereinfachtes Chinesisch, Englisch und Vietnamesisch).

## Desktop und WebUI

Öffne oben rechts das Update-Panel, wähle **Stable** oder **Preview**, lies die Release Notes und starte die Installation. Die Desktop-App bietet außerdem zwei Update-Modi:

- **Schnelles Core-Hot-Update**: ersetzt nur den Core-Dienst und die UI;
- **Vollständiges Desktop-Update**: lädt das komplette Desktop-Paket herunter und installiert es, wodurch sowohl Shell als auch Core aktualisiert werden.

Nach Abschluss des Updates lädt die Seite neu. Ein Smartphone, ein anderer Computer oder jeder andere mit demselben Dienst verbundene Browser aktualisiert und rollt auf dieselbe Weise zurück.

### Download-Quelle, Spiegel-Persistenz und Stopp-Steuerung

- **Download-Quelle und Latenztest**: Wechsle direkt im Update-Dialog zwischen **Global** und **Festlandchina**, um die integrierten Spiegel (`https://v4.gh-proxy.org` bevorzugt, `https://gh-proxy.org`, `https://v6.gh-proxy.org`, `https://g.blfrp.cn`) auf Latenz zu prüfen oder einen eigenen Spiegel hinzuzufügen.
- **Metadaten vs. Download-Routing**: Versionsprüfungen und Versionshinweise nutzen weiterhin `https://jeikcode.top/api/releases`, während Manifest- und Paket-Downloads den gewählten Spiegel bevorzugen und bei Bedarf automatisch auf GitHub zurückfallen.
- **Update stoppen**: Stockt ein Download oder bleibt bei 0 %, klicke auf **Update stoppen**, um die Übertragung sofort abzubrechen, unvollständige temporäre Dateien zu löschen und die Quellenwahl wieder freizugeben.
- **Automatische Speicherung bei Spiegel-Installation**: Installationen mit `-Mirror`, `--mirror` oder `JEIKCODE_MIRROR` schreiben `update_region`, `update_mirror` und `update_custom_mirrors` automatisch an den Anfang von `~/.jeikcode/config.toml` für WebUI, Desktop, TUI (`/update`) und CLI (`up`, `down`, `update`).

## Befehlszeile

Führe diese Befehle auf einem Headless-Server aus. Es ist kein Desktop-Fenster erforderlich. Füge `-y` hinzu, um Konfigurationsänderungen ohne Rückfrage anzuwenden.

### Veröffentlichte Versionen auflisten

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` und `list main` zeigen stabile Releases. `list beta` zeigt Preview-Releases. Die neueste Zeile ist mit `latest` markiert. Die aktuell laufende Version ist mit `current` markiert.

### Auf eine neuere Version wechseln

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update` und `upgrade` sind derselbe Befehl. Ohne Kanal wird das neueste stabile Release installiert. `up main` installiert das neueste stabile Release; eine Versionsangabe dahinter installiert genau dieses stabile Release. `up beta` installiert die neueste Preview; eine Versionsangabe dahinter installiert genau diese Preview. `--main` und `--beta` funktionieren auch nach `upgrade`.

Wenn das Ziel nicht neuer als die laufende Version ist, weist der Befehl dich darauf hin, `down` zu verwenden.

### Eine bestimmte oder ältere Version installieren

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` und `downgrade` sind derselbe Befehl. Sowohl der Kanal als auch die Version sind erforderlich.

### Zur vorherigen Binary auf der Festplatte zurückkehren

```bash
jeikcode rollback
```

Hierbei wird das laufende Programm gegen das zuvor auf der Festplatte gesicherte Backup ausgetauscht. Es erfolgt kein erneuter Download. `jeikcode up rollback` bewirkt dasselbe.

## Deinstallation

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` führt durch die Entfernung und fragt, ob die Benutzerkonfiguration behalten werden soll. Das Programm und sein `PATH`-Eintrag werden immer entfernt.
- `jeikcode uninstall simple` entfernt nur das Programm und seinen `PATH`-Eintrag und behält die Benutzerkonfiguration. Es stellt keine Rückfragen, sodass Skripte und Agents es ausführen können.
- `jeikcode uninstall all` entfernt das Programm, seinen `PATH`-Eintrag und die gesamte Benutzerkonfiguration. Es stellt keine Rückfragen, sodass Skripte und Agents es ausführen können.

Die Benutzerkonfiguration liegt in `.jeikcode` unter dem Home-Verzeichnis (`~/.jeikcode` unter Unix). Wenn `JEIKCODE_HOME` gesetzt ist, wird stattdessen dieses Verzeichnis verwendet. `simple` und `all` stoppen vor der Entfernung andere laufende JeikCode-Prozesse.
