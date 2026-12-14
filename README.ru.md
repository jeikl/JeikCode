<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Нативный граф кода · Экстремальный KV-кэш · Кроссплатформенный агент «Все в одном» (TUI / WebUI / Desktop)</h1>
  <p><strong>Нативный граф кода · 98–99% защита KV-кэша · Кроссплатформенный агент (TUI, WebUI, Desktop) · Быстрое самовосстановление</strong></p>
  <p>
    <em>Автономный ИИ-ассистент нового поколения для сложной промышленной разработки ПО — забудьте о раздувании контекста, ошибках инструментов и деградации кэша.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <strong>Русский</strong> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>Официальный сайт и документация</strong></a></p>
</div>

---

## ✨ Ключевые возможности

JeikCode — ИИ-агент для программирования на Rust, созданный для реальных репозиториев. Он объединяет поиск по коду на естественном языке, стабильный кэш промптов и настраиваемую систему инструментов в терминале, на десктопе и в WebUI.

- **CodeExplore** — поиск символов, цепочек вызовов и зависимостей на естественном языке.
- **Стабильный кэш** — сохранение стабильных префиксов промптов для снижения задержки и стоимости токенов.
- **Лёгкие инструменты** — меньше повторной работы и предотвратимых ошибок.
- **Кроссплатформенный контроль** — один агент для TUI, WebUI, десктопа и серверов, с настройкой промптов, инструментов, MCP и Skills.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="Рабочее пространство JeikCode Desktop" />
</p>

## 🚀 Установка и быстрый старт

[👉 **Пользователи в материковом Китае: нажмите здесь для загрузки (официальный сайт и зеркала)**](https://jeikcode.top)

### 1. Установка одной строкой и через AI (рекомендуется)

**Установить через AI (скопируйте промпт вашему AI-ассистенту)**

```text
Помогите пользователю установить JeikCode. Если не уверены, проверьте ОС и архитектуру, спросите, нужен ли Desktop + TUI или только TUI, и дайте свою рекомендацию: https://jeikcode.top/ru/guide/installation.html
```

**Установка одной строкой (автоустановка Desktop + TUI)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Для headless-устройств (боксы, NAS, софт-роутеры) нужен только CLI-бинарник. Подробнее: [Руководство по установке](https://jeikcode.top/ru/guide/installation).

### 2. Ручная установка десктопного приложения

Готовое кроссплатформенное десктопное приложение со встроенным WebUI и автоматической интеграцией `jeikcode` CLI в PATH:

| ОС / архитектура | Установщик | Описание |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Скачать установщик Windows (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | Графический мастер установки |
| **macOS** (Apple Silicon / Intel) | [🍏 **Скачать установщик macOS (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | Поддержка Apple Mac |
| **Linux** (x64: Debian / Ubuntu / универсальный) | [🐧 **Скачать пакет Linux (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | Автономный исполняемый пакет |

> 🍎 **macOS: исправление ошибки «приложение повреждено и не может быть открыто»**:
> Перетащите приложение в `/Applications`, затем выполните в терминале:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Предпросмотр продукта

### CodeExplore

Постройте граф кода прямо из WebUI командой `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Построение графа кода из WebUI" />
</p>

### Эффективность кэша

Проверяйте расход токенов и кэша после каждого запроса.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="Статистика попаданий в кэш JeikCode" />
</p>

---

## 💡 Быстрый старт

Перейдите в каталог любого проекта и запустите:

```bash
cd /path/to/your/project
jeikcode
```

Основные опции CLI:
```bash
# Запуск в указанном каталоге
jeikcode -C /path/to/project

# Открыть WebUI в браузере
jeikcode webui

# Продолжить предыдущую сессию
jeikcode -c

# Автономное выполнение задачи (CI/CD и скрипты)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# Обновление до последней версии одной командой
jeikcode update
```

---

## 📝 История изменений (Changelog)

> Полная история — в [CHANGELOG.md](./CHANGELOG.md) и [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Поддержка и спонсорство

Если JeikCode помогает вашему инженерному процессу, поддержите дальнейшую разработку и поддержку open-source!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 Лицензия

Этот проект использует **JeikCode Commercial Authorization License**. Некоммерческое использование, изменение и распространение разрешены свободно. Любое коммерческое использование требует предварительного письменного разрешения автора. Подробности в [LICENSE](./LICENSE).
