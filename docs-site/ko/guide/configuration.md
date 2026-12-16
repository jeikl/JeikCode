# AI 빠른 설정

JeikCode는 모델 엔드포인트, MCP 서비스, Agent Skills 라이브러리, 도구 타임아웃, 보안 정책 등 풍부한 사용자 지정 설정을 지원합니다. 시스템은 두 가지 유연한 설정 방식을 제공합니다:

- **방법 1: AI 자동 설정 (강력 권장)**: 초기 설정 이후에는 복잡한 TOML 문법을 외울 필요가 없습니다. 원하는 설정 내용을 자연어로 JeikCode에 요청하세요(예: "내 DeepSeek API 키를 sk-xxx로 설정하고 기본 모델로 지정해 줘" 또는 "Chrome DevTools MCP 서버를 연결해 줘"). 내장 AI가 자동으로 설정 파일을 업데이트하고 즉시 핫 리로드를 트리거하여 재시작 없이 변경 사항을 적용합니다!
- **방법 2: 수동 설정**: 세밀한 수동 제어를 선호하는 경우, JeikCode의 핵심 설정 파일과 영구 데이터는 기본적으로 `~/.jeikcode` 아래에 저장됩니다.

---

## 1. 핵심 설정 및 저장 경로 (`~/.jeikcode`)

JeikCode의 설정 파일과 영구 자산은 사용자 홈 디렉터리에 위치합니다:
- **Linux / macOS**: `~/.jeikcode/config.toml` (또는 `$JEIKCODE_HOME/config.toml`)
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

`~/.jeikcode` 내부의 주요 자산:
- `config.toml`: 핵심 설정 파일 (모델 자격 증명, 전역 매개변수, 타임아웃)
- `mcp.json`: 전역 MCP(Model Context Protocol) 서버 레지스트리
- `skills/`: 사용자 지정 Agent Skills 카탈로그 디렉터리
- `teaches/`: 내장 모듈형 시스템 지식 베이스 (AI 참조 및 자가 복구용)

---

## 2. 전역 기본 설정

```toml
# =============================================================================
# 전역 최상위 기본값 (반드시 파일 맨 위에 위치해야 함)
# =============================================================================
default_model = "deepseek/flash"                 # 시작 시 로드할 기본 모델
language = "zh-CN"                             # 인터페이스 및 상호작용 언어
auto_update = false                            # 자동 업데이트 (기본 비활성화)
keep_interrupted_context = true                # Ctrl-C / 중단 시 부분 턴 컨텍스트 유지
```

---

## 3. 명령 및 도구 타임아웃 (`[tools.bash]` & `[tools.timeouts]`)

하위 프로세스의 수명과 내부 도구의 타임아웃 예산을 제어합니다:

```toml
[tools.bash]
default_timeout_secs = 120                     # !cmd 실행 시 기본 타임아웃(초)
max_timeout_secs = 3600                        # 파생된 하위 프로세스의 최대 수명 상한(초)

[tools.timeouts]
search_secs = 20                               # grep / glob 검색 타임아웃(초)
web_request_secs = 72                          # web_fetch / web_search HTTP 요청 타임아웃(초)
mcp_secs = 180                                 # 단일 MCP 도구 호출 타임아웃(초)
```

---

## 4. 네트워크 보안 정책 (`[security.network]`)

사용자 및 관리자가 아웃바운드 SSRF 및 인트라넷 접근을 제어하려면 `config.toml` 또는 **시스템 설정(System Settings)**에서 `[security.network]`를 구성하세요:

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (기본값) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (기본값, Ollama/vLLM 지원) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| 모드 | 루프백 (Loopback) | 사설망 (RFC1918 / ULA) | 링크 로컬 (Link-Local) | 비메타데이터 CGNAT | 클라우드 메타데이터 |
| --- | --- | --- | --- | --- | --- |
| `strict` | 차단 | 차단 | 차단 | 차단 | 항상 차단 |
| `local` | 허용 | 허용 | 차단 | 허용 | 항상 차단 |
| `custom` | 플래그별 설정 | 플래그별 설정 | 플래그별 설정 | 플래그별 설정 | 항상 차단 |

> 클라우드 메타데이터 엔드포인트(`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), 자격 증명 격리, DNS 고정(pinning) 및 리디렉션 제어는 모드와 관계없이 항상 적용됩니다.

---

## 5. 세부 설정 가이드

JeikCode는 각 기능을 전용 문서 페이지로 모듈화하여 안내합니다:

- **[모델 설정](/ko/guide/login)**: 제공자 계정(`provider_accounts`), 모델 프로필(`models`), 추론 예산 및 비전 전처리기 설정
- **[MCP (Model Context Protocol)](/ko/advanced/mcp)**: 외부 데이터베이스, 브라우저 자동화 및 로컬 도구 서버 연결
- **[Skills 생태계](/ko/advanced/skills)**: 사용자 지정 도메인 워크플로 및 프롬프트 템플릿 작성과 관리
