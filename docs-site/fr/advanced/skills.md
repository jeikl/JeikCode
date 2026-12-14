# Écosystème Agent Skills

JeikCode prend en charge les Agent Skills modulaires. Un Skill regroupe des règles métier, des workflows, des conventions d'API et des modèles de prompts dans une unité réutilisable que le modèle peut charger à la demande ou que l'utilisateur peut insérer explicitement.

## 1. Qu'est-ce qu'un Agent Skill ?

Un Skill est un répertoire indépendant contenant **des spécifications de déclenchement, des conseils d'utilisation et des modèles de workflow**. Le modèle associe les Skills à la tâche, tandis que les utilisateurs peuvent les invoquer depuis le compositeur ou le menu des commandes slash.

## 2. Répertoires de Skills et priorité

JeikCode analyse ces répertoires de la priorité la plus basse à la plus haute :

### Global

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (ou le répertoire configuré par `JEIKCODE_HOME`)

### Espace de travail

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

Les Skills suivants portant le même nom surchargent les précédents ; le répertoire `.jeikcode/skills` de l'espace de travail a donc la priorité la plus élevée. Le fichier d'entrée peut être `SKILL.md` ou `skill.md`, sans distinction de casse.

Les commandes slash personnalisées ne sont pas des Skills. Les fichiers placés sous `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/` et `.agents/commands/` sont uniquement des modèles invoqués par l'utilisateur.

## 3. Gestion visuelle dans la WebUI

Ouvrez **Paramètres système → MCP & Skills → Skills** pour :

- Basculer entre la portée Globale et Espace de travail ;
- Créer, éditer, importer et supprimer des Skills locaux ;
- Inspecter la source et la description d'un Skill ;
- Activer ou désactiver des Skills ;
- Recharger à chaud les modifications immédiatement après enregistrement.

Le panneau **Skills** de la barre latérale offre une navigation et des interrupteurs rapides. Le menu `+` du compositeur insère `/<skill-name>`. Dans le terminal, utilisez `/skills` pour lister les Skills actifs ou `/reload` pour les recharger.

## 4. État désactivé

La désactivation des Skills est enregistrée dans :

- **Global** : `$JEIKCODE_HOME/skills/disabled.json`
- **Projet** : `<workspace>/.jeikcode/skills/disabled.json`

Un Skill portant le même nom est indisponible dès lors que l'une des deux portées le désactive. Supprimez l'entrée pour le réactiver.

## 5. Format de `SKILL.md`

Chaque Skill est un répertoire autonome avec un en-tête YAML Frontmatter en haut de son fichier d'entrée :

```markdown
---
name: code-review-expert
description: Deep security and performance audit for null pointers, concurrency races, and resource leaks.
---

# Guide expert de revue de code

Agissez en tant qu'ingénieur principal et examinez le code fourni :

1. Concurrence : granularité des verrous, interblocages et état partagé ;
2. Cycle de vie des ressources : fichiers, connexions et flux ;
3. Sécurité : injection SQL, désérialisation et identifiants en clair ;
4. Performance : clonages répétés et boucles O(N²) accidentelles.

## Exigences de sortie
- Commencez par les constats de gravité la plus élevée ;
- Incluez les numéros de ligne, les correctifs et les diffs avant/après.
```

## 6. Structure progressive et rechargement instantané

Les Skills complexes doivent séparer les références et les scripts dans des sous-répertoires afin d'éviter de charger un contexte excessif au démarrage à froid :

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Le corps des Skills est chargé littéralement via `use_skill` ; `$ARGUMENTS`, `$N`, `${SKILL_DIR}` et `` !`cmd` `` ne sont pas développés au niveau de la couche Skill. Les modèles de commandes personnalisées développent ces marqueurs avant l'envoi.

L'enregistrement d'un Skill le recharge immédiatement via la page de paramètres de la WebUI ou `/reload`. Le Skill devient disponible dès le tour suivant sans redémarrer le processus.