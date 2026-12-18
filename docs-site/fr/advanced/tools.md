# Catalogue des outils intégrés

JeikCode est doté d'une suite d'outils natifs de qualité industrielle couvrant la lecture/écriture de fichiers, l'édition chirurgicale du code, l'exécution shell, le parcours sémantique du graphe de code et l'introspection système.

---

## Référence des outils

| Outil | Rôle | Attributs clés et sécurité |
| :--- | :--- | :--- |
| `read` | Lire le contenu de fichiers, inspecter des images ou afficher des arborescences de répertoires | Canonique `read` (alias `read_file`) ; numéroté par ligne, prend en charge la pagination offset/limit et les ancres par mot-clé |
| `edit` | Remplacements chirurgicaux de chaînes exactes dans le code | Canonique `edit` (alias `edit_file`) ; la correspondance exacte de chaînes évite la dérive des réécritures complètes de fichiers |
| `write` | Création complète de fichier ou remplacement intégral | Canonique `write` (alias `write_file`) ; crée automatiquement et récursivement les répertoires parents |
| `glob` | Trouver des fichiers correspondant à des motifs génériques dans les dossiers | Correspondance rapide et multiplateforme de chemins de fichiers |
| `grep` | Recherche de contenu par expression régulière (ou littérale) dans les fichiers | Sensibilité à la casse intelligente, filtre glob, modes de sortie, pagination offset, exclusion des chemins sensibles ; utiliser `read` pour le contexte environnant |
| `run_command` | Exécuter des commandes shell dans le terminal natif | Canonique `run_command` (alias `bash`) ; garde-fous d'inactivité, les tâches résidentes en arrière-plan renvoient PID et port |
| `code_explore` | Exploration sémantique du graphe de code et des symboles | Correspondance par thésaurus bilingue pour les définitions de symboles en profondeur et la résolution du graphe d'appels |
| `todo_write` | Maintenir des listes de tâches structurées multi-étapes | Canonique `todo_write` (alias `todo`) ; planifie, suit et fusionne des lots d'actions |
| `request_user_input` | Clarification et questions interactives à l'utilisateur | Choix unique/multiple et saisie texte pour les décisions architecturales ou les jetons manquants |
| `jeikcode_config` | Gestion de la configuration globale et de l'espace de travail | Consulter les guides de modules (`guide`) ou recharger à chaud les configurations dans les sessions actives (`reload`) |
| `task` | Répartir des sous-agents parallèles | Sous-agents `explore` en lecture seule et `worker` limités à un chemin |

---

## Graphe de code sémantique et thésaurus bilingue (`code_explore`)

Dans les bases de code d'entreprise, les requêtes `grep` basiques produisent souvent énormément de bruit et de faux positifs. JeikCode intègre une intelligence de code sémantique pilotée par l'AST :

### 1. Alignement par thésaurus bilingue
JeikCode intègre un thésaurus de synonymes bilingue. Lors d'une requête formulée avec des concepts métier (par ex. « comment l'authentification est-elle validée ? »), le moteur croise les symboles de code en anglais (par ex. `AuthClaims`, `verify_token`) et cartographie précisément les hiérarchies d'appels.

### 2. Résolution précise des références et du graphe d'appels
En s'appuyant sur une analyse au niveau AST, `code_explore` isole :
- Les **définitions** de symboles ;
- Les **sites d'appel exacts en lecture et en écriture** ;
- Les **graphes d'appels complets en amont et en aval**.