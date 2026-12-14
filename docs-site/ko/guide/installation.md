# 빠른 설치 (원라인 스크립트, 데스크톱, 단일 바이너리)

JeikCode는 동일한 Rust 코어를 기반으로 두 가지 제품 형태를 제공합니다:

- **Headless / TUI** — 내장 WebUI, HTTP API, 시스템 서비스 등록, 자체 업데이터를 포함한 단일 독립 실행형 `jeikcode` 바이너리입니다. 서버, NAS, OpenWrt 라우터, 셋톱박스 및 CI 환경에 적합합니다.
- **Desktop** — GUI 환경용 Tauri 셸로, 동일한 WebUI를 열고 `jeikcode` CLI/TUI를 `PATH`에 추가합니다.

## 원라인 설치 (권장: 데스크톱 + TUI 자동 설치)

원라인 설치 스크립트는 OS와 CPU 아키텍처를 자동 감지하고 SHA256 및 파일 크기를 검증한 뒤 플랫폼에 맞게 데스크톱 또는 TUI 설치를 안내합니다. 네트워크 환경에 따라 기본 GitHub 스크립트 또는 사용자 지정 미러를 선택하세요:

### 1. 기본 GitHub 설치 스크립트

<ChinaMirrorBanner />

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

**비대화형 설치 (Agent / CI용)**

```bash
# Linux / macOS / OpenWrt: -y는 플랫폼 기본값, -n은 TUI만 설치
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -y
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y는 데스크톱, -n은 TUI만 설치
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -y
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1))) -n
```

### 2. 사용자 지정 미러 / GitHub 프록시

`JEIKCODE_MIRROR` 하나로 GitHub 프록시 접두사, `{url}` 템플릿, Releases 미러를 모두 지원합니다:

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# GitHub 프록시 접두사 사용 (예: v4.gh-proxy.org)
curl -fsSL https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://v4.gh-proxy.org sh

# 또는 자체 Releases 루트 미러 사용
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# GitHub 프록시 접두사 사용 (예: v4.gh-proxy.org)
$env:JEIKCODE_MIRROR="https://v4.gh-proxy.org"; irm https://v4.gh-proxy.org/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# 또는 자체 Releases 루트 미러 사용
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

#### 중국 본토 권장 미러

<InstallMirrorPresets>

| 미러 URL | 설명 |
|---|---|
| `https://v4.gh-proxy.org` | 기본 추천 |
| `https://gh-proxy.org` | 보조 미러 |
| `https://v6.gh-proxy.org` | 보조 미러 |
| `https://g.blfrp.cn` | 보조 미러 |

</InstallMirrorPresets>

## 데스크톱 수동 설치

**Windows, macOS 또는 Linux**용 데스크톱 설치 파일을 직접 내려받아 설치하려면 GitHub Releases에서 다운로드하세요:

[JeikCode 데스크톱 설치 패키지 수동 다운로드](https://github.com/jeikl/JeikCode/releases/latest)

> macOS 브라우저 다운로드 안내: "손상되었기 때문에 열 수 없습니다" 경고가 표시되면 앱을 `/Applications`로 옮긴 뒤 `xattr -cr "/Applications/JeikCode Desktop.app"`을 실행하세요. 위 원라인 설치 스크립트를 사용하면 이 과정이 자동으로 처리됩니다.

## 독립 실행 바이너리 및 소스 빌드

릴리스 자산은 **타깃당 하나의 실행 파일**(Windows는 `.exe`, 압축 없음)로 제공됩니다. [GitHub Releases](https://github.com/jeikl/JeikCode/releases)에서 다운로드한 뒤 실행 권한을 부여하고 `PATH`에 추가하세요.

소스에서 직접 빌드하기 (Rust 1.93+, `rust-toolchain.toml`로 고정):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
