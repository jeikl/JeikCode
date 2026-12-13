# Instalación rápida (Terminal, Escritorio, Autónomo)

JeikCode ofrece dos líneas de producto a partir del mismo núcleo en Rust:

- **Headless** — un único binario autónomo `jeikcode` con la WebUI integrada, API HTTP, registro de servicio del sistema y autoactualizador. Es la opción adecuada para cajas, NAS, servidores y CI.
- **Desktop** — una carcasa Tauri para máquinas con interfaz gráfica. Abre la misma WebUI y añade la CLI a `PATH`.

## Descarga de escritorio

La aplicación de escritorio es compatible con **Windows, macOS y Linux**.

[Descargar el instalador de escritorio de JeikCode](https://github.com/jeikl/JeikCode/releases/latest)

> Solución en macOS para «la aplicación está dañada»: arrastra la aplicación a `/Applications` y ejecuta `xattr -cr "/Applications/JeikCode Desktop.app"`.

## Línea de comandos de terminal (Terminal / TUI)

El motor central está escrito en Rust y es compatible con Linux, macOS, Windows y OpenWrt en x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

El instalador detecta tu sistema operativo y arquitectura de CPU, lee el manifiesto de lanzamiento, verifica el SHA256 y el tamaño del archivo e instala un único binario.

## Binario autónomo y compilación desde el código fuente

Los activos de lanzamiento son **un ejecutable por objetivo** (`.exe` en Windows, sin archivo comprimido). Descárgalo desde [GitHub Releases](https://github.com/jeikl/JeikCode/releases), hazlo ejecutable y colócalo en `PATH`.

Para compilar desde el código fuente (Rust 1.93+, fijado por `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```