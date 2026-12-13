# Raccourcis et commandes courants

Dans le terminal interactif (TUI), vous pouvez naviguer et éditer efficacement grâce aux raccourcis clavier. Tapez `/` pour ouvrir le menu des commandes slash avec autocomplétion floue en temps réel. La plupart des commandes d'inspection en lecture seule (telles que `/diff`, `/cost`, `/context` et `/status`) peuvent être exécutées en parallèle pendant le streaming des jetons, sans interrompre la génération en cours.

---

## 1. Référence des raccourcis du terminal

| Raccourci | Description |
| :--- | :--- |
| <kbd>Enter</kbd> | Envoyer le prompt courant dans le champ de saisie |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | **Insérer un saut de ligne** (combinaison standard ASCII LF, universelle sur tous les terminaux, contourne l'interception du terminal) |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> / <kbd>Alt</kbd> + <kbd>Enter</kbd> | Insérer un saut de ligne (prend aussi en charge `\` en fin de ligne suivi d'Entrée) |
| <kbd>Alt</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | **Coller une pièce jointe image** (coller une capture d'écran depuis le presse-papiers, combinaison alternative pour Windows Terminal) |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>C</kbd> | Copier le texte sélectionné à la souris dans le terminal vers le presse-papiers système |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Interrompre la génération en streaming active ou annuler la commande d'outil en cours |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Quitter la session lorsque le champ de saisie est vide |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Effacer l'écran du terminal (conserve le contexte de conversation) |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Parcourir l'historique des prompts |
| <kbd>Ctrl</kbd> + <kbd>R</kbd> | Recherche floue inversée dans l'historique des prompts avec remplissage dans le champ de saisie |
| <kbd>Tab</kbd> | Compléter automatiquement les commandes slash et les chemins de fichiers |
| <kbd>Esc</kbd> | Vider le prompt saisi ou fermer la carte de superposition d'état du streaming |

---

## 2. Référence des commandes slash principales

### 1. Sessions et retours arrière

| Commande | Arguments / Alias | Description |
| :--- | :--- | :--- |
| `/sessions` | - | Lister toutes les sessions historiques et basculer de manière interactive |
| `/new` | - | Démarrer une nouvelle session vierge (efface la mémoire de conversation active) |
| `/rename` | `<new-name>` | Renommer la session active (met à jour le titre dans `/sessions` et la barre latérale de la WebUI) |
| `/undo` | `[N]` | Annuler la mémoire du dernier tour (ou des N derniers tours) et restaurer le prompt dans le champ de saisie (laisse les fichiers sur disque intacts) |
| `/rewind` | - | Ouvrir le sélecteur de points de contrôle temporels : revenir sur la mémoire de conversation, les modifications de fichiers de code ou les deux |
| `/clear` | `/cls` | Effacer l'affichage du terminal sans démarrer une nouvelle session (conserve le contexte) |
| `/cd` | `<path>` | Changer de répertoire de travail et démarrer une nouvelle session (ou taper directement `cd /path`) |

### 2. Revue de code et utilitaires Git

| Commande | Arguments / Alias | Description |
| :--- | :--- | :--- |
| `/diff` | - | Afficher les modifications `git diff` non validées avec coloration syntaxique et pagination directement dans le terminal |
| `/review` | `staged`, `<base>` | Lancer des revues automatisées d'architecture et de qualité de code sur les modifications de travail, les diffs indexés ou une branche cible |
| `/commit` | - | Analyser automatiquement les fichiers modifiés, rédiger un message Conventional Commit et valider en toute sécurité |
| `/worktree` | `create`, `list`, `done` | Gérer des Git Worktrees isolés pour de grandes refactorisations parallèles, avec écrasement en un clic vers la branche principale |

### 3. Extraction de contenu et utilitaires

| Commande | Arguments / Alias | Description |
| :--- | :--- | :--- |
| `/view` | `[path]` | Visionneuse de fichiers intégrée en lecture seule. Ouvre un sélecteur flou de fichiers sur tout le projet lorsqu'elle est lancée sans argument |
| `/copy` | `[N]`, `all`, `msg` | Copier des blocs de code ou le texte complet d'une réponse Markdown dans le presse-papiers système |
| `/save` | `[filename]` | Exporter la transcription complète de la conversation et les modifications de code dans un document Markdown autonome |
| `/todo` | `add <task>`, `clear` | Inspecter et gérer la liste de tâches structurée issue de la session active |
| `/paste` | - | Coller des pièces jointes image depuis le presse-papiers (solution de repli lorsque les raccourcis du terminal sont interceptés par le système) |

### 4. Contexte, coût et configuration système

| Commande | Arguments / Alias | Description |
| :--- | :--- | :--- |
| `/compact` | `[focus]` | Déclencher manuellement un résumé intelligent du contexte afin de réduire l'usage des jetons tout en conservant les décisions de code clés |
| `/context` | - | Inspecter la répartition du budget de la fenêtre de contexte (prompt système, définitions d'outils, état de compaction, occupation de la fenêtre) |
| `/cost` | - | Consommation locale de jetons en temps réel et estimation des coûts (calculée avec précision même pour les modèles auto-hébergés) |
| `/model` | `/m` | Inspecter le modèle actif ou changer interactivement de modèle par défaut et de fournisseur |
| `/provider`| `/p` | Gérer les comptes fournisseurs, les URL de base, les clés API et les paramètres de fenêtre de contexte |
| `/reload` | - | Rechargement à chaud instantané de `config.toml`, `mcp.json` et des Skills depuis le disque sans redémarrer le processus |
| `/webui` | `stop` | Lancer le client navigateur WebUI local avec synchronisation en direct (ou arrêter le démon d'arrière-plan) |
| `/upgrade`| - | Rechercher les mises à jour et mettre à niveau JeikCode vers la dernière version stable |
| `/exit` | `/quit`, `/q` | Quitter la session de terminal interactive |