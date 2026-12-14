# Быстрая установка (одной командой, Десктоп, отдельный бинарник)

JeikCode поставляется в двух вариантах на едином Rust-ядре:

- **Headless / TUI** — единый автономный бинарник `jeikcode` со встроенным WebUI, HTTP API, регистрацией системного сервиса и автообновлением. Оптимально для серверов, NAS, роутеров OpenWrt, микрокомпьютеров и CI.
- **Desktop** — оболочка на базе Tauri для графических систем, открывающая тот же WebUI и добавляющая `jeikcode` в `PATH`.

## Установка одной командой (рекомендуется: автоустановка Десктопа + TUI)

Скрипт установки автоматически определяет ОС и архитектуру CPU, проверяет SHA256 и размер файла и предлагает установку Десктопа или TUI в зависимости от платформы. Выберите подходящий источник:

### 1. Официальный сайт JeikCode (материковый Китай + весь мир, рекомендуется)

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://jeikcode.top/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://jeikcode.top/install.ps1 | iex
```

### 2. Прямой скрипт с GitHub

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 3. Пользовательское зеркало или GitHub-прокси

Достаточно одной переменной `JEIKCODE_MIRROR` (поддерживает префикс GitHub-прокси, шаблон `{url}` или корневое зеркало Releases):

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# С префиксом GitHub-прокси (например, ghfast.top)
curl -fsSL https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://ghfast.top sh

# Или со своим корневым зеркалом Releases
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# С префиксом GitHub-прокси (например, ghfast.top)
$env:JEIKCODE_MIRROR="https://ghfast.top"; irm https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# Или со своим корневым зеркалом Releases
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 4. Неинтерактивная установка (для Agent / CI)

```bash
# Linux / macOS / OpenWrt: -y — выбор по умолчанию для платформы, -n — только TUI
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -y
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y — установка Desktop, -n — только TUI
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -y
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -n
```

## Ручная установка десктопа

Если вы предпочитаете вручную скачать и установить графический пакет для **Windows, macOS или Linux**, перейдите на страницу GitHub Releases:

[Скачать установщик JeikCode Desktop вручную](https://github.com/jeikl/JeikCode/releases/latest)

> Подсказка для macOS при загрузке через браузер: если система сообщает, что приложение повреждено и не может быть открыто, перетащите его в `/Applications` и выполните `xattr -cr "/Applications/JeikCode Desktop.app"`. При установке одной командой выше это выполняется автоматически.

## Отдельный бинарник и сборка из исходников

Релизные артефакты — это **один исполняемый файл на каждую платформу** (`.exe` для Windows, без архивов). Скачайте файл с [GitHub Releases](https://github.com/jeikl/JeikCode/releases), сделайте его исполняемым и поместите в `PATH`.

Сборка из исходного кода (Rust 1.93+, зафиксировано в `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
