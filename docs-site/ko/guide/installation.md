# 빠른 설치 (터미널, 데스크톱, 독립 실행 파일)

JeikCode는 동일한 Rust 코어를 기반으로 두 가지 제품 라인을 제공합니다:

- **Headless** — WebUI, HTTP API, 호스트 서비스 등록 및 자가 업데이터가 내장된 단일 자체 포함 `jeikcode` 바이너리입니다. 셋톱박스, NAS, 서버 및 CI 환경에 적합합니다.
- **Desktop** — GUI 머신용 Tauri 셸입니다. 동일한 WebUI를 열고 CLI를 `PATH`에 추가합니다.

## 데스크톱 다운로드

데스크톱 앱은 **Windows, macOS, Linux**를 지원합니다.

[JeikCode 데스크톱 설치 파일 다운로드](https://github.com/jeikl/JeikCode/releases/latest)

> macOS “앱이 손상되었습니다” 오류 해결: 앱을 `/Applications`로 드래그한 뒤 `xattr -cr "/Applications/JeikCode Desktop.app"`를 실행하세요.

## 터미널 명령줄 (Terminal / TUI)

코어 엔진은 Rust로 작성되었으며 x64 / ARM64 아키텍처의 Linux, macOS, Windows 및 OpenWrt를 지원합니다:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

설치 스크립트는 OS와 CPU 아키텍처를 감지하고, 릴리스 매니페스트를 읽어 SHA256과 파일 크기를 검증한 뒤 단일 바이너리를 설치합니다.

## 독립 실행 바이너리 및 소스 빌드

릴리스 자산은 **대상 플랫폼별 단일 실행 파일**(Windows는 `.exe`, 압축 아카이브 없음)로 제공됩니다. [GitHub Releases](https://github.com/jeikl/JeikCode/releases)에서 다운로드하여 실행 권한을 부여한 뒤 `PATH`에 배치하세요.

소스에서 직접 빌드하려면(Rust 1.93+, `rust-toolchain.toml`로 고정):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
