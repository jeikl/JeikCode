<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: 네이티브 코드 그래프 · 극한의 KV 캐시 · 크로스 플랫폼 올인원 에이전트 (TUI / WebUI / Desktop)</h1>
  <p><strong>네이티브 코드 그래프 · 98–99% KV 캐시 보존 · 크로스 플랫폼 올인원 에이전트 (TUI, WebUI, Desktop) · 고속 자가 복구</strong></p>
  <p>
    <em>복잡한 프로덕션 엔지니어링을 위해 구축된 차세대 자율 AI 코딩 에이전트 — 컨텍스트 비대화, 도구 루프 오류, 캐시 손실을 근본적으로 해결합니다.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <strong>한국어</strong> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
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
  <p>⭐ <a href="https://jeikcode.top"><strong>공식 웹사이트 및 사용 설명서</strong></a></p>
</div>

---

## ✨ 핵심 기능

JeikCode는 실제 저장소를 위해 만든 Rust 기반 AI 코딩 에이전트입니다. 자연어 코드 그래프 검색, 안정적인 프롬프트 캐시, 사용자 정의 가능한 도구 시스템을 터미널, 데스크톱, WebUI에서 제공합니다.

- **CodeExplore**: 자연어로 심볼, 호출 체인, 의존성을 찾습니다.
- **안정적인 캐시**: 프롬프트 접두사를 안정적으로 유지해 지연 시간과 토큰 비용을 줄입니다.
- **가벼운 도구**: 반복 작업과 예방 가능한 도구 오류를 줄입니다.
- **크로스 플랫폼 제어**: TUI, WebUI, 데스크톱, 헤드리스 서버에서 같은 에이전트를 사용하며 프롬프트, 도구, MCP, Skills를 사용자 정의할 수 있습니다.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="JeikCode Desktop 워크스페이스" />
</p>

## 🚀 설치 및 빠른 시작

[👉 **중국 본토 사용자: 여기를 클릭하여 다운로드 (공식 사이트 및 미러)**](https://jeikcode.top)

### 1. 원라인 설치 및 AI 자동 설치 (권장)

**AI로 설치하기 (아래 프롬프트를 AI 어시스턴트에 복사)**

```text
사용자의 JeikCode 설치를 도와주세요. 확실하지 않으면 OS와 아키텍처를 확인한 뒤 데스크톱 + TUI와 TUI 전용 중 원하는 방식을 묻고 추천안을 제시하세요: https://jeikcode.top/ko/guide/installation.html
```

**원라인 설치 (데스크톱 + TUI 자동 설치)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> 헤드리스 장치(박스, NAS, 소프트 라우터)는 CLI 바이너리만 필요합니다. 전체 옵션은 [설치 가이드](https://jeikcode.top/ko/guide/installation)를 참고하세요.

### 2. 데스크톱 애플리케이션 수동 설치

WebUI를 내장하고 `jeikcode` CLI를 자동으로 PATH에 추가하는 크로스 플랫폼 데스크톱 앱:

| OS / 아키텍처 | 설치 프로그램 | 설명 |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Windows 설치 프로그램 (.exe) 다운로드**](https://github.com/jeikl/JeikCode/releases/latest) | 그래픽 설치 마법사 |
| **macOS** (Apple Silicon / Intel) | [🍏 **macOS 설치 프로그램 (.dmg) 다운로드**](https://github.com/jeikl/JeikCode/releases/latest) | Apple Mac 지원 |
| **Linux** (x64: Debian / Ubuntu / 범용) | [🐧 **Linux 패키지 (.deb / .AppImage) 다운로드**](https://github.com/jeikl/JeikCode/releases/latest) | 독립 실행 패키지 |

> 🍎 **macOS에서 "손상되었기 때문에 열 수 없습니다"가 표시될 때**:
> 앱을 `/Applications`로 드래그한 뒤 터미널에서 실행:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ 제품 미리보기

### CodeExplore

WebUI에서 `/init`를 입력하면 현재 워크스페이스의 코드 그래프를 직접 구성할 수 있습니다.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="WebUI에서 코드 그래프构建" />
</p>

### 캐시 효율

각 요청 후 토큰과 캐시 사용량을 바로 확인할 수 있습니다.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="JeikCode 캐시 적중 통계" />
</p>

---

## 💡 빠른 시작

원하는 코드베이스 디렉터리에서 바로 시작:

```bash
cd /path/to/your/project
jeikcode
```

자주 쓰는 CLI 옵션:
```bash
# 지정 디렉터리에서 시작
jeikcode -C /path/to/project

# 브라우저에서 WebUI 열기
jeikcode webui

# 이전 세션 이어서 대화
jeikcode -c

# 헤드리스 자동 실행 (CI/CD 및 스크립트용)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# 최신 버전으로 원클릭 업그레이드
jeikcode update
```

---

## 📝 변경 로그 (Changelog)

> 전체 이력은 [CHANGELOG.md](./CHANGELOG.md)와 [GitHub Releases](https://github.com/jeikl/JeikCode/releases)를 참고하세요.

---

## ☕ 후원 및 지원

JeikCode가 소프트웨어 개발 워크플로에 도움이 된다면 프로젝트의 지속적인 개발과 오픈소스 유지를 위해 후원해 주세요!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 라이선스

이 프로젝트는 **JeikCode Commercial Authorization License**를 사용합니다. 비상업적 사용, 수정 및 배포는 자유롭습니다. 상업적 사용에는 작성자의 사전 서면 승인이 필요합니다. 자세한 내용은 [LICENSE](./LICENSE)를 참고하세요.
