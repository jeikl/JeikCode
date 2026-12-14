# Démarrage automatique et accès à distance

JeikCode peut fonctionner comme un service d'arrière-plan permanent sur une machine physique, un serveur cloud, un NAS ou un routeur. Vous pouvez le gérer depuis l'application Desktop ou le panneau d'accès à distance de la WebUI.

## Démarrage automatique Desktop

Ouvrez **Paramètres système** dans l'application Desktop et activez **Lancer à la connexion**. Windows démarre JeikCode silencieusement dans la zone de notification après l'ouverture de session ; macOS utilise un Launch Agent `launchd`.

## Service d'arrière-plan CLI

Lorsque vous démarrez le serveur depuis un terminal interactif, JeikCode vous demande s'il faut enregistrer un service natif :

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# Équivalent :
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# Lister les services d'arrière-plan JeikCode installés
jeikcode server list

# Arrêter et supprimer un service
jeikcode server uninstall <SERVICE_ID>
```

Après confirmation, JeikCode configure automatiquement le service de la plateforme :

- **Linux** : une unité `systemd` ;
- **OpenWrt / iStoreOS** : un service `procd` ;
- **macOS** : un Agent `launchd` au niveau utilisateur ;
- **Windows** : une tâche d'ouverture de session qui démarre JeikCode silencieusement.

Les environnements non interactifs ignorent l'assistant de configuration et laissent le serveur au premier plan.

## Accès à distance WebUI

L'application Desktop et la WebUI incluent toutes deux un panneau **Accès à distance** dans lequel vous pouvez configurer :

- L'adresse d'écoute : `127.0.0.1` ou `0.0.0.0` ;
- Le port, par défaut `13457` ;
- Le jeton d'accès ;
- HTTP ou HTTPS ;
- Le mode de certificat HTTPS : auto-signé LAN, domaine ACME ou PEM personnalisé.

Une fois l'accès à distance activé, le panneau affiche les URL LAN ou publiques copiables. L'écoute hors boucle locale exige un jeton par défaut ; l'accès sans jeton n'est autorisé que lorsque vous désactivez explicitement l'authentification.