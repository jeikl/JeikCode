use jeikcode_coding::{CodingRuntimeEvent, UserInput};
use jeikcode_kernel::event::RequestId;

/// 供 `NativeLiveWireProjector` 与现有回归测试复用的视图协调事件类型。
/// 真正的实时状态、回放与多端广播已统一收口到 `SessionRuntimeRegistry` 与 `SessionHost`。
#[derive(Clone, Debug)]
pub enum LiveViewEvent {
    InputAccepted {
        input: UserInput,
        client_input_id: Option<String>,
    },
    Steered {
        count: usize,
        inputs: Vec<jeikcode_kernel::event::SteeredInput>,
        client_input_ids: Vec<Option<String>>,
        anchor_message_id: Option<String>,
    },
    SteerPending {
        text: String,
        display_text: Option<String>,
        images: Vec<jeikcode_kernel::message::ImageContent>,
        client_input_id: Option<String>,
    },
    SteerCancelled {
        text: Option<String>,
        display_text: Option<String>,
        client_input_id: Option<String>,
    },
    CommandOutput(String),
    RequestResolved {
        request_id: RequestId,
        kind: String,
    },
    Runtime(CodingRuntimeEvent),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubError {
    Unbound,
    StaleBinding,
    StaleEvent,
    RuntimeUnavailable,
    RuntimeGenerationChanged { expected: u64, actual: u64 },
    UnknownRequest(RequestId),
    ActiveTurn,
    NoActiveTurn,
    SnapshotUnavailable(String),
    RuntimeRejected(String),
}
