# 지원 플랫폼

JeikCode는 동일한 Rust 코어를 기반으로 두 가지 제품 라인을 제공합니다:

- **Headless** — 단일 자체 포함 `jeikcode` 바이너리입니다. WebUI, HTTP API, 호스트 서비스 설치 프로그램(`systemd` / `procd` / `launchd` / Windows 로그온 작업) 및 자가 업데이터가 내장되어 있으며, Node.js, WebView 또는 데스크톱 런타임이 필요하지 않습니다.
- **Desktop** — 동일한 내장 WebUI를 열고 동일한 CLI를 `PATH`에 복사하는 경량 Tauri 셸입니다.

이 페이지는 릴리스 파이프라인이 실제로 배포하는 대상에 대한 단일 진실 공급원(Single Source of Truth)입니다. 아래 표는 [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json)에서 생성되며 CI에서 검증됩니다.

---

## 지원 정책

- **64비트 사용자 공간(userland)만 지원합니다.** 배포 바이너리는 `x86_64` 및 `aarch64`를 대상으로 합니다. 64비트 하드웨어에서 실행되는 32비트 사용자 공간(`armv8l`)은 현재 아티팩트에서 지원되지 않습니다.
- **디스크:** 바이너리, 내장 시드 캐시, SQLite 코드 인덱스 및 세션 파일을 위해 최소 **256 MB의 여유 공간**이 필요합니다.
- **메모리:** 바이너리 자체는 매우 작으며 소규모 프로젝트의 TUI/데몬 실행에는 512 MB RAM으로 충분합니다. CodeGraph는 작업 공간 심볼 그래프를 메모리에 상주시키므로 중간 규모 저장소는 1 GB 이상을 권장하며, 에이전트가 실행하는 빌드/테스트에는 별도 여유 메모리가 필요합니다.
- **단순 컴파일이 아닌 검증 기준.** 모든 릴리스 아티팩트는 올바른 머신 타입을 검증합니다. Linux 아티팩트는 정적 링크와 페이지 크기 호환성을 충족해야 하며, 릴리스 배포 전 네이티브 또는 QEMU 환경에서 스모크 테스트(`--version` + `--host` + `GET /health`)를 통과해야 합니다.

---

## Headless CLI

<!-- >>> platforms:cli -->
| 헤드리스 바이너리 | OS | 아키텍처 | 비고 |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Mach-O 바이너리 |
| `darwin-x64` | macOS | x64 | Mach-O 바이너리 |
| `linux-arm64` | Linux | ARM64 | 정적 musl 바이너리 |
| `linux-x64` | Linux | x64 | 정적 musl 바이너리 |
| `windows-arm64` | Windows | ARM64 | `.exe` 바이너리 |
| `windows-x64` | Windows | x64 | `.exe` 바이너리 |
<!-- <<< platforms:cli -->

공식 한 줄 설치 명령:

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

헤드리스 서버 시작(데스크톱 셸 불필요):

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# 또는 동일한 명령:
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

그런 다음 `http://<host>:4096/?token=sk-your-secret-token`에 접속하세요.

---

## Desktop

<!-- >>> platforms:desktop -->
| 데스크톱 패키지 | OS | 아키텍처 | 형식 |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

데스크톱 설치 파일은 GUI 머신을 위한 것입니다. 셋톱박스, NAS, 라우터, CI 러너 같은 헤드리스 장치에서는 대신 CLI 바이너리를 사용하세요. Tauri 셸은 시스템 WebView 의존성만 추가할 뿐 헤드리스 기능을 제공하지 않습니다.

---

## 의도적으로 배포하지 않는 플랫폼

| 플랫폼 | 상태 | 사유 |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | 지원되지 않음 | 릴리스 파이프라인, 설치 스크립트, 업데이터 및 npm 래퍼에서 지원이 제거되었습니다. |
| 32비트 ARM (`armv7l` / `armv8l`) | 아직 배포되지 않음 | 향후 **제한적(limited)** 대상으로 추적 중입니다. 정적 musl `armv7` 빌드는 가능하지만 현재 릴리스 매니페스트에는 포함되지 않습니다. 설치 스크립트는 잘못된 바이너리를 다운로드하는 대신 명시적인 64비트 안내 오류를 표시합니다. |
| 32비트 x86 (`i386` / `i686`) | 지원되지 않음 | 이 에이전트를 활용할 만한 비저사양 장치 수요가 유의미하지 않습니다. |
| MIPS / MIPSEL | 지원되지 않음 | 사전 빌드된 `std`가 없는 Rust Tier-3 대상이므로 릴리스 유지 비용에 맞지 않습니다. |
| 32비트 Android / Termux | 지원되지 않음 | Android 아티팩트는 빌드하지 않습니다. 대신 64비트 Linux 호스트를 사용하세요. |

설치 스크립트와 `jeikcode upgrade` 모두 이러한 플랫폼에서 읽기 쉬운 오류와 함께 fail-closed로 실패하며, 다른 아키텍처의 바이너리로 폴백하지 않습니다.

---

## 플랫폼별 CI 검증 항목

| 아티팩트 | 아키텍처 검사 | 런타임 스모크 테스트 |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`, `PT_INTERP` 없음, 정적 링크 | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`, 정적 링크, `PT_LOAD` 정렬 ≥ 16 KiB | `qemu-aarch64` 환경에서 `--version` + `--host` + `/health` |
| `windows-x64` / `windows-arm64` | PE 머신 `0x8664` / `0xAA64` | `windows-latest` (x64)에서 네이티브 `--version` |
| `darwin-x64` / `darwin-arm64` | Mach-O CPU 타입 | macOS 러너에서 네이티브 `--version` |
| Headless arm64 (소스) | 네이티브 `ubuntu-24.04-arm` 빌드 | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| 설치 스크립트 (arm64) | 네이티브 `linux-arm64` 매니페스트 픽스처 | 네이티브 arm64에서 `scripts/test_installers.py` 실행 |

> 헤드리스 스모크 테스트가 공식 합격 기준입니다. 컴파일만 되고 실행 및 `/health` 응답이 확인되지 않은 빌드는 지원 플랫폼으로 간주하지 않습니다.
