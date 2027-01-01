use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn fr(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "Session partagée (synchronisation en temps réel avec le navigateur)".into(),
        Msg::SessionModelRequired => "Aucun modèle configuré: utilisez /model ou /provider pour ajouter un modèle avant de discuter.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 Modifications de la configuration par défaut détectées (les modèles personnalisés, la sélection par défaut et les niveaux sont protégés) :\n   Les éléments MCP / skills sont décochés par défaut. Utilisez Espace pour les sélectionner et les écraser.\n   Fichiers ou dossiers à écraser (↑/↓ naviguer, [Espace] sélectionner/désélectionner, [d] voir le diff, [a] tout sélectionner, [Entrée] mettre à jour, [Échap] ignorer) :\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("Source : {source} → Cible (créer) : {target}").into(),
            super::ConfigSyncChange::Modified => format!("Source : {source} → Cible (écraser) : {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("Cible (supprimer/migrer) : {target}").into(),
        },
        Msg::ServerNoServices => "Aucun service hôte JeikCode n'est installé.".into(),
        Msg::WelcomeBannerLine1 => "Bienvenue sur JeikCode — votre assistant de code IA en terminal".into(),
        Msg::WelcomeBannerLine2 => "Posez une question ou donnez une consigne. Tapez / pour voir les commandes.".into(),
        Msg::WelcomeOptionConfigureManually => "Configurer manuellement".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "Saisir la clé API et l'URL personnalisée".into(),
        Msg::WelcomeOptionSkip => "Passer pour l'instant".into(),
        Msg::WelcomeOptionSkipHint => "Accéder au chat directement et configurer plus tard".into(),
        Msg::WelcomeTipsHeading => "Pour bien commencer:".into(),
        Msg::WelcomeTipModel => "Changer de modèle actif".into(),
        Msg::WelcomeTipProvider => "gérer les fournisseurs".into(),
        Msg::WelcomeTipModels => "gérer les modèles".into(),
        Msg::WelcomeTipResume => "Voir l'historique des sessions".into(),
        Msg::WelcomeTipSkills => "Voir les compétences disponibles".into(),
        Msg::WelcomeTipPlugin => "Gérer les plugins et extensions".into(),
        Msg::WelcomeTipWebui => "Ouvrir l'interface web".into(),
        Msg::WelcomeTipMcp => "Vérifier l'état des serveurs MCP".into(),
        Msg::WelcomeTipPlan => "Basculer en mode Plan".into(),
        Msg::WelcomeTipSession => "Démarrer une nouvelle session".into(),
        Msg::WelcomeTipGoal => "Activer le mode axé sur les objectifs".into(),
        Msg::WelcomeTipInit => "Initialiser les configurations du projet".into(),
        Msg::WelcomeTipLanguage => "Changer de langue".into(),
        Msg::ProviderPanelTabAccounts => "Fournisseurs".into(),
        Msg::ProviderPanelTabModels => "Modèles".into(),
        Msg::ProviderPanelEmptyAccounts => "(Aucun fournisseur — appuyez sur Ctrl+A pour en ajouter)".into(),
        Msg::ProviderPanelTabEndpoints => "Points de terminaison".into(),
        Msg::ProviderPanelAddEndpointRow => "+ Ajouter un point de terminaison".into(),
        Msg::ProviderPanelEndpointsHint => "Enter défaut · Ctrl+A ajouter · Ctrl+E modifier · Ctrl+Dx2 supprimer · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter défaut · Ctrl+A ajouter · Ctrl+E modifier · Ctrl+Dx2 supprimer · Tab tout · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[Ajouter un point de terminaison]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[Modifier le point de terminaison {id}]").into(),
        Msg::ProviderPanelEndpointFormHint => "Espace basculer · Ctrl+S enregistrer · Esc retour".into(),
        Msg::ProviderPanelEndpointSaved => "Point de terminaison enregistré.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(Aucun fournisseur correspondant)".into(),
        Msg::ProviderPanelEmptyModels => "(Aucun modèle — appuyez sur Ctrl+A pour en ajouter)".into(),
        Msg::ProviderPanelNoMatchingModels => "(Aucun modèle correspondant)".into(),
        Msg::ProviderPanelLegacyBadge => "ancien".into(),
        Msg::ProviderPanelDefaultBadge => "par défaut".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} modèle{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelAddModelRow => "+ Ajouter un modèle".into(),
        Msg::ProviderPanelAddProviderRow => "+ Ajouter un fournisseur personnalisé".into(),
        Msg::ProviderPanelCustomProvider => "Fournisseur personnalisé".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A ajouter · Enter/Ctrl+E modifier · Ctrl+Dx2 supprimer · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter défaut · Ctrl+A ajouter · Ctrl+E modifier · Ctrl+Dx2 supprimer · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter défaut · Ctrl+A ajouter · Ctrl+E modifier · Ctrl+Dx2 supprimer · Tab tous · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("Modèle \"{model}\" enregistré.").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "Les images sont envoyées directement à ce modèle; désactivez l'entrée d'image pour utiliser VL.".into()
        }
        Msg::ProviderPanelAddTitle => "[Ajouter un fournisseur]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[Modifier le fournisseur {account}]").into(),
        Msg::ProviderPanelAddModelTitle => "[Ajouter un modèle]".into(),
        Msg::ProviderPanelEditModelTitle => "[Modifier le modèle]".into(),
        Msg::ProviderPanelFieldVendor => "Fournisseur".into(),
        Msg::ProviderPanelFieldProvider => "Fournisseur".into(),
        Msg::ProviderPanelFieldAccount => "Fournisseur".into(),
        Msg::ProviderPanelFieldEndpoint => "Point de terminaison".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("Points de terminaison ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} point{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelEndpointFullUrl => "Perso".into(),
        Msg::ProviderPanelSaveButton => "Enregistrer".into(),
        Msg::ProviderPanelFieldName => "Nom".into(),
        Msg::ProviderPanelFieldProtocol => "Protocole".into(),
        Msg::ProviderPanelRequired => "(obligatoire)".into(),
        Msg::ProviderPanelLocked => "(verrouillé)".into(),
        Msg::ProviderPanelFieldBaseUrl => "URL de base".into(),
        Msg::ProviderPanelFieldApiKey => "Clé API".into(),
        Msg::ProviderPanelFieldModel => "Modèle".into(),
        Msg::ProviderPanelFieldWindow => "Fenêtre de contexte".into(),
        Msg::ProviderPanelFieldMaxTokens => "Sortie maximale".into(),
        Msg::ProviderPanelRecommended => "Recommandé".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "Déclaration du fournisseur".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "Consensus du catalogue".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "Inférence depuis le nom".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "Non détecté".into(),
        Msg::ProviderPanelFieldSupportsVision => "Images".into(),
        Msg::ProviderPanelVisionYes => "Oui [✓]".into(),
        Msg::ProviderPanelVisionNo => "Non [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "Prend en charge la vidéo ?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "Prend en charge l'audio ?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "Prend en charge les documents et médias enrichis ?".into(),
        Msg::ProviderPanelFieldReasoningModel => "Raisonnement".into(),
        Msg::ProviderPanelFieldReasoningHistory => "Historique de raisonnement".into(),
        Msg::ProviderPanelReasoningYes => "Oui [✓]".into(),
        Msg::ProviderPanelReasoningNo => "Non [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "Définir par défaut".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "Choisir un fournisseur".into(),
        Msg::ProviderPanelPickAccountTitle => "Choisir un fournisseur".into(),
        Msg::ProviderPanelPickEndpointTitle => "Choisir un point de terminaison".into(),
        Msg::ProviderPanelSelectHint => "Enter valider · Esc retour".into(),
        Msg::ProviderPanelEnterSearch => "Enter rechercher".into(),
        Msg::ProviderPanelNoMatches => "Aucune option correspondante".into(),
        Msg::ProviderPanelEnvHint { env } => format!("laisser vide pour utiliser ${env}").into(),
        Msg::ProviderPanelDefaultValue => "auto-recommandé".into(),
        Msg::ProviderPanelKeepOriginal => "laisser vide pour conserver la valeur".into(),
        Msg::ProviderPanelProviderFormHint => "Espace basculer · Esc retour".into(),
        Msg::ProviderPanelAccountFormHint => "Esc retour".into(),
        Msg::ProviderPanelAddAccountHint => "Espace basculer · Ctrl+N ajouter · Ctrl+D supprimer · Ctrl+S enregistrer · Esc retour".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Espace basculer · Ctrl+S enregistrer · Esc retour".into(),
        Msg::ProviderPanelEditAccountHint => "Espace basculer · Ctrl+N ajouter · Ctrl+D supprimer · Ctrl+S enregistrer · Esc retour".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(fournisseur non configuré)".into(),
        Msg::ProviderPanelModelFormHint => "Espace basculer · Ctrl+S enregistrer · Esc retour".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "Modèles disponibles".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "chargement…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} modèles").into(),
        Msg::ProviderPanelUpstreamEmpty => "Catalogue vide — tapez directement l'ID du modèle".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("Échec de récupération ({error}) — tapez l'ID du modèle").into(),
        Msg::ProviderPanelUpstreamNoUrl => "Aucune URL amont — tapez l'ID du modèle".into(),
        Msg::ModelPickerTitle => "Choisir un modèle".into(),
        Msg::ModelPickerSearchPlaceholder => "Rechercher modèle, fournisseur ou type…".into(),
        Msg::ModelsManagerTitle => "Gérer les modèles".into(),
        Msg::ModelsManagerHint => "Enter modifier · Ctrl+A ajouter · Ctrl+D supprimer · Esc retour".into(),
        Msg::ModelsAddNewRow => "+ Ajouter un modèle".into(),
        Msg::ModelsDeleteConfirmTitle => "Supprimer le modèle".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("Supprimer {provider} · {model} ?").into(),
        Msg::ModelsDeleteConfirmYes => "Supprimer".into(),
        Msg::ModelsDeleteConfirmNo => "Annuler".into(),
        Msg::ModelPickerNoModelsConfigured => "(aucun modèle configuré — utilisez /provider pour en ajouter)".into(),
        Msg::ModelPickerNoModelsMatch => "(aucun modèle correspondant)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(aucun modèle ne correspond à \"{query}\" — Retour arrière pour effacer)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  Passé à {provider} · {model} pour cette session\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  Passé à {provider} · {model} et défini par défaut pour les nouvelles sessions\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ Langue changée en {label} ({locale})\n").into(),
        Msg::CmdDescHelp => "Afficher l'aide et les commandes disponibles".into(),
        Msg::CmdDescModel => "Changer de modèle".into(),
        Msg::CmdDescProvider => "Ajouter un fournisseur".into(),
        Msg::CmdDescQuit => "Quitter JeikCode".into(),
        Msg::StreamStalled => "appuyez sur esc pour annuler".into(),
        Msg::CompactNothingShort => "(rien à compacter — la conversation est courte)\n".into(),
        Msg::CompactStarting => "(compactage par résumé LLM...)\n".into(),
        Msg::CompactInterrupted => "(compactage interrompu — le coding runtime a changé ou s'est arrêté)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("La fenêtre de contexte du modèle cible ({window}) est trop petite pour les instructions système, les définitions d'outils et le résumé (~{overhead}). Le compactage automatique est suspendu ; agrandissez la fenêtre, choisissez un modèle plus grand ou démarrez une nouvelle session.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("Compactage effectué avec le modèle précédent ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "Impossible de compacter pendant la synchronisation live ; lancez d'abord /sync off".into(),
        Msg::CompactUnavailableDuringResync => "Impossible de compacter tant que le runtime local n'a pas restauré la dernière conversation synchronisée".into(),
        Msg::LocalRuntimeRestorePending => "Le runtime local restaure la conversation synchronisée ; veuillez patienter".into(),
        Msg::LocalRuntimeRestoreTimedOut => "La restauration du runtime local a expiré ; la synchronisation Live est rétablie".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(rien à compacter — aucune économie de tokens : {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("(compacté — {} messages supprimés, {} → {} tokens)\n", messages, before, after).into(),
        Msg::Compacting => "Compactage…".into(),
        Msg::CompactingSlow => "Compactage… (lent)".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("Compacté · {} message(s) résumé(s) · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("Sortie d'outil repliée · ~{} tok économisés", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("Sortie d'outil repliée ({}) · ~{} tok économisés", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "cache froide inactive, repliement gratuit",
            CompactFoldReason::PrecomputeUnavailable =>
                "pré-compression échouée, repliement technique déclenché",
            CompactFoldReason::MaxWatermark =>
                "seuil maximal atteint, repliement technique d'urgence",
            CompactFoldReason::ColdWatermark => "cache froide au seuil, repliement technique",
            CompactFoldReason::Threshold => "seuil de compression atteint, repliement technique",
            CompactFoldReason::Suppressed => "résumé bloqué, repliement technique utilisé",
            CompactFoldReason::SummaryFailed =>
                "échec du résumé, retour au repliement des sorties d'outil",
            CompactFoldReason::SummaryTimedOut =>
                "délai du résumé dépassé, retour au repliement des sorties d'outil",
            CompactFoldReason::ManualFallback =>
                "compression manuelle sans contenu à résumer, repliement des sorties d'outil",
            CompactFoldReason::OverflowFold =>
                "dépassement du contexte, repliement d'urgence des sorties d'outil",
            CompactFoldReason::OverflowTruncate =>
                "dépassement du contexte, messages trop longs tronqués",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("Le modèle a renvoyé une réponse vide, nouvelle tentative dans {wait}s ({attempt}/{max})…")
        } else {
            format!("Le modèle a renvoyé une réponse vide, nouvelle tentative ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("Le modèle n'a renvoyé que sa réflexion, nouvelle tentative dans {wait}s ({attempt}/{max})…")
        } else {
            format!("Le modèle n'a renvoyé que sa réflexion, nouvelle tentative ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("Réponse mal formée, nouvelle tentative dans {wait}s ({attempt}/{max})…")
        } else {
            format!("Réponse mal formée, nouvelle tentative ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("Modèle lent : aucun jeton reçu en {secs}s, nouvelle tentative ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("Erreur API {reason}, nouvelle tentative dans {wait}s ({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "La requête (~{estimate_k}K tokens) atteint le seuil du contexte (fenêtre ~{window_k}K − marge {buffer_k}K) : réduisez l'entrée ou changez pour un modèle à plus grande fenêtre."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("Dépassement du contexte au tour {round} (tentative {attempt}) ; compactage et nouvelle tentative").into(),
        Msg::AgentReasoningCompatFallback =>
            "Le modèle actuel a rejeté l'historique de raisonnement d'un autre modèle ; filtrage des blocs incompatibles et nouvelle tentative".into(),
        Msg::AgentReasoningCompatRecovered =>
            "Requête rétablie après isolation du raisonnement incompatible pour ce modèle (historique d'origine conservé)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("Délai d'inactivité du flux dépassé — reconnexion ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "Réponse tronquée : finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("Version d'instantané {version} non prise en charge (version prise en charge : {supported}) ; démarrage à vide").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("Latence du modèle trop élevée, veuillez réessayer plus tard ({retries} tentatives consécutives sans premier jeton en {secs}s)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("Le modèle a renvoyé une réponse illisible {max} fois de suite (incident ponctuel du fournisseur). Vous pouvez réessayer maintenant ou plus tard.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("Le modèle n'a renvoyé que sa réflexion sans texte ni outil {max} fois de suite. Cette requête dépasse la fenêtre de contexte — réduisez l'entrée ou lancez /compact puis réessayez.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("Le modèle n'a renvoyé que sa réflexion sans texte ni outil {max} fois de suite. La requête (~{prompt_k}K tokens) approche ou dépasse la fenêtre (~{window_k}K) ; essayez /compact ou réduisez l'entrée.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("Le modèle n'a renvoyé que sa réflexion sans texte ni outil {max} fois de suite. Vous pouvez réessayer maintenant ou plus tard.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("Le modèle a renvoyé une réponse vide {max} fois de suite. Cette requête dépasse la fenêtre de contexte — réduisez l'entrée ou lancez /compact puis réessayez.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("Le modèle a renvoyé une réponse vide {max} fois de suite. La requête (~{prompt_k}K tokens) approche ou dépasse la fenêtre (~{window_k}K) ; essayez /compact ou réduisez l'entrée.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("Le modèle a renvoyé une réponse vide {max} fois de suite (incident ponctuel indépendant de la longueur du contexte). Vous pouvez réessayer maintenant ou plus tard.").into(),
        Msg::AgentStatusRateLimited => "Limite de débit dépassée ou quota épuisé".into(),
        Msg::AgentStatusUpstreamUnavailable => "Service distant temporairement indisponible".into(),
        Msg::AgentStatusResponseTimeout => "Délai de réponse du modèle dépassé".into(),
        Msg::AgentStatusConnectionFailed => "Échec de la connexion réseau".into(),
        Msg::AgentStatusInsufficientBalance => "Solde du compte insuffisant".into(),
        Msg::AgentStatusUnauthorized => "Clé API non autorisée ou expirée".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("Connexion réseau interrompue : l'hôte distant a fermé ou réinitialisé la connexion, échec après {attempts} reconnexions automatiques. Vous pouvez réessayer.").into(),
        Msg::StreamReadPartialResponse =>
            "Réponse interrompue : la partie exploitable de la réponse a été conservée, vous pouvez continuer.".into(),
        Msg::StreamReadInterrupted =>
            "Connexion réseau interrompue : l'hôte distant a fermé ou réinitialisé la connexion. Vous pouvez réessayer.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("Connexion perdue, reconnexion automatique en cours (jusqu'à {max} tentatives), sortie actuelle conservée…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("Connexion interrompue, sortie actuelle conservée, tentative {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("Flux figé par délai d'inactivité, sortie conservée, tentative {attempt}/{max}")
        } else {
            format!("Flux figé par délai d'inactivité, tentative {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("Connexion réseau perdue, sortie conservée, tentative {attempt}/{max}")
        } else {
            format!("Connexion réseau perdue, tentative {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("Connexion rétablie après {attempts} tentative(s), poursuite en cours").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "Délai du flux dépassé après les reconnexions automatiques ; tour interrompu".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("Limite de débit atteinte, nouvelle tentative dans {secs}s…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "Limite de débit atteinte ; mis en pause en attendant la réinitialisation ou un changement de modèle".into()
        } else {
            format!("Mis en pause par limite de débit : {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "Délai du flux dépassé après une réponse partielle ; le contenu reçu a été conservé et peut être poursuivi.".into(),
        Msg::StreamReadResetHint =>
            "Cette erreur survient souvent sur un réseau d'entreprise ou via un proxy ; vérifiez vos réglages proxy, VPN ou pare-feu.".into(),
        Msg::StreamReadDetailsPrefix => "Détails : ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "Boucle d'écho possible : un motif répété de sortie et d'appels d'outils a été détecté ; invitation au modèle à changer de cap avant l'arrêt du tour.".into()
        } else {
            "Boucle d'écho possible : un motif répété de sortie et d'appels d'outils a été détecté ; invitation au modèle à changer de cap.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("arrêté : le modèle a rejoué le même raisonnement, texte et motif d'appels d'outils pendant {rounds} tours consécutifs").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("boucle d'outils possible : le même appel ou lot en lecture seule a renvoyé les mêmes résultats {threshold} fois ; invitation au modèle à changer de cap").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("boucle d'outils détectée : le même appel ou lot en lecture seule a renvoyé les mêmes résultats {threshold} fois ; arrêt avant une nouvelle requête").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("arrêté : le modèle a répété le même motif d'appels d'outils pendant {rounds} tours consécutifs").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("Limite de tours atteinte ({cap}) ; exécution des outils arrêtée pour résumer l'avancement et les prochaines étapes.").into(),
        Msg::ProviderStepType => {
            "Type ? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "Type ? [{current}] (chat-completions / responses / anthropic / gemini, vide pour conserver)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "Type inconnu. Choisissez chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "Type inconnu. Choisissez chat-completions / responses / anthropic / gemini ou laissez vide."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(domaine non saisi)".into(),
        Msg::RemoteTlsEmptyPath => "(chemin non saisi)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] Initialisation de l'émission du certificat auto-signé LAN...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] Préparation de l'AC racine locale et des SAN LAN ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] Certificat serveur ECDSA P-256 émis et enregistré dans ~/.jeikcode/certs/self-signed/.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] Certificat et clé privée vérifiés ; rechargement à chaud HTTPS...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Initialisation de l'émission du certificat Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Récupération du répertoire ACME et création du compte sans e-mail ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] Répondeur HTTP-01 temporaire démarré sur le port 80 ; attente de validation CA...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] Note : impossible d'ouvrir le port 80 directement ({err}) ; la validation reste possible via reverse proxy vers le port {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] Jeton HTTP-01 enregistré et validation Let's Encrypt déclenchée...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] Domaine validé ; envoi de la CSR et téléchargement du certificat ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] Certificat vérifié et enregistré dans ~/.jeikcode/certs/acme/ ; application HTTPS...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] Initialisation de l'analyse du certificat local personnalisé...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] Lecture et vérification du certificat PEM ({cert}) et de la clé ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] Certificat vérifié (hôtes : {hosts}) ; rechargement à chaud HTTPS...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] Certificat émis, vérifié et activé avec persistance.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] Émission du certificat arrêtée par l'utilisateur.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] Redémarrage détecté ; l'émission précédente a été interrompue. Cliquez sur Réessayer.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "L'émission précédente a été interrompue par un redémarrage ; cliquez sur Réessayer.".into(),
        Msg::RemoteTlsErrStopped => "Émission arrêtée. Modifiez la configuration ou cliquez sur Réessayer.".into(),
        Msg::RemoteTlsErrNoIps => "Aucune adresse IP d'écoute détectée pour émettre le certificat auto-signé LAN.".into(),
        Msg::RemoteTlsErrCancelled => "Annulé".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "Saisissez les chemins complets du certificat et de la clé privée avant d'afficher les liens.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "Le certificat ne contient aucun SAN ni CN ; impossible de déterminer les liens d'accès.".into(),
        Msg::RemoteTlsErrInvalidDomain => "Saisissez un nom de domaine public valide (ex. ai.example.com), sans IP ni champ vide.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("Délai dépassé pour la validation HTTP-01 de {domain}. Vérifiez le DNS et l'accès au port 80.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("Échec de validation ACME pour {domain} ; vérifiez le DNS et le port 80 puis réessayez.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("Échec de vérification du certificat enregistré : {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("Échec de lecture du fichier {path} : {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("PEM de certificat ou de clé invalide : {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("Erreur de requête ACME : {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "Certificat auto-signé LAN non encore généré ; cliquez sur Appliquer.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "Clé privée auto-signée LAN introuvable.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "Aucun domaine configuré.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("Aucun certificat Let's Encrypt émis pour {domain} ; cliquez sur Appliquer.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("Clé privée introuvable pour le domaine {domain}.").into(),
        Msg::OnboardingStepHeaderInstallCli => "Étape 3/4 · Installer la CLI".into(),
        Msg::OnboardingInstallCliPrompt =>
            "JeikCode CLI n'est pas encore installé dans le PATH système. Installer jeikcode comme commande système ?".into(),
        Msg::OnboardingInstallCliYes => "Oui".into(),
        Msg::OnboardingInstallCliYesHint =>
            "Installer jeikcode dans le PATH pour l'exécuter depuis n'importe quel terminal".into(),
        Msg::OnboardingInstallCliNo => "Non".into(),
        Msg::OnboardingInstallCliNoHint => "Ignorer pour l'instant et continuer la configuration".into(),
        Msg::OnboardingInstallCliInstalling => "Installation de JeikCode CLI dans le PATH...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI installé dans le PATH : {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("Impossible d'installer JeikCode CLI dans le PATH : {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("Vous pouvez joindre jusqu’à {limit} images par requête. Vous pouvez augmenter cette limite dans les paramètres système.").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} tâches en arrière-plan").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[basculée {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[service {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[remise utilisateur {id}]").into(),
        Msg::SysEventTaskCompleted => "Tâche en arrière-plan terminée".into(),
        Msg::SysEventTaskFailed => "Échec de la tâche en arrière-plan".into(),
        Msg::SysEventUserTerminated => "Tâche arrêtée par l’utilisateur".into(),
        Msg::SysEventExternalKilled => "Processus arrêté par un signal externe".into(),
        Msg::SysEventHardTimeout => "Délai maximal atteint et tâche arrêtée".into(),
        Msg::SysEventHardTimeoutWarning => "La tâche approche du délai maximal".into(),
        Msg::SysEventDaemonRestarted => "Tâche inachevée perdue après redémarrage du service".into(),
        Msg::SysEventProgressPulse => "Point d’avancement périodique".into(),
        Msg::SysEventTaskUpdate => "Mise à jour de tâche en arrière-plan".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("Processus · premier plan {foreground} · arrière-plan {background}").into(),
        Msg::TasksPanelMore { count } => format!("… +{count} autres · /tasks pour la liste").into(),
        Msg::CmdDescTasks => "Tâches en arrière-plan".into(),
        Msg::CmdDescProcess => "Ouvrir l'inspecteur des détails clés du processus".into(),
        Msg::TasksModalTitle => "Processus".into(),
        Msg::TasksModalEmpty => "Aucune tâche d'arrière-plan active".into(),
        Msg::TasksModalHint => "↑/↓ sélectionner · Enter journal · t prendre le terminal · k arrêter · Esc fermer".into(),
        Msg::TasksLogTitle { id } => format!("Journal de tâche · {id}").into(),
        Msg::TasksLogHint => "↑/↓ défiler · PgUp/PgDn page · Esc retour".into(),
        Msg::TasksLogMissing => "Fichier journal indisponible".into(),
        Msg::TasksAttachTitle { id } => format!("Prise en main · {id}").into(),
        Msg::TasksAttachHint => "Enter envoyer · Esc retour (le processus continue)".into(),
        Msg::TasksAttachUnavailable => "La saisie terminal est disponible uniquement pour les tâches PTY en cours".into(),
        Msg::TasksPtyAgentControlled => "L'agent prend le contrôle de ce terminal ; attendez que l'agent vous cède la saisie".into(),
        Msg::TasksAttachInputLabel => "Saisie".into(),
        Msg::Sleeping => "En veille".into(),
        Msg::TasksPtyWaitingBadge => "saisie".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} terminal en attente de saisie · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab changer · Enter envoyer · Shift+Enter saut de ligne · Ctrl+Enter/F2 rendre à Agent · Ctrl+C ^C · Ctrl+H masquer · Esc retour"
                .into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab changer · Esc/Ctrl+G retour".into(),
        Msg::TasksPtyOwnerChanged => {
            "Le contrôle de saisie est revenu à l'IA avant l'envoi ; appuyez sur Esc.".into()
        }
        Msg::TasksPtyExited => "Le processus du terminal s'est terminé.".into(),
        Msg::TasksPtyMaskOn => "masqué".into(),
        Msg::TasksPtyMaskOff => "clair".into(),
        Msg::TasksKillHint { id } => format!("Appuyez de nouveau sur k pour arrêter {id}").into(),
        Msg::TasksKilled { id } => format!("{id} arrêtée").into(),
        Msg::TasksKilling { id } => format!("Signal d'arrêt envoyé à {id}").into(),
        Msg::TasksKillFailed { id } => format!("Échec de l'arrêt de {id}").into(),
        Msg::ProcessModalTitle => "Inspecteur de processus".into(),
        Msg::ProcessModalEmpty => "Aucun détail de processus pour le moment".into(),
        Msg::ProcessModalHint => "↑/↓ sélectionner · Enter/Espace replier · PgUp/PgDn défiler · Esc fermer".into(),
        Msg::ProcessKindThinking => "Réflexion".into(),
        Msg::ProcessKindTool => "Outil".into(),
        Msg::ProcessKindEvent => "Événement de tâche".into(),
        Msg::TaskKindPromoted => "premier plan".into(),
        Msg::TaskKindDetached => "arrière-plan".into(),
        Msg::TaskKindHandoff => "prise en main utilisateur".into(),
        Msg::SystemEventOwnerUser => "Utilisateur".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("Raison : {detail}").into(),
        Msg::CacheEstimateMarker => "est.".into(),
        Msg::CmdDescTokens => "Utilisation du contexte".into(),
        Msg::TokensModalTitle => "Utilisation des tokens et du contexte".into(),
        Msg::TokensModalHint => "↑/↓ défiler · PgUp/PgDn page · Esc fermer".into(),
        Msg::WelcomeTipTokens => "voir l'utilisation du contexte".into(),
        Msg::WelcomeTipCtrlT => "changer l'intensité de réflexion".into(),
        Msg::WelcomeTipPageKeys => "feuilleter la liste todo".into(),
        Msg::WelcomeTipTaskPageKeys => "feuilleter la liste des tâches".into(),
        Msg::ProviderPanelFieldReasoningEffort => "Intensité de réflexion".into(),
        Msg::InitCodeGraphTitle => "Construire le graphe de code".into(),
        Msg::InitCodeGraphBody => "Vérifiez que le dossier courant n'est pas un répertoire racine trop vaste (/root, racine du lecteur C: ou un grand dossier mêlant plusieurs projets sans rapport), sinon cela produira du bruit et une surcharge importante.".into(),
        Msg::InitCodeGraphConfirm => "Confirmé".into(),
        Msg::InitCodeGraphCancel => "Annuler".into(),
        Msg::InitCodeGraphBusy => "Initialisation du graphe de code…".into(),
        Msg::InitCodeGraphSuccessTitle => "Graphe de code initialisé".into(),
        Msg::InitCodeGraphSuccessBody => "L'index .jeikcode/codegraph a été généré pour le projet courant.".into(),
        Msg::InitCodeGraphFailed => "Échec de l'initialisation du graphe de code".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc pour fermer".into(),
        Msg::CmdDescWebui => "Ouvrir l'interface web".into(),
        Msg::CmdDescModelAdd => "Gérer les modèles".into(),
        Msg::CmdDescNew => "Démarrer une nouvelle conversation (efface le chat)".into(),
        Msg::CmdDescSessions => "Voir et changer l'historique des sessions".into(),
        Msg::CmdDescInit => "Initialiser le graphe de code".into(),
        Msg::CmdDescSetup => "Réinitialiser JeikCode".into(),
        Msg::SetupConfirmTitle => "/setup réinitialiser".into(),
        Msg::SetupConfirmBody =>
            "Les ressources de configuration par défaut, les prompts et les réglages seront resynchronisés aux valeurs par défaut, et les compétences/commandes rechargées.\nL'historique des chats, les enregistrements de session, les sessions du projet et la configuration des modèles sont conservés et NE seront PAS supprimés.\nAprès confirmation, l'écran est effacé et revient à la page d'accueil. Continuer ?".into(),
        Msg::SetupConfirmAccept => "Confirmer la réinitialisation".into(),
        Msg::SetupConfirmCancel => "Annuler".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ Saut de ligne : Ctrl+J, Shift/Ctrl+Enter, Alt+Enter plein écran\n    Coller une image : Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "Prompt des compétences".into(),
        Msg::CtxLabelMcpPrompt => "Prompt MCP".into(),
        Msg::CliHelpResume => "Reprendre une session spécifique par ID (ou \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "Lancer l’interface interactive et envoyer une requête initiale".into(),
        _ => super::en::en(msg),
    }
}
