# CodeExplore

CodeExplore는 JeikCode를 기존의 AI 코딩 어시스턴트와 차별화하는 핵심 혁신 기술입니다. JeikCode는 중국어 및 영어 자연어 시맨틱 검색을 기본 지원하는 초저부하·변경 감지형 가중치 코드 그래프 엔진을 내장하고 있습니다.

파일 간 함수 호출과 타입 정의를 추적하든, 자연어와 비즈니스 용어가 섞인 모호한 요구사항을 탐색하든, CodeExplore는 에이전트를 정확한 구현 위치로 안내합니다.

---

## 언어 및 생태계 지원

JeikCode는 주요 프로그래밍 언어에 대한 AST 파싱과 토폴로지 추출을 기본 지원합니다:

| 언어 / 프레임워크 | 파서 | 지원 기능 |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | 구조체, 열거형, 트레이트 구현, 매크로 확장 컨텍스트, 모듈 계층 구조 |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | 클래스, 함수, 화살표 함수, 인터페이스, JSX/TSX 내보내기 및 가져오기 |
| **Python** | Tree-Sitter Python | 클래스, 함수, 데코레이터, 모듈, 동적 참조 |
| **Go** | Tree-Sitter Go | 구조체, 인터페이스, 함수, 패키지 메서드, 리시버 |
| **Java** | Tree-Sitter Java | 클래스, 메서드, 애너테이션, 상속 체인, 인터페이스 구현 |
| **C / C++** | Tree-Sitter C/CPP | 함수 프로토타입, 헤더 참조, 클래스, 네임스페이스 |
| **C#** | Tree-Sitter C# | 클래스, 네임스페이스, 프로퍼티, 비동기 메서드, 패턴 매칭 |
| **Vue** | Tree-Sitter Vue | `<script setup>` Composition API, 템플릿 바인딩, 컴포넌트 의존성 |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | OOP 구조, 함수, 클래스 상속 네트워크 |

---

## 인덱스 구축 및 설정 가이드

### 1. 자동 인덱싱 및 실시간 변경 감시
일반적인 프로젝트 작업 공간 내에서는 **수동 인덱싱이 필요하지 않습니다**. 에이전트가 필요 시 자동으로 인덱스를 초기화하며, 일상적인 개발 중에는 엔진이 파일 저장 이벤트를 감시하여 수동 재빌드 없이 단일 파일 증분 diff 패치(1~3ms 업데이트)를 적용합니다.

### 2. 다중 저장소 모범 사례
여러 독립 저장소가 포함된 상위 디렉터리에서 JeikCode를 실행하는 경우:
- **각 개별 프로젝트 디렉터리 내부에서 실행하거나 인덱스를 구축하는 것을 강력히 권장합니다.**
- 이렇게 하면 프로젝트 간 심볼 충돌과 불필요한 인덱싱 노이즈를 방지할 수 있습니다.
- *예외*: 동일한 저장소 내에 통합 풀스택 아키텍처(예: `web/`과 `server/`)를 공유하는 모노레포.

### 3. 수동 구축

터미널로 전환하지 않고 WebUI 입력창에 `/init`을 바로 입력해 현재 작업 공간의 코드 그래프를 구축할 수 있습니다.

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="코드 그래프를 구축하기 위해 WebUI에 /init 입력"
  title="WebUI에서 빌드"
  description="입력창에서 /init을 선택해 현재 프로젝트의 코드 그래프를 생성합니다."
/>

프로젝트 루트에서 CLI 명령을 실행할 수도 있습니다:

```bash
# 초기 또는 증분 인덱스 빌드
jeikcode init

# 전체 강제 재스캔 및 재빌드 (이전 캐시 삭제)
jeikcode init --force
```

### 4. `code_explore` 도구와의 통합
작업 실행 중 모델은 내장 `code_explore` 도구를 사용하여 코드 그래프를 질의합니다:

```text
User: "Explain how user login JWT authentication and middleware interceptors work."
↓
Agent invokes: code_explore(path="src", query="user login JWT auth middleware")
↓
Code Graph:
1. Expands query via thesaurus to TokenValidator, verify_token, AuthMiddleware
2. Resolves call topology and extracts context code chunks
3. Aggregates upstream interceptor pipelines and downstream route handlers
↓
Agent returns exact execution timeline and file line references
```

정확한 파일명이나 심볼 시그니처를 미리 알지 못해도 상위 수준의 비즈니스 또는 아키텍처 질문을 할 수 있습니다.

---

## 코드 그래프 무시 시스템: .gitignore 및 .codegraphignore

코드 그래프 인덱스가 최대의 신호 대 잡음비와 밀리초 미만의 검색 속도를 유지하도록, 인덱싱 엔진은 **자동 `.gitignore` 정렬**, **독립적인 사용자 지정 분리**, **하드코딩된 기본값**을 지원하는 엄격한 무시 및 필터링 메커니즘으로 동작합니다.

### 1. `.gitignore` 기본 연동
표준 Git 저장소에서 코드 그래프 크롤러(고처리량 `git ls-files` 파이프라인 기반)는 **기본적으로 저장소의 `.gitignore` 규칙을 엄격하게 준수합니다**. 외부 의존성(`node_modules/`, `target/`), 빌드 출력물, 임시 캐시, 로컬 설정 파일은 자동으로 건너뛰며 그래프를 오염시키지 않습니다.

### 2. 심층 분리: 전용 `.codegraphignore`
기업 코드베이스와 팀 워크플로에서는 **특정 파일을 Git에 커밋하여 추적해야 하지만, 코드 그래프에서는 절대 파싱하거나 인덱싱해서는 안 되는** 상황이 자주 발생합니다:
- 대용량 테스트 데이터셋 (Mock JSON, 데이터베이스 픽스처, 대량 SQL 시딩 스크립트)
- 트리 내 벤더 의존성 및 축소된 UMD 번들 (예: 번들링된 UI 라이브러리)
- 자동 생성된 프로토콜 스텁 (Protobuf 출력물, 대용량 ORM 엔티티 매핑)
- 번들링된 정적 바이너리 자산 또는 템플릿 파일

이들을 `.gitignore`에 추가하면 Git이 필요한 코드를 추적하지 못하게 됩니다. **JeikCode는 `.codegraphignore`를 통해 코드 그래프 인덱싱을 Git 무시 규칙으로부터 깔끔하게 분리합니다**:
- **핵심 메커니즘**: **`.codegraphignore`에 선언된 모든 파일이나 패턴은 Git에서 활발히 추적 및 커밋되고 있더라도 코드 그래프 인덱서에서 건너뜁니다!**
- **구문 표준**: 표준 Glob 및 GitIgnore 구문과 완벽하게 호환됩니다(와일드카드 `*`, 디렉터리 앵커 `/`, 부정 패턴 `!` 지원).

#### 설정 위치
다음 위치 중 한 곳에 `.codegraphignore`를 배치할 수 있습니다(로컬 프로젝트에서 전역 범위로 자동 계단식 적용):
1. **작업 공간 루트 (권장)**: `<workspace>/.codegraphignore` (현재 프로젝트에 적용)
2. **프로젝트 숨김 폴더**: `<workspace>/.jeikcode/.codegraphignore`
3. **전역 사용자 설정**: `~/.jeikcode/.codegraphignore` (모든 로컬 프로젝트에 전역 적용)

#### 예제 템플릿
`.codegraphignore`를 생성하거나 편집하여 코드 그래프 파싱에서 제외할 패턴을 지정하세요:

```sh
# ==============================================================================
# .codegraphignore — Code Graph & Symbol Index Ignore Rules
# ==============================================================================
# Regardless of whether files are tracked in Git, matching entries are excluded from CodeGraph.

# 1. Generated & Minified Assets
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. Frontend Dependencies & Build Caches
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Python Virtual Environments & Bytecode
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Java / JVM Build Artifacts
.gradle/
*.class
*.jar
*.war

# 5. Rust Build Targets
target/
*.rlib

# 6. C / C++ / Native Binaries & Symbol Dumps
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. C# / .NET outputs (MSBuild config dirs only; a directory named bin can be source)
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Go / PHP In-tree Vendors
vendor/

# 9. IDEs & OS Metadata
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **핫 리로드**: `.codegraphignore` 변경 사항은 다음 인덱스 재빌드 시(또는 파일 저장으로 증분 감시가 트리거되거나 `jeikcode init --force` 실행 시) 즉시 적용됩니다.

### 3. 내장 하드코딩 안전장치
`.gitignore`나 `.codegraphignore`가 없는 프로젝트에서도 JeikCode 엔진은 내장 방어 필터를 적용합니다:
- **디렉터리 건너뛰기 목록 (`SKIP_DIR_NAMES`)**: `node_modules`, `target`, `obj`, `dist`, `build`, `.venv`, `vendor`, `coverage` 및 기타 빌드/의존성 폴더를 자동으로 가지치기합니다. `bin`이라는 이름의 디렉터리는 유지되며(Rust `src/bin`, Ruby 및 npm `bin/`은 소스임), `bin/Debug` 및 `bin/Release`는 여전히 제외됩니다.
- **생성 파일 감지 (`is_generated_source`)**: `*.designer.cs`, `*.g.cs`, `*.AssemblyAttributes.cs`, `*.min.js`, `*.bundle.js`, `*.map` 등 생성되거나 축소된 파일을 건너뜁니다. 수동 작성된 `Properties/AssemblyInfo.cs`는 인덱스에 유지됩니다.
- **축소된 웹 번들 인터셉터 (`is_minified_web_bundle`)**: Tree-Sitter AST 폭주를 방지하기 위해 고밀도 JS/CSS 파일(>32KB이면서 처음 4KB 내 줄바꿈이 4개 미만인 경우)을 감지합니다.
- **파일당 크기 제한 (`max_index_file_bytes`)**: 웹 스크립트/스타일은 256KB, 일반 소스 코드는 768KB 상한이 적용됩니다.
