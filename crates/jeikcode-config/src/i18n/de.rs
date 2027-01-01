use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn de(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "Aktuelle Sitzung freigegeben (Echtzeit-Synchronisierung mit dem Browser)".into(),
        Msg::SessionModelRequired => "Kein Modell konfiguriert: Verwenden Sie /model oder /provider, um vor dem Chat ein Modell hinzuzufügen.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 Änderungen an der Standardkonfiguration erkannt (eigene Modelle, Standardauswahl und Stufen bleiben geschützt):\n   MCP- / skills-Einträge sind standardmäßig abgewählt. Mit Leertaste zum Überschreiben auswählen.\n   Dateien oder Verzeichnisse (↑/↓ navigieren, [Leertaste] auswählen/abwählen, [d] Diff anzeigen, [a] alle auswählen, [Enter] aktualisieren, [ESC] überspringen):\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("Quelle: {source} → Ziel (erstellen): {target}").into(),
            super::ConfigSyncChange::Modified => format!("Quelle: {source} → Ziel (überschreiben): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("Ziel (entfernen/migrieren): {target}").into(),
        },
        Msg::ServerNoServices => "Keine JeikCode-Hostdienste installiert.".into(),
        Msg::WelcomeBannerLine1 => "Willkommen bei JeikCode — Ihrem Terminal-KI-Programmierassistenten".into(),
        Msg::WelcomeBannerLine2 => "Geben Sie eine Frage oder Aufgabe ein, um zu beginnen. Geben Sie / für Befehle ein.".into(),
        Msg::WelcomeOptionConfigureManually => "Manuell konfigurieren".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "API-Schlüssel und benutzerdefinierte URL eingeben".into(),
        Msg::WelcomeOptionSkip => "Vorerst überspringen".into(),
        Msg::WelcomeOptionSkipHint => "Direkt zum Chat, später konfigurieren".into(),
        Msg::WelcomeTipsHeading => "Erste Schritte:".into(),
        Msg::WelcomeTipModel => "Aktives Modell wechseln".into(),
        Msg::WelcomeTipProvider => "Anbieter verwalten".into(),
        Msg::WelcomeTipModels => "Modelle verwalten".into(),
        Msg::WelcomeTipResume => "Sitzungsverlauf anzeigen".into(),
        Msg::WelcomeTipSkills => "Verfügbare Skills anzeigen".into(),
        Msg::WelcomeTipPlugin => "Plugins und Marktplätze verwalten".into(),
        Msg::WelcomeTipWebui => "Web-UI öffnen".into(),
        Msg::WelcomeTipMcp => "Status der MCP-Server prüfen".into(),
        Msg::WelcomeTipPlan => "Plan-Modus umschalten".into(),
        Msg::WelcomeTipSession => "Neue Sitzung starten".into(),
        Msg::WelcomeTipGoal => "Zielorientierten Modus aktivieren".into(),
        Msg::WelcomeTipInit => "Projektkonfiguration initialisieren".into(),
        Msg::WelcomeTipLanguage => "Sprache wechseln".into(),
        Msg::ProviderPanelTabAccounts => "Anbieter".into(),
        Msg::ProviderPanelTabModels => "Modelle".into(),
        Msg::ProviderPanelEmptyAccounts => "(Keine Anbieter — drücken Sie Strg+A zum Hinzufügen)".into(),
        Msg::ProviderPanelTabEndpoints => "Endpunkte".into(),
        Msg::ProviderPanelAddEndpointRow => "+ Endpunkt hinzufügen".into(),
        Msg::ProviderPanelEndpointsHint => "Enter Standard · Ctrl+A hinzufügen · Ctrl+E bearbeiten · Ctrl+Dx2 löschen · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter Standard · Ctrl+A hinzufügen · Ctrl+E bearbeiten · Ctrl+Dx2 löschen · Tab alle · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[Endpunkt hinzufügen]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[Endpunkt {id} bearbeiten]").into(),
        Msg::ProviderPanelEndpointFormHint => "Leertaste umschalten · Ctrl+S speichern · Esc zurück".into(),
        Msg::ProviderPanelEndpointSaved => "Endpunkt gespeichert.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(Keine passenden Anbieter)".into(),
        Msg::ProviderPanelEmptyModels => "(Keine Modelle — drücken Sie Strg+A zum Hinzufügen)".into(),
        Msg::ProviderPanelNoMatchingModels => "(Keine passenden Modelle)".into(),
        Msg::ProviderPanelLegacyBadge => "Legacy".into(),
        Msg::ProviderPanelDefaultBadge => "Standard".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} Modell{}", if count == 1 { "" } else { "e" }).into(),
        Msg::ProviderPanelAddModelRow => "+ Modell hinzufügen".into(),
        Msg::ProviderPanelAddProviderRow => "+ Benutzerdefinierten Anbieter hinzufügen".into(),
        Msg::ProviderPanelCustomProvider => "Benutzerdefinierter Anbieter".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A hinzufügen · Enter/Ctrl+E bearbeiten · Ctrl+Dx2 löschen · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter Standard · Ctrl+A hinzufügen · Ctrl+E bearbeiten · Ctrl+Dx2 löschen · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter Standard · Ctrl+A hinzufügen · Ctrl+E bearbeiten · Ctrl+Dx2 löschen · Tab alle · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("Modell \"{model}\" gespeichert.").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "Bilder gehen direkt an dieses Modell; deaktivieren Sie die Bildeingabe, um VL zu nutzen.".into()
        }
        Msg::ProviderPanelAddTitle => "[Anbieter hinzufügen]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[Anbieter {account} bearbeiten]").into(),
        Msg::ProviderPanelAddModelTitle => "[Modell hinzufügen]".into(),
        Msg::ProviderPanelEditModelTitle => "[Modell bearbeiten]".into(),
        Msg::ProviderPanelFieldVendor => "Anbieter".into(),
        Msg::ProviderPanelFieldProvider => "Anbieter".into(),
        Msg::ProviderPanelFieldAccount => "Anbieter".into(),
        Msg::ProviderPanelFieldEndpoint => "Endpunkt".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("Endpunkte ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} Endpunkt{}", if count == 1 { "" } else { "e" }).into(),
        Msg::ProviderPanelEndpointFullUrl => "Eigene".into(),
        Msg::ProviderPanelSaveButton => "Speichern".into(),
        Msg::ProviderPanelFieldName => "Name".into(),
        Msg::ProviderPanelFieldProtocol => "Protokoll".into(),
        Msg::ProviderPanelRequired => "(erforderlich)".into(),
        Msg::ProviderPanelLocked => "(gesperrt)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Basis-URL".into(),
        Msg::ProviderPanelFieldApiKey => "API-Schlüssel".into(),
        Msg::ProviderPanelFieldModel => "Modell".into(),
        Msg::ProviderPanelFieldWindow => "Kontextfenster".into(),
        Msg::ProviderPanelFieldMaxTokens => "Maximale Ausgabe".into(),
        Msg::ProviderPanelRecommended => "Empfohlen".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "Anbieterangabe".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "Katalog-Konsens".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "Ableitung aus dem Namen".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "Nicht erkannt".into(),
        Msg::ProviderPanelFieldSupportsVision => "Bildeingabe".into(),
        Msg::ProviderPanelVisionYes => "Ja [✓]".into(),
        Msg::ProviderPanelVisionNo => "Nein [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "Videoeingabe unterstützen?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "Audioeingabe unterstützen?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "Dokument- und Rich-Media-Eingabe unterstützen?".into(),
        Msg::ProviderPanelFieldReasoningModel => "Denkmodell".into(),
        Msg::ProviderPanelFieldReasoningHistory => "Gedankengang-Verlauf".into(),
        Msg::ProviderPanelReasoningYes => "Ja [✓]".into(),
        Msg::ProviderPanelReasoningNo => "Nein [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "Als Standard festlegen".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "Anbieter wählen".into(),
        Msg::ProviderPanelPickAccountTitle => "Anbieter wählen".into(),
        Msg::ProviderPanelPickEndpointTitle => "Endpunkt wählen".into(),
        Msg::ProviderPanelSelectHint => "Enter bestätigen · Esc zurück".into(),
        Msg::ProviderPanelEnterSearch => "Enter suchen".into(),
        Msg::ProviderPanelNoMatches => "Keine Treffer".into(),
        Msg::ProviderPanelEnvHint { env } => format!("leer verwendet ${env}").into(),
        Msg::ProviderPanelDefaultValue => "automatisch empfohlen".into(),
        Msg::ProviderPanelKeepOriginal => "leer behält aktuellen Wert bei".into(),
        Msg::ProviderPanelProviderFormHint => "Leertaste umschalten · Esc zurück".into(),
        Msg::ProviderPanelAccountFormHint => "Esc zurück".into(),
        Msg::ProviderPanelAddAccountHint => "Leertaste umschalten · Ctrl+N hinzufügen · Ctrl+D löschen · Ctrl+S speichern · Esc zurück".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Leertaste umschalten · Ctrl+S speichern · Esc zurück".into(),
        Msg::ProviderPanelEditAccountHint => "Leertaste umschalten · Ctrl+N hinzufügen · Ctrl+D löschen · Ctrl+S speichern · Esc zurück".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(Anbieter noch nicht konfiguriert)".into(),
        Msg::ProviderPanelModelFormHint => "Leertaste umschalten · Ctrl+S speichern · Esc zurück".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "Verfügbare Modelle".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "wird geladen…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} Modelle").into(),
        Msg::ProviderPanelUpstreamEmpty => "Katalog leer — Modell-ID direkt eingeben".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("Fehler beim Abrufen ({error}) — Modell-ID eingeben").into(),
        Msg::ProviderPanelUpstreamNoUrl => "Keine URL vorhanden — Modell-ID eingeben".into(),
        Msg::ModelPickerTitle => "Modell wählen".into(),
        Msg::ModelPickerSearchPlaceholder => "Nach Modell, Anbieter oder Typ suchen…".into(),
        Msg::ModelsManagerTitle => "Modelle verwalten".into(),
        Msg::ModelsManagerHint => "Enter bearbeiten · Ctrl+A hinzufügen · Ctrl+D löschen · Esc zurück".into(),
        Msg::ModelsAddNewRow => "+ Neues Modell hinzufügen".into(),
        Msg::ModelsDeleteConfirmTitle => "Modell löschen".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("{provider} · {model} löschen?").into(),
        Msg::ModelsDeleteConfirmYes => "Löschen".into(),
        Msg::ModelsDeleteConfirmNo => "Abbrechen".into(),
        Msg::ModelPickerNoModelsConfigured => "(keine Modelle konfiguriert — mit /provider hinzufügen)".into(),
        Msg::ModelPickerNoModelsMatch => "(keine übereinstimmenden Modelle)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(keine Modelle für \"{query}\" gefunden — Rücktaste zum Löschen)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  Zu {provider} · {model} für diese Sitzung gewechselt\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  Zu {provider} · {model} gewechselt und als Standard für neue Sitzungen festgelegt\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ Sprache zu {label} ({locale}) gewechselt\n").into(),
        Msg::CmdDescHelp => "Hilfe und verfügbare Befehle anzeigen".into(),
        Msg::CmdDescModel => "Modell wechseln".into(),
        Msg::CmdDescProvider => "Anbieter hinzufügen".into(),
        Msg::CmdDescQuit => "JeikCode beenden".into(),
        Msg::StreamStalled => "Esc zum Abbrechen drücken".into(),
        Msg::CompactNothingShort => "(nichts zu komprimieren — Unterhaltung ist kurz)\n".into(),
        Msg::CompactStarting => "(Komprimierung mit LLM-Zusammenfassung...)\n".into(),
        Msg::CompactInterrupted => "(Komprimierung unterbrochen — die coding runtime wurde geändert oder gestoppt)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("Das Kontextfenster des Zielmodells ({window}) ist zu klein für Systemanweisungen, Werkzeugdefinitionen und Zusammenfassungs-Overhead (~{overhead}). Die automatische Komprimierung ist pausiert; vergrößere das Fenster, wechsle zu einem größeren Modell oder starte eine neue Sitzung.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("Mit dem vorherigen Modell komprimiert ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "Während der Live-Synchronisierung kann nicht komprimiert werden; führe zuerst /sync off aus".into(),
        Msg::CompactUnavailableDuringResync => "Komprimieren ist erst möglich, wenn die lokale Runtime die zuletzt synchronisierte Unterhaltung wiederhergestellt hat".into(),
        Msg::LocalRuntimeRestorePending => "Die lokale Runtime stellt die synchronisierte Unterhaltung wieder her; bitte warten".into(),
        Msg::LocalRuntimeRestoreTimedOut => "Zeitüberschreitung bei der Wiederherstellung der lokalen Runtime; Live-Synchronisierung wiederhergestellt".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(nichts zu komprimieren — würde keine Tokens sparen: {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("(komprimiert — {} Nachrichten verworfen, {} → {} tokens)\n", messages, before, after).into(),
        Msg::Compacting => "Komprimiere…".into(),
        Msg::CompactingSlow => "Komprimiere… (langsam)".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("Komprimiert · {} Nachricht(en) zusammengefasst · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("Tool-Ausgabe eingeklappt · ~{} tok gespart", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("Tool-Ausgabe eingeklappt ({}) · ~{} tok gespart", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "Kaltcache im Leerlauf, kostenloses Einklappen",
            CompactFoldReason::PrecomputeUnavailable =>
                "Vorverdichtung fehlgeschlagen, technisches Einklappen ausgelöst",
            CompactFoldReason::MaxWatermark =>
                "Maximalwasserstand erreicht, technisches Notfall-Einklappen",
            CompactFoldReason::ColdWatermark =>
                "Kaltcache-Wasserstand erreicht, technisches Einklappen",
            CompactFoldReason::Threshold =>
                "Verdichtungsschwelle erreicht, technisches Einklappen",
            CompactFoldReason::Suppressed =>
                "Zusammenfassung unterdrückt, technisches Einklappen verwendet",
            CompactFoldReason::SummaryFailed =>
                "Zusammenfassung fehlgeschlagen, Rückfall auf Werkzeugausgabe-Einklappen",
            CompactFoldReason::SummaryTimedOut =>
                "Zeitüberschreitung der Zusammenfassung, Rückfall auf Werkzeugausgabe-Einklappen",
            CompactFoldReason::ManualFallback =>
                "manuelle Verdichtung ohne zusammenzufassenden Inhalt, Rückfall auf Werkzeugausgabe-Einklappen",
            CompactFoldReason::OverflowFold =>
                "Kontextüberlauf, Notfall-Einklappen der Werkzeugausgabe",
            CompactFoldReason::OverflowTruncate =>
                "Kontextüberlauf, überlange Nachrichten gekürzt",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("Modell lieferte eine leere Antwort, neuer Versuch in {wait}s ({attempt}/{max})…")
        } else {
            format!("Modell lieferte eine leere Antwort, neuer Versuch ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("Modell lieferte nur Denkprozesse, neuer Versuch in {wait}s ({attempt}/{max})…")
        } else {
            format!("Modell lieferte nur Denkprozesse, neuer Versuch ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("Ungültiges Antwortformat, neuer Versuch in {wait}s ({attempt}/{max})…")
        } else {
            format!("Ungültiges Antwortformat, neuer Versuch ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("Modell reagiert langsam: kein Token innerhalb von {secs}s, neuer Versuch ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API-Fehler {reason}, neuer Versuch in {wait}s ({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "Anfrage (~{estimate_k}K Tokens) erreicht die Kontextgrenze (Fenster ~{window_k}K − Puffer {buffer_k}K): Eingabe kürzen oder ein Modell mit größerem Fenster wählen."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("Kontextüberlauf in Runde {round} (Versuch {attempt}); komprimiere und versuche es erneut").into(),
        Msg::AgentReasoningCompatFallback =>
            "Das aktuelle Modell hat den Denkverlauf eines anderen Modells abgelehnt; inkompatible Blöcke werden entfernt und die Anfrage wiederholt".into(),
        Msg::AgentReasoningCompatRecovered =>
            "Anfrage nach Isolierung inkompatibler Denkblöcke für dieses Modell wiederhergestellt (ursprünglicher Verlauf bleibt erhalten)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("Stream-Zeitüberschreitung bei Leerlauf — verbinde neu ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "Antwort abgeschnitten: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("Nicht unterstützte Snapshot-Version {version} (unterstützt: {supported}); starte mit leerer Sitzung").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("Modelllatenz zu hoch, bitte später erneut versuchen ({retries} Versuche in Folge ohne erstes Token in {secs}s)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("Modell lieferte {max} Mal hintereinander unlesbare Antworten (vorübergehender Anbieterfehler). Du kannst es direkt oder später erneut versuchen.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("Modell lieferte {max} Mal hintereinander nur Denkprozesse ohne Text oder Tool-Aufrufe. Diese Anfrage überschreitet das Kontextfenster — Eingabe kürzen oder /compact ausführen.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("Modell lieferte {max} Mal hintereinander nur Denkprozesse ohne Text oder Tool-Aufrufe. Aktuelle Anfrage ~{prompt_k}K Tokens nahe am Fenster (~{window_k}K); nutze /compact oder kürze die Eingabe.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("Modell lieferte {max} Mal hintereinander nur Denkprozesse ohne Text oder Tool-Aufrufe. Du kannst es direkt oder später erneut versuchen.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("Modell lieferte {max} Mal hintereinander leere Antworten. Diese Anfrage überschreitet das Kontextfenster — Eingabe kürzen oder /compact ausführen.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("Modell lieferte {max} Mal hintereinander leere Antworten. Aktuelle Anfrage ~{prompt_k}K Tokens nahe am Fenster (~{window_k}K); nutze /compact oder kürze die Eingabe.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("Modell lieferte {max} Mal hintereinander leere Antworten (vorübergehender Anbieterfehler, unabhängig von der Kontextlänge). Du kannst es direkt oder später erneut versuchen.").into(),
        Msg::AgentStatusRateLimited => "Anfragelimit überschritten oder Kontingent erschöpft".into(),
        Msg::AgentStatusUpstreamUnavailable => "Anbieterdienst vorübergehend nicht verfügbar".into(),
        Msg::AgentStatusResponseTimeout => "Zeitüberschreitung bei der Modellantwort".into(),
        Msg::AgentStatusConnectionFailed => "Netzwerkverbindung fehlgeschlagen".into(),
        Msg::AgentStatusInsufficientBalance => "Kontoguthaben nicht ausreichend".into(),
        Msg::AgentStatusUnauthorized => "API-Schlüssel nicht autorisiert oder abgelaufen".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("Netzwerkverbindung unterbrochen: Gegenstelle hat die Verbindung geschlossen oder zurückgesetzt, Wiederverbindung nach {attempts} Versuchen fehlgeschlagen. Du kannst es erneut versuchen.").into(),
        Msg::StreamReadPartialResponse =>
            "Antwort unterbrochen: der bisher sichere Teil der Antwort wurde erhalten, du kannst fortfahren.".into(),
        Msg::StreamReadInterrupted =>
            "Netzwerkverbindung unterbrochen: Gegenstelle hat die Verbindung geschlossen oder zurückgesetzt. Du kannst es erneut versuchen.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("Verbindung getrennt, automatische Wiederverbindung läuft (bis zu {max} Versuche), aktuelle Ausgabe erhalten…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("Verbindung unterbrochen, aktuelle Ausgabe erhalten, Versuch {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("Stream-Zeitüberschreitung, aktuelle Ausgabe erhalten, Versuch {attempt}/{max}")
        } else {
            format!("Stream-Zeitüberschreitung, Versuch {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("Netzwerkverbindung abgebrochen, aktuelle Ausgabe erhalten, Versuch {attempt}/{max}")
        } else {
            format!("Netzwerkverbindung abgebrochen, Versuch {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("Verbindung nach {attempts} Versuch(en) wiederhergestellt, fahre fort").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "Stream-Zeitüberschreitung auch nach automatischen Wiederverbindungen; Runde beendet".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("Ratenlimit erreicht, automatischer neuer Versuch in {secs}s…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "Ratenlimit erreicht; pausiert bis zum Zurücksetzen oder Modellwechsel".into()
        } else {
            format!("Wegen Ratenlimit pausiert: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "Stream-Zeitüberschreitung nach Teilantwort; die Teilantwort wurde erhalten und kann fortgesetzt werden.".into(),
        Msg::StreamReadResetHint =>
            "Dieser Fehler tritt häufig in Firmennetzen oder mit Proxy auf; bitte Proxy-, VPN- und Firewall-Einstellungen prüfen.".into(),
        Msg::StreamReadDetailsPrefix => "Details: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "Mögliche Wiederholungsschleife: Dasselbe Ausgabe- und Werkzeugmuster wurde erneut erkannt; das Modell wird vor dem Abbruch dieser Runde zum Kurswechsel aufgefordert.".into()
        } else {
            "Mögliche Wiederholungsschleife: Dasselbe Ausgabe- und Werkzeugmuster wurde erkannt; das Modell wird zum Kurswechsel aufgefordert.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("gestoppt: das Modell hat dasselbe Denk-, Text- und Werkzeugaufrufmuster {rounds} Runden in Folge wiederholt").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("mögliche Werkzeugschleife: derselbe Aufruf oder schreibgeschützte Stapel hat {threshold}-mal dasselbe Ergebnis geliefert; fordere das Modell zum Kurswechsel auf").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("Werkzeugschleife erkannt: derselbe Aufruf oder schreibgeschützte Stapel hat {threshold}-mal dasselbe Ergebnis geliefert; Abbruch vor einer weiteren Modellantfrage").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("gestoppt: das Modell hat dasselbe Werkzeugaufrufmuster {rounds} Runden in Folge wiederholt").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("Rundenlimit ({cap}) erreicht; Werkzeugausführung gestoppt, um den Fortschritt und die nächsten Schritte zusammenzufassen.").into(),
        Msg::ProviderStepType => {
            "Typ? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "Typ? [{current}] (chat-completions / responses / anthropic / gemini, leer zum Beibehalten)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "Unbekannter Typ. Wähle chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "Unbekannter Typ. Wähle chat-completions / responses / anthropic / gemini oder lass es leer."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(Domain nicht angegeben)".into(),
        Msg::RemoteTlsEmptyPath => "(Pfad nicht angegeben)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] Initialisiere Ausstellung des selbstsignierten LAN-Zertifikats...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] Bereite lokale Stamm-CA und LAN-SAN-Adressen ({ips}) vor...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] ECDSA-P-256-Serverzertifikat ausgestellt und unter ~/.jeikcode/certs/self-signed/ gespeichert.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] Zertifikat und Schlüssel geprüft; HTTPS-Listener wird im Betrieb neu geladen...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Initialisiere Let's-Encrypt-Zertifikatsausstellung...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Rufe ACME-Verzeichnis ab und registriere Konto ohne E-Mail ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] Temporärer HTTP-01-Listener auf Port 80 gestartet; warte auf CA-Prüfung...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] Hinweis: Port 80 konnte nicht direkt gebunden werden ({err}); Prüfung klappt dennoch über Reverse-Proxy auf Port {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] HTTP-01-Token registriert und Let's Encrypt zur Prüfung benachrichtigt...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] Domain bestätigt; sende CSR und lade Zertifikat herunter ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] Zertifikat geprüft und unter ~/.jeikcode/certs/acme/ gespeichert; aktiviere HTTPS...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] Initialisiere Parser für lokales benutzerdefiniertes Zertifikat...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] Lese und prüfe PEM-Zertifikat ({cert}) und Privatschlüssel ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] Zertifikat geprüft (Hosts: {hosts}); HTTPS-Listener wird neu geladen...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] Zertifikat ausgestellt, geprüft, gespeichert und aktiv.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] Zertifikatsausstellung vom Benutzer gestoppt.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] Dienstneustart erkannt; vorherige Zertifikatsausstellung wurde unterbrochen. Auf Erneut versuchen klicken.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "Vorherige Zertifikatsausstellung wurde durch einen Neustart unterbrochen; auf Erneut versuchen klicken.".into(),
        Msg::RemoteTlsErrStopped => "Zertifikatsausstellung gestoppt. Einstellungen anpassen oder auf Erneut versuchen klicken.".into(),
        Msg::RemoteTlsErrNoIps => "Keine Listen-IP-Adresse für ein selbstsigniertes LAN-Zertifikat gefunden.".into(),
        Msg::RemoteTlsErrCancelled => "Abgebrochen".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "Geben Sie Zertifikats- und Schlüsselpfad an, bevor HTTPS-Links angezeigt werden.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "Zertifikat enthält keine SAN-Domains/IPs oder CN-Hostnamen.".into(),
        Msg::RemoteTlsErrInvalidDomain => "Gültige öffentliche Domain angeben (z. B. ai.example.com); IP oder leer ist unzulässig.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("Zeitüberschreitung bei HTTP-01-Prüfung für {domain}. DNS und Port-80-Erreichbarkeit prüfen.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("ACME-Prüfung für {domain} fehlgeschlagen; DNS und Port 80 prüfen und erneut versuchen.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("Gespeichertes Zertifikat ungültig: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("Datei {path} konnte nicht gelesen werden: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("Ungültiges Zertifikats-/Schlüssel-PEM: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME-Anfragefehler: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "Selbstsigniertes LAN-Zertifikat noch nicht erstellt; auf Anwenden klicken.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "Privatschlüssel des selbstsignierten LAN-Zertifikats fehlt.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "Noch keine Domain konfiguriert.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("Noch kein Let's-Encrypt-Zertifikat für {domain} ausgestellt; auf Anwenden klicken.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("Privatschlüssel für Domain {domain} fehlt.").into(),
        Msg::OnboardingStepHeaderInstallCli => "Schritt 3/4 · CLI installieren".into(),
        Msg::OnboardingInstallCliPrompt =>
            "Die JeikCode CLI ist noch nicht im System-PATH installiert. Soll jeikcode als Systembefehl installiert werden?".into(),
        Msg::OnboardingInstallCliYes => "Ja".into(),
        Msg::OnboardingInstallCliYesHint =>
            "jeikcode im PATH installieren, um es aus jedem Terminal zu starten".into(),
        Msg::OnboardingInstallCliNo => "Nein".into(),
        Msg::OnboardingInstallCliNoHint => "Vorerst überspringen und Einrichtung fortsetzen".into(),
        Msg::OnboardingInstallCliInstalling => "JeikCode CLI wird im PATH installiert...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI im PATH installiert: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("JeikCode CLI konnte nicht im PATH installiert werden: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("Sie können pro Anfrage maximal {limit} Bilder anhängen. Sie können dieses Limit in den Systemeinstellungen erhöhen.").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} Hintergrundaufgaben").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[ausgelagert {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[Dienst {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[an Benutzer übergeben {id}]").into(),
        Msg::SysEventTaskCompleted => "Hintergrundaufgabe abgeschlossen".into(),
        Msg::SysEventTaskFailed => "Hintergrundaufgabe fehlgeschlagen".into(),
        Msg::SysEventUserTerminated => "Aufgabe manuell beendet".into(),
        Msg::SysEventExternalKilled => "Hintergrundprozess extern beendet".into(),
        Msg::SysEventHardTimeout => "Maximales Zeitlimit überschritten und beendet".into(),
        Msg::SysEventHardTimeoutWarning => "Aufgabe nähert sich dem Zeitlimit".into(),
        Msg::SysEventDaemonRestarted => "Unvollständige Aufgabe nach Dienstneustart verloren".into(),
        Msg::SysEventProgressPulse => "Periodische Fortschrittsprüfung".into(),
        Msg::SysEventTaskUpdate => "Hintergrundaufgaben-Update".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("Prozesse · Vordergrund {foreground} · Hintergrund {background}").into(),
        Msg::TasksPanelMore { count } => format!("… +{count} weitere · /tasks für die Liste").into(),
        Msg::CmdDescTasks => "Hintergrundaufgaben".into(),
        Msg::CmdDescProcess => "Prozess-Detailansicht öffnen".into(),
        Msg::TasksModalTitle => "Prozesse".into(),
        Msg::TasksModalEmpty => "Keine aktiven Hintergrundaufgaben".into(),
        Msg::TasksModalHint => "↑/↓ auswählen · Enter Protokoll · t Terminal übernehmen · k beenden · Esc schließen".into(),
        Msg::TasksLogTitle { id } => format!("Aufgabenprotokoll · {id}").into(),
        Msg::TasksLogHint => "↑/↓ scrollen · PgUp/PgDn blättern · Esc zurück".into(),
        Msg::TasksLogMissing => "Protokolldatei nicht verfügbar".into(),
        Msg::TasksAttachTitle { id } => format!("Aufgabenübernahme · {id}").into(),
        Msg::TasksAttachHint => "Enter senden · Esc zurück (Prozess läuft weiter)".into(),
        Msg::TasksAttachUnavailable => "Terminale Eingabe ist nur für laufende PTY-Aufgaben verfügbar".into(),
        Msg::TasksPtyAgentControlled => "Der Agent übernimmt dieses Terminal; warte, bis der Agent die Eingabe übergibt".into(),
        Msg::TasksAttachInputLabel => "Eingabe".into(),
        Msg::Sleeping => "Schlafmodus".into(),
        Msg::TasksPtyWaitingBadge => "Eingabe".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} Terminal wartet auf Eingabe · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab wechseln · Enter senden · Shift+Enter Zeilenumbruch · Ctrl+Enter/F2 an Agent übergeben · Ctrl+C ^C · Ctrl+H maskieren · Esc zurück"
                .into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab wechseln · Esc/Ctrl+G zurück".into(),
        Msg::TasksPtyOwnerChanged => {
            "Eingabesteuerung wurde vor dem Senden an die KI zurückgegeben; Esc für zurück."
                .into()
        }
        Msg::TasksPtyExited => "Terminalprozess wurde beendet.".into(),
        Msg::TasksPtyMaskOn => "maskiert".into(),
        Msg::TasksPtyMaskOff => "Klartext".into(),
        Msg::TasksKillHint { id } => format!("Erneut k drücken, um {id} zu beenden").into(),
        Msg::TasksKilled { id } => format!("{id} beendet").into(),
        Msg::TasksKilling { id } => format!("Stoppsignal an {id} gesendet").into(),
        Msg::TasksKillFailed { id } => format!("{id} konnte nicht beendet werden").into(),
        Msg::ProcessModalTitle => "Prozessansicht".into(),
        Msg::ProcessModalEmpty => "Noch keine Prozessdetails".into(),
        Msg::ProcessModalHint => "↑/↓ auswählen · Enter/Leertaste falten · PgUp/PgDn scrollen · Esc schließen".into(),
        Msg::ProcessKindThinking => "Denken".into(),
        Msg::ProcessKindTool => "Werkzeug".into(),
        Msg::ProcessKindEvent => "Aufgabenereignis".into(),
        Msg::TaskKindPromoted => "Vordergrund".into(),
        Msg::TaskKindDetached => "Hintergrund".into(),
        Msg::TaskKindHandoff => "Benutzerübergabe".into(),
        Msg::SystemEventOwnerUser => "Benutzer".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("Grund: {detail}").into(),
        Msg::CacheEstimateMarker => "gesch.".into(),
        Msg::CmdDescTokens => "Kontextnutzung".into(),
        Msg::TokensModalTitle => "Token- und Kontextnutzung".into(),
        Msg::TokensModalHint => "↑/↓ scrollen · PgUp/PgDn blättern · Esc schließen".into(),
        Msg::WelcomeTipTokens => "Kontextnutzung anzeigen".into(),
        Msg::WelcomeTipCtrlT => "Denkintensität wechseln".into(),
        Msg::WelcomeTipPageKeys => "Todo-Liste seitenweise scrollen".into(),
        Msg::WelcomeTipTaskPageKeys => "Aufgabenliste seitenweise scrollen".into(),
        Msg::ProviderPanelFieldReasoningEffort => "Denkintensität".into(),
        Msg::InitCodeGraphTitle => "Codegraph aufbauen".into(),
        Msg::InitCodeGraphBody => "Bitte sicherstellen, dass das aktuelle Verzeichnis kein sehr großes Wurzelverzeichnis ist (/root, Laufwerkswurzel C: oder ein großes Verzeichnis mit vielen unabhängigen Projekten), sonst entstehen starke Störsignale und hohe Leistungskosten.".into(),
        Msg::InitCodeGraphConfirm => "Bestätigt".into(),
        Msg::InitCodeGraphCancel => "Abbrechen".into(),
        Msg::InitCodeGraphBusy => "Codegraph wird initialisiert…".into(),
        Msg::InitCodeGraphSuccessTitle => "Codegraph erfolgreich initialisiert".into(),
        Msg::InitCodeGraphSuccessBody => "Der Index .jeikcode/codegraph wurde für das aktuelle Projekt erstellt.".into(),
        Msg::InitCodeGraphFailed => "Codegraph-Initialisierung fehlgeschlagen".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc zum Schließen".into(),
        Msg::CmdDescWebui => "Web-UI öffnen".into(),
        Msg::CmdDescModelAdd => "Modelle verwalten".into(),
        Msg::CmdDescNew => "Neue Unterhaltung starten (Chat leeren)".into(),
        Msg::CmdDescSessions => "Sitzungsverlauf anzeigen und wechseln".into(),
        Msg::CmdDescInit => "Codegraph initialisieren".into(),
        Msg::CmdDescSetup => "JeikCode neu initialisieren".into(),
        Msg::SetupConfirmTitle => "/setup neu initialisieren".into(),
        Msg::SetupConfirmBody =>
            "Standard-Konfigurationsressourcen, Prompts und Einstellungen werden auf die Standardwerte zurückgesetzt und Skills/Befehle neu geladen.\nChatverlauf, Sitzungsprotokolle, Projekt-Sitzungen und Modellkonfiguration bleiben erhalten und werden NICHT gelöscht.\nNach Bestätigung wird der Bildschirm geleert und zur Startseite zurückgekehrt. Fortfahren?".into(),
        Msg::SetupConfirmAccept => "Zurücksetzen bestätigen".into(),
        Msg::SetupConfirmCancel => "Abbrechen".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ Zeilenumbruch: Ctrl+J, Shift/Ctrl+Enter, Alt+Enter Vollbild\n    Bild einfügen: Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "Fähigkeiten-Prompt".into(),
        Msg::CtxLabelMcpPrompt => "MCP-Prompt".into(),
        Msg::CliHelpResume => "Bestimmte Sitzung per ID fortsetzen (oder \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "Interaktive Oberfläche starten und einen Startprompt senden".into(),
        _ => super::en::en(msg),
    }
}
