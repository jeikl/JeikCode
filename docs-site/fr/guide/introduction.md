# Qu'est-ce que JeikCode ?

Cet agent vous appartient.

JeikCode est un agent de codage IA minimaliste, obsédé par le cache et offrant une grande liberté, développé en Rust. Chaque prompt est pensé pour un contexte épuré, une mise en cache agressive et une intention claire. Chaque outil a été affiné à maintes reprises par l'auteur. Chaque interaction et décision de conception provient de l'observation de la quasi-totalité des agents du marché.

Il fonctionne avec les modèles orientés outils, des plus légers aux modèles de pointe, notamment Claude, Grok, DeepSeek et Step, ainsi qu'avec les modèles orientés terminal comme GPT et Mimo.

## Multiplateforme et mémoire minimale

JeikCode prend en charge Windows, Linux, macOS, OpenWrt, iStoreOS et presque toutes les plateformes courantes. Sans serveur MCP monté, le démarrage à froid du backend ne consomme que 20 Mo de mémoire au minimum. Il fonctionne sur bureau, TUI et web, et peut même tourner sur un simple routeur de 256 Mo, des boîtiers Amlogic, un Raspberry Pi, des NAS et des serveurs modestes. L'accès à distance prend en charge HTTP et HTTPS.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="Espace de travail bureau JeikCode avec sessions, graphe de code et contrôles Git"
  title="Espace de travail bureau"
  description="Les sessions, les graphes de code, les opérations Git et l'éditeur cohabitent dans un même espace de travail."
/>

L'accès SSH natif et un puissant mode Bot Team figurent sur la feuille de route.

## Minimaliste

Un agent IA n'est pas meilleur simplement parce qu'il est plus petit.

Si vous avez déjà conçu des agents sérieusement, vous savez que le vrai travail consiste à réduire la réinvention de la roue, les traces de raisonnement inutiles, les erreurs d'outils, les erreurs de format et les problèmes de compatibilité syntaxique que le code peut résoudre. Le modèle doit se concentrer sur le problème lui-même, car c'est là que se trouve le coût réel.

## Haute efficacité de cache

Chaque requête JeikCode suit le comportement des quatre grands protocoles d'IA. Les taux de succès du cache peuvent atteindre 99 % ou plus, préservant la vitesse du premier jeton et maîtrisant les coûts.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="Panneau d'utilisation des jetons et du cache de JeikCode"
  title="Succès de cache et utilisation des jetons"
  description="Inspectez directement l'utilisation du contexte, de l'entrée, du cache et de la sortie après chaque requête."
/>

## Vitesse

Nous nous sommes inspirés de CodeGraph, le serveur MCP de graphe de code open source devenu très populaire. En production, cependant, il ne nous convenait pas : il privilégie les symboles de code au détriment du langage naturel.

L'auteur a donc créé CodeExplore, un outil local de graphe de code vectorisé conçu autour de cette idée. Il permet de trouver le code métier principal directement en langage naturel, avec un contexte d'outil extrêmement contenu.

## Contrôle total

Nous avons la liberté de Pi, mais avec plus de retenue que le minimalisme de Pi.

Vous pouvez personnaliser chaque prompt, outil, serveur MCP, Skill, règle globale et portée de projet de JeikCode. Pi est un bon produit d'agent, mais son expérience de raisonnement peut être hostile aux agents : une conception d'outils minimaliste et une configuration de contexte transforment une commande en une étape en cinq étapes de réinvention de la roue, tandis que des erreurs de guillemets sans intérêt font perdre encore plus de temps.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'Paramètres de prompts et de règles JeikCode',
      title: 'Prompts et règles',
      description: 'Configurez les règles système, la stratégie d\'exécution et l\'enrobage des prompts globalement ou par espace de travail.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'Gestion des serveurs MCP JeikCode',
      title: 'Serveurs MCP',
      description: 'Gérez les outils externes, l\'état de connexion et la portée au même endroit.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'Gestion des Skills JeikCode',
      title: 'Skills',
      description: 'Transformez les connaissances métier en workflows réutilisables activés à la demande.',
    },
  ]"
/>

## Interaction

Chaque raccourci et chaque détail de conception provient des irritants rencontrés par l'auteur lui-même.

Vous pouvez répondre aux questions de l'agent avec les touches numériques, revenir en arrière avec Échap, valider avec Entrée et utiliser un historique de commandes haut/bas de style terminal. L'éditeur prend également en charge l'édition en aperçu Ctrl+Shift+V à la manière de VS Code.

Une fois habitué à JeikCode, vous trouverez à redire sur les raccourcis de tous les autres agents.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="Session TUI dans le terminal JeikCode"
  title="TUI Terminal"
  description="Les commandes, l'exécution des outils et l'historique de conversation restent dans un flux pensé pour le clavier."
/>

## Modèles et protocoles

JeikCode prend nativement en charge les protocoles OpenAI Chat Completions, OpenAI Responses, Anthropic Messages et Google Gemini, et se connecte via ceux-ci à des modèles tels que Claude, GPT, DeepSeek, Grok, Step et Mimo.

## Feuille de route

- Accès SSH natif
- Puissant mode Bot Team

## Étapes suivantes

- [Installer JeikCode](./installation)
- [Démarrage rapide](./getting-started)
- [Configurer les modèles](./configuration)