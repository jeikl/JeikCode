## Version majeure : JeikCode v7.8.0-beta.0

Cette préversion majeure offre **une réactivité accrue et une empreinte matérielle réduite** tout en transformant **le moteur de stockage, la consommation mémoire, l’écosystème de fournisseurs, la fiabilité et la sécurité**, avec des gains clés **partagés sur Windows, macOS et Linux**.

### 1. Allègement mémoire spectaculaire : service principal à 20,8 Mo

![Capture réelle de la consommation mémoire de JeikCode v7.8.0-beta.0](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-8-0-beta-0-memory.png)

| État | Valeur mesurée / typique |
| :--- | :--- |
| Démarrage à froid du service principal (`jeikcode.exe`) | **`20,8 Mo`** |
| Démarrage à froid de l’enveloppe bureau (`jeikcode-desktop.exe`) | **`24,9 Mo`** |
| Veille inactive en arrière-plan | **env. `16–50 Mo`** |
| Conversation active | **env. `170 Mo`** |

- **Gains multiplateformes** : interrogation à la demande du catalogue `models.dev` via SQLite, aplatissement du graphe de code et symboles compacts, mise en veille et éviction progressives des caches inactifs, caches de pages SQLite allégés, IndexedDB fragmenté et coloration syntaxique différée pour une bien meilleure compatibilité sur les machines disposant de peu de RAM.
- **Réglages dédiés par OS** : toutes les plateformes utilisent par défaut l’allocateur natif `System` du système (Windows bascule sur `HeapAlloc` pour éliminer la rétention de segments tout en conservant `JEIKCODE_ALLOCATOR=mimalloc` en option) ; macOS et Linux activent automatiquement `mmap` pour SQLite à partir de 1,5 Gio de RAM disponible.

### 2. Refonte du stockage : SQLite partitionné et migration 12 fois plus rapide

- Migration des sessions JSON dispersées vers une **architecture SQLite partitionnée** (`1 | 4 | 8` partitions choisies selon la mémoire, jusqu’à `16` via `JEIKCODE_SQLITE_SHARDS`), complétée par un pool média dédupliqué global et `telemetry.db` unifié.
- Conservation et indexation complètes des événements de compaction, nouvelle tentative, erreur, avertissement, troncature, limitation et expiration ainsi que des sorties d’outils, avec sauvegarde `.tar.zst` et restauration sans perte en un clic.
- La migration parallèle par lots ramène 1 092 sessions (2,28 Go) d’environ **13 minutes à ~1 minute**, avec fenêtre instantanée, analyse en arrière-plan, barre de progression fluide et avertissement de fermeture (la réduction dans la zone de notification laisse la migration se terminer en toute sécurité).

### 3. Nouvelle configuration des modèles : 337 fournisseurs intégrés

- Interface entièrement repensée autour du modèle découplé Provider / Protocol / Account / Endpoint : configuration en un clic, menus déroulants avec recherche, réutilisation et clonage d’identifiants, indicateurs multimodaux, tri intelligent et affichage `None` lorsque le raisonnement est désactivé.

### 4. Fiabilité de pré-compaction et sécurité renforcée

- Les résumés de compaction utilisent désormais `ToolChoice::Auto` avec repli automatique vers une transcription texte brute sans outil en cas d’erreur 400 déterministe ou d’appels répétés, complétés par un contrôle de budget, une nouvelle tentative HTTP 413 et une compaction dégradée lors du changement de modèle.
- L’accès distant ajoute des règles CIDR, le TTL des jetons, la rotation atomique et le redémarrage conscient de l’activité ; l’enveloppe bureau est exemptée de sa propre expiration TTL et se verrouille automatiquement en cas de modification externe du jeton.

### 5. Flux, outils et finition de l’interface

- Résolution de `#137` grâce au contrat unifié `(message_id, part_id, part_rev)` corrigeant la perte de caractères/ponctuations/retours à la ligne répétés et les anomalies de rendu du canevas liées au backend.
- Amélioration de `code_explore`, `edit`, de la stabilité PTY, des règles de cohérence de `System Rules.md` et des API compatibles ; l’infobulle de la zone de notification est simplifiée en `JeikCode`.

Passez sur le canal **Bêta** dans Paramètres → Mise à jour logicielle pour tester `v7.8.0-beta.0`. Veuillez éviter de quitter de force pendant la migration d’un ancien historique (vous pouvez réduire dans la zone de notification). Merci pour votre soutien !
