# Agent Skills 생태계

JeikCode는 모듈형 Agent Skills를 지원합니다. Skill은 도메인 규칙, 워크플로, API 규약 및 프롬프트 템플릿을 재사용 가능한 단위로 패키징하여 모델이 필요 시 로드하거나 사용자가 명시적으로 삽입할 수 있게 합니다.

## 1. Agent Skill이란?

Skill은 **트리거 사양, 사용 지침 및 워크플로 템플릿**이 포함된 독립적인 디렉터리입니다. 모델은 작업에 맞는 Skill을 매칭하며, 사용자는 입력창이나 슬래시 명령 메뉴에서 이를 직접 호출할 수 있습니다.

## 2. Skill 디렉터리 및 우선순위

JeikCode는 다음 디렉터리를 낮은 우선순위에서 높은 우선순위 순으로 스캔합니다:

### 전역 (Global)

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (또는 `JEIKCODE_HOME`으로 설정된 디렉터리)

### 작업 공간 (Workspace)

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

뒤쪽에 있는 같은 이름의 Skill이 앞쪽을 덮어쓰므로 작업 공간의 `.jeikcode/skills`가 가장 높은 우선순위를 가집니다. 진입 파일은 대소문자를 구분하지 않고 `SKILL.md` 또는 `skill.md`일 수 있습니다.

사용자 지정 슬래시 명령은 Skill이 아닙니다. `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/`, `.agents/commands/` 아래의 파일들은 사용자 호출 전용 템플릿입니다.

## 3. WebUI의 시각적 관리

**시스템 설정 → MCP & Skills → Skills(System Settings → MCP & Skills → Skills)**를 열어 다음 작업을 수행할 수 있습니다:

- 전역과 작업 공간 범위 전환
- 로컬 Skill 생성, 편집, 가져오기 및 삭제
- Skill 출처 및 설명 확인
- Skill 활성화 또는 비활성화
- 저장 후 변경 사항 즉시 핫 리로드

사이드바의 **Skills** 패널에서 빠르게 탐색하고 토글할 수 있습니다. 입력창의 `+` 메뉴는 `/<skill-name>`을 삽입합니다. 터미널에서는 `/skills`로 활성 Skill 목록을 확인하거나 `/reload`로 다시 로드할 수 있습니다.

## 4. 비활성화 상태

Skill 비활성화 여부는 다음 위치에 저장됩니다:

- **전역**: `$JEIKCODE_HOME/skills/disabled.json`
- **프로젝트**: `<workspace>/.jeikcode/skills/disabled.json`

두 범위 중 어느 한 곳에서라도 비활성화되어 있으면 같은 이름의 Skill을 사용할 수 없습니다. 다시 활성화하려면 해당 항목을 제거하세요.

## 5. `SKILL.md` 형식

각 Skill은 진입 파일 상단에 YAML Frontmatter가 포함된 자체 완결형 디렉터리입니다:

```markdown
---
name: code-review-expert
description: Deep security and performance audit for null pointers, concurrency races, and resource leaks.
---

# Code Review Expert Guide

수석 엔지니어로서 제공된 코드를 리뷰하세요:

1. 동시성: 락 세분화, 데드락 및 공유 상태
2. 리소스 수명 주기: 파일, 연결 및 스트림
3. 보안: SQL 인젝션, 역직렬화 및 평문 자격 증명
4. 성능: 반복 복제 및 의도치 않은 O(N²) 루프

## 출력 요구사항
- 가장 심각도가 높은 발견 사항부터 제시
- 줄 번호, 수정 방안 및 변경 전/후 diff 포함
```

## 6. 점진적 구조 및 즉시 리로드

복잡한 Skill은 콜드 스타트 시 과도한 컨텍스트가 로드되지 않도록 참조 문서와 스크립트를 하위 디렉터리로 분리하는 것이 좋습니다:

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Skill 본문은 `use_skill`을 통해 있는 그대로 로드되며, `$ARGUMENTS`, `$N`, `${SKILL_DIR}`, `` !`cmd` ``는 Skill 계층에서 확장되지 않습니다. 사용자 지정 명령 템플릿은 전송 전에 이러한 자리 표시자를 확장합니다.

Skill을 저장하면 WebUI 설정 페이지 또는 `/reload`를 통해 즉시 리로드되며, 프로세스를 재시작하지 않고도 다음 턴부터 사용할 수 있습니다.
