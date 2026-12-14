<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Grafo de Código Nativo · Caché KV Extrema · Agente Todo en Uno Multiplataforma (TUI / WebUI / Desktop)</h1>
  <p><strong>Grafo de Código Nativo · 98–99% Protección de Caché KV · Agente Multiplataforma (TUI, WebUI, Desktop) · Recuperación Ultrarrápida</strong></p>
  <p>
    <em>Agente de programación autónomo con IA de última generación diseñado para ingeniería de software compleja en producción — eliminando el desbordamiento de contexto, bucles de herramientas rotos y la degradación de caché.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <strong>Español</strong> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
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
  <p>⭐ <a href="https://jeikcode.top"><strong>Sitio web oficial y documentación</strong></a></p>
</div>

---

## ✨ Características principales

JeikCode es un agente de programación con IA basado en Rust para repositorios reales. Combina búsqueda de código en lenguaje natural, caché estable de prompts y un sistema de herramientas personalizable en terminal, escritorio y WebUI.

- **CodeExplore**: encuentra símbolos, cadenas de llamadas y dependencias en lenguaje natural.
- **Caché estable**: mantiene estables los prefijos de prompts para reducir latencia y coste de tokens.
- **Herramientas ligeras**: reduce trabajo repetido y errores evitables.
- **Control multiplataforma**: usa el mismo agente en TUI, WebUI, escritorio y servidores sin interfaz, con prompts, herramientas, MCP y Skills personalizables.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="Espacio de trabajo de JeikCode Desktop" />
</p>

## 🚀 Instalación y inicio rápido

[👉 **Usuarios en China continental: haz clic aquí para descargar (Sitio oficial y espejos)**](https://jeikcode.top)

### 1. Instalación en una línea y con IA (recomendada)

**Instalar con IA (copia este prompt a tu asistente de IA)**

```text
Ayuda al usuario a instalar JeikCode. Si tienes dudas, revisa su sistema operativo y arquitectura, pregunta si prefiere Escritorio + TUI o solo TUI, y da tu recomendación: https://jeikcode.top/es/guide/installation.html
```

**Instalación en una línea (Escritorio + TUI automático)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Los dispositivos sin interfaz (cajas, NAS, routers software) solo necesitan el binario CLI. Consulta [Todas las opciones](https://jeikcode.top/es/guide/installation).

### 2. Instalación manual de la aplicación de escritorio

Aplicación de escritorio multiplataforma lista para usar, con WebUI integrada y añadido automático del CLI `jeikcode` al PATH:

| SO / arquitectura | Instalador | Descripción |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Descargar instalador de Windows (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | Asistente gráfico |
| **macOS** (Apple Silicon / Intel) | [🍏 **Descargar instalador de macOS (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | Compatible con Apple Mac |
| **Linux** (x64: Debian / Ubuntu / universal) | [🐧 **Descargar paquete de Linux (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | Paquete autónomo |

> 🍎 **macOS: solución al mensaje «la aplicación está dañada y no se puede abrir»**:
> Arrastra la aplicación a `/Applications` y ejecuta en Terminal:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Vista previa del producto

### CodeExplore

Construye el grafo de código directamente desde WebUI con `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Construir un grafo de código desde WebUI" />
</p>

### Eficiencia de caché

Consulta el consumo de tokens y caché después de cada solicitud.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="Estadísticas de aciertos de caché de JeikCode" />
</p>

---

## 💡 Inicio rápido

Entra en cualquier repositorio de código y ejecuta:

```bash
cd /path/to/your/project
jeikcode
```

Opciones CLI habituales:
```bash
# Iniciar en un directorio concreto
jeikcode -C /path/to/project

# Abrir la WebUI en el navegador
jeikcode webui

# Continuar la sesión anterior
jeikcode -c

# Ejecución autónoma de una tarea (CI/CD y scripts)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# Actualizar a la última versión con un clic
jeikcode update
```

---

## 📝 Registro de cambios (Changelog)

> Historial completo en [CHANGELOG.md](./CHANGELOG.md) y [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Soporte y patrocinio

Si JeikCode mejora tu flujo de trabajo, puedes apoyar el desarrollo continuo y el mantenimiento open source.

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 Licencia

Este proyecto utiliza la **Licencia de Autorización Comercial de JeikCode**. El uso, la modificación y la distribución no comerciales son libres. Cualquier uso comercial requiere autorización escrita previa del autor. Consulta [LICENSE](./LICENSE).
