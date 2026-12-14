# Points de terminaison de compatibilité API (OpenAI, Anthropic)

Lorsqu'il est lancé avec `jeikcode --host` ou `jeikcode serve`, JeikCode expose des points de terminaison HTTP compatibles LLM standard sur le même port que la WebUI. Les clients tiers, extensions IDE, outils de traduction et agents d'automatisation peuvent s'y connecter avec leurs SDK existants.

Ces points de terminaison ne sont **pas un proxy sans état**. JeikCode est un backend d'agent avec état : le prompt, l'historique, les outils, la liste de tâches, la compaction et le plan vivent tous sur le serveur. Une requête est traitée comme un utilisateur tapant dans le compositeur de la WebUI et appuyant sur Envoyer. Seul le message utilisateur le plus récent est admis ; le backend gère tout ce qui suit.

---

## 1. Points de terminaison pris en charge

| Méthode | Chemin | Protocole et description |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | Protocole compatible **OpenAI Chat Completions** (streaming SSE, blocs de réflexion, appels d'outils) |
| `POST` | `/v1/responses` | Protocole compatible **OpenAI Responses** |
| `POST` | `/v1/messages` | Protocole **Anthropic Claude Messages** |
| `GET` | `/v1/models` | Lister tous les modèles montés (IDs au format `account/model`) |
| `GET` | `/v1/anthropic/models` | Liste des modèles au format Anthropic (mêmes IDs `account/model`) |
| `GET` | `/v1/models/{id}` | Récupérer un modèle (tolérant aux barres obliques) |
| `GET` | `/v1/sessions` | Lister les sessions JeikCode ; filtrer avec `?user=<session-key>` |
| `GET` | `/v1/sessions/{id}` | Lire une session par UUID, préfixe ou clé `user` exacte |

Les trois points de terminaison de chat acceptent leurs formats réseau natifs et renvoient leurs structures de réponse et SSE natives. Les métadonnées propres à JeikCode sont additives et placées sous l'objet `jeikcode`, afin que les parseurs SDK standard puissent les ignorer.

---

## 2. Authentification

Transmettez le jeton Bearer configuré au démarrage :

```http
Authorization: Bearer <your-token>
```

N'omettez l'en-tête que lorsque le démon a été démarré avec `--no-token`.

---

## 3. Sémantique de conversation

### 3.1 Seul le message utilisateur le plus récent est admis

Le backend détient l'historique de conversation. Pour chaque requête :

- Seul le **dernier message `role=user`** est utilisé comme nouveau tour.
- Les messages `user` / `assistant` / `tool` antérieurs, y compris un pré-remplissage assistant en fin de liste, sont ignorés.
- Envoyez le nouveau message utilisateur en dernier message autant que possible ; une ligne assistant/tool finale est ignorée plutôt que rejouée.
- Les messages `system` / `developer` du client et `instructions` d'OpenAI Responses sont ignorés. Le prompt système du backend, les règles du projet (`AGENTS.md`), la mémoire, les skills, les outils MCP et le glossaire sont les seules sources d'instructions.
- Envoyez le nouveau message utilisateur comme dernier message de la requête. Ne rejouez pas toute la conversation.

Ce choix est intentionnel : c'est le même contrat qu'un frontend léger envoyant un message à la WebUI. Cela signifie aussi qu'un historique côté client ne peut pas compenser l'absence de session côté serveur — si vous omettez `user`, chaque requête crée une nouvelle session.

### 3.2 `user` est la clé de session

`user` est une clé de session durable, et non un simple identifiant de suivi des abus :

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analyze this repository" }]
}
```

- Même valeur `user` : reprend la même session JeikCode.
- Valeur `user` différente : crée une session différente.
- `user` omis ou vide : une clé éphémère `api-<uuid>` est générée pour cette requête. Les requêtes anonymes ne partagent jamais une session globale.

Le serveur enregistre la clé comme un `protocol_key` immuable aux côtés de la session, de sorte que renommer la session dans la WebUI ne casse pas la reprise par API. La réponse inclut toujours l'identité résolue :

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

Les clients qui ne peuvent pas définir `user` peuvent lire `jeikcode.session_id` à des fins de diagnostic, mais le contrat de reprise pris en charge repose sur la clé `user`. Aucun en-tête personnalisé ni champ supplémentaire n'est requis.

### 3.3 Mode Auto, aucune fenêtre modale d'approbation

Chaque tour `/v1/*` est forcé en approbation **Auto** :

- Aucun `permission_request` et aucune fenêtre modale d'approbation interactive.
- Aucune fenêtre modale `user_input_request`.
- Le sélecteur global de mode de la WebUI (Plan / Build / Accept Edits) n'affecte pas les tours API.
- Lorsque le modèle appelle `request_user_input`, la question est renvoyée comme texte final de l'assistant et l'appel d'outil est décliné afin que le modèle attende le prochain message utilisateur. Le client API répond en envoyant le message utilisateur suivant.

C'est le mode « le modèle demande en texte brut ». Une requête ne reste jamais bloquée sur une interaction navigateur.

### 3.4 Une deuxième requête pendant un tour en cours le préempte

Ces points de terminaison appliquent une sémantique du dernier gagnant :

- Une deuxième requête avec le même `user` pendant l'exécution du premier tour arrête le premier tour.
- Le serveur attend la vidange de l'instantané et de l'affichage du premier tour, puis démarre le nouveau tour.
- Cela équivaut au chemin **Stop + Send** de la WebUI (la branche `promote` de « Send now » sur une carte de guidage déjà en file), et non à `/chat/steer`.
- L'attente est plafonnée à 60 secondes. Si l'ancien tour ne se libère pas à temps, la requête renvoie HTTP 409 `session_busy`.

Le guidage véritable en cours de tour est une fonctionnalité interactive avec état et n'est pas représentable dans un appel OpenAI/Anthropic à une requête et une réponse. Les clients souhaitant envoyer deux messages dans le même tour doivent utiliser la WebUI ou un futur canal de guidage explicite.

### 3.5 Modèle et outils

- `model` est résolu à chaque requête. Les IDs `account/model` issus de `/v1/models` sont acceptés, tout comme les noms de modèle bruts sur le fil et les anciennes clés de catalogue. Les réponses renvoient l'ID canonique `account/model`.
- Les outils backend de JeikCode s'exécutent sur le serveur ; les appels d'outils sont diffusés en continu dans le format natif du protocole.
- Les définitions d'outils fournies par le client et l'historique `role=tool` ne sont pas utilisés. Si votre agent attend des boucles d'outils côté client, ce point de terminaison n'est pas un fournisseur de modèles sans état — utilisez la WebUI ou une intégration d'agent dédiée.
- Les images du message utilisateur le plus récent sont transmises au modèle sélectionné (ou au préprocesseur de vision configuré lorsque le modèle est uniquement textuel).

### 3.6 Streaming et mode non-streaming

- `stream: true` renvoie des fragments SSE natifs (`/v1/chat/completions`, `/v1/responses`) ou des événements SSE Anthropic.
- `stream: false` renvoie une réponse JSON unique. Le collecteur hors streaming fournit la réponse finale destinée à l'utilisateur, avec le repli Todo-guard : si le tour se termine par un outil todo après une réponse substantielle, la réponse précédant l'outil est retenue à la place d'une brève remarque de clôture.
- La fermeture de la connexion HTTP annule le tour propriétaire, de sorte qu'un délai d'attente côté client ne continue pas à consommer des jetons.

---

## 4. Exemples

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analyze the architecture of this codebase"}
    ],
    "stream": true
  }'
```

Poursuivez la même conversation en envoyant le message suivant avec le même `user` et uniquement le nouveau message utilisateur :

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Now focus on the daemon session admission path"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "Summarize the likely failure modes of this change",
    "stream": true
  }'
```

`input` peut être une chaîne ou un tableau d'éléments `message` / `input_text` ; `input_image` est accepté pour le tour utilisateur le plus récent. `instructions` est accepté sur le fil mais ignoré, car le prompt du backend fait autorité.

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "Explain the session outline pipeline"}
    ],
    "stream": true
  }'
```

Le champ `system` d'Anthropic est accepté mais ignoré pour la même raison.

### 4.4 Lister les modèles et les sessions

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. Notes de compatibilité

| Comportement | Contrat |
| :--- | :--- |
| Formats réseau | Structures natives OpenAI Chat Completions, OpenAI Responses et Anthropic Messages |
| Historique de conversation | Détenu par le serveur ; historique client ignoré |
| Prompts système client | Ignorés |
| Outils / résultats d'outils client | Non utilisés ; les outils backend de JeikCode s'exécutent à la place |
| Identité de session | Clé `user` ; même clé reprend la session, clé différente crée une nouvelle session |
| `user` absent | `api-<uuid>` éphémère ; aucune session globale partagée |
| Mode d'approbation | Auto forcé ; aucune fenêtre modale de permission ou de saisie utilisateur |
| Deuxième requête pendant l'exécution | Préemption (arrêt + nouveau tour), pas de guidage |
| Réponse finale hors streaming | Dernière réponse substantielle, avec repli Todo-guard |
| Coupure de connexion | Annule le tour propriétaire |

Si un client semble « oublier » la conversation, vérifiez qu'il envoie la même clé `user` à chaque requête et qu'il ne s'attend pas à ce que son propre historique `messages` soit rejoué. Lorsque `user` est omis, chaque requête est volontairement une nouvelle session.

---

## 6. Dépannage

- **La réponse ignore le prompt système du client.** Attendu : le prompt du backend est la seule autorité.
- **Le modèle ne voit pas les messages client précédents.** Attendu : seul le message utilisateur le plus récent est admis. Reprenez la conversation en réutilisant `user`.
- **La WebUI affiche une session différente de celle attendue.** Vérifiez `jeikcode.session_id` et `user` dans la réponse ; la session a peut-être été créée sous une clé `api-<uuid>` parce que `user` a été omis.
- **Une requête renvoie 409 `session_busy`.** Le tour précédent ne s'est pas libéré en moins de 60 secondes. Arrêtez-le depuis la WebUI ou réessayez une fois le tour actuel stabilisé.
- **Une boucle d'outils côté client se bloque.** Le point de terminaison n'accepte pas les résultats d'outils client. Utilisez les outils côté serveur ou un client d'agent dédié.