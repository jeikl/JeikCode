# Instructions de projet et modèles de prompts

JeikCode gère les prompts système, les règles de projet, les préférences utilisateur et la mémoire persistante dans des couches distinctes. La configuration globale réside sous `~/.jeikcode/` ; la configuration du projet réside à la racine de l'espace de travail ou dans `.jeikcode/`. Les modifications sont rechargées à chaud automatiquement.

## 1. Blocs de prompts et portée

Les prompts système sont des modules Markdown purs chargés depuis deux portées :

- **Global** : `~/.jeikcode/prompts/*.md`
- **Espace de travail** : `<workspace>/.jeikcode/prompts/*.md`
- **Ordre et activation** : `order.json` dans chaque répertoire enregistre l'ordre des modules, leur état d'activation, leur rôle et leur comportement lors de la première requête utilisateur.

Les modules par défaut incluent `System Rules.md`, `Command Execution.md` et `Explore Strategy.md`, ainsi que la ressource intégrée de zone utilisateur `Toolcall Batch.md` injectée avant le premier véritable message utilisateur. `Environment` est une information d'exécution intégrée en lecture seule et n'a pas de fichier sur le disque.

Dans **Paramètres système → Prompts**, vous pouvez basculer entre Global et Espace de travail, éditer les modules, les réordonner par glisser-déposer, activer ou désactiver des blocs, et prévisualiser `user-wrap` ainsi que la première saisie utilisateur.

## 2. Instructions de projet et préférences globales

### Instructions de projet

JeikCode sélectionne le premier fichier non vide depuis la racine de l'espace de travail dans cet ordre, sans distinction de casse :

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

Les instructions de projet sont injectées sous forme de `<project_instructions>` et définissent le style de code, les règles de branche, les contraintes architecturales et les exigences de test. Les règles de projet prévalent sur les préférences personnelles globales et les règles système par défaut.

### Préférences personnelles globales

Les préférences personnelles inter-projets résident dans :

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

Les anciens fichiers situés à la racine migrent automatiquement vers `preferences/`. Les préférences globales sont injectées sous forme de `<user_preferences>` et ne s'appliquent que lorsqu'elles n'entrent pas en conflit avec les règles du projet.

### Stabilité du cache

Les instructions de projet, les préférences globales et les packs de connaissances restent stables tout au long d'une session. La compaction ne les supprime pas, ce qui préserve les préfixes de Prompt Caching.

## 3. Enrobage de prompt utilisateur (`user-wrap.md`)

`user-wrap.md` enrobe automatiquement chaque saisie utilisateur soumise. L'ordre de résolution est :

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

Le modèle doit inclure le marqueur <span v-pre><code>{{input}}</code></span> :

::: v-pre
```markdown
Propose an implementation for the following request:

{{input}}

Requirements:
1. Preserve backward compatibility;
2. Run relevant tests after changes;
3. Explain the result in English.
```
:::

Les modifications enregistrées s'appliquent dès la prochaine saisie utilisateur sans redémarrage.

## 4. Mémoire persistante (`memory.md`)

La mémoire stocke des faits techniques, des registres privés et des préférences personnelles d'une session à l'autre :

- **Global** : `~/.jeikcode/preferences/memory.md`
- **Projet** : `<workspace>/.jeikcode/preferences/memory.md`

Enregistrement rapide depuis le terminal :

```text
/remember All API responses in this service must wrap in ApiResponse<T>
/remember -g Use Conventional Commits for every commit
```

La mémoire est injectée en tant que message `synthetic User` sous la protection `sacred_floor` et reste disponible après plusieurs tours et `/compact`.

## 5. Gestion visuelle dans la WebUI

**Paramètres système → Prompts** fournit :

- Le basculement entre la portée Globale et Espace de travail ;
- L'édition, l'ordonnancement et l'activation des modules Markdown ;
- Les aperçus de `user-wrap` et de la première saisie utilisateur ;
- Les avertissements de modifications non enregistrées et la sauvegarde via `Ctrl+S` / `Cmd+S` ;
- Un interrupteur pour la mention de co-auteur GitHub.

Vous pouvez toujours utiliser `/init` dans le terminal pour générer un fichier `AGENTS.md` de projet, ou éditer directement les fichiers Markdown.