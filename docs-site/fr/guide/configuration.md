# Configuration rapide par l'IA

JeikCode propose un ensemble complet de paramètres personnalisables, incluant les points de terminaison de modèles, les services MCP, les bibliothèques Agent Skills, les délais d'expiration des outils et les politiques de sécurité. Le système offre deux méthodes de configuration flexibles :

- **Méthode 1 : Auto-configuration par l'IA (fortement recommandée)** : après la configuration initiale, vous n'avez pas besoin de mémoriser une syntaxe TOML complexe. Demandez simplement à JeikCode en langage naturel ce que vous souhaitez configurer (par ex. « Configure ma clé API DeepSeek sur sk-xxx et définis-la comme modèle par défaut » ou « Monte le serveur MCP Chrome DevTools »). L'IA intégrée mettra automatiquement à jour les fichiers de configuration et déclenchera un rechargement à chaud instantané, appliquant les modifications sans redémarrage !
- **Méthode 2 : Configuration manuelle** : si vous préférez un contrôle manuel granulaire, les fichiers de configuration principaux et les données persistantes de JeikCode se trouvent par défaut dans `~/.jeikcode`.

---

## 1. Chemins principaux de configuration et de stockage (`~/.jeikcode`)

Les fichiers de configuration et les ressources persistantes de JeikCode résident dans votre répertoire personnel :
- **Linux / macOS** : `~/.jeikcode/config.toml` (ou `$JEIKCODE_HOME/config.toml`)
- **Windows** : `C:\Users\<username>\.jeikcode\config.toml`

Ressources principales dans `~/.jeikcode` :
- `config.toml` : fichier de configuration principal (identifiants de modèles, paramètres globaux, délais d'expiration)
- `mcp.json` : registre global des serveurs MCP (Model Context Protocol)
- `skills/` : répertoire du catalogue des Agent Skills personnalisés
- `teaches/` : base de connaissances système modulaire intégrée (pour référence de l'IA et auto-réparation)

---

## 2. Configurations globales par défaut

```toml
# =============================================================================
# Valeurs globales de premier niveau par défaut (doivent figurer tout en haut du fichier)
# =============================================================================
default_model = "deepseek/flash"                 # Modèle par défaut chargé au démarrage
language = "zh-CN"                             # Langue d'interface et d'interaction
auto_update = false                            # Mise à jour automatique (désactivée par défaut)
auto_commit = false                            # Valider automatiquement les modifications après chaque tour
keep_interrupted_context = true                # Conserver le contexte partiel du tour lors d'un Ctrl-C / interruption
```

---

## 3. Délais d'expiration et liste blanche de commandes longues (`[timeouts]`)

Pour éviter que des sous-shells bloqués ou des invites interactives involontaires ne figent les tours :

```toml
[timeouts]
# Temps d'inactivité maximal des commandes courtes avant invite ou passage en arrière-plan (secondes)
command_idle_secs = 30

# Liste blanche des commandes lentes de compilation/test pour éviter les expirations prématurées
long_running_keywords = ["cargo", "npm", "pnpm", "mvn", "gradle", "docker", "make"]
```

---

## 4. Politique de sécurité réseau (`[security.network]`)

Pour permettre aux utilisateurs et administrateurs de contrôler le SSRF sortant et l'accès intranet, configurez `[security.network]` dans `config.toml` ou via **Paramètres système** :

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (par défaut) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (par défaut, prend en charge Ollama/vLLM) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| Mode | Boucle locale | Privé (RFC1918 / ULA) | Lien local | CGNAT hors métadonnées | Métadonnées cloud |
| --- | --- | --- | --- | --- | --- |
| `strict` | Bloqué | Bloqué | Bloqué | Bloqué | Toujours bloqué |
| `local` | Autorisé | Autorisé | Bloqué | Autorisé | Toujours bloqué |
| `custom` | Par option | Par option | Par option | Par option | Toujours bloqué |

> Les points de terminaison de métadonnées cloud (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), l'isolation des identifiants, l'épinglage DNS et le contrôle des redirections restent appliqués quel que soit le mode.

---

## 5. Guides de configuration dédiés

JeikCode organise les capacités spécifiques en pages de documentation dédiées :

- **[Configuration des modèles](/fr/guide/login)** : configurez les comptes fournisseurs (`provider_accounts`), les profils de modèles (`models`), les budgets de raisonnement et les préprocesseurs de vision ;
- **[MCP (Model Context Protocol)](/fr/advanced/mcp)** : connectez des bases de données externes, l'automatisation de navigateur et des serveurs d'outils locaux ;
- **[Écosystème Skills](/fr/advanced/skills)** : créez et gérez des workflows métier personnalisés et des modèles de prompts.