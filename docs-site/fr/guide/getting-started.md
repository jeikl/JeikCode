# Démarrage rapide

Ce tutoriel vous accompagne de zéro dans la prise en main du flux de travail principal de JeikCode.

---

## 1. Installer JeikCode

Avant de commencer, veuillez consulter le [Guide d'installation](/fr/guide/installation) pour installer JeikCode.

---

## 2. Quatre façons de lancer JeikCode

JeikCode prend en charge quatre modes de lancement adaptés à vos préférences de développement et à votre environnement réseau :

### Méthode 1 : Application Desktop (recommandée)

Si vous préférez une application graphique native, lancez JeikCode directement depuis votre bureau ou votre lanceur d'applications :

- **Interface prête à l'emploi** : démarre instantanément dans une fenêtre de bureau native, sans aucune commande manuelle ;
- **Écoute sur tout le réseau avec jeton automatique** : le serveur d'arrière-plan Desktop écoute sur `0.0.0.0` par défaut et génère un jeton d'accès aléatoire cryptographiquement sûr ;
- **Collaboration fluide entre appareils** : en plus d'un usage local instantané, ouvrez l'URL affichée avec le jeton sur votre téléphone, tablette ou un autre ordinateur portable du même réseau pour collaborer sans couture.

---

### Méthode 2 : CLI interactive dans le terminal (TUI)

Si vous préférez la ligne de commande, ouvrez un terminal dans le répertoire de votre projet, tapez `jeikcode` et appuyez sur Entrée :

```bash
jeikcode
```

Au premier lancement, JeikCode vous guide à travers la configuration de base du modèle. Vous pouvez également passer directement un chemin de projet ou une tâche ponctuelle :

```bash
# Lancer la TUI interactive dans un répertoire précis
jeikcode /path/to/my-project

# Exécution headless non interactive d'une tâche unique
jeikcode run "Analyze dependencies in this project and generate a security report"
```

---

### Méthode 3 : Lancer la WebUI depuis le terminal

Une fois dans le terminal interactif, si vous souhaitez passer à la vue Web dans le navigateur, tapez simplement la commande slash dans le champ de saisie :

```text
/webui
```

JeikCode démarre un service HTTP local et ouvre automatiquement votre navigateur. L'interface navigateur et le terminal restent en **synchronisation bidirectionnelle en temps réel (Live Sync)**. Pour arrêter le service, tapez `/webui stop`.

---

### Méthode 4 : Démon persistant en arrière-plan et gestion à distance

Si vous souhaitez exécuter JeikCode comme service démon permanent en arrière-plan ou le déployer sur un serveur ou une passerelle distante, exécutez une seule commande dans votre terminal :

```bash
# Démarrer le service en arrière-plan et suivre l'assistant pour activer le démarrage automatique
jeikcode --host 0.0.0.0 --port 13457 --token sk-your-secret-token
```

La CLI détecte automatiquement votre système d'exploitation (Linux, macOS, Windows, OpenWrt) afin de configurer le démon de démarrage automatique adapté, puis affiche l'URL de gestion à distance de la WebUI.

> 💡 **Détails sur le démarrage automatique et la synchronisation multi-appareils** : pour approfondir les mécanismes de démarrage automatique de la CLI et les écouteurs intégrés de Desktop, consultez le guide dédié [Démarrage automatique et accès à distance](/fr/guide/autostart-and-remote).

---

## 3. CodeExplore et recherche sémantique

> 💡 **Chapitre dédié** : pour plus de détails sur les thésaurus bilingues, les topologies AST et la prise en charge des langages, consultez la page dédiée [CodeExplore](/fr/usage/codegraph).

CodeExplore fournit une compréhension approfondie de l'architecture et des flux du code, offrant à l'Agent une vue structurelle de l'ensemble du dépôt.

Dans des conditions normales, si vous développez dans un dépôt de projet standard, vous n'avez généralement pas besoin de construire les index de code manuellement. L'Agent est automatiquement guidé pour construire les index au bon moment et les maintenir à jour en temps réel. **Toutefois, si vous travaillez dans un dossier racine multi-dépôts et que ces dépôts n'appartiennent pas au même projet, il est fortement recommandé de créer les index manuellement (entrez de préférence dans chaque sous-dépôt spécifique pour construire des index séparés, afin d'éviter un bruit inter-projets excessif et la confusion des symboles ; sauf si votre configuration multi-dépôts associe étroitement un frontend et un backend du même projet, auquel cas une indexation conjointe est pertinente)**.

Les commandes de création manuelle d'index sont les suivantes :

### Construction manuelle de l'index

Exécutez la commande init à la racine de votre dépôt cible pour analyser la base de code et construire le cache en quelques secondes :

```bash
# Première construction de l'index ou mise à jour incrémentale
jeikcode init

# Forcer une réindexation complète et propre du dépôt
jeikcode init --force
```

---

### Capacités clés

1. **Large prise en charge multi-langages** :
   - Propulsé par les moteurs syntaxiques Tree-Sitter, prenant en charge **Rust, TypeScript, JavaScript, Python, Go, Java, C, C++, C#, Vue, PHP, Ruby**, et plus encore ;
2. **Empreinte ultra-faible et mise à jour incrémentale transparente** :
   - Empreinte mémoire extrêmement faible sans consommation CPU à vide ;
   - Surveillance des modifications de fichiers en temps réel avec des mises à jour incrémentales par fichier en 1 à 3 ms — **entièrement automatique par la suite, sans aucune maintenance** ;
3. **Au-delà des outils traditionnels : recherche en langage naturel et métier** :
   - Les outils traditionnels de recherche de code reposent strictement sur la correspondance exacte de symboles et de noms AST ;
   - CodeExplore de JeikCode combine des thésaurus de domaine bilingues (`thesaurus`) et la topologie d'appels. **Surtout, il permet de poser des questions en pur langage naturel ou en terminologie métier** (par ex. « comment fonctionne l'annulation de commande après expiration du délai ? », « où l'intercepteur d'authentification prend-il effet ? »), et l'Agent localise précisément les implémentations pertinentes ainsi que les chaînes d'appels en amont et en aval.

---

## 4. Terminal interactif (TUI)

En entrant dans l'environnement terminal, vous verrez le terminal texte enrichi de JeikCode :

```text
┌────────────────────────────────────────────────────────┐
│ JeikCode v7.1.x                [Model: claude-3-7-sonnet]│
├────────────────────────────────────────────────────────┤
│ > Hello! I'm JeikCode. Ready to help with your code.   │
│                                                        │
├────────────────────────────────────────────────────────┤
│ Type your prompt and press Enter. Type / for commands. │
└────────────────────────────────────────────────────────┘
```

- **Champ de saisie inférieur** : saisissez des tâches en langage naturel (par ex. « Refactor authentication from JWT to Session cookies »).
- **Commandes slash** : tapez `/` pour ouvrir le menu rapide des commandes (`/help`, `/webui`, `/model`, `/clear`, etc.).
- **Cartes d'outils en direct** : les exécutions d'outils (lecture/écriture de fichiers, commandes shell, recherches) affichent des cartes dépliables en temps réel avec leur état d'exécution.

---

## 5. Étapes suivantes

- Mettre à jour, revenir en arrière ou désinstaller : [Mises à jour et désinstallation](/fr/guide/updates)
- Découvrir CodeGraph et la recherche sémantique : [CodeExplore](/fr/usage/codegraph)
- Découvrir la configuration principale et l'auto-configuration : [Configuration rapide par l'IA](/fr/guide/configuration)
- Apprendre à configurer les modèles et comptes fournisseurs : [Configuration des modèles](/fr/guide/login)
- Découvrir les commandes et raccourcis clavier : [Commandes slash et raccourcis](/fr/usage/slash-commands)
- Découvrir la WebUI et la collaboration à distance : [WebUI et accès à distance](/fr/usage/webui)