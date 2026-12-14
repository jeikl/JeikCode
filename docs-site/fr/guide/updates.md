# Mises à jour et désinstallation

L'application Desktop, un navigateur ouvert depuis une autre machine et une CLI headless prennent tous en charge les mises à jour multi-versions et les retours arrière. Windows, macOS et Linux utilisent les mêmes commandes. Les invites suivent la langue d'interface de JeikCode (chinois simplifié, anglais et vietnamien).

## Desktop et WebUI

Ouvrez le panneau de mise à jour en haut à droite, choisissez **Stable** ou **Preview**, lisez les notes de version et installez. L'application Desktop propose également deux modes de mise à jour :

- **Mise à jour à chaud rapide du cœur** : remplace uniquement le service principal et l'interface utilisateur ;
- **Mise à jour Desktop complète** : télécharge et installe le paquet Desktop complet, mettant à jour l'enveloppe ainsi que le cœur.

Une fois la mise à jour terminée, la page se recharge. Un téléphone, un autre ordinateur ou tout autre navigateur connecté au même service se met à jour et revient en arrière de la même manière.

### Source de téléchargement, persistance du miroir et arrêt

- **Choix de la source et test de latence** : basculez entre **Global** et **Chine continentale** directement dans la fenêtre de mise à jour pour tester les miroirs intégrés (`https://v4.gh-proxy.org` préféré, `https://gh-proxy.org`, `https://v6.gh-proxy.org`, `https://g.blfrp.cn`) ou ajouter un miroir personnalisé.
- **Métadonnées vs téléchargements** : la vérification des versions et les notes de version continuent d'utiliser `https://jeikcode.top/api/releases`, tandis que les manifestes et installateurs passent en priorité par le miroir sélectionné avec repli automatique sur GitHub.
- **Arrêter la mise à jour** : si un téléchargement reste bloqué à 0 % ou ralentit, cliquez sur **Arrêter la mise à jour** pour interrompre immédiatement le transfert, nettoyer les fichiers temporaires incomplets et réactiver la sélection de source.
- **Persistance automatique à l'installation** : une installation via `-Mirror`, `--mirror` ou `JEIKCODE_MIRROR` enregistre automatiquement `update_region`, `update_mirror` et `update_custom_mirrors` en tête de `~/.jeikcode/config.toml`, partagés entre WebUI, Desktop, TUI (`/update`) et CLI (`up`, `down`, `update`).

## Ligne de commande

Exécutez ces commandes sur un serveur headless. Aucune fenêtre Desktop n'est requise. Ajoutez `-y` pour appliquer les modifications de configuration sans invite interactive.

### Lister les versions publiées

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` et `list main` affichent les versions stables. `list beta` affiche les versions préliminaires. La ligne la plus récente est marquée `latest`. La version en cours d'exécution est marquée `current`.

### Passer à une version plus récente

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update` et `upgrade` désignent la même commande. Sans canal, elle installe la dernière version stable. `up main` installe la dernière version stable ; suivie d'une version, elle installe cette version stable précise. `up beta` installe la dernière préversion ; suivie d'une version, elle installe cette préversion précise. `--main` et `--beta` fonctionnent aussi après `upgrade`.

Si la cible n'est pas plus récente que la version en cours d'exécution, la commande vous invite à utiliser `down`.

### Installer une version spécifique ou antérieure

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` et `downgrade` désignent la même commande. Le canal et la version sont tous deux obligatoires.

### Revenir au binaire précédent sur disque

```bash
jeikcode rollback
```

Cette commande échange le programme en cours d'exécution avec la sauvegarde précédente conservée sur le disque, sans retélécharger. `jeikcode up rollback` effectue la même opération.

## Désinstallation

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` vous guide pas à pas et demande s'il faut conserver la configuration utilisateur. Le programme et son entrée dans le PATH sont toujours supprimés.
- `jeikcode uninstall simple` supprime uniquement le programme et son entrée dans le PATH, tout en conservant la configuration utilisateur. Il ne pose aucune question, ce qui permet aux scripts et aux agents de l'exécuter.
- `jeikcode uninstall all` supprime le programme, son entrée dans le PATH et toute la configuration utilisateur. Il ne pose aucune question, ce qui permet aux scripts et aux agents de l'exécuter.

La configuration utilisateur réside dans `.jeikcode` sous le répertoire personnel (`~/.jeikcode` sous Unix). Lorsque `JEIKCODE_HOME` est défini, ce répertoire est utilisé à la place. `simple` et `all` arrêtent les autres processus JeikCode en cours d'exécution avant de supprimer le programme.