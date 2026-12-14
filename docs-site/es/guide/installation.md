# Instalación rápida (Script en una línea, Escritorio, Binario independiente)

JeikCode ofrece dos líneas de producto desde el mismo núcleo en Rust:

- **Headless / TUI** — un único binario `jeikcode` autocontenido con WebUI integrada, API HTTP, registro como servicio y autoactualizador. Ideal para servidores, NAS, routers OpenWrt, dispositivos embebidos y CI.
- **Escritorio (Desktop)** — una carcasa Tauri para equipos con entorno gráfico que abre la misma WebUI y añade `jeikcode` al `PATH`.

## Instalación en una línea (Recomendado: Escritorio + TUI automáticos)

El instalador en una línea detecta automáticamente tu sistema operativo y arquitectura de CPU, verifica el SHA256 y el tamaño del archivo, y te guía para instalar Escritorio o TUI según tu plataforma. Elige cualquiera de los tres canales:

### 1. Sitio oficial de JeikCode (China continental + Global, Recomendado)

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://jeikcode.top/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://jeikcode.top/install.ps1 | iex
```

### 2. Script nativo de GitHub

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 3. Espejo o proxy de GitHub personalizado

Solo necesitas `JEIKCODE_MIRROR` (admite prefijo de proxy GitHub, plantilla `{url}` o raíz de espejo Releases):

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# Con prefijo de proxy de GitHub (p. ej. ghfast.top)
curl -fsSL https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://ghfast.top sh

# O con tu propio espejo de Releases
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# Con prefijo de proxy de GitHub (p. ej. ghfast.top)
$env:JEIKCODE_MIRROR="https://ghfast.top"; irm https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# O con tu propio espejo de Releases
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 4. Instalación no interactiva (para Agent / CI)

```bash
# Linux / macOS / OpenWrt: -y acepta el valor predeterminado, -n instala solo TUI
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -y
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y instala Desktop, -n instala solo TUI
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -y
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -n
```

## Instalación manual de escritorio

Si prefieres descargar e instalar manualmente el paquete gráfico para **Windows, macOS o Linux**, obtén el instalador desde GitHub Releases:

[Descargar manualmente JeikCode Desktop](https://github.com/jeikl/JeikCode/releases/latest)

> Consejo en macOS al descargar desde el navegador: si macOS avisa que *«JeikCode Desktop.app está dañado y no se puede abrir»*, arrastra la aplicación a `/Applications` y ejecuta `xattr -cr "/Applications/JeikCode Desktop.app"`. El instalador en una línea lo resuelve automáticamente.

## Binario independiente y compilación desde código fuente

Los artefactos publicados son **un ejecutable por destino** (`.exe` en Windows, sin comprimir). Descárgalo desde [GitHub Releases](https://github.com/jeikl/JeikCode/releases), dale permisos de ejecución y colócalo en tu `PATH`.

Compilar desde el código fuente (Rust 1.93+, fijado por `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
