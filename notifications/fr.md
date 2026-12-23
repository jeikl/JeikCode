## Bienvenue dans la dernière version de JeikCode

Pour profiter de la meilleure expérience, nous **recommandons vivement de passer à la version v7.7.0 ou ultérieure**.

Principales améliorations de cette version :

- **Stabilité nettement renforcée** : correction de nombreux bogues dans WebUI, TUI et la pré-compression du contexte.
- **Contrôle partagé du terminal interactif** : ajout d'un transfert bidirectionnel de la saisie entre le modèle et l'utilisateur pour fluidifier les interventions manuelles et les confirmations.
- **Cohérence sur tout le cycle de vie** : unification de la synchronisation des sessions, des tâches et des vues multiples, offrant un vrai bond en avant en automatisation, tâches longues et exécution concurrente.

### Retour d'essai sur tâche longue

Lors d'un test réel avec **DeepSeek-V4.1-flash-1214**, JeikCode a exécuté une tâche continue de près de **3 heures** avec d'excellents résultats et une orchestration très fluide :

- utilisation efficace des temps morts entre les appels d'outils pour mener des tâches indépendantes en parallèle ;
- continuité solide du contexte et du travail après plusieurs cycles de compression.

### Paramètres recommandés

#### 1. Outils et délais d'expiration

![Paramètres recommandés pour les outils et délais](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-timeouts.png)

| Paramètre | Valeur recommandée |
| :--- | :--- |
| Palier de réveil des processus Bash | `60 s → 120 s → 240 s` |
| Intervalle de vérification du terminal interactif | `30 s` |
| Délai d'attente des en-têtes de réponse | `240 s` |
| Délai d'attente du premier jeton | `240 s` |
| Délai maximal de transition de phase | `360 s` |

#### 2. Contexte et compression

![Paramètres recommandés pour le contexte et la compression](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-compaction.jpg)

| Paramètre | Valeur recommandée | Aperçu fenêtre 1M (entrée utile 980K) |
| :--- | :--- | :--- |
| Seuil standard de compression | `88%` | `862.4K` |
| Marge d'anticipation de pré-compression | Auto | `-48K` (démarrage à `814.4K`) |
| Seuil maximal pendant la pré-compression | `95%` | `931K` |
| Attente après dépassement du seuil maximal | `10 s` | — |
| Délai total du résumé de compression | `600 s` | — |
| Part minimale conservée de conversation récente | `13%` | `≥ 127.4K` |

Merci pour votre soutien et vos retours continus.
