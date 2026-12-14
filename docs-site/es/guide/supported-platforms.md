# Plataformas compatibles

JeikCode ofrece dos líneas de producto a partir del mismo núcleo en Rust:

- **Headless** — un único binario autónomo `jeikcode`. Incluye la WebUI integrada, la API HTTP, el instalador de servicio del sistema (`systemd` / `procd` / `launchd` / tarea de inicio de sesión de Windows) y el autoactualizador. No requiere Node.js, WebView ni entorno de escritorio.
- **Desktop** — una carcasa ligera en Tauri que abre la misma WebUI integrada y copia la misma CLI en tu `PATH`.

Esta página es la única fuente de verdad sobre lo que realmente publica la canalización de lanzamiento. Las tablas siguientes se generan a partir de [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) y se verifican en CI.

---

## Política de soporte

- **Solo espacio de usuario de 64 bits.** Los binarios publicados están orientados a `x86_64` y `aarch64`. Un espacio de usuario de 32 bits en hardware de 64 bits (`armv8l`) no es compatible con los artefactos actuales.
- **Disco:** al menos **256 MB libres** para el binario, la caché de semillas integrada, el índice de código SQLite y los archivos de sesión.
- **Memoria:** el binario en sí es pequeño; 512 MB de RAM bastan para la TUI/daemon en proyectos pequeños. CodeGraph mantiene el grafo de símbolos del espacio de trabajo en memoria, por lo que los repositorios medianos se benefician de 1 GB o más, y las compilaciones/pruebas lanzadas por el agente necesitan su propio margen.
- **Verificación, no solo compilación.** Cada artefacto de lanzamiento se comprueba para el tipo de máquina correcto; los artefactos de Linux deben ser estáticos y compatibles con el tamaño de página; los artefactos de Linux pasan pruebas de humo (`--version` + `--host` + `GET /health`) de forma nativa o bajo QEMU antes de publicar el lanzamiento.

---

## CLI Headless

<!-- >>> platforms:cli -->
| Binario headless | SO | Arquitectura | Notas |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Binario Mach-O |
| `darwin-x64` | macOS | x64 | Binario Mach-O |
| `linux-arm64` | Linux | ARM64 | Binario musl estático |
| `linux-x64` | Linux | x64 | Binario musl estático |
| `windows-arm64` | Windows | ARM64 | Binario `.exe` |
| `windows-x64` | Windows | x64 | Binario `.exe` |
<!-- <<< platforms:cli -->

Instala con el comando oficial de una sola línea:

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Inicia un servidor headless (la carcasa de escritorio no es necesaria):

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# o, de forma equivalente:
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

Luego abre `http://<host>:4096/?token=sk-your-secret-token`.

---

## Escritorio

<!-- >>> platforms:desktop -->
| Paquete Desktop | SO | Arquitectura | Formatos |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

Los instaladores de escritorio existen para máquinas con interfaz gráfica. Los dispositivos sin pantalla (cajas, NAS, routers, runners de CI) deben usar el binario CLI en su lugar: la carcasa Tauri añade una dependencia del WebView del sistema y ninguna capacidad headless.

---

## Plataformas no publicadas deliberadamente

| Plataforma | Estado | Motivo |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | No compatible | Soporte eliminado de la canalización de lanzamiento, el instalador, el actualizador y el paquete npm. |
| ARM de 32 bits (`armv7l` / `armv8l`) | Aún no publicado | Seguido como objetivo **limitado** futuro: `armv7` con musl estático es compilable, pero no forma parte del manifiesto de lanzamiento actual. El instalador falla con un mensaje explícito de 64 bits en lugar de descargar un binario incorrecto. |
| x86 de 32 bits (`i386` / `i686`) | No compatible | Sin base significativa de dispositivos no de gama baja para este agente. |
| MIPS / MIPSEL | No compatible | Objetivo Rust tier-3 sin `std` precompilado; no es viable para el presupuesto de lanzamientos. |
| Android de 32 bits / Termux | No compatible | No se compila ningún artefacto para Android; usa un host Linux de 64 bits en su lugar. |

Tanto el instalador como `jeikcode upgrade` fallan de forma segura (fail-closed) en estas plataformas con un error legible: nunca recurren al binario de otra arquitectura.

---

## Qué verifica CI por plataforma

| Artefacto | Comprobación de arquitectura | Prueba de humo en ejecución |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`, sin `PT_INTERP`, estático | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`, estático, alineación `PT_LOAD` ≥ 16 KiB | `--version` + `--host` + `/health` bajo `qemu-aarch64` |
| `windows-x64` / `windows-arm64` | Máquina PE `0x8664` / `0xAA64` | `--version` nativo en `windows-latest` (x64) |
| `darwin-x64` / `darwin-arm64` | Tipo de CPU Mach-O | `--version` nativo en runners de macOS |
| arm64 headless (fuente) | Compilación nativa `ubuntu-24.04-arm` | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| Instalador (arm64) | Fixture nativo de manifiesto `linux-arm64` | `scripts/test_installers.py` en arm64 nativo |

> La prueba de humo headless es el criterio de aceptación: una compilación que solo compila no se considera una plataforma compatible.