# 대화형 질문 및 승인

모델이 임의로 파괴적인 변경을 가하거나 여러 아키텍처 경로가 있을 때 추측으로 진행하는 것을 방지하기 위해, JeikCode는 **대화형 사용자 확인(interactive user clarification)**과 **작업 승인 게이트(action approval gates)**를 통합하고 있습니다.

---

## 대화형 확인 (`request_user_input`)

작업 요구사항이 모호하거나 실행 가능한 대안이 여러 개 존재하거나 특정 시크릿/자격 증명이 누락된 경우, JeikCode가 능동적으로 입력을 요청합니다:

```text
? Please select the migration strategy:
  ❯ 1. Strategy A: Smooth migration with backward-compatible deprecation
    2. Strategy B: Breaking refactor directly to the new architecture
    3. Strategy C: Custom user approach
```

### 지원되는 질문 형식
1. **단일 선택**: 상호 배타적인 아키텍처 또는 설정 옵션 중 하나를 선택합니다.
2. **다중 선택**: 포함할 여러 컴포넌트, 플래그 또는 테스트 스위트를 체크합니다.
3. **텍스트 입력**: 설정되지 않은 API 토큰, 사용자 지정 포트 번호 또는 파일 경로를 안전하게 입력받습니다.

터미널에서는 방향키, 스페이스바, Enter를 사용하고, WebUI에서는 대화형 카드 버튼을 직접 클릭하세요.

---

## 작업 승인 게이트

JeikCode는 엄격한 안전 경계를 제공하기 위해 작업을 위험 수준별로 분류합니다:

### 1. 자동 승인되는 읽기 작업
- 파일 및 디렉터리 구조 검사(`read`), 패턴 검색(`grep`), 경로 매칭(`glob`)
- AST 코드 그래프를 통한 심볼 추적(`code_explore`)
- 안전한 읽기 전용 셸 명령(예: `git status`, `cargo check`)

### 2. 보호된 파괴적 작업
- 대규모 디렉터리 삭제 또는 일괄 파일 덮어쓰기
- 위험한 셸 호출(`rm -rf`, 프로세스 강제 종료, 권한 상승)
- 검증되지 않은 페이로드를 신뢰할 수 없는 엔드포인트로 전송하는 아웃바운드 네트워크 요청

보호된 작업이 트리거되면 터미널과 WebUI 모두 diff 또는 명령을 강조 표시하고, 사용자가 명시적으로 승인할 때까지 실행을 일시 중지합니다.
