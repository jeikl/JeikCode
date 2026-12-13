# 프로젝트 지침 및 프롬프트 템플릿

JeikCode는 시스템 프롬프트, 프로젝트 규칙, 사용자 기본 설정, 영구 메모리를 분리된 계층으로 관리합니다. 전역 설정은 `~/.jeikcode/` 아래에 위치하며, 프로젝트 설정은 작업 공간 루트 또는 `.jeikcode/`에 위치합니다. 변경 사항은 자동으로 핫 리로드됩니다.

## 1. 프롬프트 블록 및 범위

시스템 프롬프트는 두 가지 범위에서 로드되는 순수 Markdown 모듈입니다:

- **전역 (Global)**: `~/.jeikcode/prompts/*.md`
- **작업 공간 (Workspace)**: `<workspace>/.jeikcode/prompts/*.md`
- **순서 및 토글**: 각 디렉터리의 `order.json`이 모듈 순서, 활성화 상태, 역할 및 첫 번째 사용자 쿼리 동작을 기록합니다.

기본 모듈에는 `System Rules.md`, `Command Execution.md`, `Explore Strategy.md`가 포함되며, 첫 번째 실제 사용자 메시지 앞에 주입되는 내장 사용자 영역 자산 `Toolcall Batch.md`가 있습니다. `Environment`는 디스크에 파일이 없는 내장 읽기 전용 런타임 정보입니다.

**시스템 설정 → 프롬프트(System Settings → Prompts)**에서 전역과 작업 공간 사이를 전환하고, 모듈을 편집하며, 드래그하여 순서를 바꾸고, 블록을 활성화/비활성화하고, `user-wrap`과 첫 번째 사용자 입력을 미리 볼 수 있습니다.

## 2. 프로젝트 지침 및 전역 기본 설정

### 프로젝트 지침

JeikCode는 작업 공간 루트에서 대소문자를 구분하지 않고 다음 순서대로 첫 번째 비어 있지 않은 파일을 선택합니다:

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

프로젝트 지침은 `<project_instructions>`로 주입되며 코딩 스타일, 브랜치 규칙, 아키텍처 제약 사항 및 테스트 요구사항을 정의합니다. 프로젝트 규칙은 전역 개인 기본 설정 및 기본 시스템 규칙보다 우선합니다.

### 전역 개인 기본 설정

프로젝트 전반에 걸친 개인 기본 설정은 다음에 위치합니다:

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

기존 루트 수준 파일은 자동으로 `preferences/`로 마이그레이션됩니다. 전역 기본 설정은 `<user_preferences>`로 주입되며 프로젝트 규칙과 충돌하지 않는 경우에만 적용됩니다.

### 캐시 안정성

프로젝트 지침, 전역 기본 설정 및 지식 팩은 세션 전반에 걸쳐 안정적으로 유지됩니다. 컴팩션 시에도 이를 버리지 않으므로 Prompt Caching 접두사(prefix)가 보존됩니다.

## 3. 사용자 프롬프트 래퍼 (`user-wrap.md`)

`user-wrap.md`는 제출되는 모든 사용자 입력을 자동으로 감쌉니다. 해석 순서는 다음과 같습니다:

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

템플릿에는 반드시 <span v-pre><code>{{input}}</code></span> 자리 표시자가 포함되어야 합니다:

::: v-pre
```markdown
다음 요청에 대한 구현 방안을 제안하세요:

{{input}}

요구사항:
1. 하위 호환성을 유지할 것;
2. 변경 후 관련 테스트를 실행할 것;
3. 결과를 한국어로 설명할 것.
```
:::

저장된 변경 사항은 재시작 없이 다음 사용자 입력부터 즉시 적용됩니다.

## 4. 영구 메모리 (`memory.md`)

메모리는 세션 전반에 걸쳐 기술적 사실, 사설 레지스트리 및 개인 기본 설정을 저장합니다:

- **전역**: `~/.jeikcode/preferences/memory.md`
- **프로젝트**: `<workspace>/.jeikcode/preferences/memory.md`

터미널에서 빠르게 기록하기:

```text
/remember 이 서비스의 모든 API 응답은 ApiResponse<T>로 감싸야 합니다
/remember -g 모든 커밋에 Conventional Commits를 사용합니다
```

메모리는 `sacred_floor` 보호 아래 `synthetic User` 메시지로 주입되며 여러 턴과 `/compact` 이후에도 계속 유지됩니다.

## 5. WebUI의 시각적 관리

**시스템 설정 → 프롬프트(System Settings → Prompts)**는 다음 기능을 제공합니다:

- 전역 / 작업 공간 범위 전환
- Markdown 모듈 편집, 순서 지정 및 토글
- `user-wrap` 및 첫 번째 사용자 입력 미리보기
- 저장되지 않은 변경 사항 경고 및 `Ctrl+S` / `Cmd+S` 저장
- GitHub 공동 작성자(co-authorship) 표기 토글

터미널에서 `/init`을 사용해 프로젝트 `AGENTS.md`를 생성하거나 Markdown 파일을 직접 편집할 수도 있습니다.
