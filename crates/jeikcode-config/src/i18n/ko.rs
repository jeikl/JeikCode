use super::messages::{CompactFoldReason, Msg};
use std::borrow::Cow;

pub(super) fn ko(msg: Msg<'_>) -> Cow<'static, str> {
    match msg {
        Msg::SessionShared => "현재 세션이 공유되었습니다 (브라우저와 실시간 동기화)".into(),
        Msg::SessionModelRequired => "모델이 설정되지 않았습니다: 대화를 시작하기 전에 /model 또는 /provider 명령어로 모델을 추가해 주세요.".into(),
        Msg::ConfigSyncIntroduction => "\n🔍 기본 구성 변경이 감지되었습니다(사용자 지정 모델, 기본 모델 선택 및 티어는 보호됩니다):\n   MCP / skills 항목은 기본적으로 선택 해제되어 있습니다. 덮어쓰려면 스페이스바로 선택하세요.\n   대상 파일/디렉터리(↑/↓ 이동, [Space] 선택/해제, [d] 차이 보기, [a] 전체 선택, [Enter] 업데이트, [ESC] 건너뛰기):\n".into(),
        Msg::ConfigSyncSourceTarget { change, source, target } => match change {
            super::ConfigSyncChange::New => format!("원본: {source} → 대상(새로 만들기): {target}").into(),
            super::ConfigSyncChange::Modified => format!("원본: {source} → 대상(덮어쓰기): {target}").into(),
            super::ConfigSyncChange::Obsolete => format!("대상(정리/이전): {target}").into(),
        },
        Msg::ServerNoServices => "설치된 JeikCode 서비스가 없습니다.".into(),
        Msg::WelcomeBannerLine1 => "JeikCode에 오신 것을 환영합니다 — 터미널 AI 코딩 어시스턴트".into(),
        Msg::WelcomeBannerLine2 => "질문이나 작업을 입력하여 대화를 시작하세요. / 를 입력하면 명령어 목록이 표시됩니다.".into(),
        Msg::WelcomeOptionConfigureManually => "수동 구성".into(),
        Msg::WelcomeOptionConfigureManuallyHint => "API 키 및 엔드포인트 직접 입력".into(),
        Msg::WelcomeOptionSkip => "지금은 건너뛰기".into(),
        Msg::WelcomeOptionSkipHint => "대화 화면으로 바로 이동, 나중에 설정".into(),
        Msg::WelcomeTipsHeading => "시작 가이드:".into(),
        Msg::WelcomeTipModel => "현재 모델 전환".into(),
        Msg::WelcomeTipProvider => "제공자 관리".into(),
        Msg::WelcomeTipModels => "모델 관리".into(),
        Msg::WelcomeTipResume => "세션 기록 보기".into(),
        Msg::WelcomeTipSkills => "사용 가능한 스킬 목록".into(),
        Msg::WelcomeTipPlugin => "플러그인 및 마켓플레이스 관리".into(),
        Msg::WelcomeTipWebui => "웹 UI 열기".into(),
        Msg::WelcomeTipMcp => "MCP 서버 상태 확인".into(),
        Msg::WelcomeTipPlan => "Plan 모드 확인 및 전환".into(),
        Msg::WelcomeTipSession => "새 대화 세션 시작".into(),
        Msg::WelcomeTipGoal => "목표 기반 에이전트 모드".into(),
        Msg::WelcomeTipInit => "프로젝트 구성 초기화".into(),
        Msg::WelcomeTipLanguage => "언어 전환".into(),
        Msg::ProviderPanelTabAccounts => "공급자".into(),
        Msg::ProviderPanelTabModels => "모델".into(),
        Msg::ProviderPanelEmptyAccounts => "（공급자가 없습니다 — Ctrl+A를 눌러 추가）".into(),
        Msg::ProviderPanelTabEndpoints => "엔드포인트".into(),
        Msg::ProviderPanelAddEndpointRow => "+ 엔드포인트 추가".into(),
        Msg::ProviderPanelEndpointsHint => "Enter 기본값 · Ctrl+A 추가 · Ctrl+E 편집 · Ctrl+Dx2 삭제 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredEndpointsHint { account } =>
            format!("[{account}] · Enter 기본값 · Ctrl+A 추가 · Ctrl+E 편집 · Ctrl+Dx2 삭제 · Tab 전체 · Esc").into(),
        Msg::ProviderPanelAddEndpointTitle => "[엔드포인트 추가]".into(),
        Msg::ProviderPanelEditEndpointTitle { id } =>
            format!("[엔드포인트 {id} 편집]").into(),
        Msg::ProviderPanelEndpointFormHint => "Space 전환 · Ctrl+S 저장 · Esc 뒤로".into(),
        Msg::ProviderPanelEndpointSaved => "엔드포인트를 저장했습니다.".into(),
        Msg::ProviderPanelNoMatchingAccounts => "（일치하는 공급자가 없습니다）".into(),
        Msg::ProviderPanelEmptyModels => "（모델이 없습니다 — Ctrl+A를 눌러 추가, 상위 /models 가져오기）".into(),
        Msg::ProviderPanelNoMatchingModels => "（일치하는 모델이 없습니다）".into(),
        Msg::ProviderPanelLegacyBadge => "레거시".into(),
        Msg::ProviderPanelDefaultBadge => "기본값".into(),
        Msg::ProviderPanelModelCount { count } => format!("{count}개 모델").into(),
        Msg::ProviderPanelAddModelRow => "+ 모델 추가".into(),
        Msg::ProviderPanelAddProviderRow => "+ 사용자 정의 공급자 추가".into(),
        Msg::ProviderPanelCustomProvider => "사용자 정의 공급자".into(),
        Msg::ProviderPanelAccountsHint =>
            "Ctrl+A 추가 · Enter/Ctrl+E 수정 · Ctrl+Dx2 삭제 · Tab · Esc".into(),
        Msg::ProviderPanelModelsHint =>
            "Enter 기본값 · Ctrl+A 추가 · Ctrl+E 수정 · Ctrl+Dx2 삭제 · Tab · Esc".into(),
        Msg::ProviderPanelFilteredModelsHint { account } =>
            format!("[{account}] · Enter 기본값 · Ctrl+A 추가 · Ctrl+E 수정 · Ctrl+Dx2 삭제 · Tab 전체 · Esc").into(),
        Msg::ProviderPanelModelSaved { model } => format!("모델 \"{model}\"이(가) 저장되었습니다.").into(),
        Msg::ProviderPanelImageDirectWhileVlSet => {
            "이미지가 이 모델로 직접 전송됩니다. VL을 사용하려면 이미지 입력을 끄세요.".into()
        }
        Msg::ProviderPanelAddTitle => "[공급자 추가]".into(),
        Msg::ProviderPanelEditAccountTitle { account } =>
            format!("[공급자 {account} 수정]").into(),
        Msg::ProviderPanelAddModelTitle => "[모델 추가]".into(),
        Msg::ProviderPanelEditModelTitle => "[모델 수정]".into(),
        Msg::ProviderPanelFieldVendor => "제공자".into(),
        Msg::ProviderPanelFieldProvider => "공급자".into(),
        Msg::ProviderPanelFieldAccount => "공급자".into(),
        Msg::ProviderPanelFieldEndpoint => "엔드포인트".into(),
        Msg::ProviderPanelFieldEndpoints { count } => format!("엔드포인트 ({count})").into(),
        Msg::ProviderPanelEndpointCount { count } => format!("{count}개 엔드포인트").into(),
        Msg::ProviderPanelEndpointFullUrl => "사용자 지정".into(),
        Msg::ProviderPanelSaveButton => "저장".into(),
        Msg::ProviderPanelFieldName => "이름".into(),
        Msg::ProviderPanelFieldProtocol => "프로토콜".into(),
        Msg::ProviderPanelRequired => "(필수)".into(),
        Msg::ProviderPanelLocked => "(잠김)".into(),
        Msg::ProviderPanelFieldBaseUrl => "Base URL".into(),
        Msg::ProviderPanelFieldApiKey => "API 키".into(),
        Msg::ProviderPanelFieldModel => "모델".into(),
        Msg::ProviderPanelFieldWindow => "컨텍스트 창 크기".into(),
        Msg::ProviderPanelFieldMaxTokens => "최대 출력".into(),
        Msg::ProviderPanelRecommended => "추천".into(),
        Msg::ProviderPanelCapabilitySourceVendorList => "공급자 선언".into(),
        Msg::ProviderPanelCapabilitySourceModelsDev => "카탈로그 합의".into(),
        Msg::ProviderPanelCapabilitySourceNameInference => "이름 기반 추론".into(),
        Msg::ProviderPanelCapabilitySourceUnknown => "감지되지 않음".into(),
        Msg::ProviderPanelFieldSupportsVision => "이미지 입력".into(),
        Msg::ProviderPanelVisionYes => "예 [✓]".into(),
        Msg::ProviderPanelVisionNo => "아니오 [ ]".into(),
        Msg::ProviderPanelFieldSupportsVideo => "비디오 입력 지원 여부?".into(),
        Msg::ProviderPanelFieldSupportsAudio => "오디오 입력 지원 여부?".into(),
        Msg::ProviderPanelFieldSupportsRichMedia => "문서 및 리치 미디어 입력 지원 여부?".into(),
        Msg::ProviderPanelFieldReasoningModel => "추론 모델".into(),
        Msg::ProviderPanelFieldReasoningHistory => "추론 기록".into(),
        Msg::ProviderPanelReasoningYes => "예 [✓]".into(),
        Msg::ProviderPanelReasoningNo => "아니오 [ ]".into(),
        Msg::ProviderPanelFieldMakeDefault => "기본값으로 설정".into(),
        Msg::ProviderPanelSwitchHint => "".into(),
        Msg::ProviderPanelSearchHint => "Enter".into(),
        Msg::ProviderPanelPickProviderTitle => "제공업체 선택".into(),
        Msg::ProviderPanelPickAccountTitle => "공급자 선택".into(),
        Msg::ProviderPanelPickEndpointTitle => "엔드포인트 선택".into(),
        Msg::ProviderPanelSelectHint => "Enter 확인 · Esc 뒤로".into(),
        Msg::ProviderPanelEnterSearch => "Enter 검색".into(),
        Msg::ProviderPanelNoMatches => "일치하는 항목 없음".into(),
        Msg::ProviderPanelEnvHint { env } => format!("비워둘 경우 ${env} 사용").into(),
        Msg::ProviderPanelDefaultValue => "자동 추천".into(),
        Msg::ProviderPanelKeepOriginal => "비워둘 경우 현재 값 유지".into(),
        Msg::ProviderPanelProviderFormHint => "Space 전환 · Esc 뒤로".into(),
        Msg::ProviderPanelAccountFormHint => "Esc 뒤로".into(),
        Msg::ProviderPanelAddAccountHint => "Space 전환 · Ctrl+N 추가 · Ctrl+D 삭제 · Ctrl+S 저장 · Esc 뒤로".into(),
        Msg::ProviderPanelEditAccountLockedHint => "Space 전환 · Ctrl+S 저장 · Esc 뒤로".into(),
        Msg::ProviderPanelEditAccountHint => "Space 전환 · Ctrl+N 추가 · Ctrl+D 삭제 · Ctrl+S 저장 · Esc 뒤로".into(),
        Msg::ProviderPanelAccountNeedsKeyHint => "(이 공급자는 아직 구성되지 않았습니다)".into(),
        Msg::ProviderPanelModelFormHint => "Space 전환 · Ctrl+S 저장 · Esc 뒤로".into(),
        Msg::ProviderPanelModelPlaceholder => "—".into(),
        Msg::ProviderPanelUpstreamListLabel => "상위 모델 목록".into(),
        Msg::ProviderPanelUpstreamPickHint => "Tab/Enter".into(),
        Msg::ProviderPanelUpstreamLoading => "로딩 중…".into(),
        Msg::ProviderPanelUpstreamLoaded { n } =>
            format!("{n}개 모델").into(),
        Msg::ProviderPanelUpstreamEmpty => "상위 모델 목록이 비어 있습니다. 모델 ID를 직접 입력하세요".into(),
        Msg::ProviderPanelUpstreamFailed { error } =>
            format!("상위 목록 조회 실패 ({error}). 모델 ID를 직접 입력하세요").into(),
        Msg::ProviderPanelUpstreamNoUrl => "상위 URL이 없습니다. 모델 ID를 직접 입력하세요".into(),
        Msg::ModelPickerTitle => "모델 선택".into(),
        Msg::ModelPickerSearchPlaceholder => "모델, 제공자, 유형으로 검색…".into(),
        Msg::ModelsManagerTitle => "모델 관리".into(),
        Msg::ModelsManagerHint => "Enter 편집 · Ctrl+A 추가 · Ctrl+D 삭제 · Esc 뒤로".into(),
        Msg::ModelsAddNewRow => "+ 새 모델 추가".into(),
        Msg::ModelsDeleteConfirmTitle => "모델 삭제".into(),
        Msg::ModelsDeleteConfirmBody { provider, model } =>
            format!("{provider} · {model} 모델을 삭제할까요?").into(),
        Msg::ModelsDeleteConfirmYes => "삭제".into(),
        Msg::ModelsDeleteConfirmNo => "취소".into(),
        Msg::ModelPickerNoModelsConfigured => "(구성된 모델이 없습니다 — /provider 명령어로 추가하세요)".into(),
        Msg::ModelPickerNoModelsMatch => "(일치하는 모델이 없습니다)".into(),
        Msg::ModelPickerNoModelsMatchQuery { query } =>
            format!("(\"{query}\"와(과) 일치하는 모델이 없습니다 — Backspace를 눌러 지우기)").into(),
        Msg::ModelSwitched { provider, model } =>
            format!("  현재 세션이 {provider} · {model}(으)로 전환되었습니다\n").into(),
        Msg::ModelSwitchedAndDefault { provider, model } =>
            format!("  {provider} · {model}(으)로 전환되었으며 새 세션의 기본값으로 설정되었습니다\n").into(),
        Msg::LanguageSwitched { label, locale } =>
            format!("✓ 언어가 {label} ({locale})(으)로 변경되었습니다\n").into(),
        Msg::CmdDescHelp => "도움말 및 사용 가능한 명령어 보기".into(),
        Msg::CmdDescModel => "모델 전환".into(),
        Msg::CmdDescProvider => "공급자 추가".into(),
        Msg::CmdDescQuit => "JeikCode 대화 종료".into(),
        Msg::StreamStalled => "esc를 눌러 취소".into(),
        Msg::CompactNothingShort => "（압축할 필요 없음 — 대화가 짧음）\n".into(),
        Msg::CompactStarting => "（LLM 요약으로 압축 중...）\n".into(),
        Msg::CompactInterrupted => "（압축이 중단됨 — coding runtime 이 변경되었거나 중지됨）\n".into(),
        Msg::CompactWindowTooSmall { window, overhead } =>
            format!("대상 모델의 컨텍스트 창({window})이 시스템 지침, 도구 정의 및 요약 오버헤드(약 {overhead})를 담기에 너무 작습니다. 자동 압축이 일시 중지되었습니다. 창 크기를 늘리거나 더 큰 모델로 전환하거나 새 세션을 시작하세요.").into(),
        Msg::CompactModelDownshiftNote { from_window, to_window } =>
            format!("이전 모델로 축소 압축 완료 ({from_window} → {to_window})").into(),
        Msg::CompactUnavailableDuringSync => "라이브 동기화 중에는 압축할 수 없습니다. 먼저 /sync off 를 실행하세요".into(),
        Msg::CompactUnavailableDuringResync => "로컬 runtime 이 최신 동기화 대화를 복원할 때까지 압축할 수 없습니다".into(),
        Msg::LocalRuntimeRestorePending => "로컬 runtime 이 동기화 대화를 복원 중입니다. 잠시 기다려 주세요".into(),
        Msg::LocalRuntimeRestoreTimedOut => "로컬 runtime 복원 시간이 초과되었습니다. Live 동기화로 다시 연결했습니다".into(),
        Msg::CompactNothingNoSavings { before, after } =>
            format!("（압축할 필요 없음 — 토큰을 절약할 수 없음: {} → {}）\n", before, after).into(),
        Msg::CompactDropped { messages, before, after } =>
            format!("（압축됨 — {}개 메시지 삭제, {} → {} tokens）\n", messages, before, after).into(),
        Msg::Compacting => "압축 중…".into(),
        Msg::CompactingSlow => "압축 중…（느림）".into(),
        Msg::CompactMarkDrain { messages, before, after } =>
            format!("압축됨 · {}개 요약 · ~{}→~{} tok", messages, before, after).into(),
        Msg::CompactMarkStub { saved, reason } if reason.is_empty() =>
            format!("도구 출력 접힘 · ~{} tok 절약", saved).into(),
        Msg::CompactMarkStub { saved, reason } =>
            format!("도구 출력 접힘 ({}) · ~{} tok 절약", reason, saved).into(),
        Msg::CompactFoldReason(reason) => match reason {
            CompactFoldReason::ColdCache => "콜드 캐시 유휴 무료 접기",
            CompactFoldReason::PrecomputeUnavailable =>
                "사전 압축 실패, 엔지니어링 접기 실행",
            CompactFoldReason::MaxWatermark => "최대 수위 도달, 긴급 엔지니어링 접기",
            CompactFoldReason::ColdWatermark => "콜드 캐시 수위 도달, 엔지니어링 접기",
            CompactFoldReason::Threshold => "압축 기준선 도달, 엔지니어링 접기",
            CompactFoldReason::Suppressed => "요약이 억제되어 엔지니어링 접기로 전환",
            CompactFoldReason::SummaryFailed => "요약 실패, 도구 출력 접기로 폴백",
            CompactFoldReason::SummaryTimedOut => "요약 시간 초과, 도구 출력 접기로 폴백",
            CompactFoldReason::ManualFallback =>
                "수동 압축에 요약할 항목이 없어 도구 출력 접기로 폴백",
            CompactFoldReason::OverflowFold => "컨텍스트 초과, 도구 출력 긴급 접기",
            CompactFoldReason::OverflowTruncate => "컨텍스트 초과, 과도하게 긴 메시지 잘라내기",
        }
        .into(),
        Msg::AgentRetryEmpty { attempt, max, wait } => if wait > 0 {
            format!("모델이 빈 응답을 반환했습니다. {wait}초 후 재시도합니다({attempt}/{max})…")
        } else {
            format!("모델이 빈 응답을 반환했습니다. 재시도 중입니다({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryThinking { attempt, max, wait } => if wait > 0 {
            format!("모델이 추론 내용만 반환했습니다. {wait}초 후 재시도합니다({attempt}/{max})…")
        } else {
            format!("모델이 추론 내용만 반환했습니다. 재시도 중입니다({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryMalformed { attempt, max, wait } => if wait > 0 {
            format!("응답 형식이 올바르지 않습니다. {wait}초 후 재시도합니다({attempt}/{max})…")
        } else {
            format!("응답 형식이 올바르지 않습니다. 재시도 중입니다({attempt}/{max})…")
        }.into(),
        Msg::AgentRetryFirstToken { secs, attempt, max } =>
            format!("모델 지연이 높습니다: {secs}초 동안 응답이 없어 재시도 중입니다({attempt}/{max})…").into(),
        Msg::AgentRetryApi { reason, wait, attempt, max } =>
            format!("API 오류 {reason}, {wait}초 후 재시도합니다({attempt}/{max})…").into(),
        Msg::AgentOverWindow { estimate_k, window_k, buffer_k } =>
            format!(
                "요청 크기가 약 {estimate_k}K tokens로 컨텍스트 임계치에 도달했습니다(창 ~{window_k}K − 여유 {buffer_k}K). 입력을 줄이거나 더 큰 컨텍스트 모델로 전환하세요."
            ).into(),
        Msg::AgentContextOverflow { round, attempt } =>
            format!("{round}라운드에서 컨텍스트가 초과되었습니다(시도 {attempt}회). 압축 후 재시도합니다").into(),
        Msg::AgentReasoningCompatFallback =>
            "현재 모델이 이전 타 모델의 추론 기록을 거부하여 호환되지 않는 블록을 제외하고 재시도합니다".into(),
        Msg::AgentReasoningCompatRecovered =>
            "이 모델에 대해 호환되지 않는 이전 추론 기록을 분리하고 요청을 복구했습니다(원본 기록은 유지됨)".into(),
        Msg::AgentStreamReconnecting { attempt, max } =>
            format!("스트림 유휴 시간 초과 — 다시 연결 중({attempt}/{max})").into(),
        Msg::AgentResponseTruncated => "응답이 길이 제한으로 잘렸습니다: finish_reason=length".into(),
        Msg::AgentUnsupportedSnapshot { version, supported } =>
            format!("지원되지 않는 스냅샷 버전 {version}(지원 버전 {supported})이므로 빈 세션으로 시작합니다").into(),
        Msg::AgentModelHighLatencyTerminal { retries, secs } =>
            format!("모델 지연 시간이 너무 깁니다. 잠시 후 다시 시도해 주세요({retries}회 연속 {secs}초 내 첫 응답 없음)").into(),
        Msg::AgentExhaustedMalformed { max } =>
            format!("모델이 구문 분석할 수 없는 응답을 {max}회 연속 반환했습니다(상위 서비스 일시 오류). 바로 재시도하거나 잠시 후 다시 시도하세요.").into(),
        Msg::AgentExhaustedThinkingOverWindowIntro { max } =>
            format!("모델이 본문이나 도구 호출 없이 추론만 {max}회 연속 반환했습니다. 요청이 컨텍스트 한도를 초과했으므로 입력을 줄이거나 /compact 후 재시도하세요.").into(),
        Msg::AgentExhaustedThinkingOverWindowSize { max, prompt_k, window_k } =>
            format!("모델이 본문이나 도구 호출 없이 추론만 {max}회 연속 반환했습니다. 현재 요청은 약 {prompt_k}K tokens로 모델 한도(약 {window_k}K)에 근접했으므로 /compact 또는 입력 축소를 권장합니다.").into(),
        Msg::AgentExhaustedThinkingGeneric { max } =>
            format!("모델이 본문이나 도구 호출 없이 추론만 {max}회 연속 반환했습니다. 바로 재시도하거나 잠시 후 다시 시도하세요.").into(),
        Msg::AgentExhaustedEmptyOverWindowIntro { max } =>
            format!("모델이 빈 응답을 {max}회 연속 반환했습니다. 요청이 컨텍스트 한도를 초과했으므로 입력을 줄이거나 /compact 후 재시도하세요.").into(),
        Msg::AgentExhaustedEmptyOverWindowSize { max, prompt_k, window_k } =>
            format!("모델이 빈 응답을 {max}회 연속 반환했습니다. 현재 요청은 약 {prompt_k}K tokens로 모델 한도(약 {window_k}K)에 근접했으므로 /compact 또는 입력 축소를 권장합니다.").into(),
        Msg::AgentExhaustedEmptyGeneric { max } =>
            format!("모델이 빈 응답을 {max}회 연속 반환했습니다(컨텍스트 길이와 무관한 일시적 상위 오류). 바로 재시도하거나 잠시 후 다시 시도하세요.").into(),
        Msg::AgentStatusRateLimited => "요청 속도 제한을 초과했거나 할당량이 소진되었습니다".into(),
        Msg::AgentStatusUpstreamUnavailable => "상위 서비스를 일시적으로 사용할 수 없습니다".into(),
        Msg::AgentStatusResponseTimeout => "모델 응답 시간이 초과되었습니다".into(),
        Msg::AgentStatusConnectionFailed => "네트워크 연결에 실패했습니다".into(),
        Msg::AgentStatusInsufficientBalance => "계정 잔액이 부족합니다".into(),
        Msg::AgentStatusUnauthorized => "API 키 인증에 실패했거나 만료되었습니다".into(),
        Msg::StreamReadRetryExhausted { attempts } =>
            format!("네트워크 연결이 끊어졌습니다: 원격 호스트가 연결을 종료하거나 재설정했으며 {attempts}회 자동 재연결에 실패했습니다. 다시 시도할 수 있습니다.").into(),
        Msg::StreamReadPartialResponse =>
            "응답이 중단되었습니다: 안전하게 보관된 부분 응답이 유지되므로 이어서 진행할 수 있습니다.".into(),
        Msg::StreamReadInterrupted =>
            "네트워크 연결이 끊어졌습니다: 원격 호스트가 연결을 종료하거나 재설정했습니다. 다시 시도할 수 있습니다.".into(),
        Msg::AgentAutoRetry { max } =>
            format!("연결이 끊어져 현재 출력을 유지한 채 자동 재연결 중입니다(최대 {max}회)…").into(),
        Msg::AgentRetryProgress { attempt, max } =>
            format!("연결이 끊어졌으며 현재 출력을 유지한 채 재시도 중입니다({attempt}/{max})").into(),
        Msg::AgentRetryStallProgress { attempt, max, has_output } => if has_output {
            format!("스트림 유휴 시간 초과: 현재 출력을 유지한 채 재시도 중({attempt}/{max})")
        } else {
            format!("스트림 유휴 시간 초과: 재시도 중({attempt}/{max})")
        }.into(),
        Msg::AgentRetryDropProgress { attempt, max, has_output } => if has_output {
            format!("네트워크 연결 끊김: 현재 출력을 유지한 채 재시도 중({attempt}/{max})")
        } else {
            format!("네트워크 연결 끊김: 재시도 중({attempt}/{max})")
        }.into(),
        Msg::AgentRetryRecovered { attempts } =>
            format!("연결이 복구되었습니다({attempts}회 재시도 후 계속 진행)").into(),
        Msg::AgentStreamTimeoutTerminal =>
            "자동 재연결 후에도 스트림 응답 시간이 초과되어 이번 턴을 종료했습니다".into(),
        Msg::AgentRateLimitedWaiting { secs } =>
            format!("속도 제한에 도달했습니다. {secs}초 후 자동으로 재시도합니다…").into(),
        Msg::AgentRateLimitedPaused { detail } => if detail.trim().is_empty() {
            "속도 제한 한도에 도달하여 일시 중지되었습니다. 초기화될 때까지 기다리거나 모델을 전환해 계속하세요".into()
        } else {
            format!("속도 제한으로 일시 중지됨: {detail}").into()
        },
        Msg::AgentStreamTimeoutPartialResponse =>
            "일부 응답 생성 후 스트림 시간이 초과되었습니다. 부분 응답은 유지되어 이어서 진행할 수 있습니다.".into(),
        Msg::StreamReadResetHint =>
            "이 오류는 사내 네트워크나 프록시 환경에서 자주 발생합니다. 프록시, VPN, 방화벽 설정을 확인한 뒤 다시 시도하세요.".into(),
        Msg::StreamReadDetailsPrefix => "세부 정보: ".into(),
        Msg::AgentEchoLoopNotice { final_warning } => if final_warning {
            "반복 루프 의심: 동일한 출력과 도구 호출 패턴이 반복되고 있어 턴을 중지하기 전에 모델에 방향 전환을 요청했습니다.".into()
        } else {
            "반복 루프 의심: 동일한 출력과 도구 호출 패턴이 반복되고 있어 모델에 방향 전환을 요청했습니다.".into()
        },
        Msg::AgentEchoLoopTerminal { rounds } =>
            format!("중지됨: 모델이 {rounds}라운드 연속으로 동일한 추론/텍스트 및 도구 호출 패턴을 반복했습니다").into(),
        Msg::AgentToolLoopWarning { threshold } =>
            format!("도구 루프 의심: 동일한 호출 또는 읽기 전용 일괄 실행이 {threshold}회 연속 같은 결과를 반환하여 모델에 방향 전환을 요청했습니다").into(),
        Msg::AgentToolLoopTerminal { threshold } =>
            format!("도구 루프 감지됨: 동일한 호출 또는 읽기 전용 일괄 실행이 {threshold}회 연속 같은 결과를 반환하여 다음 요청 전에 중지합니다").into(),
        Msg::AgentRepeatLoopTerminal { rounds } =>
            format!("중지됨: 모델이 {rounds}라운드 연속으로 동일한 도구 호출 패턴을 반복했습니다").into(),
        Msg::AgentMaxRoundsReached { cap } =>
            format!("최대 라운드 한도({cap}라운드)에 도달하여 도구 호출을 중단하고 진행 상황과 다음 단계를 요약합니다.").into(),
        Msg::ProviderStepType => {
            "유형? (chat-completions / responses / anthropic / gemini)".into()
        }
        Msg::ProviderStepTypeWithHint { current } => format!(
            "유형? [{current}] (chat-completions / responses / anthropic / gemini, 비워 두면 유지)"
        )
        .into(),
        Msg::ProviderUnknownType => {
            "알 수 없는 유형입니다. chat-completions / responses / anthropic / gemini 중 선택하세요."
                .into()
        }
        Msg::ProviderUnknownTypeEdit => {
            "알 수 없는 유형입니다. chat-completions / responses / anthropic / gemini 중 선택하거나 비워 두세요."
                .into()
        }
        Msg::RemoteTlsEmptyDomain => "(도메인 미입력)".into(),
        Msg::RemoteTlsEmptyPath => "(경로 미입력)".into(),
        Msg::RemoteTlsLogSelfSignedInit => "[01/04] LAN 자체 서명 인증서 발급 작업을 초기화하는 중...".into(),
        Msg::RemoteTlsLogSelfSignedCa { ips } => format!("[02/04] 로컬 루트 CA 및 LAN SAN 주소({ips})를 준비하는 중...").into(),
        Msg::RemoteTlsLogSelfSignedSaved => "[03/04] ECDSA P-256 서버 인증서를 발급하여 ~/.jeikcode/certs/self-signed/에 저장했습니다.".into(),
        Msg::RemoteTlsLogSelfSignedApply => "[04/04] 인증서 및 개인 키 검증 완료; HTTPS 리스너를 핫 리로드하는 중...".into(),
        Msg::RemoteTlsLogAcmeInit => "[01/05] Let's Encrypt 도메인 인증서 발급 작업을 초기화하는 중...".into(),
        Msg::RemoteTlsLogAcmeAccount { domain } => format!("[02/05] Let's Encrypt ACME 디렉터리를 가져와 이메일 없이 계정을 등록하는 중({domain})...").into(),
        Msg::RemoteTlsLogAcmePort80 => "[03/05] 80번 포트에서 임시 HTTP-01 검증 리스너를 시작했습니다. CA 확인을 기다리는 중...".into(),
        Msg::RemoteTlsLogAcmePort80Fallback { port, err } => format!("[03/05] 참고: 80번 포트를 직접 바인딩하지 못했습니다({err}). 리버스 프록시가 {port} 포트로 전달 중이면 계속 검증할 수 있습니다...").into(),
        Msg::RemoteTlsLogAcmeTrigger => "[03/05] HTTP-01 검증 토큰을 등록하고 Let's Encrypt에 검증을 요청했습니다...".into(),
        Msg::RemoteTlsLogAcmeCsr { domain } => format!("[04/05] 도메인 소유권 확인 완료; CSR을 제출하고 신뢰된 인증서를 다운로드하는 중({domain})...").into(),
        Msg::RemoteTlsLogAcmeApply => "[05/05] 인증서 검증 후 ~/.jeikcode/certs/acme/에 저장했습니다. HTTPS 리스너를 적용하는 중...".into(),
        Msg::RemoteTlsLogCustomInit => "[01/03] 로컬 사용자 지정 인증서 파서를 초기화하는 중...".into(),
        Msg::RemoteTlsLogCustomRead { cert, key } => format!("[02/03] PEM 인증서({cert})와 개인 키({key})를 읽어 검증하는 중...").into(),
        Msg::RemoteTlsLogCustomApply { hosts } => format!("[03/03] 인증서 검증 완료(호스트: {hosts}); HTTPS 리스너를 핫 리로드하는 중...").into(),
        Msg::RemoteTlsLogSucceeded => "[OK] 인증서 발급 및 검증에 성공하여 영구 적용되었습니다.".into(),
        Msg::RemoteTlsLogStopped => "[STOP] 사용자가 인증서 발급 작업을 중지했습니다.".into(),
        Msg::RemoteTlsLogRestartInterrupted => "[STOP] 서비스 재시작으로 이전 인증서 발급이 중단되었습니다. 재시도를 눌러 계속하세요.".into(),
        Msg::RemoteTlsLogErrorLine { detail } => format!("[ERR] {detail}").into(),
        Msg::RemoteTlsErrRestartInterrupted => "서비스 재시작으로 이전 인증서 발급이 중단되었습니다. 재시도를 눌러 계속하세요.".into(),
        Msg::RemoteTlsErrStopped => "인증서 발급이 중지되었습니다. 설정을 수정하거나 재시도를 누르세요.".into(),
        Msg::RemoteTlsErrNoIps => "사용 가능한 수신 IP 주소가 감지되지 않아 LAN 자체 서명 인증서를 발급할 수 없습니다.".into(),
        Msg::RemoteTlsErrCancelled => "취소됨".into(),
        Msg::RemoteTlsErrCustomPathsMissing => "접속 링크를 표시하려면 인증서 파일과 개인 키 파일 경로를 모두 입력해야 합니다.".into(),
        Msg::RemoteTlsErrCustomNoHosts => "인증서에 SAN 도메인/IP 또는 CN 호스트 이름이 없어 접속 링크를 확인할 수 없습니다.".into(),
        Msg::RemoteTlsErrInvalidDomain => "유효한 공인 도메인(예: ai.example.com)을 입력하세요. IP 주소나 빈 값은 사용할 수 없습니다.".into(),
        Msg::RemoteTlsErrAcmeTimeout { domain } => format!("{domain} HTTP-01 검증 시간이 초과되었습니다. DNS가 이 기기를 가리키고 80번 포트가 외부에서 연결 가능한지 확인하세요.").into(),
        Msg::RemoteTlsErrAcmeFailed { domain } => format!("{domain} ACME 검증에 실패했습니다. DNS 및 80번 포트 연결 상태를 확인한 후 다시 시도하세요.").into(),
        Msg::RemoteTlsErrSavedVerify { detail } => format!("저장된 인증서 검증 실패: {detail}").into(),
        Msg::RemoteTlsErrReadFile { path, detail } => format!("파일 {path} 읽기 실패: {detail}").into(),
        Msg::RemoteTlsErrPemInvalid { detail } => format!("인증서 또는 개인 키 PEM이 유효하지 않습니다: {detail}").into(),
        Msg::RemoteTlsErrAcmeRequest { detail } => format!("ACME 요청 오류: {detail}").into(),
        Msg::RemoteTlsErrNeedSelfSigned => "LAN 자체 서명 인증서가 아직 생성되지 않았습니다. 적용을 눌러 생성하세요.".into(),
        Msg::RemoteTlsErrMissingSelfSignedKey => "LAN 자체 서명 개인 키 파일을 찾을 수 없습니다.".into(),
        Msg::RemoteTlsErrNoDomainConfigured => "도메인이 아직 설정되지 않았습니다.".into(),
        Msg::RemoteTlsErrNoAcmeCert { domain } => format!("도메인 {domain}의 Let's Encrypt 인증서가 아직 발급되지 않았습니다. 적용을 눌러 발급하세요.").into(),
        Msg::RemoteTlsErrMissingAcmeKey { domain } => format!("도메인 {domain}의 개인 키 파일을 찾을 수 없습니다.").into(),
        Msg::OnboardingStepHeaderInstallCli => "3/4단계 · CLI 설치".into(),
        Msg::OnboardingInstallCliPrompt =>
            "이 컴퓨터의 시스템 PATH에 JeikCode CLI가 아직 설치되어 있지 않습니다. jeikcode를 시스템 명령어로 설치할까요?".into(),
        Msg::OnboardingInstallCliYes => "예".into(),
        Msg::OnboardingInstallCliYesHint =>
            "어느 터미널에서나 실행할 수 있도록 jeikcode를 PATH에 설치합니다".into(),
        Msg::OnboardingInstallCliNo => "아니요".into(),
        Msg::OnboardingInstallCliNoHint => "지금은 건너뛰고 설정을 계속합니다".into(),
        Msg::OnboardingInstallCliInstalling => "JeikCode CLI를 PATH에 설치하는 중입니다...".into(),
        Msg::OnboardingInstallCliSuccess { path } =>
            format!("✓ JeikCode CLI가 PATH에 설치되었습니다: {path}").into(),
        Msg::OnboardingInstallCliFailed { error } =>
            format!("JeikCode CLI를 PATH에 설치하지 못했습니다: {error}").into(),
        Msg::AttachMaxImagesLimit { limit } =>
            format!("요청당 최대 {limit}장의 이미지만 첨부할 수 있습니다. 시스템 설정에서 상한을 높일 수 있습니다.").into(),
        Msg::StatusBgTasksBadge { count } => format!("백그라운드 작업 {count}개").into(),
        Msg::BgTaskPromotedBadge { id } => format!("[백그라운드 전환 {id}]").into(),
        Msg::BgTaskDetachedBadge { id } => format!("[상주 서비스 {id}]").into(),
        Msg::BgTaskHandoffBadge { id } => format!("[사용자 인계 {id}]").into(),
        Msg::SysEventTaskCompleted => "백그라운드 작업 완료".into(),
        Msg::SysEventTaskFailed => "백그라운드 작업 실패".into(),
        Msg::SysEventUserTerminated => "사용자가 작업을 중지함".into(),
        Msg::SysEventExternalKilled => "외부 신호로 작업이 종료됨".into(),
        Msg::SysEventHardTimeout => "제한 시간 초과로 작업이 종료됨".into(),
        Msg::SysEventHardTimeoutWarning => "작업이 최대 제한 시간에 근접함".into(),
        Msg::SysEventDaemonRestarted => "서비스 재시작 전 미완료 작업 안내".into(),
        Msg::SysEventProgressPulse => "정기 진행 점검".into(),
        Msg::SysEventTaskUpdate => "백그라운드 작업 업데이트".into(),
        Msg::TasksPanelHeader { foreground, background } => format!("프로세스 · 포그라운드 {foreground} · 백그라운드 {background}").into(),
        Msg::TasksPanelMore { count } => format!("… 외 {count}개 · /tasks 로 목록 보기").into(),
        Msg::CmdDescTasks => "백그라운드 작업".into(),
        Msg::CmdDescProcess => "핵심 세부 과정 뷰어 열기".into(),
        Msg::TasksModalTitle => "프로세스 목록".into(),
        Msg::TasksModalEmpty => "실행 중인 백그라운드 작업이 없습니다".into(),
        Msg::TasksModalHint => "↑/↓ 선택 · Enter 로그 · t 터미널 인계 · k 종료 · Esc 닫기".into(),
        Msg::TasksLogTitle { id } => format!("작업 로그 · {id}").into(),
        Msg::TasksLogHint => "↑/↓ 스크롤 · PgUp/PgDn 페이지 · Esc 뒤로".into(),
        Msg::TasksLogMissing => "로그 파일을 사용할 수 없습니다".into(),
        Msg::TasksAttachTitle { id } => format!("작업 인계 · {id}").into(),
        Msg::TasksAttachHint => "Enter 전송 · Esc 돌아가기 (프로세스 계속 실행)".into(),
        Msg::TasksAttachUnavailable => "터미널 입력은 실행 중인 PTY 작업에서만 사용할 수 있습니다".into(),
        Msg::TasksPtyAgentControlled => "Agent가 이 터미널을 인계하는 중입니다. Agent가 입력을 넘겨줄 때까지 기다리세요".into(),
        Msg::TasksAttachInputLabel => "입력".into(),
        Msg::Sleeping => "절전 중".into(),
        Msg::TasksPtyWaitingBadge => "입력 대기".into(),
        Msg::TasksPtyWaitingHint { count } => {
            format!("터미널 {count}개 입력 대기 · Ctrl+G").into()
        }
        Msg::TasksPtyTabHint => {
            "Tab/Shift+Tab 전환 · Enter 전송 · Shift+Enter 줄바꿈 · Ctrl+Enter/F2 Agent에 반환 · Ctrl+C ^C · Ctrl+H 가리기 · Esc 뒤로".into()
        }
        Msg::TasksPtyLockedHint => "Tab/Shift+Tab 전환 · Esc/Ctrl+G 뒤로".into(),
        Msg::TasksPtyOwnerChanged => {
            "전송 전에 입력 제어권이 AI로 돌아갔습니다. Esc로 돌아가세요.".into()
        }
        Msg::TasksPtyExited => "터미널 프로세스가 종료되었습니다.".into(),
        Msg::TasksPtyMaskOn => "가림".into(),
        Msg::TasksPtyMaskOff => "표시".into(),
        Msg::TasksKillHint { id } => format!("k를 한 번 더 눌러 {id} 종료").into(),
        Msg::TasksKilled { id } => format!("{id} 종료됨").into(),
        Msg::TasksKilling { id } => format!("{id}에 종료 신호를 보냈습니다").into(),
        Msg::TasksKillFailed { id } => format!("{id} 종료 실패").into(),
        Msg::ProcessModalTitle => "과정 뷰어".into(),
        Msg::ProcessModalEmpty => "아직 과정 세부 정보가 없습니다".into(),
        Msg::ProcessModalHint => "↑/↓ 선택 · Enter/Space 접기 · PgUp/PgDn 내용 스크롤 · Esc 닫기".into(),
        Msg::ProcessKindThinking => "사고".into(),
        Msg::ProcessKindTool => "도구".into(),
        Msg::ProcessKindEvent => "작업 이벤트".into(),
        Msg::TaskKindPromoted => "포그라운드".into(),
        Msg::TaskKindDetached => "백그라운드".into(),
        Msg::TaskKindHandoff => "사용자 인계".into(),
        Msg::SystemEventOwnerUser => "사용자".into(),
        Msg::SystemEventOwnerAgent => "Agent".into(),
        Msg::SystemEventReason { detail } => format!("사유: {detail}").into(),
        Msg::CacheEstimateMarker => "추정".into(),
        Msg::CmdDescTokens => "컨텍스트 사용량".into(),
        Msg::TokensModalTitle => "토큰 및 컨텍스트 사용량".into(),
        Msg::TokensModalHint => "↑/↓ 스크롤 · PgUp/PgDn 페이지 · Esc 닫기".into(),
        Msg::WelcomeTipTokens => "컨텍스트 사용량 보기".into(),
        Msg::WelcomeTipCtrlT => "사고 강도 전환".into(),
        Msg::WelcomeTipPageKeys => "Todo 목록 페이지 이동".into(),
        Msg::WelcomeTipTaskPageKeys => "작업 목록 페이지 이동".into(),
        Msg::ProviderPanelFieldReasoningEffort => "추론 강도".into(),
        Msg::InitCodeGraphTitle => "코드 그래프 구축".into(),
        Msg::InitCodeGraphBody => "현재 디렉터리가 /root, C 드라이브 루트 또는 관련 없는 여러 프로젝트가 섞인 거대한 루트가 아닌지 확인하세요. 그렇지 않으면 노이즈와 성능 저하가 심각해집니다.".into(),
        Msg::InitCodeGraphConfirm => "확인됨".into(),
        Msg::InitCodeGraphCancel => "취소".into(),
        Msg::InitCodeGraphBusy => "코드 그래프 초기화 중…".into(),
        Msg::InitCodeGraphSuccessTitle => "코드 그래프 초기화 성공".into(),
        Msg::InitCodeGraphSuccessBody => "현재 프로젝트에 .jeikcode/codegraph 인덱스를 생성했습니다.".into(),
        Msg::InitCodeGraphFailed => "코드 그래프 초기화 실패".into(),
        Msg::InitCodeGraphNoticeHint => "Enter / Esc 닫기".into(),
        Msg::CmdDescWebui => "웹 UI 열기".into(),
        Msg::CmdDescModelAdd => "모델 관리".into(),
        Msg::CmdDescNew => "새 대화 시작 (대화 내용 지우기)".into(),
        Msg::CmdDescSessions => "세션 기록 보기 및 전환".into(),
        Msg::CmdDescInit => "코드 그래프 초기화".into(),
        Msg::CmdDescSetup => "JeikCode 다시 초기화".into(),
        Msg::SetupConfirmTitle => "/setup 다시 초기화".into(),
        Msg::SetupConfirmBody =>
            "기본 설정 자산, 프롬프트, 설정 항목을 기본값으로 다시 동기화하고 스킬과 명령을 다시 불러옵니다.\n채팅 기록, 세션 기록, 프로젝트 세션 기록, 모델 설정은 보존되며 삭제되지 않습니다.\n확인 후 화면을 지우고 환영 페이지로 돌아갑니다. 계속할까요?".into(),
        Msg::SetupConfirmAccept => "초기화 확인".into(),
        Msg::SetupConfirmCancel => "취소".into(),
        Msg::HintMultiLineInput =>
            "  ⓘ 줄바꿈 입력：Ctrl+J、Shift/Ctrl+Enter、Alt+Enter 전체 화면\n    이미지 붙여넣기：Alt+V\n\n"
                .into(),
        Msg::CtxLabelSkillsPrompt => "스킬 프롬프트".into(),
        Msg::CtxLabelMcpPrompt => "MCP 프롬프트".into(),
        Msg::CliHelpResume => "ID로 특정 세션 재개 (또는 \"latest\")".into(),
        Msg::CliHelpInitialPrompt => "대화형 화면을 시작하고 초기 프롬프트를 전송".into(),
        _ => super::en::en(msg),
    }
}
