# Model Context Protocol

JeikCode prend nativement en charge **Model Context Protocol (MCP)**, permettant de connecter à l'agent des bases de données externes, des API tierces, l'automatisation de navigateur, des systèmes de fichiers et d'autres outils.

## 1. Emplacements de configuration et portée

La configuration MCP comporte deux couches :

- **Global** : `$JEIKCODE_HOME/mcp.json`, par défaut `~/.jeikcode/mcp.json` ;
- **Espace de travail** : `<workspace>/.jeikcode/mcp.json` s'il est présent, sinon `<workspace>/.mcp.json`.

La configuration d'espace de travail convient au partage via Git ; la configuration globale est destinée aux outils et services personnels. Une définition d'espace de travail surcharge une définition globale de même nom, tandis que l'état désactivé est fusionné entre les deux couches.

Utilisez **Paramètres système → MCP & Skills** et basculez entre **Global / Workspace** pour gérer chaque couche. La vue globale ne mélange pas les surcharges d'espace de travail.

## 2. Gestion et statut dans la WebUI

**Paramètres système → MCP & Skills** fournit :

- Le basculement entre la portée Globale et Espace de travail ;
- L'édition par formulaire et en JSON ;
- Les contrôles d'activation, de désactivation, d'approbation de confiance et de reconnexion ;
- L'état de connexion et l'inspection du catalogue d'outils ;
- Le rechargement à chaud après enregistrement sans redémarrer JeikCode.

Le panneau **MCP** de la barre latérale est pratique pour vérifier rapidement les statuts Running / Failed / Blocked. Une configuration de projet issue d'un dépôt non approuvé est bloquée ; accordez-lui votre confiance dans les Paramètres ou exécutez `/mcp trust` dans le terminal.

## 3. Configuration rapide en CLI

```bash
# Ajouter à l'espace de travail courant : .jeikcode/mcp.json d'abord, sinon .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# Ajouter au fichier global ~/.jeikcode/mcp.json
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# Cibler un espace de travail spécifique
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# MCP distant officiel GitHub
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

Commandes courantes :

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. Modes de cycle de vie `scope`

`scope` contrôle la limite de connexion et de processus :

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (par défaut)** : les sessions de premier plan, les sessions d'arrière-plan et les terminaux d'un même espace de travail partagent les connexions via le pool du projet.
- **`session`** : chaque session dispose d'un transport et d'un processus indépendants, adaptés à l'état de connexion d'un navigateur, aux outils de conception et aux autres services avec état.
- **`global`** : déclaré dans la configuration globale et partagé entre les espaces de travail, adapté aux outils publics sans état.

## 5. Cycle de vie des processus et concurrence

Lorsqu'une session reste inactive au-delà de `[mcp.session] idle_ttl_secs` (600 secondes par défaut), JeikCode ferme les processus MCP de portée session et les redémarre à l'appel suivant. La suppression d'une session ou la fermeture de JeikCode nettoie tous les processus MCP.

Chaque serveur peut limiter les appels simultanés avec `maxConcurrentCalls`, qui vaut `8` par défaut et accepte `1–64`. Utilisez `1` pour les services avec état et conservez la valeur par défaut pour les requêtes sans état.