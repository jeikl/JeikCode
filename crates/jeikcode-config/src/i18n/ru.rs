use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn ru(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "Текущая сессия открыта для общего доступа (синхронизация с браузером)".into(),
        Msg::SessionModelRequired => "Модель не настроена: используйте /model или /provider для добавления перед началом диалога.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 Обнаружены изменения конфигурации по умолчанию (пользовательские модели, выбор модели и уровни защищены):\n   Элементы MCP / skills по умолчанию не отмечены. Нажмите Space, чтобы выбрать их для перезаписи.\n   Файлы или каталоги для обновления (↑/↓ выбор, [Space] отметить/снять, [d] показать diff, [a] выбрать все, [Enter] применить, [ESC] пропустить):\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("Источник: {source} → Цель (создать): {target}").into(),
            super::ConfigSyncChange::Modified => format!("Источник: {source} → Цель (перезаписать): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("Цель (удалить/перенести): {target}").into(),
        },
        Msg::ServerNoServices => "Службы JeikCode не установлены.".into(),
        Msg::WelcomeBannerLine1 => "Добро пожаловать в JeikCode — ваш ИИ-ассистент в терминале".into(),
        Msg::WelcomeBannerLine2 => "Введите вопрос или задачу для начала диалога. Введите / для списка команд.".into(),
        Msg::WelcomeOptionConfigureManually => "Настроить вручную".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "Указать API-ключ и адрес эндпоинта".into(),
        Msg::WelcomeOptionSkip => "Пропустить".into(),
        Msg::WelcomeOptionSkipHint => "Перейти в чат, настроить позже".into(),
        Msg::WelcomeTipsHeading => "С чего начать:".into(),
        Msg::WelcomeTipModel => "Переключить текущую модель".into(),
        Msg::WelcomeTipProvider => "управлять провайдерами".into(),
        Msg::WelcomeTipModels => "управлять моделями".into(),
        Msg::WelcomeTipResume => "Просмотр истории сессий".into(),
        Msg::WelcomeTipSkills => "Список доступных навыков".into(),
        Msg::WelcomeTipPlugin => "Управление плагинами и каталогами".into(),
        Msg::WelcomeTipWebui => "Открыть веб-интерфейс".into(),
        Msg::WelcomeTipMcp => "Проверить статус MCP-серверов".into(),
        Msg::WelcomeTipPlan => "Режим планирования (Plan)".into(),
        Msg::WelcomeTipSession => "Начать новую сессию".into(),
        Msg::WelcomeTipGoal => "Режим выполнения цели".into(),
        Msg::WelcomeTipInit => "Инициализировать конфигурацию проекта".into(),
        Msg::WelcomeTipLanguage => "Сменить язык".into(),
        Msg::ProviderPanelTabAccounts => "Провайдеры".into(),
        Msg::ProviderPanelTabModels => "Модели".into(),
        Msg::ProviderPanelEmptyAccounts => "(Нет провайдеров — нажмите Ctrl+A для добавления)".into(),
        Msg::ProviderPanelTabEndpoints => "Конечные точки".into(),
        Msg::ProviderPanelAddEndpointRow => "+ Добавить конечную точку".into(),
        Msg::ProviderPanelEndpointsHint => "Enter по умолч. · Ctrl+A добавить · Ctrl+E изменить · Ctrl+Dx2 удалить · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter по умолч. · Ctrl+A добавить · Ctrl+E изменить · Ctrl+Dx2 удалить · Tab все · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[Добавить конечную точку]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[Изменить конечную точку {id}]").into(),
        Msg::ProviderPanelEndpointFormHint => "Space перекл. · Ctrl+S сохранить · Esc назад".into(),
        Msg::ProviderPanelEndpointSaved => "Конечная точка сохранена.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "(Провайдеры не найдены)".into(),
        Msg::ProviderPanelEmptyModels => "(Нет моделей — нажмите Ctrl+A для добавления)".into(),
        Msg::ProviderPanelNoMatchingModels => "(Модели не найдены)".into(),
        Msg::ProviderPanelLegacyBadge => "устар.".into(),
        Msg::ProviderPanelDefaultBadge => "по умолч.".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count} мод.").into(),
        Msg::ProviderPanelAddModelRow => "+ Добавить модель".into(),
        Msg::ProviderPanelAddProviderRow => "+ Добавить кастомного провайдера".into(),
        Msg::ProviderPanelCustomProvider => "Кастомный провайдер".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A добавить · Enter/Ctrl+E изменить · Ctrl+Dx2 удалить · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter по умолч. · Ctrl+A добавить · Ctrl+E изменить · Ctrl+Dx2 удалить · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter по умолч. · Ctrl+A добавить · Ctrl+E изменить · Ctrl+Dx2 удалить · Tab все · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("Модель \"{model}\" сохранена.").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "Изображения отправляются напрямую в эту модель. Отключите ввод изображений для использования VL.".into()
        }
        Msg::ProviderPanelAddTitle => "[Добавить провайдера]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[Изменить провайдера {account}]").into(),
        Msg::ProviderPanelAddModelTitle => "[Добавить модель]".into(),
        Msg::ProviderPanelEditModelTitle => "[Изменить модель]".into(),
        Msg::ProviderPanelFieldVendor => "Провайдер".into(),
        Msg::ProviderPanelFieldProvider => "Провайдер".into(),
        Msg::ProviderPanelFieldAccount => "Провайдер".into(),
        Msg::ProviderPanelFieldEndpoint => "Конечная точка".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("Конечные точки ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count} конечных точек").into(),
        Msg::ProviderPanelEndpointFullUrl => "Свой URL".into(),
        Msg::ProviderPanelSaveButton => "Сохранить".into(),
        Msg::ProviderPanelFieldName => "Имя".into(),
        Msg::ProviderPanelFieldProtocol => "Протокол".into(),
        Msg::ProviderPanelRequired => "(обязательно)".into(),
        Msg::ProviderPanelLocked => "(заблокировано)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "API-ключ".into(),
        Msg::ProviderPanelFieldModel => "Модель".into(),
        Msg::ProviderPanelFieldWindow => "Контекстное окно".into(),
        Msg::ProviderPanelFieldMaxTokens => "Максимальный вывод".into(),
        Msg::ProviderPanelRecommended => "Рекомендация".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "Заявление поставщика".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "Консенсус каталога".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "Вывод по названию".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "Не обнаружено".into(),
        Msg::ProviderPanelFieldSupportsVision => "Изображения".into(),
        Msg::ProviderPanelVisionYes => "Да [✓]".into(),
        Msg::ProviderPanelVisionNo => "Нет [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "Поддержка видео?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "Поддержка аудио?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "Поддержка документов и мультимедиа?".into(),
        Msg::ProviderPanelFieldReasoningModel => "Модель рассуждений".into(),
        Msg::ProviderPanelFieldReasoningHistory => "История рассуждений".into(),
        Msg::ProviderPanelReasoningYes => "Да [✓]".into(),
        Msg::ProviderPanelReasoningNo => "Нет [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "Сделать по умолчанию".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "Выберите провайдера".into(),
        Msg::ProviderPanelPickAccountTitle => "Выберите провайдера".into(),
        Msg::ProviderPanelPickEndpointTitle => "Выберите конечную точку".into(),
        Msg::ProviderPanelSelectHint => "Enter подтвердить · Esc назад".into(),
        Msg::ProviderPanelEnterSearch => "Enter поиск".into(),
        Msg::ProviderPanelNoMatches => "Совпадений не найдено".into(),
        Msg::ProviderPanelEnvHint { env } => format!("пусто использует ${env}").into(),
        Msg::ProviderPanelDefaultValue => "авто-рекомендация".into(),
        Msg::ProviderPanelKeepOriginal => "оставьте пустым для сохранения значения".into(),
        Msg::ProviderPanelProviderFormHint => "Space перекл. · Esc назад".into(),
        Msg::ProviderPanelAccountFormHint => "Esc назад".into(),
        Msg::ProviderPanelAddAccountHint => "Space перекл. · Ctrl+N добавить · Ctrl+D удалить · Ctrl+S сохранить · Esc назад".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space перекл. · Ctrl+S сохранить · Esc назад".into(),
        Msg::ProviderPanelEditAccountHint => "Space перекл. · Ctrl+N добавить · Ctrl+D удалить · Ctrl+S сохранить · Esc назад".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(провайдер ещё не настроен)".into(),
        Msg::ProviderPanelModelFormHint => "Space перекл. · Ctrl+S сохранить · Esc назад".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "Модели провайдера".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "загрузка…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n} мод.").into(),
        Msg::ProviderPanelUpstreamEmpty => "Список моделей пуст — введите ID вручную".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("Ошибка получения списка ({error}) — введите ID вручную").into(),
        Msg::ProviderPanelUpstreamNoUrl => "Нет адреса эндпоинта — введите ID вручную".into(),
        Msg::ModelPickerTitle => "Выбор модели".into(),
        Msg::ModelPickerSearchPlaceholder => "Поиск по модели, провайдеру или типу…".into(),
        Msg::ModelsManagerTitle => "Управление моделями".into(),
        Msg::ModelsManagerHint => "Enter изменить · Ctrl+A добавить · Ctrl+D удалить · Esc назад".into(),
        Msg::ModelsAddNewRow => "+ Добавить новую модель".into(),
        Msg::ModelsDeleteConfirmTitle => "Удалить модель".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("Удалить {provider} · {model}?").into(),
        Msg::ModelsDeleteConfirmYes => "Удалить".into(),
        Msg::ModelsDeleteConfirmNo => "Отмена".into(),
        Msg::ModelPickerNoModelsConfigured => "(модели не настроены — добавьте через /provider)".into(),
        Msg::ModelPickerNoModelsMatch => "(нет совпадений)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(нет моделей по запросу \"{query}\" — Backspace для очистки)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  Переключено на {provider} · {model} для текущей сессии\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  Переключено на {provider} · {model} и установлено по умолчанию\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ Язык изменён на {label} ({locale})\n").into(),
        Msg::CmdDescHelp => "Показать справку и доступные команды".into(),
        Msg::CmdDescModel => "Сменить модель".into(),
        Msg::CmdDescProvider => "Добавить провайдера".into(),
        Msg::CmdDescQuit => "Выйти из JeikCode".into(),
        Msg::StreamStalled => "нажмите esc для отмены".into(),
        Msg::CompactNothingShort => "(нечего сжимать — разговор короткий)\n".into(),
        Msg::CompactStarting => "(сжатие с помощью LLM-сводки...)\n".into(),
        Msg::CompactInterrupted => "(сжатие прервано — coding runtime изменился или остановлен)\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("Окно контекста целевой модели ({window}) слишком мало для системных инструкций, определений инструментов и накладных расходов сводки (~{overhead}). Автосжатие приостановлено; увеличьте окно, выберите более крупную модель или начните новый сеанс.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("Сжатие выполнено предыдущей моделью ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "Нельзя сжимать при активной live-синхронизации; сначала выполните /sync off".into(),
        Msg::CompactUnavailableDuringResync => "Нельзя сжимать, пока локальный runtime не восстановит последний синхронизированный диалог".into(),
        Msg::LocalRuntimeRestorePending => "Локальный runtime восстанавливает синхронизированный диалог; подождите".into(),
        Msg::LocalRuntimeRestoreTimedOut => "Восстановление локального runtime истекло по времени; Live-синхронизация восстановлена".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("(нечего сжимать — экономии токенов не будет: {} → {})\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("(сжато — удалено {} сообщений, {} → {} tokens)\n", messages, before, after).into(),
        Msg::Compacting => "Сжатие…".into(),
        Msg::CompactingSlow => "Сжатие… (медленно)".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("Сжато · {} сообщ. суммировано · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("Вывод инструментов свёрнут · сэкономлено ~{} tok", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("Вывод инструментов свёрнут ({}) · сэкономлено ~{} tok", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "холодный кэш простаивает — бесплатное сворачивание",
            CompactFoldReason::PrecomputeUnavailable =>
                "предсжатие не удалось, запущено техническое сворачивание",
            CompactFoldReason::MaxWatermark =>
                "достигнут максимальный уровень — аварийное техническое сворачивание",
            CompactFoldReason::ColdWatermark =>
                "холодный кэш достиг уровня — техническое сворачивание",
            CompactFoldReason::Threshold =>
                "достигнут порог сжатия — техническое сворачивание",
            CompactFoldReason::Suppressed =>
                "суммирование подавлено — используется техническое сворачивание",
            CompactFoldReason::SummaryFailed =>
                "суммирование не удалось — откат к сворачиванию вывода инструментов",
            CompactFoldReason::SummaryTimedOut =>
                "тайм-аут суммирования — откат к сворачиванию вывода инструментов",
            CompactFoldReason::ManualFallback =>
                "при ручном сжатии нечего суммировать — откат к сворачиванию вывода инструментов",
            CompactFoldReason::OverflowFold =>
                "переполнение контекста — аварийное сворачивание вывода инструментов",
            CompactFoldReason::OverflowTruncate =>
                "переполнение контекста — обрезка слишком длинных сообщений",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("Модель вернула пустой ответ, повтор через {wait}с ({attempt}/{max})…")
        } else {
            format!("Модель вернула пустой ответ, повторная попытка ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("Модель вернула только размышления, повтор через {wait}с ({attempt}/{max})…")
        } else {
            format!("Модель вернула только размышления, повторная попытка ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("Некорректный формат ответа, повтор через {wait}с ({attempt}/{max})…")
        } else {
            format!("Некорректный формат ответа, повторная попытка ({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("Высокая задержка модели: нет ответа в течение {secs}с, повтор ({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("Ошибка API {reason}, повтор через {wait}с ({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "Запрос ~{estimate_k}K tokens достиг порога контекста (окно ~{window_k}K − запас {buffer_k}K): сократите ввод или выберите модель с большим окном."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("Переполнение контекста на раунде {round} (попытка {attempt}); выполняется сжатие и повтор").into(),
        Msg::AgentReasoningCompatFallback =>
            "Текущая модель отклонила историю рассуждений от другой модели; исключаем несовместимые блоки и повторяем запрос".into(),
        Msg::AgentReasoningCompatRecovered =>
            "Запрос восстановлен после изоляции несовместимых рассуждений для этой модели (исходная история сохранена)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("Тайм-аут простоя потока — переподключение ({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "Ответ обрезан по лимиту длины: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("Неподдерживаемая версия снимка {version} (поддерживается {supported}); запуск с пустой сессией").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("Слишком высокая задержка модели, попробуйте позже ({retries} попыток подряд без первого токена за {secs}с)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("Модель {max} раз подряд вернула нечитаемый ответ (временный сбой сервера). Можно повторить сразу или позже.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("Модель {max} раз подряд вернула только размышления без текста и вызовов инструментов. Запрос превышает контекстное окно — сократите ввод или выполните /compact.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("Модель {max} раз подряд вернула только размышления без текста и вызовов инструментов. Текущий запрос ~{prompt_k}K tokens близок к лимиту окна (~{window_k}K); выполните /compact или сократите ввод.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("Модель {max} раз подряд вернула только размышления без текста и вызовов инструментов. Можно повторить сразу или позже.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("Модель {max} раз подряд вернула пустой ответ. Запрос превышает контекстное окно — сократите ввод или выполните /compact.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("Модель {max} раз подряд вернула пустой ответ. Текущий запрос ~{prompt_k}K tokens близок к лимиту окна (~{window_k}K); выполните /compact или сократите ввод.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("Модель {max} раз подряд вернула пустой ответ (временный сбой сервера, не связанный с длиной контекста). Можно повторить сразу или позже.").into(),
        Msg::AgentStatusRateLimited => "Превышен лимит частоты запросов или исчерпана квота".into(),
        Msg::AgentStatusUpstreamUnavailable => "Вышестоящий сервис временно недоступен".into(),
        Msg::AgentStatusResponseTimeout => "Время ожидания ответа модели истекло".into(),
        Msg::AgentStatusConnectionFailed => "Сбой сетевого подключения".into(),
        Msg::AgentStatusInsufficientBalance => "Недостаточно средств на счёте".into(),
        Msg::AgentStatusUnauthorized => "Ключ API не авторизован или истёк".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("Сетевое соединение прервано: удалённый узел закрыл или сбросил соединение, не удалось переподключиться за {attempts} попыток. Можно повторить.").into(),
        Msg::StreamReadPartialResponse =>
            "Ответ прерван: безопасная часть ответа сохранена, можно продолжить.".into(),
        Msg::StreamReadInterrupted =>
            "Сетевое соединение прервано: удалённый узел закрыл или сбросил соединение. Можно повторить.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("Соединение прервано, выполняется автоматическое переподключение (до {max} попыток), текущий вывод сохранён…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("Соединение прервано, текущий вывод сохранён, повтор {attempt}/{max}").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("Поток завис по тайм-ауту, текущий вывод сохранён, повтор {attempt}/{max}")
        } else {
            format!("Поток завис по тайм-ауту, повтор {attempt}/{max}")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("Сетевое соединение прервано, текущий вывод сохранён, повтор {attempt}/{max}")
        } else {
            format!("Сетевое соединение прервано, повтор {attempt}/{max}")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("Соединение восстановлено после {attempts} повторов, продолжаем").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "Ответ потока по-прежнему превышает тайм-аут после автоматических переподключений; ход завершён".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("Сработало ограничение частоты, автоповтор через {secs}с…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "Достигнут лимит запросов, выполнение приостановлено; дождитесь сброса или переключите модель".into()
        } else {
            format!("Приостановлено из-за лимита запросов: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "Тайм-аут потока после частичного ответа; полученная часть сохранена, можно продолжить.".into(),
        Msg::StreamReadResetHint =>
            "Эта ошибка часто возникает в корпоративных сетях или при использовании прокси; проверьте настройки прокси, VPN и брандмауэра.".into(),
        Msg::StreamReadDetailsPrefix => "Подробности: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "Возможный цикл повторов: обнаружен повторяющийся шаблон вывода и вызовов инструментов; модели предложено сменить курс перед остановкой хода.".into()
        } else {
            "Возможный цикл повторов: обнаружен повторяющийся шаблон вывода и вызовов инструментов; модели предложено сменить курс.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("остановлено: модель воспроизводила один и тот же шаблон рассуждений, текста и вызовов инструментов {rounds} раундов подряд").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("возможен цикл инструментов: один и тот же вызов или пакет только для чтения вернул одинаковый результат {threshold} раз(а); модели предложено сменить курс").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("обнаружен цикл инструментов: один и тот же вызов или пакет только для чтения вернул одинаковый результат {threshold} раз(а); остановка до следующего запроса").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("остановлено: модель повторяла один и тот же шаблон вызовов инструментов {rounds} раундов подряд").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("Достигнут лимит раундов ({cap}); вызовы инструментов остановлены для подведения итогов и следующих шагов.").into(),
        Msg::ProviderStepType => {
            "Тип? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "Тип? [{current}] (chat-completions / responses / anthropic / gemini, пусто — без изменений)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "Неизвестный тип. Выберите chat-completions / responses / anthropic / gemini.".into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "Неизвестный тип. Выберите chat-completions / responses / anthropic / gemini или оставьте пустым."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(домен не указан)".into(),
        Msg::RemoteTlsEmptyPath => "(путь не указан)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] Инициализация выпуска самоподписанного сертификата для LAN...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] Подготовка локального корневого CA и SAN-адресов LAN ({ips})...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] Серверный сертификат ECDSA P-256 выпущен и сохранён в ~/.jeikcode/certs/self-signed/.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] Сертификат и ключ проверены; горячая перезагрузка HTTPS...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Инициализация выпуска доменного сертификата Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Запрос каталога Let's Encrypt ACME и регистрация аккаунта без email ({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] Запущен временный HTTP-01 обработчик на порту 80; ожидание проверки CA...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] Примечание: не удалось занять порт 80 напрямую ({err}); проверка возможна через обратный прокси на порт {port}...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] Токен HTTP-01 зарегистрирован, отправлен запрос проверки в Let's Encrypt...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] Домен подтверждён; отправка CSR и загрузка доверенного сертификата ({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] Сертификат проверен и сохранён в ~/.jeikcode/certs/acme/; применение HTTPS...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] Инициализация разбора локального пользовательского сертификата...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] Чтение и проверка PEM-сертификата ({cert}) и ключа ({key})...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] Сертификат проверен (хосты: {hosts}); горячая перезагрузка HTTPS...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] Сертификат успешно выпущен, проверен и применён.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] Выпуск сертификата остановлен пользователем.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] Обнаружен перезапуск службы; предыдущий выпуск прерван. Нажмите Повторить.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "Предыдущий выпуск сертификата прерван из-за перезапуска службы; нажмите Повторить.".into(),
        Msg::RemoteTlsErrStopped => "Выпуск сертификата остановлен. Измените настройки или нажмите Повторить.".into(),
        Msg::RemoteTlsErrNoIps => "Не найдены доступные IP-адреса прослушивания для выпуска LAN-сертификата.".into(),
        Msg::RemoteTlsErrCancelled => "Отменено".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "Укажите пути к файлам сертификата и закрытого ключа перед отображением ссылок.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "В сертификате отсутствуют SAN-домены/IP и CN; невозможно определить ссылки доступа.".into(),
        Msg::RemoteTlsErrInvalidDomain => "Введите корректный публичный домен (например ai.example.com); IP-адрес и пустое значение недопустимы.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("Превышено время ожидания HTTP-01 для {domain}. Проверьте DNS и доступность порта 80 извне.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("Ошибка проверки ACME для {domain}; проверьте DNS и доступность порта 80 и повторите попытку.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("Ошибка проверки сохранённого сертификата: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("Не удалось прочитать файл {path}: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("Недопустимый PEM сертификата или ключа: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("Ошибка запроса ACME: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "Самоподписанный LAN-сертификат ещё не создан; нажмите «Применить».".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "Не найден файл закрытого ключа LAN-сертификата.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "Домен ещё не настроен.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("Сертификат Let's Encrypt для {domain} ещё не выпущен; нажмите «Применить».").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("Не найден файл закрытого ключа для домена {domain}.").into(),
        Msg::OnboardingStepHeaderInstallCli => "Шаг 3/4 · Установка CLI".into(),
        Msg::OnboardingInstallCliPrompt =>
            "JeikCode CLI ещё не добавлен в системный PATH. Установить jeikcode как системную команду?".into(),
        Msg::OnboardingInstallCliYes => "Да".into(),
        Msg::OnboardingInstallCliYesHint =>
            "Установить jeikcode в PATH для запуска из любого терминала".into(),
        Msg::OnboardingInstallCliNo => "Нет".into(),
        Msg::OnboardingInstallCliNoHint => "Пропустить сейчас и продолжить настройку".into(),
        Msg::OnboardingInstallCliInstalling => "Установка JeikCode CLI в PATH...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI установлен в PATH: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("Не удалось установить JeikCode CLI в PATH: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("К одному запросу можно прикрепить не более {limit} изображений. Лимит можно увеличить в настройках системы.").into(),
        Msg::StatusBgTasksBadge { count } => format!("Фоновых задач: {count}").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[в фоне {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[фоновая служба {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[передано пользователю {id}]").into(),
        Msg::SysEventTaskCompleted => "Фоновая задача завершена".into(),
        Msg::SysEventTaskFailed => "Ошибка фоновой задачи".into(),
        Msg::SysEventUserTerminated => "Задача остановлена пользователем".into(),
        Msg::SysEventExternalKilled => "Фоновый процесс завершён внешним сигналом".into(),
        Msg::SysEventHardTimeout => "Превышен жёсткий лимит времени, задача остановлена".into(),
        Msg::SysEventHardTimeoutWarning => "Задача приближается к жёсткому лимиту времени".into(),
        Msg::SysEventDaemonRestarted => "Незавершённая задача утрачена после перезапуска службы".into(),
        Msg::SysEventProgressPulse => "Периодическая проверка прогресса".into(),
        Msg::SysEventTaskUpdate => "Обновление фоновой задачи".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("Процессы · передний план {foreground} · фон {background}").into(),
        Msg::TasksPanelMore { count } => format!("… ещё {count} · /tasks — список процессов").into(),
        Msg::CmdDescTasks => "Фоновые задачи".into(),
        Msg::CmdDescProcess => "Открыть просмотр ключевых деталей процесса".into(),
        Msg::TasksModalTitle => "Процессы".into(),
        Msg::TasksModalEmpty => "Нет активных фоновых задач".into(),
        Msg::TasksModalHint => "↑/↓ выбор · Enter журнал · t захват терминала · k остановить · Esc закрыть".into(),
        Msg::TasksLogTitle { id } => format!("Журнал задачи · {id}").into(),
        Msg::TasksLogHint => "↑/↓ прокрутка · PgUp/PgDn страница · Esc назад".into(),
        Msg::TasksLogMissing => "Файл журнала недоступен".into(),
        Msg::TasksAttachTitle { id } => format!("Приём задачи · {id}").into(),
        Msg::TasksAttachHint => "Enter отправить · Esc назад (процесс продолжает работу)".into(),
        Msg::TasksAttachUnavailable => "Ввод в терминал доступен только для запущенных PTY-задач".into(),
        Msg::TasksPtyAgentControlled => "Агент принимает этот терминал; дождитесь, пока агент передаст вам ввод".into(),
        Msg::TasksAttachInputLabel => "Ввод".into(),
        Msg::Sleeping => "Спящий режим".into(),
        Msg::TasksPtyWaitingBadge => "ждёт ввода".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("Терминалов ждёт ввода: {count} · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab переключить · Enter отправить · Shift+Enter перенос строки · Ctrl+Enter/F2 вернуть Agent · Ctrl+C ^C · Ctrl+H скрыть · Esc назад"
                .into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab переключить · Esc/Ctrl+G назад".into(),
        Msg::TasksPtyOwnerChanged => {
            "Управление вводом вернулось к ИИ до отправки; нажмите Esc.".into()
        }
        Msg::TasksPtyExited => "Процесс терминала завершился.".into(),
        Msg::TasksPtyMaskOn => "скрыто".into(),
        Msg::TasksPtyMaskOff => "открыто".into(),
        Msg::TasksKillHint { id } => format!("Нажмите k ещё раз, чтобы остановить {id}").into(),
        Msg::TasksKilled { id } => format!("Задача {id} остановлена").into(),
        Msg::TasksKilling { id } => format!("Сигнал остановки отправлен задаче {id}").into(),
        Msg::TasksKillFailed { id } => format!("Не удалось остановить {id}").into(),
        Msg::ProcessModalTitle => "Просмотр процесса".into(),
        Msg::ProcessModalEmpty => "Деталей процесса пока нет".into(),
        Msg::ProcessModalHint => "↑/↓ выбор · Enter/Пробел свернуть · PgUp/PgDn прокрутка · Esc закрыть".into(),
        Msg::ProcessKindThinking => "Размышление".into(),
        Msg::ProcessKindTool => "Инструмент".into(),
        Msg::ProcessKindEvent => "Событие задачи".into(),
        Msg::TaskKindPromoted => "передний план".into(),
        Msg::TaskKindDetached => "фон".into(),
        Msg::TaskKindHandoff => "передача пользователю".into(),
        Msg::SystemEventOwnerUser => "Пользователь".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("Причина: {detail}").into(),
        Msg::CacheEstimateMarker => "оценка".into(),
        Msg::CmdDescTokens => "Использование контекста".into(),
        Msg::TokensModalTitle => "Использование токенов и контекста".into(),
        Msg::TokensModalHint => "↑/↓ прокрутка · PgUp/PgDn страница · Esc закрыть".into(),
        Msg::WelcomeTipTokens => "Просмотр использования контекста".into(),
        Msg::WelcomeTipCtrlT => "Переключить интенсивность мышления".into(),
        Msg::WelcomeTipPageKeys => "Листать список задач".into(),
        Msg::WelcomeTipTaskPageKeys => "Листать список активных задач".into(),
        Msg::ProviderPanelFieldReasoningEffort => "Глубина размышлений".into(),
        Msg::InitCodeGraphTitle => "Построение графа кода".into(),
        Msg::InitCodeGraphBody => "Убедитесь, что текущий каталог не является огромным корневым каталогом (/root, корень диска C: или большой каталог со множеством несвязанных проектов), иначе это вызовет сильную зашумленность и нагрузку.".into(),
        Msg::InitCodeGraphConfirm => "Подтверждено".into(),
        Msg::InitCodeGraphCancel => "Отмена".into(),
        Msg::InitCodeGraphBusy => "Инициализация графа кода…".into(),
        Msg::InitCodeGraphSuccessTitle => "Граф кода успешно инициализирован".into(),
        Msg::InitCodeGraphSuccessBody => "Индекс .jeikcode/codegraph создан для текущего проекта.".into(),
        Msg::InitCodeGraphFailed => "Не удалось инициализировать граф кода".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc — закрыть".into(),
        Msg::CmdDescWebui => "Открыть веб-интерфейс".into(),
        Msg::CmdDescModelAdd => "Управление моделями".into(),
        Msg::CmdDescNew => "Начать новый диалог (очистить переписку)".into(),
        Msg::CmdDescSessions => "Просмотр и переключение истории сессий".into(),
        Msg::CmdDescInit => "Инициализировать граф кода".into(),
        Msg::CmdDescSetup => "Повторно инициализировать JeikCode".into(),
        Msg::SetupConfirmTitle => "/setup повторная инициализация".into(),
        Msg::SetupConfirmBody =>
            "Ресурсы конфигурации по умолчанию, промпты и параметры будут повторно синхронизированы со значениями по умолчанию, а навыки и команды перезагружены.\nИстория чата, записи сессий, записи сессий проекта и настройки модели сохраняются и НЕ удаляются.\nПосле подтверждения экран очистится и откроется приветственная страница. Продолжить?".into(),
        Msg::SetupConfirmAccept => "Подтвердить сброс".into(),
        Msg::SetupConfirmCancel => "Отмена".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ Перенос строки: Ctrl+J, Shift/Ctrl+Enter, Alt+Enter полный экран\n    Вставить изображение: Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "Промпт навыков".into(),
        Msg::CtxLabelMcpPrompt => "Промпт MCP".into(),
        Msg::CliHelpResume => "Возобновить указанный сеанс по ID (или \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "Запустить интерактивный интерфейс и отправить начальный запрос".into(),
        _ => super::en::en(msg),
    }
}
