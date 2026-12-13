# Questions interactives et approbations

Pour éviter que les modèles n'effectuent des modifications destructrices arbitraires ou ne devinent lorsque plusieurs pistes architecturales existent, JeikCode intègre des **clarifications utilisateur interactives** et des **portes d'approbation d'actions**.

---

## Clarification interactive (`request_user_input`)

Lorsque les exigences d'une tâche sont ambiguës, que plusieurs alternatives viables existent ou que des secrets/identifiants spécifiques manquent, JeikCode sollicite activement une saisie :

```text
? Please select the migration strategy:
  ❯ 1. Strategy A: Smooth migration with backward-compatible deprecation
    2. Strategy B: Breaking refactor directly to the new architecture
    3. Strategy C: Custom user approach
```

### Formats de questions pris en charge
1. **Choix unique** : sélectionner une option parmi des choix d'architecture ou de configuration mutuellement exclusifs ;
2. **Choix multiple** : cocher plusieurs composants, options ou suites de tests à inclure ;
3. **Saisie texte** : demander de manière sécurisée des jetons API non configurés, des numéros de port personnalisés ou des chemins de fichiers.

Utilisez les touches fléchées, Espace et Entrée dans le terminal, ou cliquez directement sur les boutons des cartes interactives dans la WebUI.

---

## Portes d'approbation d'actions

JeikCode classe les opérations par niveau de risque afin d'offrir des limites de sécurité strictes :

### 1. Actions de lecture approuvées automatiquement
- Inspection de fichiers et de structures de répertoires (`read`), recherche de motifs (`grep`), correspondance de chemins (`glob`) ;
- Traçage de symboles via les graphes de code AST (`code_explore`) ;
- Commandes shell sûres en lecture seule (par ex. `git status`, `cargo check`).

### 2. Actions destructrices encadrées
- Suppressions de répertoires à grande échelle ou réécritures massives de fichiers ;
- Invocations shell dangereuses (`rm -rf`, arrêt de processus, élévations de privilèges) ;
- Requêtes réseau sortantes envoyant des charges utiles non vérifiées vers des points de terminaison non approuvés.

Lorsqu'une action encadrée est déclenchée, le terminal et la WebUI mettent en évidence le diff ou la commande et suspendent l'exécution jusqu'à votre approbation explicite.