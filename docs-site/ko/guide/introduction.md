# JeikCode란 무엇인가요?

이 에이전트는 당신의 것입니다.

JeikCode는 Rust로 구축된 미니멀하고 캐시 효율을 극대화한 고자유도 AI 코딩 에이전트입니다. 모든 프롬프트는 간결한 컨텍스트, 공격적인 캐싱, 명확한 의도 전달을 위해 다듬어졌습니다. 모든 도구는 저자가 반복해서 개선했으며, 모든 상호작용과 설계 결정은 시중의 거의 모든 에이전트를 관찰한 경험에서 나왔습니다.

Claude, Grok, DeepSeek, Step 같은 경량부터 프론티어급 도구 지향 모델은 물론, GPT, Mimo 같은 터미널 지향 모델과도 함께 동작합니다.

## 크로스 플랫폼 · 초경량 메모리

JeikCode는 Windows, Linux, macOS, OpenWrt, iStoreOS 등 거의 모든 일반 플랫폼을 지원합니다. MCP 서버를 마운트하지 않은 상태에서 백엔드 콜드 스타트는 최소 20MB 메모리만으로 실행됩니다. 데스크톱, TUI, 웹에서 실행되며 일반 256MB 라우터, Amlogic 박스, Raspberry Pi, NAS 장치 및 저사양 서버에서도 구동할 수 있습니다. 원격 접속은 HTTP와 HTTPS를 지원합니다.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="세션, 코드 그래프, Git 제어가 통합된 JeikCode 데스크톱 작업 공간"
  title="데스크톱 작업 공간"
  description="세션, 코드 그래프, Git 작업, 편집기가 하나의 작업 공간에 모여 있습니다."
/>

네이티브 SSH와 강력한 Bot Team 모드가 로드맵에 포함되어 있습니다.

## 미니멀리즘

AI 에이전트는 단순히 작다고 해서 더 좋은 것이 아닙니다.

에이전트를 진지하게 개발해 보았다면, 진짜 핵심 작업은 바퀴의 재발명, 쓸모없는 추론 추적, 도구 오류, 형식 오류, 그리고 코드로 해결할 수 있는 구문 호환성 문제를 줄이는 것임을 알 수 있습니다. 모델은 가장 비용이 큰 부분인 문제 자체에 집중해야 합니다.

## 높은 캐시 효율

JeikCode의 모든 요청은 4대 주요 AI 프로토콜의 동작 방식을 따릅니다. 캐시 적중률은 99% 이상에 도달할 수 있어 첫 토큰 응답 속도를 유지하고 비용을 안정적으로 통제합니다.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="JeikCode 토큰 및 캐시 사용량 패널"
  title="캐시 적중 및 토큰 사용량"
  description="각 요청 직후 컨텍스트, 입력, 캐시, 출력 사용량을 직접 확인할 수 있습니다."
/>

## 속도

우리는 크게 인기를 끌었던 오픈소스 코드 그래프 MCP인 CodeGraph에서 영감을 얻었습니다. 그러나 프로덕션 환경에서는 자연어보다 코드 심볼에 치우쳐 있어 우리 목적에 잘 맞지 않았습니다.

그래서 저자는 그 아이디어를 바탕으로 로컬 벡터화 코드 그래프 도구인 CodeExplore를 만들었습니다. 극도로 절제된 도구 컨텍스트 설계를 통해 자연어로 핵심 비즈니스 코드를 직접 찾을 수 있습니다.

## 완전한 제어권

Pi와 같은 자유도를 갖추면서도, Pi의 미니멀리즘보다 더 절제된 균형을 지향합니다.

JeikCode의 모든 프롬프트, 도구, MCP 서버, Skill, 전역 규칙 및 프로젝트 범위를 사용자 정의할 수 있습니다. Pi는 훌륭한 에이전트 제품이지만 추론 경험 측면에서는 에이전트에게 가혹할 수 있습니다. 과도하게 단순한 도구 설계와 컨텍스트 설정 때문에 한 단계면 끝날 명령을 다섯 단계로 다시 만들어야 하고, 사소한 따옴표 오류로 시간을 허비하게 됩니다.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'JeikCode 프롬프트 및 규칙 설정',
      title: '프롬프트와 규칙',
      description: '시스템 규칙, 실행 전략, 프롬프트 래핑을 전역 또는 작업 공간별로 구성합니다.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'JeikCode MCP 서버 관리',
      title: 'MCP 서버',
      description: '외부 도구, 연결 상태, 적용 범위를 한곳에서 관리합니다.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'JeikCode Skills 관리',
      title: 'Skills',
      description: '도메인 지식을 필요할 때 활성화되는 재사용 가능한 워크플로로 만듭니다.',
    },
  ]"
/>

## 상호작용

모든 단축키와 설계 세부 사항은 저자가 직접 겪은 불편함에서 비롯되었습니다.

숫자 키로 에이전트 질문에 답하고, Esc로 뒤로 가며, Enter로 제출하고, 터미널처럼 위/아래 화살표로 명령 히스토리를 탐색할 수 있습니다. 편집기는 VS Code 스타일의 Ctrl+Shift+V 미리보기 편집도 지원합니다.

JeikCode에 익숙해지고 나면 다른 모든 에이전트의 단축키 설계가 아쉽게 느껴질 것입니다.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="JeikCode 터미널 TUI 세션"
  title="터미널 TUI"
  description="명령, 도구 실행, 대화 기록이 하나의 키보드 중심 흐름으로 이어집니다."
/>

## 모델과 프로토콜

JeikCode는 OpenAI Chat Completions, OpenAI Responses, Anthropic Messages, Google Gemini 프로토콜을 기본 지원하며, 이를 통해 Claude, GPT, DeepSeek, Grok, Step, Mimo 등의 모델에 연결합니다.

## 로드맵

- 네이티브 SSH 접속
- 강력한 Bot Team 모드

## 다음 단계

- [JeikCode 설치](./installation)
- [빠른 시작](./getting-started)
- [모델 설정](./configuration)
