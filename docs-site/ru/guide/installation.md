# Быстрая установка (терминал, ПК, автономный бинарный файл)

JeikCode поставляется в двух редакциях на базе одного ядра Rust:

- **Headless** — единый автономный бинарный файл `jeikcode` со встроенным WebUI, HTTP API, регистрацией системной службы и механизмом самообновления. Оптимальный выбор для ТВ-приставок, NAS, серверов и CI.
- **Desktop** — оболочка Tauri для систем с графическим интерфейсом. Она открывает тот же WebUI и добавляет CLI в `PATH`.

## Загрузка версии для ПК

Десктопное приложение поддерживает **Windows, macOS и Linux**.

[Скачать установщик JeikCode для ПК](https://github.com/jeikl/JeikCode/releases/latest)

> Исправление ошибки «приложение повреждено» на macOS: перетащите приложение в `/Applications`, затем выполните `xattr -cr "/Applications/JeikCode Desktop.app"`.

## Командная строка терминала (Terminal / TUI)

Ядро написано на Rust и поддерживает Linux, macOS, Windows и OpenWrt на архитектурах x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Установщик автоматически определяет ОС и архитектуру процессора, считывает манифест релиза, проверяет SHA256 и размер файла и устанавливает единый бинарный файл.

## Автономный бинарный файл и сборка из исходников

Артефакты релиза представляют собой **один исполняемый файл на платформу** (`.exe` на Windows, без архива). Скачайте нужный файл со страницы [GitHub Releases](https://github.com/jeikl/JeikCode/releases), сделайте его исполняемым и поместите в каталог из `PATH`.

Для сборки из исходного кода (требуется Rust 1.93+, зафиксированный в `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
