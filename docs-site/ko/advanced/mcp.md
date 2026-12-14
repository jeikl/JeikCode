# Model Context Protocol

JeikCode는 **Model Context Protocol (MCP)**을 기본 지원하여 외부 데이터베이스, 서드파티 API, 브라우저 자동화, 파일 시스템 및 기타 도구를 에이전트에 연결할 수 있습니다.

## 1. 설정 위치 및 범위

MCP 설정에는 두 개의 계층이 있습니다:

- **전역 (Global)**: `$JEIKCODE_HOME/mcp.json`, 기본값은 `~/.jeikcode/mcp.json`
- **작업 공간 (Workspace)**: `<workspace>/.jeikcode/mcp.json`이 있으면 해당 파일을, 없으면 `<workspace>/.mcp.json`을 사용

작업 공간 설정은 Git 공유에 적합하고, 전역 설정은 개인 도구 및 서비스에 적합합니다. 작업 공간 정의는 같은 이름의 전역 정의를 재정의하며, 비활성화 상태는 두 계층에 걸쳐 병합됩니다.

**시스템 설정 → MCP & Skills(System Settings → MCP & Skills)**에서 **전역 / 작업 공간(Global / Workspace)**을 전환해 각 계층을 관리하세요. 전역 보기에는 작업 공간 재정의 항목이 섞이지 않습니다.

## 2. WebUI 관리 및 상태

**시스템 설정 → MCP & Skills(System Settings → MCP & Skills)**는 다음 기능을 제공합니다:

- 전역 / 작업 공간 범위 전환
- 폼 및 JSON 편집
- 활성화, 비활성화, 신뢰(trust) 및 재연결 제어
- 연결 상태 및 도구 카탈로그 검사
- JeikCode 재시작 없이 저장 후 핫 리로드

사이드바의 **MCP** 패널은 Running / Failed / Blocked 상태를 빠르게 확인하는 데 유용합니다. 신뢰하지 않는 저장소의 프로젝트 설정은 차단되며, 설정에서 신뢰하거나 터미널에서 `/mcp trust`를 실행해 허용할 수 있습니다.

## 3. CLI 빠른 설정

```bash
# 현재 작업 공간에 추가: .jeikcode/mcp.json 우선, 없으면 .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# 전역 ~/.jeikcode/mcp.json에 추가
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# 특정 작업 공간 지정
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# GitHub 공식 원격 MCP
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

자주 쓰는 명령:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. `scope` 수명 주기 모드

`scope`는 연결과 프로세스 경계를 제어합니다:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (기본값)**: 하나의 작업 공간 내 포그라운드 세션, 백그라운드 세션, 터미널이 프로젝트 풀을 통해 연결을 공유합니다.
- **`session`**: 각 세션이 독립적인 트랜스포트와 프로세스를 할당받으며, 브라우저 로그인 상태, 디자이너 등 상태 저장형 서비스에 적합합니다.
- **`global`**: 전역 설정에 선언되어 작업 공간 간에 공유되며, 무상태 공용 도구에 적합합니다.

## 5. 프로세스 수명 주기 및 동시성

세션이 `[mcp.session] idle_ttl_secs`(기본값 600초) 이상 유휴 상태로 유지되면 JeikCode는 세션 범위 MCP 프로세스를 종료하고 다음 호출 시 다시 시작합니다. 세션을 삭제하거나 JeikCode를 종료하면 모든 MCP 프로세스가 정리됩니다.

각 서버는 `maxConcurrentCalls`로 동시 호출 수를 제한할 수 있으며, 기본값은 `8`이고 `1–64` 범위를 허용합니다. 상태 저장형 서비스에는 `1`을 사용하고 무상태 조회에는 기본값을 유지하세요.
