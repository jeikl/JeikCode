# API 호환 엔드포인트 (OpenAI, Anthropic)

`jeikcode --host` 또는 `jeikcode serve`로 실행하면 JeikCode는 WebUI와 동일한 포트에서 표준 LLM 호환 HTTP 엔드포인트를 노출합니다. 서드파티 클라이언트, IDE 플러그인, 번역 도구, 자동화 에이전트가 기존 SDK를 사용해 그대로 연결할 수 있습니다.

이 엔드포인트들은 **무상태(stateless) 프록시가 아닙니다**. JeikCode는 상태 저장형 에이전트 백엔드이며, 프롬프트, 대화 기록, 도구, 체크리스트, 컴팩션, 아웃라인이 모두 서버에 존재합니다. 각 요청은 사용자가 WebUI 입력창에 입력하고 전송을 누르는 것과 동일하게 처리됩니다. 가장 최신의 사용자 메시지만 수락되며, 이후의 모든 흐름은 백엔드가 관리합니다.

---

## 1. 지원되는 엔드포인트

| 메서드 | 경로 | 프로토콜 및 설명 |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | **OpenAI Chat Completions** 호환 프로토콜 (SSE 스트리밍, 사고 블록, 도구 호출) |
| `POST` | `/v1/responses` | **OpenAI Responses** 호환 프로토콜 |
| `POST` | `/v1/messages` | **Anthropic Claude Messages** 프로토콜 |
| `GET` | `/v1/models` | 마운트된 모든 모델 목록 조회 (ID 형식: `account/model`) |
| `GET` | `/v1/anthropic/models` | Anthropic 형식의 모델 목록 (동일한 `account/model` ID) |
| `GET` | `/v1/models/{id}` | 단일 모델 조회 (슬래시 안전) |
| `GET` | `/v1/sessions` | JeikCode 세션 목록 조회 (`?user=<session-key>`로 필터링 가능) |
| `GET` | `/v1/sessions/{id}` | UUID, 접두사 또는 정확한 `user` 키로 단일 세션 읽기 |

세 가지 채팅 엔드포인트는 각각의 네이티브 와이어 포맷을 수락하고 네이티브 응답/SSE 형태를 반환합니다. JeikCode 전용 메타데이터는 `jeikcode` 객체 아래에 추가적으로 포함되므로 표준 SDK 파서가 안전하게 무시할 수 있습니다.

---

## 2. 인증

시작 시 설정한 Bearer 토큰을 전달하세요:

```http
Authorization: Bearer <your-token>
```

데몬을 `--no-token`으로 시작한 경우에만 이 헤더를 생략할 수 있습니다.

---

## 3. 대화 시맨틱

### 3.1 가장 최신 사용자 메시지만 수락

대화 기록은 백엔드가 소유합니다. 모든 요청에 대해:

- **마지막 `role=user` 메시지**만 새 턴으로 사용됩니다.
- 이전의 `user` / `assistant` / `tool` 메시지(후행 어시스턴트 프리필 포함)는 무시됩니다.
- 가능하면 새 사용자 메시지를 마지막 메시지로 전송하세요. 뒤에 이어지는 assistant/tool 행은 재생되지 않고 무시됩니다.
- 클라이언트의 `system` / `developer` 메시지와 OpenAI Responses의 `instructions`는 무시됩니다. 백엔드 시스템 프롬프트, 프로젝트 규칙(`AGENTS.md`), 메모리, Skills, MCP 도구 및 용어집만이 유일한 지시 소스입니다.
- 요청의 마지막 메시지로 새 사용자 메시지만 전송하세요. 전체 대화를 다시 보내지 마세요.

이는 의도된 설계이며, 얇은 프론트엔드가 WebUI로 메시지 하나를 전송하는 것과 동일한 계약입니다. 또한 클라이언트 측 히스토리로는 누락된 서버 측 세션을 대체할 수 없으므로, `user`를 생략하면 모든 요청이 새 세션으로 취급됩니다.

### 3.2 `user`가 세션 키입니다

`user`는 단순한 남용 추적 식별자가 아니라 영속적인 세션 키입니다:

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analyze this repository" }]
}
```

- 동일한 `user` 값: 동일한 JeikCode 세션을 이어갑니다.
- 다른 `user` 값: 다른 세션을 생성합니다.
- 생략되거나 비어 있는 `user`: 해당 요청에 대해 임시 `api-<uuid>` 키가 생성됩니다. 익명 요청은 절대 전역 세션을 공유하지 않습니다.

서버는 이 키를 세션과 함께 불변의 `protocol_key`로 저장하므로 WebUI에서 세션 이름을 변경해도 API 재개가 깨지지 않습니다. 응답에는 항상 해석된 식별 정보가 포함됩니다:

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

`user`를 설정할 수 없는 클라이언트는 진단용으로 `jeikcode.session_id`를 읽을 수 있지만, 공식적으로 지원되는 재개 계약은 `user` 키입니다. 별도의 커스텀 헤더나 추가 필드는 필요하지 않습니다.

### 3.3 Auto 모드, 승인 모달 없음

모든 `/v1/*` 턴은 강제로 **Auto** 승인 모드로 실행됩니다:

- `permission_request`나 대화형 승인 모달이 뜨지 않습니다.
- `user_input_request` 모달이 뜨지 않습니다.
- WebUI 전역 모드 스위치(Plan / Build / Accept Edits)는 API 턴에 영향을 주지 않습니다.
- 모델이 `request_user_input`을 호출하면 질문이 어시스턴트의 최종 텍스트로 반환되고 도구 호출은 거절되어 모델이 다음 사용자 메시지를 기다립니다. API 클라이언트는 다음 사용자 메시지를 보내 응답하면 됩니다.

이는 "모델이 일반 텍스트로 질문하는" 모드입니다. 요청이 브라우저 상호작용 때문에 블로킹되는 일은 절대 없습니다.

### 3.4 턴 실행 중 두 번째 요청이 오면 선점(preempt)

이 엔드포인트들은 최신 우선(latest-wins) 시맨틱을 사용합니다:

- 첫 번째 턴이 실행 중인 상태에서 동일한 `user`로 두 번째 요청이 들어오면 첫 번째 턴을 중지합니다.
- 서버는 첫 번째 턴의 스냅샷/화면 플러시를 기다린 뒤 새 턴을 시작합니다.
- 이는 `/chat/steer`가 아니라 WebUI의 **Stop + Send** 경로(이미 대기 중인 steer 카드에서 "Send now"의 `promote` 분기)와 동일합니다.
- 대기는 최대 60초로 제한됩니다. 이전 턴이 시간 내에 해제되지 않으면 요청은 HTTP 409 `session_busy`를 반환합니다.

진정한 턴 중간 조향(mid-turn steering)은 상태 저장형 대화형 기능이므로 1요청/1응답 OpenAI/Anthropic 호출에서는 표현할 수 없습니다. 한 턴 내에 두 개의 메시지를 보내고 싶은 클라이언트는 WebUI 또는 향후 제공될 명시적 steer 채널을 사용해야 합니다.

### 3.5 모델과 도구

- `model`은 매 요청마다 해석됩니다. `/v1/models`의 `account/model` ID는 물론 기본 와이어 모델 이름과 레거시 카탈로그 키도 허용됩니다. 응답은 정규화된 `account/model` ID를 반환합니다.
- JeikCode의 백엔드 도구는 서버에서 실행되며, 도구 호출은 프로토콜의 네이티브 형식으로 스트리밍 반환됩니다.
- 클라이언트가 제공한 도구 정의와 `role=tool` 히스토리는 사용되지 않습니다. 에이전트가 클라이언트 측 도구 루프를 기대한다면 이 엔드포인트는 무상태 모델 제공자가 아니므로 WebUI나 전용 에이전트 연동을 사용하세요.
- 가장 최신 사용자 메시지에 포함된 이미지는 선택한 모델(또는 모델이 텍스트 전용인 경우 설정된 비전 전처리기)로 전달됩니다.

### 3.6 스트리밍 및 비스트리밍

- `stream: true`는 네이티브 SSE 청크(`/v1/chat/completions`, `/v1/responses`) 또는 Anthropic SSE 이벤트를 반환합니다.
- `stream: false`는 단일 JSON 응답을 반환합니다. 비스트림 수집기는 Todo-guard 폴백과 함께 최종 사용자 대상 답변을 전달합니다. 즉, 턴이 실질적인 답변 이후 todo 도구로 끝난 경우 짧은 마무리 멘트 대신 도구 호출 전 답변이 선택됩니다.
- HTTP 연결을 닫으면 소유 중인 턴이 취소되므로 클라이언트 타임아웃 시 토큰이 계속 소모되지 않습니다.

---

## 4. 예제

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analyze the architecture of this codebase"}
    ],
    "stream": true
  }'
```

동일한 대화를 이어가려면 같은 `user`와 새로운 사용자 메시지만 보내세요:

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Now focus on the daemon session admission path"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "Summarize the likely failure modes of this change",
    "stream": true
  }'
```

`input`은 문자열이거나 `message` / `input_text` 항목 배열일 수 있으며, 가장 최신 사용자 턴에는 `input_image`도 허용됩니다. `instructions`는 와이어 수준에서 수락되지만 백엔드 프롬프트가 권위를 가지므로 무시됩니다.

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "Explain the session outline pipeline"}
    ],
    "stream": true
  }'
```

Anthropic의 `system` 필드도 같은 이유로 수락되지만 무시됩니다.

### 4.4 모델 및 세션 목록 조회

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. 호환성 참고 사항

| 동작 | 계약 |
| :--- | :--- |
| 와이어 포맷 | 네이티브 OpenAI Chat Completions, OpenAI Responses, Anthropic Messages 형식 |
| 대화 기록 | 서버 소유; 클라이언트 히스토리 무시 |
| 클라이언트 시스템 프롬프트 | 무시 |
| 클라이언트 도구 / 도구 결과 | 사용되지 않음; JeikCode 백엔드 도구가 대신 실행됨 |
| 세션 식별자 | `user` 키; 같은 키면 재개, 다른 키면 새 세션 |
| `user` 누락 시 | 임시 `api-<uuid>`; 전역 세션 공유 없음 |
| 승인 모드 | 강제 Auto; 권한 또는 사용자 입력 모달 없음 |
| 실행 중 두 번째 요청 | steer가 아닌 선점(중지 + 새 턴) |
| 비스트림 최종 답변 | 마지막 실질적 답변 (Todo-guard 폴백 포함) |
| 연결 끊김 | 소유 중인 턴 취소 |

클라이언트가 대화를 "잊어버리는" 것처럼 보인다면, 매 요청마다 동일한 `user` 키를 전송하고 있는지와 클라이언트 자신의 `messages` 히스토리가 재생되기를 기대하고 있지는 않은지 확인하세요. `user`를 생략하면 의도적으로 매 요청이 새 세션이 됩니다.

---

## 6. 문제 해결

- **답변이 클라이언트의 시스템 프롬프트를 무시합니다.** 정상 동작입니다. 백엔드 프롬프트가 유일한 권위를 가집니다.
- **모델이 이전 클라이언트 메시지를 보지 못합니다.** 정상 동작입니다. 가장 최신 사용자 메시지만 수락됩니다. `user`를 재사용하여 대화를 이어가세요.
- **WebUI에 예상과 다른 세션이 표시됩니다.** 응답의 `jeikcode.session_id`와 `user`를 확인하세요. `user`가 생략되어 `api-<uuid>` 키로 세션이 생성되었을 수 있습니다.
- **요청이 409 `session_busy`를 반환합니다.** 이전 턴이 60초 내에 해제되지 않았습니다. WebUI에서 중지하거나 현재 턴이 정리된 뒤 다시 시도하세요.
- **클라이언트 측 도구 루프가 멈춥니다.** 이 엔드포인트는 클라이언트 도구 결과를 수락하지 않습니다. 서버 측 도구나 전용 에이전트 클라이언트를 사용하세요.
