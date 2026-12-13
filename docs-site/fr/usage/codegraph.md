# CodeExplore

CodeExplore est une innovation majeure qui distingue JeikCode des assistants de codage IA classiques. JeikCode intègre un moteur de graphe de code pondéré, sensible aux modifications et à très faible empreinte, offrant une recherche sémantique native en langage naturel chinois et anglais.

Qu'il s'agisse de suivre des appels de fonctions et des définitions de types entre fichiers, ou d'explorer des besoins flous formulés en langage naturel mêlé à du vocabulaire métier, CodeExplore guide précisément l'Agent vers les emplacements d'implémentation exacts.

---

## Prise en charge des langages et écosystèmes

JeikCode prend nativement en charge l'analyse AST et l'extraction topologique pour les principaux langages de programmation :

| Langage / Framework | Analyseur | Fonctionnalités prises en charge |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | Structs, enums, impls de traits, contextes d'expansion de macros, hiérarchie de modules |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | Classes, fonctions, fonctions fléchées, interfaces, exports et imports JSX/TSX |
| **Python** | Tree-Sitter Python | Classes, fonctions, décorateurs, modules, références dynamiques |
| **Go** | Tree-Sitter Go | Structs, interfaces, fonctions, méthodes de paquets, récepteurs |
| **Java** | Tree-Sitter Java | Classes, méthodes, annotations, chaînes d'héritage, impls d'interfaces |
| **C / C++** | Tree-Sitter C/CPP | Prototypes de fonctions, références d'en-têtes, classes, espaces de noms |
| **C#** | Tree-Sitter C# | Classes, espaces de noms, propriétés, méthodes async, filtrage par motif |
| **Vue** | Tree-Sitter Vue | API de composition `<script setup>`, liaisons de template, dépendances de composants |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | Structures POO, fonctions, réseaux d'héritage de classes |

---

## Guide de construction et de configuration de l'index

### 1. Indexation automatique et surveillance des modifications en temps réel
Dans des conditions normales au sein d'un espace de travail de projet, **l'indexation manuelle n'est pas nécessaire**. L'Agent initialise automatiquement l'index à la demande ; au fil du développement quotidien, le moteur surveille les événements d'enregistrement de fichiers et applique des correctifs incrémentaux par fichier (mises à jour de 1 à 3 ms) sans nécessiter de reconstruction manuelle.

### 2. Bonnes pratiques multi-dépôts
Si JeikCode est lancé depuis un répertoire parent contenant plusieurs dépôts indépendants :
- **Il est fortement recommandé de lancer ou de construire l'index dans chaque répertoire de projet individuel** ;
- Cela évite les collisions de symboles inter-projets et le bruit d'indexation inutile ;
- *Exception* : les monorepos partageant une architecture full-stack unifiée (par ex. `web/` et `server/` dans le même dépôt).

### 3. Construction manuelle

Tapez `/init` directement dans le compositeur de la WebUI pour construire le graphe de code de l'espace de travail courant sans basculer vers un terminal.

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="Saisie de /init dans la WebUI pour construire le graphe de code"
  title="Construire depuis la WebUI"
  description="Choisissez /init dans le compositeur pour générer le graphe de code du projet courant."
/>

Vous pouvez également exécuter la commande CLI depuis la racine du projet :

```bash
# Construction initiale ou incrémentale de l'index
jeikcode init

# Forcer une réanalyse et reconstruction complète (efface le cache précédent)
jeikcode init --force
```

### 4. Intégration avec l'outil `code_explore`
Pendant l'exécution des tâches, le modèle interroge le graphe de code à l'aide de l'outil intégré `code_explore` :

```text
User: "Explain how user login JWT authentication and middleware interceptors work."
↓
Agent invokes: code_explore(path="src", query="user login JWT auth middleware")
↓
Code Graph:
1. Expands query via thesaurus to TokenValidator, verify_token, AuthMiddleware
2. Resolves call topology and extracts context code chunks
3. Aggregates upstream interceptor pipelines and downstream route handlers
↓
Agent returns exact execution timeline and file line references
```

Vous pouvez poser des questions métier ou architecturales de haut niveau sans connaître à l'avance les noms exacts des fichiers ou les signatures de symboles.

---

## Système d'exclusion du graphe de code : .gitignore et .codegraphignore

Pour garantir que l'index du graphe de code conserve un rapport signal/bruit maximal et des temps de recherche inférieurs à la milliseconde, le moteur d'indexation s'appuie sur des mécanismes stricts d'exclusion et de filtrage, prenant en charge **l'alignement automatique sur `.gitignore`**, **le découplage personnalisé indépendant** et **des valeurs par défaut codées en dur**.

### 1. Liaison par défaut à `.gitignore`
Dans les dépôts Git standard, l'explorateur du graphe de code (propulsé par un pipeline `git ls-files` à haut débit) **respecte strictement par défaut les règles `.gitignore` du dépôt**. Les dépendances externes (`node_modules/`, `target/`), les artefacts de compilation, les caches temporaires et les fichiers de configuration locaux sont automatiquement ignorés et ne polluent jamais le graphe.

### 2. Découplage avancé : `.codegraphignore` dédié
Dans les bases de code d'entreprise et les flux d'équipe, les développeurs rencontrent fréquemment des cas où **certains fichiers doivent être validés et suivis dans Git, mais ne doivent jamais être analysés ni indexés par le graphe de code** :
- Jeux de données de test massifs (JSON simulés, fixtures de base de données, scripts SQL d'amorçage en masse) ;
- Dépendances vendored dans l'arborescence et bundles UMD minifiés (par ex. bibliothèques UI intégrées) ;
- Stubs de protocoles générés automatiquement (sorties Protobuf, mappings d'entités ORM volumineux) ;
- Ressources binaires statiques embarquées ou fichiers de gabarits.

Les ajouter à `.gitignore` empêcherait Git de suivre du code nécessaire. **JeikCode découple proprement l'indexation du graphe de code des règles d'exclusion Git via `.codegraphignore`** :
- **Mécanisme central** : **Tout fichier ou motif déclaré dans `.codegraphignore` est ignoré par l'indexeur du graphe de code, même s'il est activement suivi et validé dans Git !**
- **Standards de syntaxe** : entièrement compatible avec la syntaxe standard Glob et GitIgnore (prend en charge les jokers `*`, les ancres de répertoire `/` et les motifs de négation `!`).

#### Emplacements de configuration
Vous pouvez placer `.codegraphignore` à l'un des emplacements suivants (avec cascade automatique du projet local vers la portée globale) :
1. **Racine de l'espace de travail (recommandé)** : `<workspace>/.codegraphignore` (s'applique au projet courant)
2. **Dossier caché du projet** : `<workspace>/.jeikcode/.codegraphignore`
3. **Configuration utilisateur globale** : `~/.jeikcode/.codegraphignore` (s'applique globalement à tous les projets locaux)

#### Modèle d'exemple
Créez ou éditez `.codegraphignore` et indiquez les motifs à exclure de l'analyse du graphe de code :

```sh
# ==============================================================================
# .codegraphignore — Règles d'exclusion du graphe de code et de l'index des symboles
# ==============================================================================
# Que les fichiers soient suivis dans Git ou non, les entrées correspondantes sont exclues de CodeGraph.

# 1. Ressources générées et minifiées
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. Dépendances frontend et caches de build
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Environnements virtuels Python et bytecode
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Artefacts de build Java / JVM
.gradle/
*.class
*.jar
*.war

# 5. Cibles de build Rust
target/
*.rlib

# 6. Binaires natifs C / C++ et vidages de symboles
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. Sorties C# / .NET (répertoires de config MSBuild uniquement ; un répertoire nommé bin peut contenir des sources)
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Dépendances Go / PHP dans l'arborescence
vendor/

# 9. IDE et métadonnées OS
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **Rechargement à chaud** : les modifications apportées à `.codegraphignore` prennent effet immédiatement lors de la prochaine reconstruction de l'index (ou dès qu'un enregistrement de fichier déclenche la surveillance incrémentale, ou via `jeikcode init --force`).

### 3. Garde-fous intégrés codés en dur
Même dans les projets dépourvus de `.gitignore` ou `.codegraphignore`, le moteur JeikCode applique des filtres défensifs intégrés :
- **Liste d'exclusion de répertoires (`SKIP_DIR_NAMES`)** : élague automatiquement `node_modules`, `target`, `obj`, `dist`, `build`, `.venv`, `vendor`, `coverage` et autres dossiers de build ou de dépendances. Un répertoire nommé `bin` est conservé (les `src/bin` Rust, `bin/` Ruby et npm contiennent des sources) ; `bin/Debug` et `bin/Release` restent élagués ;
- **Détection de fichiers générés (`is_generated_source`)** : ignore `*.designer.cs`, `*.g.cs`, `*.AssemblyAttributes.cs`, `*.min.js`, `*.bundle.js`, `*.map` et les fichiers générés ou minifiés similaires. Les `Properties/AssemblyInfo.cs` écrits à la main restent dans l'index ;
- **Intercepteur de bundles web minifiés (`is_minified_web_bundle`)** : détecte les fichiers JS/CSS denses (> 32 Ko avec < 4 sauts de ligne dans les 4 premiers Ko) afin d'éviter l'explosion de l'AST Tree-Sitter ;
- **Limites de taille par fichier (`max_index_file_bytes`)** : plafond de 256 Ko pour les scripts/styles web et de 768 Ko pour le code source général.