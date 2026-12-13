# WebUI et accès à distance

En plus de l'environnement terminal interactif (TUI), JeikCode dispose d'une interface graphique web intégrée. Elle offre non seulement un espace visuel pour les conversations multi-tours et la gestion de l'espace de travail dans votre navigateur, mais partage également en temps réel exactement le même contexte de session en direct avec votre terminal, tout en prenant en charge un accès à distance flexible sur les réseaux locaux et sur Internet.

---

## Méthodes pour lancer la WebUI

### Méthode 1 : Application Desktop (recommandée)

Installez l'application de bureau officielle (Windows / macOS / Linux) et lancez-la directement :

- **Interface native instantanée** : double-cliquez sur l'icône pour ouvrir une fenêtre native dotée de toutes les fonctionnalités de discussion et d'espace de travail ;
- **Écoute réseau globale et jeton automatiques** : le serveur d'arrière-plan Desktop écoute par défaut sur `0.0.0.0` et génère un jeton d'accès aléatoire cryptographiquement sûr ;
- **Collaboration locale et multi-appareils fluide** : la fenêtre locale s'ouvre automatiquement avec le jeton injecté. Les autres appareils du même réseau local (téléphones, tablettes, ordinateurs portables) peuvent accéder directement à `http://<your-ip>:13457/?token=<random-token>` dans leur navigateur pour collaborer sans friction.

---

### Méthode 2 : Lancement en un clic depuis le terminal interactif

Dans n'importe quelle session de terminal JeikCode active, tapez simplement la commande slash :

```text
/webui
```

Cela effectuera automatiquement :
1. Le démarrage d'un serveur HTTP / WebSocket léger sur votre machine locale (par défaut : `127.0.0.1:13457`) ;
2. L'ouverture de votre navigateur web par défaut sur `http://127.0.0.1:13457/?token=<security-token>` ;
3. La synchronisation en temps réel de votre session terminal active avec l'interface du navigateur.

Pour arrêter le service WebUI, tapez dans votre terminal :

```text
/webui stop
```

---

### Méthode 3 : Lancement direct par commande CLI

Dans les environnements serveur headless, ou lorsque vous souhaitez contourner la TUI du terminal, passez les arguments directement en ligne de commande :

```bash
# Écouter sur toutes les interfaces avec un jeton d'authentification (Sécurité : le jeton est OBLIGATOIRE pour une exposition publique)
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# Ou utiliser la sous-commande équivalente serve / daemon
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# Mode sans jeton (autorisé uniquement dans des réseaux privés entièrement approuvés et isolés)
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **Exigence de sécurité** : lors d'une écoute sur toute adresse hors boucle locale (autre que `127.0.0.1` ou `localhost`), **le serveur impose strictement un jeton d'accès via `--token` ou la variable d'environnement `JEIKCODE_SERVER_TOKEN`**. Un démarrage sans jeton sur des interfaces externes échoue de manière sûre afin d'empêcher l'exécution non autorisée de commandes ou l'altération du système de fichiers.

---

## Guide d'accès à distance et mobile sécurisé

::: danger La sécurité d'abord : authentification obligatoire pour l'exposition publique
JeikCode dispose des privilèges permettant d'exécuter des commandes shell arbitraires et de modifier des fichiers de code locaux. **L'exposition publique exige un jeton d'accès, et les ports publics non authentifiés sont strictement refusés.**
:::

### Option 1 : Réseau superposé privé (EasyTier / Tailscale / WireGuard / VPN P2P)
1. Installez EasyTier, Tailscale ou WireGuard sur votre machine de développement et votre appareil mobile ou ordinateur portable ;
2. Liez le serveur à votre adresse VPN :
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. Connectez-vous depuis le navigateur de votre mobile en utilisant l'IP VPN chiffrée, sans aucun risque d'exposition publique.

### Option 2 : Tunnel de redirection de port SSH (Tunnel SSH)
Lorsque vous développez sur un serveur cloud distant :

```bash
# Exécuter la redirection de port sur votre poste de travail local
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

Ouvrez `http://127.0.0.1:13457/?token=...` dans votre navigateur local pour accéder à la session distante en toute sécurité.

### Option 3 : Reverse proxy Nginx + HTTPS + authentification HTTP Basic
Lorsque vous fournissez un accès partagé sur un domaine personnalisé, imposez le chiffrement SSL et l'authentification par mot de passe :

```nginx
location / {
    # Imposer l'authentification HTTP basique
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # Relayer vers le démon local
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # En-têtes WebSocket obligatoires pour Live Sync
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### Option 4 : IPv6 publique + DDNS + accès par jeton (ultra-rapide et recommandée)
Lorsqu'il est lancé avec l'option standard `--host 0.0.0.0`, JeikCode tente par défaut automatiquement une écoute double pile pour IPv4 et IPv6 (`[::]`), sans configuration complexe requise. La plupart des connexions résidentielles et réseaux mobiles disposent désormais d'adresses IPv6 publiques natives :
1. **Démarrage du serveur (double pile par défaut)** :
   ```bash
   # --host 0.0.0.0 tente automatiquement une écoute double pile (IPv4 + IPv6) avec un jeton sécurisé
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **Associer avec un DNS dynamique (DDNS)** : si vous possédez un nom de domaine, utilisez un outil DDNS (tel que DDNS-Go, Cloudflare DDNS ou le DNS de votre fournisseur cloud) pour associer automatiquement l'IPv6 dynamique de votre hôte à un sous-domaine (par ex. `jeik.yourdomain.com`) ;
3. **Accès direct ultra-rapide** : accédez directement depuis votre téléphone ou votre ordinateur portable distant via `http://jeik.yourdomain.com:13457/?token=your-secret-token` (ou `http://[your-ipv6-address]:13457/?token=...`) sans surcharge de VPN tiers, protégé par votre jeton secret.