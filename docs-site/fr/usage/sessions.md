# Raccourcis et sessions

JeikCode associe un stockage de sessions durable, un retour arrière par points de contrôle et des raccourcis terminal afin que les tâches de longue durée survivent aux redémarrages et aux mauvais tours.

---

## Raccourcis du terminal

| Raccourci | Description |
| :--- | :--- |
| <kbd>Enter</kbd> | Envoyer le prompt courant |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> ou <kbd>Alt</kbd> + <kbd>Enter</kbd> | Insérer un saut de ligne |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Interrompre le streaming ou annuler l'outil en cours d'exécution |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Quitter la session lorsque le champ de saisie est vide |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Effacer l'écran tout en conservant la conversation |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Parcourir l'historique des prompts |
| <kbd>Tab</kbd> | Compléter automatiquement les commandes slash et les chemins de fichiers |

---

## Cycle de vie et gestion des sessions

### 1. Commandes de session

- **`/sessions`** (alias `/resume`, `/continue`) : ouvrir le sélecteur interactif de sessions et basculer vers n'importe quelle session enregistrée, incluant ses messages, son répertoire de travail et son modèle ;
- **`/new`** : démarrer une conversation vierge dans le répertoire courant ;
- **`/rename <name>`** : renommer la session courante dans le sélecteur et la barre latérale de la WebUI ;
- **`/cd <path>`** : changer de répertoire de travail et y démarrer une nouvelle session.

### 2. Sauvegarde et reprise automatiques

Chaque tour, appel d'outil et décision est persisté localement. Après un plantage, une sortie accidentelle ou un redémarrage, exécutez `jeikcode` dans le même répertoire (ou utilisez `/sessions`) et reprenez depuis le dernier état validé.

---

## Protection du cache KV (Sacred Floor)

Pour maximiser la mise en cache des prompts côté fournisseur :

- le préfixe de conversation est en ajout seul et stable au niveau des octets ;
- les faits d'environnement et les instructions de projet (comme `AGENTS.md`) sont consolidés une seule fois au démarrage de la session ;
- les entrées mémoire écrites via `/remember` et `memory.md` sont protégées par `sacred_floor`, de sorte que la compaction du contexte ne les évince jamais.

---

## Annulation, retour arrière et points de contrôle

### 1. `/undo` limité à la conversation

`/undo` (ou `/undo N`) fait reculer la mémoire de conversation d'un ou de N tours et restaure le prompt de ce tour dans le champ de saisie. **Il ne modifie jamais les fichiers sur le disque** — utilisez `/rewind` lorsque le code doit aussi reculer.

### 2. Sélecteur `/rewind` du terminal

`/rewind` (ou double-<kbd>Esc</kbd> lorsque la saisie est inactive) ouvre le sélecteur de points de contrôle :

- parcourir les instantanés enregistrés par tour ;
- **la restauration de la conversation est disponible dès aujourd'hui** ;
- la restauration du code apparaît comme indisponible avec une raison explicite — le stockage fantôme par session ne dispose pas encore de ramasse-miettes ni de quota borné, l'activer pourrait donc saturer le disque. Le retour arrière de conversation n'est pas affecté.

### 3. Retour arrière visuel dans la WebUI

Chaque carte de tour assistant dans la WebUI dispose d'une action de retour arrière. Elle tronque la conversation et l'état de la branche jusqu'à ce point afin que vous puissiez réviser le prompt et continuer. La restauration du code suit le même verrouillage que le sélecteur du terminal (actuellement indisponible).