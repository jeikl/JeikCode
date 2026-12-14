# 모델 설정

JeikCode는 **제공자 계정(`provider_accounts`)**과 **모델 프로필(`models`)**을 분리하여 주요 LLM 벤더의 공식 API, 프록시 게이트웨이, OpenAI 호환 로컬 추론 런타임(vLLM, LM Studio 등)을 지원합니다.

---

## 1. 지원되는 제공자 프로토콜

JeikCode는 다음 업스트림 LLM 통신 프로토콜을 기본적으로 지원합니다:

- `chat-completions`: OpenAI Chat Completions 호환 API 및 프록시 게이트웨이
- `responses`: OpenAI Responses 네이티브 스트리밍 프로토콜
- `anthropic`: Anthropic Claude 네이티브 Messages 프로토콜
- `gemini`: Google Gemini 네이티브 프로토콜

---

## 2. 핵심 TOML 모델 설정 템플릿

`~/.jeikcode/config.toml`에서 제공자 계정과 모델을 구성하세요:

```toml
# =============================================================================
# 1. 제공자 계정 [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # 내장 프리셋: deepseek, openai, anthropic, zhipu 등
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # 프리셋 엔드포인트가 내장되어 있으며 필요 시 여기서 재정의

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # OpenAI Chat Completions 프로토콜
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. 모델 프로필 [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # 업스트림 실제 모델 ID
context_window = 1000000                   # 컨텍스트 윈도우 토큰 제한 (DeepSeek V4는 1M 지원)
max_tokens = 384000                        # 최대 완성 토큰 수
reasoning_model = true                     # 추론/사고(thinking) 모델 여부 선언
reasoning_history = "include"              # 사고 과정 재생 전략: "include" | "exclude"
reasoning_effort = "max"                   # 기본 사고 예산: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # 터미널에서 Ctrl+T로 빠르게 순환할 레벨
image_input = true                         # 멀티모달 이미지 직접 입력 활성화
```

---

## 3. 대화형 터미널 명령 관리

대화형 터미널에서는 매번 파일을 수동으로 편집하지 않고 슬래시 명령으로 모델과 자격 증명을 관리할 수 있습니다:

### 활성 모델 전환 (`/model`)

```text
/model
```

설정된 모델과 현재 활성화된 기본 모델을 보여주는 대화형 메뉴를 엽니다. 방향키를 사용하여 모델 간에 빠르게 전환할 수 있습니다.

### 제공자 및 API 키 설정 (`/provider`)

```text
/provider
```

제공자 계정(DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter 등)을 대화형으로 추가하거나 편집하고, API 키를 입력하여 설정에 저장합니다.

---

## 4. 환경 변수

환경 변수를 통해 API 키를 내보낼 수도 있습니다. JeikCode는 시작 시 이를 읽어옵니다:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI 또는 호환 게이트웨이
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# 현재 터미널 세션
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# 영구 사용자 환경 변수
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. 비전 전처리기 폴백 (`vision_preprocessor_provider`)

활성 기본 모델이 텍스트 전용 코딩 모델이지만 스크린샷이나 디자인 자산을 첨부해야 하는 경우:

```toml
# 이미지 첨부 파일을 전처리하고 분석하는 데 사용할 모델 프로필
vision_preprocessor_provider = "custom/claude-sonnet"
```

에이전트는 첨부된 이미지를 먼저 이 비전 지원 모델로 자동 라우팅하여 UI 레이아웃과 스택 트레이스를 구조화된 설명으로 변환한 뒤 기본 모델에 프롬프트를 전달합니다.
