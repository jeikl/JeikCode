# Настройка моделей

JeikCode разделяет **учётные записи провайдеров (`provider_accounts`)** и **профили моделей (`models`)**, поддерживая официальные API крупнейших поставщиков LLM, прокси-шлюзы и локальные OpenAI-совместимые среды инференса (такие как vLLM и LM Studio).

---

## 1. Поддерживаемые протоколы провайдеров

JeikCode нативно поддерживает следующие протоколы взаимодействия с внешними LLM:

- `chat-completions`: API и прокси-шлюзы, совместимые с OpenAI Chat Completions
- `responses`: нативный потоковый протокол OpenAI Responses
- `anthropic`: нативный протокол Messages для Anthropic Claude
- `gemini`: нативный протокол Google Gemini

---

## 2. Базовый шаблон TOML-конфигурации моделей

Настройте учётные записи провайдеров и модели в `~/.jeikcode/config.toml`:

```toml
# =============================================================================
# 1. Учётные записи провайдеров [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Встроенные пресеты: deepseek, openai, anthropic, zhipu и др.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # Предустановленные URL встроены; при необходимости переопределите здесь

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # Протокол OpenAI Chat Completions
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Профили моделей [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # Фактический идентификатор модели у провайдера
context_window = 1000000                   # Лимит контекстного окна в токенах (DeepSeek V4 поддерживает 1M)
max_tokens = 384000                        # Максимальное число токенов ответа
reasoning_model = true                     # Пометить как модель с рассуждением/мышлением
reasoning_history = "include"              # Стратегия передачи рассуждений: "include" | "exclude"
reasoning_effort = "max"                   # Бюджет рассуждения по умолчанию: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Быстрое переключение уровней по Ctrl+T в терминале
image_input = true                         # Включить прямой мультимодальный ввод изображений
```

---

## 3. Управление через интерактивный терминал

В интерактивном терминале не обязательно каждый раз редактировать файлы вручную — управлять моделями и ключами можно с помощью слэш-команд:

### Переключение активной модели (`/model`)

```text
/model
```

Открывает интерактивное меню со списком настроенных моделей и текущей активной основной моделью. Используйте клавиши со стрелками для быстрого переключения.

### Настройка провайдеров и API-ключей (`/provider`)

```text
/provider
```

Позволяет в интерактивном режиме добавить или отредактировать учётные записи провайдеров (DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter и др.) и сохранить API-ключ в конфигурацию.

---

## 4. Переменные окружения

Вы также можете задавать API-ключи через переменные окружения. JeikCode считывает их при запуске:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI или совместимый шлюз
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# Текущая сессия терминала
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# Постоянная пользовательская переменная окружения
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. Резервный препроцессор изображений (`vision_preprocessor_provider`)

Если ваша активная основная модель предназначена только для текста, но вам нужно прикреплять скриншоты или макеты интерфейса:

```toml
# Профиль модели для предварительной обработки и анализа прикреплённых изображений
vision_preprocessor_provider = "custom/claude-sonnet"
```

Агент автоматически направит прикреплённые изображения сначала в эту модель с поддержкой зрения, преобразовав макеты UI и трассировки стека в структурированные описания перед передачей основной модели.
