use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn es(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "Sesión compartida (sincronización en tiempo real con el navegador)".into(),
        Msg::SessionModelRequired => "Ningún modelo configurado: use /model o /provider para añadir un modelo antes de chatear.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 Se detectaron cambios en la configuración predeterminada (los modelos personalizados, la selección predeterminada y los niveles están protegidos):\n   Los elementos MCP / skills vienen desmarcados por defecto. Pulse Espacio para seleccionarlos y sobrescribirlos.\n   Archivos o directorios a sobrescribir (↑/↓ navegar, [Espacio] marcar/desmarcar, [d] ver diff, [a] seleccionar todo, [Enter] actualizar, [ESC] omitir):\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("Origen: {source} → Destino (crear): {target}").into(),
            super::ConfigSyncChange::Modified => format!("Origen: {source} → Destino (sobrescribir): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("Destino (eliminar/migrar): {target}").into(),
        },
        Msg::ServerNoServices => "No hay servicios de JeikCode instalados.".into(),
        Msg::WelcomeBannerLine1 => "Bienvenido a JeikCode — su asistente de programación IA en terminal".into(),
        Msg::WelcomeBannerLine2 => "Escriba una pregunta o tarea para comenzar. Escriba / para ver la lista de comandos.".into(),
        Msg::WelcomeOptionConfigureManually => "Configurar manualmente".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "Introducir clave API y URL personalizada".into(),
        Msg::WelcomeOptionSkip => "Omitir por ahora".into(),
        Msg::WelcomeOptionSkipHint => "Ir directamente al chat, configurar más tarde".into(),
        Msg::WelcomeTipsHeading => "Consejos para empezar:".into(),
        Msg::WelcomeTipModel => "Cambiar de modelo activo".into(),
        Msg::WelcomeTipProvider => "gestionar proveedores".into(),
        Msg::WelcomeTipModels => "gestionar modelos".into(),
        Msg::WelcomeTipResume => "Ver historial de sesiones".into(),
        Msg::WelcomeTipSkills => "Ver habilidades disponibles".into(),
        Msg::WelcomeTipPlugin => "Administrar complementos y marketplaces".into(),
        Msg::WelcomeTipWebui => "Abrir la interfaz web".into(),
        Msg::WelcomeTipMcp => "Ver estado de los servidores MCP".into(),
        Msg::WelcomeTipPlan => "Cambiar o ver modo Plan".into(),
        Msg::WelcomeTipSession => "Iniciar una nueva sesión".into(),
        Msg::WelcomeTipGoal => "Activar modo orientado a objetivos".into(),
        Msg::WelcomeTipInit => "Inicializar configuración del proyecto".into(),
        Msg::WelcomeTipLanguage => "Cambiar idioma".into(),
        Msg::ProviderPanelTabAccounts => "Proveedores".into(),
        Msg::ProviderPanelTabModels => "Modelos".into(),
        Msg::ProviderPanelEmptyAccounts => "(Sin proveedores — presione Ctrl+A para añadir uno)".into(),
        Msg::ProviderPanelTabEndpoints => "Puntos de conexión".into(),
        Msg::ProviderPanelAddEndpointRow => "+ Añadir punto de conexión".into(),
        Msg::ProviderPanelEndpointsHint => "Enter pred. · Ctrl+A añadir · Ctrl+E editar · Ctrl+Dx2 eliminar · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter pred. · Ctrl+A añadir · Ctrl+E editar · Ctrl+Dx2 eliminar · Tab todo · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[Añadir punto de conexión]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[Editar punto de conexión {id}]").into(),
        Msg::ProviderPanelEndpointFormHint => "Espacio alternar · Ctrl+S guardar · Esc volver".into(),
        Msg::ProviderPanelEndpointSaved => "Punto de conexión guardado.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(No se encontraron proveedores coincidentes)".into(),
        Msg::ProviderPanelEmptyModels => "(Sin modelos — presione Ctrl+A para añadir uno)".into(),
        Msg::ProviderPanelNoMatchingModels => "(No se encontraron modelos coincidentes)".into(),
        Msg::ProviderPanelLegacyBadge => "heredado".into(),
        Msg::ProviderPanelDefaultBadge => "predeterminado".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} modelo{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelAddModelRow => "+ Añadir modelo".into(),
        Msg::ProviderPanelAddProviderRow => "+ Añadir proveedor personalizado".into(),
        Msg::ProviderPanelCustomProvider => "Proveedor personalizado".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A añadir · Enter/Ctrl+E editar · Ctrl+Dx2 eliminar · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter pred. · Ctrl+A añadir · Ctrl+E editar · Ctrl+Dx2 eliminar · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter pred. · Ctrl+A añadir · Ctrl+E editar · Ctrl+Dx2 eliminar · Tab todos · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("Modelo \"{model}\" guardado.").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "Las imágenes se envían directamente a este modelo; desactive la entrada de imágenes para usar VL.".into()
        }
        Msg::ProviderPanelAddTitle => "[Añadir proveedor]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[Editar proveedor {account}]").into(),
        Msg::ProviderPanelAddModelTitle => "[Añadir modelo]".into(),
        Msg::ProviderPanelEditModelTitle => "[Editar modelo]".into(),
        Msg::ProviderPanelFieldVendor => "Proveedor".into(),
        Msg::ProviderPanelFieldProvider => "Proveedor".into(),
        Msg::ProviderPanelFieldAccount => "Proveedor".into(),
        Msg::ProviderPanelFieldEndpoint => "Punto de conexión".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("Puntos de conexión ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} punto{}", if count == 1 { "" } else { "s" }).into(),
        Msg::ProviderPanelEndpointFullUrl => "Personalizada".into(),
        Msg::ProviderPanelSaveButton => "Guardar".into(),
        Msg::ProviderPanelFieldName => "Nombre".into(),
        Msg::ProviderPanelFieldProtocol => "Protocolo".into(),
        Msg::ProviderPanelRequired => "(obligatorio)".into(),
        Msg::ProviderPanelLocked => "(bloqueado)".into(),
        Msg::ProviderPanelFieldBaseUrl => "URL base".into(),
        Msg::ProviderPanelFieldApiKey => "Clave API".into(),
        Msg::ProviderPanelFieldModel => "Modelo".into(),
        Msg::ProviderPanelFieldWindow => "Ventana de contexto".into(),
        Msg::ProviderPanelFieldMaxTokens => "Salida máxima".into(),
        Msg::ProviderPanelRecommended => "Recomendado".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "Declaración del proveedor".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "Consenso del catálogo".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "Inferencia por nombre".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "No detectado".into(),
        Msg::ProviderPanelFieldSupportsVision => "Imágenes".into(),
        Msg::ProviderPanelVisionYes => "Sí [✓]".into(),
        Msg::ProviderPanelVisionNo => "No [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "¿Soporta vídeo?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "¿Soporta audio?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "¿Soporta documentos y contenido multimedia?".into(),
        Msg::ProviderPanelFieldReasoningModel => "Razonamiento".into(),
        Msg::ProviderPanelFieldReasoningHistory => "Historial de razonamiento".into(),
        Msg::ProviderPanelReasoningYes => "Sí [✓]".into(),
        Msg::ProviderPanelReasoningNo => "No [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "Establecer como predeterminado".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "Seleccionar proveedor".into(),
        Msg::ProviderPanelPickAccountTitle => "Seleccionar proveedor".into(),
        Msg::ProviderPanelPickEndpointTitle => "Seleccionar punto de enlace".into(),
        Msg::ProviderPanelSelectHint => "Enter confirmar · Esc volver".into(),
        Msg::ProviderPanelEnterSearch => "Enter buscar".into(),
        Msg::ProviderPanelNoMatches => "Sin coincidencias".into(),
        Msg::ProviderPanelEnvHint { env } => format!("en blanco usa ${env}").into(),
        Msg::ProviderPanelDefaultValue => "auto-recomendado".into(),
        Msg::ProviderPanelKeepOriginal => "en blanco conserva el valor actual".into(),
        Msg::ProviderPanelProviderFormHint => "Espacio alternar · Esc volver".into(),
        Msg::ProviderPanelAccountFormHint => "Esc volver".into(),
        Msg::ProviderPanelAddAccountHint => "Espacio alternar · Ctrl+N añadir · Ctrl+D eliminar · Ctrl+S guardar · Esc volver".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Espacio alternar · Ctrl+S guardar · Esc volver".into(),
        Msg::ProviderPanelEditAccountHint => "Espacio alternar · Ctrl+N añadir · Ctrl+D eliminar · Ctrl+S guardar · Esc volver".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(proveedor aún no configurado)".into(),
        Msg::ProviderPanelModelFormHint => "Espacio alternar · Ctrl+S guardar · Esc volver".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "Modelos del proveedor".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "cargando…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} modelos").into(),
        Msg::ProviderPanelUpstreamEmpty => "Catálogo vacío — escriba el ID del modelo".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("Error al obtener lista ({error}) — escriba el ID del modelo").into(),
        Msg::ProviderPanelUpstreamNoUrl => "Sin URL del proveedor — escriba el ID del modelo".into(),
        Msg::ModelPickerTitle => "Seleccionar modelo".into(),
        Msg::ModelPickerSearchPlaceholder => "Buscar modelo, proveedor o tipo…".into(),
        Msg::ModelsManagerTitle => "Gestionar modelos".into(),
        Msg::ModelsManagerHint => "Enter editar · Ctrl+A añadir · Ctrl+D eliminar · Esc volver".into(),
        Msg::ModelsAddNewRow => "+ Añadir nuevo modelo".into(),
        Msg::ModelsDeleteConfirmTitle => "Eliminar modelo".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("¿Eliminar {provider} · {model}?").into(),
        Msg::ModelsDeleteConfirmYes => "Eliminar".into(),
        Msg::ModelsDeleteConfirmNo => "Cancelar".into(),
        Msg::ModelPickerNoModelsConfigured => "(sin modelos configurados — use /provider para añadir)".into(),
        Msg::ModelPickerNoModelsMatch => "(ningún modelo coincide)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(ningún modelo coincide con \"{query}\" — Retroceso para borrar)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  Cambiado a {provider} · {model} para esta sesión\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  Cambiado a {provider} · {model}; establecido como predeterminado para nuevas sesiones\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ Idioma cambiado a {label} ({locale})\n").into(),
        Msg::CmdDescHelp => "Mostrar ayuda y comandos disponibles".into(),
        Msg::CmdDescModel => "Cambiar modelo".into(),
        Msg::CmdDescProvider => "Añadir un proveedor".into(),
        Msg::CmdDescQuit => "Salir de JeikCode".into(),
        Msg::StreamStalled => "presione esc para cancelar".into(),
        Msg::CompactNothingShort => "(nada que compactar — la conversación es corta)\n".into(),
        Msg::CompactStarting => "(compactando con resumen LLM...)\n".into(),
        Msg::CompactInterrupted => "(compactación interrumpida — el coding runtime cambió o se detuvo)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("La ventana de contexto del modelo destino ({window}) es demasiado pequeña para las instrucciones del sistema, las definiciones de herramientas y el resumen (~{overhead}). La compactación automática está en pausa; amplía la ventana, cambia a un modelo más grande o inicia una nueva sesión.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("Compactado con el modelo anterior ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "No se puede compactar durante la sincronización live; ejecuta /sync off primero".into(),
        Msg::CompactUnavailableDuringResync => "No se puede compactar hasta que el runtime local restaure la última conversación sincronizada".into(),
        Msg::LocalRuntimeRestorePending => "El runtime local está restaurando la conversación sincronizada; espera".into(),
        Msg::LocalRuntimeRestoreTimedOut => "La restauración del runtime local agotó el tiempo; se restauró la sincronización Live".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(nada que compactar — no ahorraría tokens: {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("(compactado — {} mensajes descartados, {} → {} tokens)\n", messages, before, after).into(),
        Msg::Compacting => "Compactando…".into(),
        Msg::CompactingSlow => "Compactando… (lento)".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("Compactado · {} mensaje(s) resumido(s) · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("Salida de herramienta plegada · ~{} tok ahorrados", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("Salida de herramienta plegada ({}) · ~{} tok ahorrados", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "caché frío inactivo, plegado gratuito",
            CompactFoldReason::PrecomputeUnavailable =>
                "precompresión fallida, plegado técnico activado",
            CompactFoldReason::MaxWatermark =>
                "nivel máximo alcanzado, plegado técnico de emergencia",
            CompactFoldReason::ColdWatermark => "caché frío alcanzó el nivel, plegado técnico",
            CompactFoldReason::Threshold => "umbral de compresión alcanzado, plegado técnico",
            CompactFoldReason::Suppressed => "resumen suprimido, usando plegado técnico",
            CompactFoldReason::SummaryFailed =>
                "resumen fallido, vuelta al plegado de salidas de herramienta",
            CompactFoldReason::SummaryTimedOut =>
                "tiempo de resumen agotado, vuelta al plegado de salidas de herramienta",
            CompactFoldReason::ManualFallback =>
                "compresión manual sin nada que resumir, vuelta al plegado de salidas de herramienta",
            CompactFoldReason::OverflowFold =>
                "desbordamiento de contexto, plegado de emergencia de salidas de herramienta",
            CompactFoldReason::OverflowTruncate =>
                "desbordamiento de contexto, mensajes demasiado largos truncados",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("El modelo devolvió una respuesta vacía, reintentando en {wait}s ({attempt}/{max})…")
        } else {
            format!("El modelo devolvió una respuesta vacía, reintentando ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("El modelo solo devolvió razonamiento, reintentando en {wait}s ({attempt}/{max})…")
        } else {
            format!("El modelo solo devolvió razonamiento, reintentando ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("Respuesta con formato inválido, reintentando en {wait}s ({attempt}/{max})…")
        } else {
            format!("Respuesta con formato inválido, reintentando ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("Modelo lento: sin respuesta en {secs}s, reintentando ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("Error de API {reason}, reintentando en {wait}s ({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "La solicitud (~{estimate_k}K tokens) alcanzó el límite de contexto (ventana ~{window_k}K − margen {buffer_k}K): reduce la entrada o cambia a un modelo con mayor ventana."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("Desbordamiento de contexto en la ronda {round} (intento {attempt}); compactando y reintentando").into(),
        Msg::AgentReasoningCompatFallback =>
            "El modelo actual rechazó el historial de razonamiento de otro modelo; omitiendo bloques incompatibles y reintentando".into(),
        Msg::AgentReasoningCompatRecovered =>
            "Solicitud recuperada tras aislar el razonamiento incompatible para este modelo (el historial original se conserva)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("Tiempo de espera inactivo del flujo — reconectando ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "Respuesta truncada: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("Versión de instantánea {version} no compatible (compatible: {supported}); iniciando sesión vacía").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("La latencia del modelo es demasiado alta, inténtalo más tarde ({retries} intentos consecutivos sin respuesta inicial en {secs}s)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("El modelo devolvió respuestas no analizables {max} veces seguidas (fallo puntual del proveedor). Puedes reintentar ahora o más tarde.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("El modelo solo devolvió razonamiento sin texto ni herramientas {max} veces seguidas. Esta solicitud supera la ventana de contexto; reduce la entrada o usa /compact y reintenta.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("El modelo solo devolvió razonamiento sin texto ni herramientas {max} veces seguidas. La solicitud (~{prompt_k}K tokens) se acerca o supera la ventana (~{window_k}K); prueba /compact o reduce la entrada.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("El modelo solo devolvió razonamiento sin texto ni herramientas {max} veces seguidas. Puedes reintentar ahora o más tarde.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("El modelo devolvió respuestas vacías {max} veces seguidas. Esta solicitud supera la ventana de contexto; reduce la entrada o usa /compact y reintenta.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("El modelo devolvió respuestas vacías {max} veces seguidas. La solicitud (~{prompt_k}K tokens) se acerca o supera la ventana (~{window_k}K); prueba /compact o reduce la entrada.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("El modelo devolvió respuestas vacías {max} veces seguidas (fallo puntual del proveedor, sin relación con la longitud del contexto). Puedes reintentar ahora o más tarde.").into(),
        Msg::AgentStatusRateLimited => "Límite de frecuencia superado o cuota agotada".into(),
        Msg::AgentStatusUpstreamUnavailable => "Servicio remoto temporalmente no disponible".into(),
        Msg::AgentStatusResponseTimeout => "Tiempo de espera de respuesta del modelo agotado".into(),
        Msg::AgentStatusConnectionFailed => "Error de conexión de red".into(),
        Msg::AgentStatusInsufficientBalance => "Saldo de cuenta insuficiente".into(),
        Msg::AgentStatusUnauthorized => "Clave API no autorizada o caducada".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("Conexión de red interrumpida: el servidor remoto cerró o reinició la conexión y falló tras {attempts} reconexiones automáticas. Puedes reintentar.").into(),
        Msg::StreamReadPartialResponse =>
            "Respuesta interrumpida: se conservó la parte segura de la respuesta, puedes continuar.".into(),
        Msg::StreamReadInterrupted =>
            "Conexión de red interrumpida: el servidor remoto cerró o reinició la conexión. Puedes reintentar.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("Conexión perdida, reconectando automáticamente (hasta {max} intentos), salida actual conservada…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("Conexión interrumpida, salida actual conservada, reintento {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("Flujo detenido por inactividad, salida conservada, reintento {attempt}/{max}")
        } else {
            format!("Flujo detenido por inactividad, reintento {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("Conexión de red caída, salida conservada, reintento {attempt}/{max}")
        } else {
            format!("Conexión de red caída, reintento {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("Conexión restablecida tras {attempts} reintento(s), continuando").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "El flujo volvió a agotar el tiempo de espera tras las reconexiones automáticas; turno detenido".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("Límite de velocidad alcanzado, reintento automático en {secs}s…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "Límite de velocidad alcanzado; en pausa hasta que se restablezca o cambies de modelo".into()
        } else {
            format!("En pausa por límite de velocidad: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "Tiempo de espera del flujo agotado tras respuesta parcial; se conservó lo recibido y puedes continuar.".into(),
        Msg::StreamReadResetHint =>
            "Este error es común en redes corporativas o con proxy; revisa la configuración de proxy, VPN y cortafuegos.".into(),
        Msg::StreamReadDetailsPrefix => "Detalles: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "Posible bucle de repetición: se detectó el mismo patrón de salida y llamadas a herramientas; pidiendo al modelo que cambie de rumbo antes de detener el turno.".into()
        } else {
            "Posible bucle de repetición: se detectó el mismo patrón de salida y llamadas a herramientas; pidiendo al modelo que cambie de rumbo.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("detenido: el modelo reprodujo el mismo patrón de razonamiento, texto y llamadas a herramientas durante {rounds} rondas consecutivas").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("posible bucle de herramientas: la misma llamada o lote de solo lectura devolvió los mismos resultados {threshold} veces; pidiendo al modelo que cambie de rumbo").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("bucle de herramientas detectado: la misma llamada o lote de solo lectura devolvió los mismos resultados {threshold} veces; deteniendo antes de otra solicitud").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("detenido: el modelo repitió el mismo patrón de llamadas a herramientas durante {rounds} rondas consecutivas").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("Se alcanzó el límite de rondas ({cap}); se detuvo la ejecución de herramientas para resumir el progreso y los siguientes pasos.").into(),
        Msg::ProviderStepType => {
            "¿Tipo? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "¿Tipo? [{current}] (chat-completions / responses / anthropic / gemini, vacío para mantener)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "Tipo desconocido. Elige chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "Tipo desconocido. Elige chat-completions / responses / anthropic / gemini o déjalo vacío."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(dominio vacío)".into(),
        Msg::RemoteTlsEmptyPath => "(ruta vacía)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] Iniciando emisión del certificado autofirmado para LAN...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] Preparando CA raíz local y direcciones SAN de LAN ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] Certificado de servidor ECDSA P-256 emitido y guardado en ~/.jeikcode/certs/self-signed/.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] Certificado y clave verificados; recargando escucha HTTPS en caliente...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Iniciando emisión del certificado Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Obteniendo directorio ACME y registrando cuenta sin correo ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] Desafío HTTP-01 iniciado en el puerto 80; esperando verificación de la CA...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] Aviso: no se pudo abrir el puerto 80 directamente ({err}); se validará si el proxy inverso reenvía al puerto {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] Token HTTP-01 registrado; solicitando validación a Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] Dominio verificado; enviando CSR y descargando certificado de confianza ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] Certificado verificado y guardado en ~/.jeikcode/certs/acme/; aplicando escucha HTTPS...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] Iniciando análisis del certificado PEM local personalizado...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] Leyendo y verificando el certificado PEM ({cert}) y la clave ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] Certificado verificado (hosts: {hosts}); recargando escucha HTTPS en caliente...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] Certificado emitido, verificado y persistido correctamente.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] Emisión del certificado detenida por el usuario.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] Reinicio detectado; se interrumpió la emisión anterior. Haz clic en Reintentar.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "La emisión anterior se interrumpió por un reinicio del servicio; haz clic en Reintentar.".into(),
        Msg::RemoteTlsErrStopped => "Emisión detenida. Ajusta la configuración o haz clic en Reintentar.".into(),
        Msg::RemoteTlsErrNoIps => "No se detectó ninguna IP de escucha para emitir el certificado autofirmado LAN.".into(),
        Msg::RemoteTlsErrCancelled => "Cancelado".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "Introduce las rutas completas del certificado y de la clave privada antes de mostrar los enlaces.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "El certificado no incluye ningún dominio/IP SAN ni CN; no se pueden determinar los enlaces.".into(),
        Msg::RemoteTlsErrInvalidDomain => "Introduce un dominio público válido (p. ej., ai.example.com), no una IP ni un campo vacío.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("Tiempo de espera agotado para HTTP-01 en {domain}. Comprueba el DNS y el acceso público al puerto 80.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("Falló la validación ACME para {domain}; revisa el DNS y el puerto 80 y reintenta.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("Error al verificar el certificado guardado: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("Error al leer {path}: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("PEM de certificado o clave inválido: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("Error en la solicitud ACME: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "El certificado autofirmado LAN aún no se ha generado; haz clic en Aplicar.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "No se encontró la clave privada autofirmada LAN.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "Aún no hay ningún dominio configurado.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("Aún no se ha emitido certificado de Let's Encrypt para {domain}; haz clic en Aplicar.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("No se encontró el archivo de clave privada para {domain}.").into(),
        Msg::OnboardingStepHeaderInstallCli => "Paso 3/4 · Instalar CLI".into(),
        Msg::OnboardingInstallCliPrompt =>
            "JeikCode CLI aún no está instalado en el PATH del sistema. ¿Instalar jeikcode como comando del sistema?".into(),
        Msg::OnboardingInstallCliYes => "Sí".into(),
        Msg::OnboardingInstallCliYesHint =>
            "Instalar jeikcode en el PATH para ejecutarlo desde cualquier terminal".into(),
        Msg::OnboardingInstallCliNo => "No".into(),
        Msg::OnboardingInstallCliNoHint => "Omitir por ahora y continuar la configuración".into(),
        Msg::OnboardingInstallCliInstalling => "Instalando JeikCode CLI en el PATH...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI instalado en el PATH: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("No se pudo instalar JeikCode CLI en el PATH: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("Puedes adjuntar hasta {limit} imágenes por solicitud. Puedes aumentar este límite en Configuración del sistema.").into(),
        Msg::StatusBgTasksBadge { count } => format!("{count} tareas en segundo plano").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[promovida {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[servicio {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[entregada al usuario {id}]").into(),
        Msg::SysEventTaskCompleted => "Tarea en segundo plano completada".into(),
        Msg::SysEventTaskFailed => "La tarea en segundo plano falló".into(),
        Msg::SysEventUserTerminated => "Tarea detenida por el usuario".into(),
        Msg::SysEventExternalKilled => "Proceso terminado externamente".into(),
        Msg::SysEventHardTimeout => "Tiempo máximo alcanzado y tarea detenida".into(),
        Msg::SysEventHardTimeoutWarning => "La tarea se acerca al límite de tiempo".into(),
        Msg::SysEventDaemonRestarted => "Tarea inconclusa perdida tras reiniciar el servicio".into(),
        Msg::SysEventProgressPulse => "Comprobación periódica de progreso".into(),
        Msg::SysEventTaskUpdate => "Actualización de tarea en segundo plano".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("Procesos · primer plano {foreground} · segundo plano {background}").into(),
        Msg::TasksPanelMore { count } => format!("… +{count} más · /tasks para ver la lista").into(),
        Msg::CmdDescTasks => "Tareas en segundo plano".into(),
        Msg::CmdDescProcess => "Abrir el inspector de detalles clave del proceso".into(),
        Msg::TasksModalTitle => "Procesos".into(),
        Msg::TasksModalEmpty => "No hay tareas en segundo plano activas".into(),
        Msg::TasksModalHint => "↑/↓ seleccionar · Enter registro · t tomar terminal · k detener · Esc cerrar".into(),
        Msg::TasksLogTitle { id } => format!("Registro de tarea · {id}").into(),
        Msg::TasksLogHint => "↑/↓ desplazar · PgUp/PgDn página · Esc volver".into(),
        Msg::TasksLogMissing => "Archivo de registro no disponible".into(),
        Msg::TasksAttachTitle { id } => format!("Toma de tarea · {id}").into(),
        Msg::TasksAttachHint => "Enter enviar · Esc volver (el proceso sigue)".into(),
        Msg::TasksAttachUnavailable => "La entrada de terminal solo está disponible para tareas PTY en ejecución".into(),
        Msg::TasksPtyAgentControlled => "El agente está tomando este terminal; espera a que el agente te ceda la entrada".into(),
        Msg::TasksAttachInputLabel => "Entrada".into(),
        Msg::Sleeping => "En espera".into(),
        Msg::TasksPtyWaitingBadge => "entrada".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("{count} terminal esperando entrada · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab cambiar · Enter enviar · Shift+Enter salto de línea · Ctrl+Enter/F2 devolver a Agent · Ctrl+C ^C · Ctrl+H ocultar · Esc volver".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab cambiar · Esc/Ctrl+G volver".into(),
        Msg::TasksPtyOwnerChanged => {
            "El control de entrada volvió a la IA antes de enviar; pulsa Esc.".into()
        }
        Msg::TasksPtyExited => "El proceso del terminal ha finalizado.".into(),
        Msg::TasksPtyMaskOn => "oculto".into(),
        Msg::TasksPtyMaskOff => "visible".into(),
        Msg::TasksKillHint { id } => format!("Pulsa k de nuevo para detener {id}").into(),
        Msg::TasksKilled { id } => format!("{id} detenida").into(),
        Msg::TasksKilling { id } => format!("Señal de parada enviada a {id}").into(),
        Msg::TasksKillFailed { id } => format!("No se pudo detener {id}").into(),
        Msg::ProcessModalTitle => "Inspector de proceso".into(),
        Msg::ProcessModalEmpty => "Aún no hay detalles del proceso".into(),
        Msg::ProcessModalHint => "↑/↓ seleccionar · Enter/Espacio plegar · PgUp/PgDn desplazar · Esc cerrar".into(),
        Msg::ProcessKindThinking => "Razonamiento".into(),
        Msg::ProcessKindTool => "Herramienta".into(),
        Msg::ProcessKindEvent => "Evento de tarea".into(),
        Msg::TaskKindPromoted => "primer plano".into(),
        Msg::TaskKindDetached => "segundo plano".into(),
        Msg::TaskKindHandoff => "control del usuario".into(),
        Msg::SystemEventOwnerUser => "Usuario".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("Motivo: {detail}").into(),
        Msg::CacheEstimateMarker => "est.".into(),
        Msg::CmdDescTokens => "Uso del contexto".into(),
        Msg::TokensModalTitle => "Uso de tokens y contexto".into(),
        Msg::TokensModalHint => "↑/↓ desplazar · PgUp/PgDn página · Esc cerrar".into(),
        Msg::WelcomeTipTokens => "ver uso del contexto".into(),
        Msg::WelcomeTipCtrlT => "cambiar la intensidad de razonamiento".into(),
        Msg::WelcomeTipPageKeys => "paginar la lista de tareas".into(),
        Msg::WelcomeTipTaskPageKeys => "paginar la lista de tareas activas".into(),
        Msg::ProviderPanelFieldReasoningEffort => "Intensidad de razonamiento".into(),
        Msg::InitCodeGraphTitle => "Construir grafo de código".into(),
        Msg::InitCodeGraphBody => "Comprueba que el directorio actual no sea una raíz demasiado grande (/root, raíz de C: o un gran directorio con varios proyectos no relacionados), de lo contrario generará mucho ruido y un consumo de rendimiento elevado.".into(),
        Msg::InitCodeGraphConfirm => "Confirmado".into(),
        Msg::InitCodeGraphCancel => "Cancelar".into(),
        Msg::InitCodeGraphBusy => "Inicializando el grafo de código…".into(),
        Msg::InitCodeGraphSuccessTitle => "Grafo de código inicializado".into(),
        Msg::InitCodeGraphSuccessBody => "Se generó el índice .jeikcode/codegraph para el proyecto actual.".into(),
        Msg::InitCodeGraphFailed => "Error al inicializar el grafo de código".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc para cerrar".into(),
        Msg::CmdDescWebui => "Abrir la interfaz web".into(),
        Msg::CmdDescModelAdd => "Gestionar modelos".into(),
        Msg::CmdDescNew => "Iniciar una nueva conversación (borra el chat)".into(),
        Msg::CmdDescSessions => "Ver y cambiar historial de sesiones".into(),
        Msg::CmdDescInit => "Inicializar el grafo de código".into(),
        Msg::CmdDescSetup => "Reinicializar JeikCode".into(),
        Msg::SetupConfirmTitle => "/setup reinicializar".into(),
        Msg::SetupConfirmBody =>
            "Los recursos de configuración predeterminados, prompts y ajustes se volverán a sincronizar con los valores predeterminados, y se recargarán habilidades y comandos.\nEl historial de chats, los registros de sesión, las sesiones del proyecto y la configuración del modelo se conservan y NO se eliminarán.\nTras confirmar, se limpiará la pantalla y volverás a la página de bienvenida. ¿Continuar?".into(),
        Msg::SetupConfirmAccept => "Confirmar restablecimiento".into(),
        Msg::SetupConfirmCancel => "Cancelar".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ Salto de línea: Ctrl+J, Shift/Ctrl+Enter, Alt+Enter pantalla completa\n    Pegar imagen: Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "Prompt de habilidades".into(),
        Msg::CtxLabelMcpPrompt => "Prompt MCP".into(),
        Msg::CliHelpResume => "Reanudar una sesión específica por ID (o \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "Iniciar la interfaz interactiva y enviar un mensaje inicial".into(),
        _ => super::en::en(msg),
    }
}
