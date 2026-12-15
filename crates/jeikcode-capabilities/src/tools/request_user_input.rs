//! The `request_user_input` tool: the model poses ONE structured question
//! (single / multiple / text); the turn pauses; the user answers in the driver UI;
//! the answer returns as the tool result. Rides the generic kernel request/respond
//! round-trip via `ToolContext::request`. Types are defined here for drivers to import.

use async_trait::async_trait;
use jeikcode_kernel::message::ImageContent;
use jeikcode_kernel::tool::{Tool, ToolContext, ToolResult};

/// The `kind` string for the generic driver round-trip carrying a user-input request.
pub const REQUEST_USER_INPUT_KIND: &str = "request_user_input";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserInputMode {
    Single,
    Multiple,
    Text,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserInputOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserInputRequest {
    pub header: String,
    pub question: String,
    pub mode: UserInputMode,
    #[serde(default)]
    pub options: Vec<UserInputOption>,
    /// Legacy wire field retained for backward-compatible deserialization.
    /// Model-authored requests are normalized to true so choice questions
    /// always offer a free-form answer.
    #[serde(default = "default_true")]
    pub custom: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct UserInputResponse {
    pub declined: bool,
    #[serde(default)]
    pub selected: Vec<String>, // single: len<=1; multiple: 0..N (labels)
    #[serde(default)]
    pub text: Option<String>, // text mode
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageContent>,
}

impl UserInputResponse {
    pub fn declined() -> Self {
        Self {
            declined: true,
            ..Default::default()
        }
    }
}

/// Max questions a single batch may pose.
pub const MAX_QUESTIONS: usize = 4;

fn validate_question(req: &UserInputRequest) -> Result<(), String> {
    if matches!(req.mode, UserInputMode::Single | UserInputMode::Multiple) && req.options.is_empty()
    {
        return Err(
            "request_user_input: single/multiple mode requires a non-empty `options` array".into(),
        );
    }
    Ok(())
}

/// Parse raw tool args into a `UserInputRequest`. Rejects choice modes with no options.
/// Returns a human message on failure (never panics).
pub fn parse_args(args: &str) -> Result<UserInputRequest, String> {
    let mut req: UserInputRequest = serde_json::from_str(args)
        .map_err(|e| format!("invalid request_user_input arguments: {e}"))?;
    // Keep accepting the legacy field for wire compatibility, but a
    // human-facing question must always leave the user a free-form escape hatch.
    req.custom = true;
    validate_question(&req)?;
    Ok(req)
}

/// Parse args into 1..=`MAX_QUESTIONS` questions. Accepts a `{ "questions": [...] }`
/// array (batch) or the flat single-question shape (legacy). The bool is `is_batch`
/// — the caller uses it to pick the wire shape. Clamps a batch to `MAX_QUESTIONS`.
pub fn parse_batch(args: &str) -> Result<(Vec<UserInputRequest>, bool), String> {
    let mut val: serde_json::Value = serde_json::from_str(args)
        .map_err(|e| format!("invalid request_user_input arguments: {e}"))?;
    crate::tools::repair::decode_lenient_array_field(&mut val, "questions", false);
    crate::tools::repair::decode_lenient_array_field(&mut val, "options", false);
    if let Some(arr) = val
        .get_mut("questions")
        .and_then(serde_json::Value::as_array_mut)
    {
        for q in arr.iter_mut() {
            crate::tools::repair::decode_lenient_array_field(q, "options", false);
        }
    }
    if let Some(qs) = val.get("questions").and_then(serde_json::Value::as_array) {
        if qs.is_empty() {
            return Err("request_user_input: `questions` must be a non-empty array".into());
        }
        let mut out = Vec::new();
        for q in qs.iter().take(MAX_QUESTIONS) {
            let mut req: UserInputRequest = serde_json::from_value(q.clone())
                .map_err(|e| format!("invalid question in `questions`: {e}"))?;
            req.custom = true;
            validate_question(&req)?;
            out.push(req);
        }
        // A 1-element `questions` array is NOT a batch: send it down the single-question
        // wire so both drivers render the populated question. (A batch payload carries no
        // top-level header/question, so a driver that picks the single card off `len==1`
        // — e.g. the webui — would otherwise show an empty card.)
        let is_batch = out.len() > 1;
        Ok((out, is_batch))
    } else {
        Ok((vec![parse_args(&val.to_string())?], false))
    }
}

/// Summarize a non-declined answer (shared by the single + batch paths).
///
/// `selected` and `text` are NOT mutually exclusive: in `multiple` mode a driver can let the
/// user tick options AND type a custom note, and both come back on the wire. Returning early
/// on `text` dropped every ticked option before the model ever saw it — the user picked
/// "Python" and added "plus Rust", and the model was only ever told about "plus Rust".
fn answer_summary(resp: &UserInputResponse) -> String {
    let text = resp.text.as_deref().filter(|t| !t.trim().is_empty());
    let selected = (!resp.selected.is_empty()).then(|| {
        resp.selected
            .iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    });
    match (selected, text) {
        (Some(sel), Some(t)) => format!("User selected: {sel}, and User answered: {t:?}"),
        (Some(sel), None) => format!("User selected: {sel}"),
        (None, Some(t)) => format!("User answered: {t:?}"),
        // Nothing ticked and nothing typed. A text-mode submission that is present but
        // blank keeps its historical shape; a wholly absent answer reads as no selection.
        (None, None) => match &resp.text {
            Some(t) => format!("User answered: {t:?}"),
            None => "User selected nothing.".to_string(),
        },
    }
}

/// Inline fact for one skipped question. Rules live in `SKIP_BATCH_FOOTER` so a mixed
/// batch does not repeat the same long guidance per line.
const SKIPPED_QUESTION_FACT: &str = "User skipped this question.";

/// Batch-level footer, appended once when at least one question in the batch was skipped.
const SKIP_BATCH_FOOTER: &str =
    "Note: skipped questions in this batch received no answer. This means the user chose not \
     to answer for now; it does not authorize you to decide or act on their behalf. Do not \
     invent answers for these unanswered questions, and do not treat a skip as permission for \
     a destructive or irreversible action. Continue only where the intent and answer are \
     already clear from the existing context, and state any assumption you make. If later work \
     depends on these missing answers, stop, give your recommendation with the reasoning, and \
     ask the user to confirm.";

/// Guidance when every question was skipped. A single question and a real batch differ in
/// number and phrasing, so they get separate sentences instead of a `N question(s)` template.
fn skipped_all_answer(count: usize) -> String {
    if count <= 1 {
        return "User skipped this question; no answer was given. This means the user chose not \
                to answer for now; it does not authorize you to decide or act on their behalf. \
                Do not invent an answer for this unanswered question, and do not treat a skip \
                as permission for a destructive or irreversible action. Continue only where \
                the intent and answer are already clear from the existing context, and state \
                any assumption you make. If later work depends on this missing answer, stop, \
                give your recommendation with the reasoning, and ask the user to confirm."
            .to_string();
    }
    format!(
        "User skipped all {count} questions; none received an answer. This means the user \
         chose not to answer for now; it does not authorize you to decide or act on their \
         behalf. Do not invent answers for these unanswered questions, and do not treat a skip \
         as permission for a destructive or irreversible action. Continue only where the \
         intent and answer are already clear from the existing context, and state each \
         assumption you make. If later work depends on these missing answers, stop, give your \
         recommendation with the reasoning, and ask the user to confirm."
    )
}

/// Map one question's response to its answer clause (shared by single + batch).
fn answer_clause(resp: &UserInputResponse) -> String {
    if resp.declined {
        return SKIPPED_QUESTION_FACT.to_string();
    }
    let summary = answer_summary(resp);
    if resp.images.is_empty() {
        summary
    } else {
        format!("{} ({} image(s) attached)", summary, resp.images.len())
    }
}

/// Format a batch of answers, one line per question keyed by its `header`. When every
/// question was skipped, degrade to the same count-aware skip guidance a single skip gives.
pub fn format_batch_result(reqs: &[UserInputRequest], resps: &[UserInputResponse]) -> ToolResult {
    if resps.len() >= reqs.len() && resps.iter().all(|r| r.declined) {
        // Prefer an explicit driver handoff message (e.g. YOLO residual → final answer).
        if let Some(t) = resps
            .iter()
            .find_map(|r| r.text.as_ref())
            .filter(|t| !t.is_empty())
        {
            return ok_result(t.clone());
        }
        return ok_result(skipped_all_answer(reqs.len()));
    }
    let mut image_offset = 0;
    let mut any_skipped = false;
    let lines: Vec<String> = reqs
        .iter()
        .enumerate()
        .map(|(i, req)| {
            let clause = resps
                .get(i)
                .map(|resp| {
                    let mut clause = answer_clause(resp);
                    if resp.declined {
                        any_skipped = true;
                    } else if !resp.images.is_empty() {
                        let indices = (image_offset + 1..=image_offset + resp.images.len())
                            .map(|n| n.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        clause.push_str(&format!(
                            " [attached below in order from this response: {indices}]"
                        ));
                        image_offset += resp.images.len();
                    }
                    clause
                })
                .unwrap_or_else(|| {
                    // A missing response is an unanswered question, not an implicit answer.
                    any_skipped = true;
                    SKIPPED_QUESTION_FACT.to_string()
                });
            format!("Q{} ({}): {}", i + 1, req.header, clause)
        })
        .collect();
    let mut content = lines.join("\n");
    if any_skipped {
        content.push_str("\n\n");
        content.push_str(SKIP_BATCH_FOOTER);
    }
    let mut result = ok_result(content);
    result.images = resps
        .iter()
        .take(reqs.len())
        .filter(|r| !r.declined)
        .flat_map(|r| tag_user_input_images(&r.images))
        .collect();
    result
}

/// 将用户通过 `request_user_input` 提交的回答图片显式标注为 `UserInput` 来源，
/// 避免内核经由 `synthetic_user_with_images` 透传时被多模态管线误识别为工具返回图。
fn tag_user_input_images(images: &[ImageContent]) -> Vec<ImageContent> {
    images
        .iter()
        .cloned()
        .map(|mut img| {
            if img.origin.is_none() {
                img.origin = Some(jeikcode_kernel::message::ImageOriginMeta::user_input());
            }
            img
        })
        .collect()
}

fn err_result(msg: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: msg.into(),
        is_error: true,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}

fn ok_result(msg: impl Into<String>) -> ToolResult {
    ToolResult {
        call_id: String::new(),
        content: msg.into(),
        is_error: false,
        images: vec![],
        exit_status: None,
        background_meta: None,
    }
}

/// Map the user's answer to a tool result string.
pub fn format_result(resp: &UserInputResponse) -> ToolResult {
    if resp.declined {
        // Drivers may attach a handoff reason in `text` (e.g. residual call under
        // YOLO/API: question already returned as the user-visible final answer).
        // Prefer that over the generic skip guidance so the model waits for the
        // next user message instead of guessing.
        if let Some(t) = resp.text.as_ref().filter(|t| !t.is_empty()) {
            return ok_result(t.clone());
        }
        return ok_result(skipped_all_answer(1));
    }
    let mut result = ok_result(answer_clause(resp));
    result.images = tag_user_input_images(&resp.images);
    result
}

/// Result when no driver can present the question (Null round-trip / missing requester).
///
/// The user never saw the question, so this must never read as a refusal: the model may not
/// substitute an answer they never gave, and has no interactive channel to re-ask through.
pub fn null_result() -> ToolResult {
    err_result(
        "The question could not be shown to the user, so no answer exists: the user never saw \
         it, and this is neither a refusal nor a skip. Do not assume their intent, and do not \
         treat the missing answer as permission. Continue only where the intent is already \
         clear from the existing context, and state any assumption you make explicitly; \
         otherwise restate the question plainly in your reply, give your recommendation, and \
         wait for the user's next message.",
    )
}

pub struct RequestUserInputTool;

#[async_trait]
impl Tool for RequestUserInputTool {
    fn name(&self) -> &str {
        "request_user_input"
    }

    fn description(&self) -> &str {
        "Present a single-choice, multiple-choice, or text input prompt to collect user input. \
         Use when information is insufficient, multiple approaches exist, secrets or tokens are needed, or destructive actions require confirmation. \
         Inquiring about matters that can be determined autonomously is not supported."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        let question = serde_json::json!({
            "type": "object",
            "required": ["header", "question", "mode"],
            "properties": {
                "header": {"type": "string", "description": "Very short label (a few words)."},
                "question": {"type": "string", "description": "One clear sentence, ideally ending in '?'."},
                "mode": {"type": "string", "enum": ["single", "multiple", "text"]},
                "options": {
                    "type": "array",
                    "description": "Choices for single/multiple; omit for text.",
                    "items": {
                        "type": "object",
                        "required": ["label"],
                        "properties": {
                            "label": {"type": "string"},
                            "description": {"type": "string"}
                        }
                    }
                }
            }
        });
        serde_json::json!({
            "type": "object",
            "required": ["questions"],
            "properties": {
                "questions": {
                    "type": "array",
                    "description": "Array of 1 to 4 questions to present to the user.",
                    "maxItems": 4,
                    "items": question
                }
            }
        })
    }

    async fn execute(&self, args: &str, ctx: &ToolContext) -> ToolResult {
        let (reqs, is_batch) = match parse_batch(args) {
            Ok(x) => x,
            Err(e) => return err_result(e),
        };
        if !is_batch {
            // Legacy single-question path — wire + result unchanged.
            let payload = match serde_json::to_value(&reqs[0]) {
                Ok(v) => v,
                Err(e) => return err_result(format!("request_user_input: serialize failed: {e}")),
            };
            let resp_val = ctx.request(REQUEST_USER_INPUT_KIND, payload).await;
            if resp_val.is_null() {
                return null_result();
            }
            return match serde_json::from_value::<UserInputResponse>(resp_val) {
                Ok(resp) => format_result(&resp),
                Err(_) => format_result(&UserInputResponse::declined()),
            };
        }
        // Batch path.
        let payload = serde_json::json!({ "questions": reqs });
        let resp_val = ctx.request(REQUEST_USER_INPUT_KIND, payload).await;
        interpret_batch_response(&reqs, &resp_val)
    }
}

fn interpret_batch_response(reqs: &[UserInputRequest], resp_val: &serde_json::Value) -> ToolResult {
    if resp_val.is_null() {
        return null_result();
    }
    let Some(items) = resp_val.get("responses").and_then(|r| r.as_array()) else {
        return err_result(
            "request_user_input: invalid batch response: expected a responses array",
        );
    };
    let mut invalid = Vec::new();
    let resps: Vec<UserInputResponse> = items
        .iter()
        .take(reqs.len())
        .enumerate()
        .map(|(i, item)| {
            serde_json::from_value(item.clone()).unwrap_or_else(|_| {
                invalid.push(i + 1);
                UserInputResponse::declined()
            })
        })
        .collect();
    let checked = items.len().min(reqs.len());
    let mut result = format_batch_result(reqs, &resps);
    if items.len() != reqs.len() || !invalid.is_empty() {
        result.content.push_str(&format!(
            "\nWarning: invalid batch response (expected {} answers, received {}; malformed question positions: {:?}). Missing or malformed answers were not provided.",
            reqs.len(), items.len(), invalid
        ));
        // Only flag tool error when nothing usable arrived; partial answers still proceed.
        if checked == 0 || invalid.len() >= checked {
            result.is_error = true;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_answers_preserve_images_and_legacy_responses() {
        let legacy: UserInputResponse =
            serde_json::from_value(serde_json::json!({"declined": false})).unwrap();
        assert!(legacy.images.is_empty());
        let wire: Vec<UserInputResponse> = serde_json::from_value(serde_json::json!([
            {"declined": false, "text": "look", "images": [{"media_type":"image/png","data":"QUJD"}]},
            {"declined": false, "images": [{"media_type":"image/jpeg","data":"REVG"}]}
        ])).unwrap();
        assert_eq!(wire[0].images[0].data, "QUJD");
        assert_eq!(wire[1].images[0].media_type, "image/jpeg");
    }

    #[test]
    fn single_and_batch_forward_images_in_order() {
        let image = |data: &str| ImageContent::user("image/png", data);
        let first = UserInputResponse {
            images: vec![image("QUJD")],
            ..Default::default()
        };
        let second = UserInputResponse {
            images: vec![image("REVG")],
            ..Default::default()
        };
        assert_eq!(format_result(&first).images, first.images);
        let req = UserInputRequest {
            header: "H".into(),
            question: "?".into(),
            mode: UserInputMode::Text,
            options: vec![],
            custom: true,
        };
        assert_eq!(
            format_batch_result(&[req.clone(), req], &[first, second]).images,
            vec![image("QUJD"), image("REVG")]
        );
    }

    #[test]
    fn batch_image_indices_follow_forwarded_response_order() {
        let image = |data: &str| ImageContent::user("image/png", data);
        let req = UserInputRequest {
            header: "H".into(),
            question: "?".into(),
            mode: UserInputMode::Text,
            options: vec![],
            custom: true,
        };
        let responses = vec![
            UserInputResponse {
                images: vec![image("a"), image("b")],
                ..Default::default()
            },
            UserInputResponse {
                declined: true,
                images: vec![image("ignored")],
                ..Default::default()
            },
            UserInputResponse::default(),
            UserInputResponse {
                images: vec![image("c")],
                ..Default::default()
            },
        ];
        let result = format_batch_result(&[req.clone(), req.clone(), req.clone(), req], &responses);
        assert_eq!(result.images, vec![image("a"), image("b"), image("c")]);
        let lines: Vec<_> = result.content.lines().collect();
        assert!(lines[0].contains("attached below in order from this response: 1, 2"));
        assert!(!lines[1].contains("attached below in order from this response"));
        assert!(!lines[2].contains("attached below in order from this response"));
        assert!(lines[3].contains("attached below in order from this response: 3"));
    }

    #[test]
    fn partial_malformed_batch_warns_without_setting_is_error() {
        let reqs = vec![
            UserInputRequest {
                header: "Q1".into(),
                question: "One?".into(),
                mode: UserInputMode::Text,
                options: vec![],
                custom: true,
            },
            UserInputRequest {
                header: "Q2".into(),
                question: "Two?".into(),
                mode: UserInputMode::Text,
                options: vec![],
                custom: true,
            },
        ];
        let res = interpret_batch_response(
            &reqs,
            &serde_json::json!({
                "responses": [
                    { "declined": false, "text": "ok" },
                    "not-an-object"
                ]
            }),
        );
        assert!(!res.is_error, "partial valid batch must not set is_error");
        assert!(res.content.contains("Warning: invalid batch response"));

        let res_bad = interpret_batch_response(
            &reqs,
            &serde_json::json!({
                "responses": ["bad1", "bad2"]
            }),
        );
        assert!(res_bad.is_error, "all-malformed batch must set is_error");
    }

    #[test]
    fn parse_rejects_choice_without_options() {
        assert!(
            parse_args(r#"{"header":"H","question":"Q?","mode":"single","options":[]}"#).is_err()
        );
    }

    #[test]
    fn parse_text_ignores_options() {
        let r = parse_args(r#"{"header":"H","question":"Q?","mode":"text"}"#).unwrap();
        assert_eq!(r.mode, UserInputMode::Text);
    }

    #[test]
    fn parse_single_ok() {
        let r = parse_args(
            r#"{"header":"Auth","question":"Which?","mode":"single","options":[{"label":"OAuth"}]}"#,
        )
        .unwrap();
        assert_eq!(r.options.len(), 1);
    }

    #[test]
    fn format_single() {
        let r = format_result(&UserInputResponse {
            declined: false,
            selected: vec!["OAuth".into()],
            text: None,
            images: vec![],
        });
        assert_eq!(r.content, r#"User selected: "OAuth""#);
        assert!(!r.is_error);
    }

    #[test]
    fn format_multiple_and_empty() {
        assert_eq!(
            format_result(&UserInputResponse {
                declined: false,
                selected: vec!["A".into(), "B".into()],
                text: None,
                images: vec![],
            })
            .content,
            r#"User selected: "A", "B""#
        );
        assert_eq!(
            format_result(&UserInputResponse {
                declined: false,
                selected: vec![],
                text: None,
                images: vec![],
            })
            .content,
            "User selected nothing."
        );
    }

    #[test]
    fn format_text_and_declined() {
        assert_eq!(
            format_result(&UserInputResponse {
                declined: false,
                selected: vec![],
                text: Some("hi".into()),
                images: vec![],
            })
            .content,
            r#"User answered: "hi""#
        );
        let d = format_result(&UserInputResponse::declined());
        assert!(
            !d.is_error,
            "declined must not be an error — model should proceed, not retry/abort"
        );
        assert_eq!(d.content, skipped_all_answer(1));
    }

    #[test]
    fn format_declined_prefers_handoff_text() {
        let d = format_result(&UserInputResponse {
            declined: true,
            selected: vec![],
            text: Some("wait for next message".into()),
            images: vec![],
        });
        assert!(!d.is_error);
        assert_eq!(d.content, "wait for next message");
    }

    /// The no-driver result must read as friendly, scenario-based guidance the model can
    /// act on — never a bare "not supported" error string.
    #[test]
    fn null_result_is_friendly_guidance_not_a_bare_unsupported_error() {
        let r = null_result();
        let lower = r.content.to_lowercase();
        assert!(
            !lower.contains("not supported"),
            "must not surface a bare 'not supported': {}",
            r.content
        );
        assert!(
            lower.contains("do not assume their intent"),
            "must forbid inventing an answer the user never gave: {}",
            r.content
        );
        assert!(
            lower.contains("restate the question"),
            "must let the model surface the question again: {}",
            r.content
        );
    }

    #[test]
    fn parse_batch_reads_questions_array_and_clamps_to_four() {
        let args = r#"{"questions":[
            {"header":"A","question":"Q1?","mode":"single","options":[{"label":"x"}]},
            {"header":"B","question":"Q2?","mode":"text"},
            {"header":"C","question":"Q3?","mode":"text"},
            {"header":"D","question":"Q4?","mode":"text"},
            {"header":"E","question":"Q5?","mode":"text"}
        ]}"#;
        let (reqs, is_batch) = parse_batch(args).unwrap();
        assert!(is_batch);
        assert_eq!(reqs.len(), 4, "clamped to MAX_QUESTIONS");
        assert_eq!(reqs[0].header, "A");
    }

    #[test]
    fn parse_batch_single_element_questions_is_not_a_batch() {
        // A 1-element `questions` array must go down the single wire (is_batch=false) so the
        // flat populated payload reaches the driver — otherwise a batch payload has no
        // top-level header/question and a length-based driver renders an empty card.
        let (reqs, is_batch) =
            parse_batch(r#"{"questions":[{"header":"H","question":"Q?","mode":"text"}]}"#).unwrap();
        assert!(!is_batch, "one question is not a batch");
        assert_eq!(reqs.len(), 1);
    }

    #[test]
    fn parse_batch_falls_back_to_single_legacy_shape() {
        let (reqs, is_batch) =
            parse_batch(r#"{"header":"H","question":"Q?","mode":"text"}"#).unwrap();
        assert!(!is_batch);
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].mode, UserInputMode::Text);
    }

    #[test]
    fn parse_batch_validates_each_question_options() {
        let args = r#"{"questions":[{"header":"A","question":"Q?","mode":"single","options":[]}]}"#;
        assert!(parse_batch(args).is_err(), "choice question needs options");
    }

    #[test]
    fn format_batch_keys_each_line_by_header_and_declines_untouched() {
        let reqs = vec![
            UserInputRequest {
                header: "Auth".into(),
                question: "?".into(),
                mode: UserInputMode::Single,
                options: vec![UserInputOption {
                    label: "OAuth".into(),
                    description: None,
                }],
                custom: true,
            },
            UserInputRequest {
                header: "Note".into(),
                question: "?".into(),
                mode: UserInputMode::Text,
                options: vec![],
                custom: true,
            },
        ];
        let resps = vec![
            UserInputResponse {
                declined: false,
                selected: vec!["OAuth".into()],
                text: None,
                images: vec![],
            },
            UserInputResponse::declined(),
        ];
        let out = format_batch_result(&reqs, &resps).content;
        assert_eq!(
            out,
            format!(
                "Q1 (Auth): User selected: \"OAuth\"\nQ2 (Note): {SKIPPED_QUESTION_FACT}\n\n{SKIP_BATCH_FOOTER}"
            )
        );

        let three = vec![reqs[0].clone(), reqs[1].clone(), reqs[1].clone()];
        let mixed = vec![
            UserInputResponse::declined(),
            UserInputResponse {
                declined: false,
                selected: vec![],
                text: Some("keep going".into()),
                images: vec![],
            },
            UserInputResponse::declined(),
        ];
        assert_eq!(
            format_batch_result(&three, &mixed).content,
            format!(
                "Q1 (Auth): {SKIPPED_QUESTION_FACT}\nQ2 (Note): User answered: \"keep going\"\nQ3 (Note): {SKIPPED_QUESTION_FACT}\n\n{SKIP_BATCH_FOOTER}"
            )
        );
    }

    #[test]
    fn format_batch_all_declined_reports_skip_count_and_guidance() {
        let reqs = vec![UserInputRequest {
            header: "A".into(),
            question: "?".into(),
            mode: UserInputMode::Text,
            options: vec![],
            custom: true,
        }];
        let out = format_batch_result(&reqs, &[UserInputResponse::declined()]);
        assert!(!out.is_error);
        assert_eq!(out.content, skipped_all_answer(1));
        assert!(out.content.contains("do not treat a skip as permission"));
        assert!(out
            .content
            .contains("give your recommendation with the reasoning"));
        // 批量全部跳过也必须带上真实题数，而不是退化成无信息的一句话。
        let two = vec![reqs[0].clone(), reqs[0].clone()];
        assert_eq!(
            format_batch_result(
                &two,
                &[UserInputResponse::declined(), UserInputResponse::declined()]
            )
            .content,
            skipped_all_answer(2)
        );
        assert!(skipped_all_answer(2).starts_with("User skipped all 2 questions;"));
    }

    /// 全部作答的批次绝不能带上跳过页脚，否则规则会污染正常答案。
    #[test]
    fn fully_answered_batch_has_no_skip_footer() {
        let reqs = vec![UserInputRequest {
            header: "A".into(),
            question: "?".into(),
            mode: UserInputMode::Text,
            options: vec![],
            custom: true,
        }];
        let resps = vec![UserInputResponse {
            declined: false,
            selected: vec![],
            text: Some("ok".into()),
            images: vec![],
        }];
        let out = format_batch_result(&reqs, &resps);
        assert!(!out.content.contains(SKIP_BATCH_FOOTER));
        assert_eq!(out.content, "Q1 (A): User answered: \"ok\"");
    }

    #[test]
    fn legacy_custom_false_is_accepted_but_normalized_true() {
        let r = parse_args(
            r#"{"header":"H","question":"Q?","mode":"single","options":[{"label":"A"}]}"#,
        )
        .unwrap();
        assert!(r.custom, "custom absent → defaults true");
        let r2 = parse_args(
            r#"{"header":"H","question":"Q?","mode":"single","options":[{"label":"A"}],"custom":false}"#,
        )
        .unwrap();
        assert!(
            r2.custom,
            "legacy custom:false must not remove the user's free-form escape hatch"
        );
        let schema = RequestUserInputTool.parameters_schema();
        assert!(
            schema["properties"].get("custom").is_none(),
            "the model-facing schema must not expose the legacy switch"
        );
    }

    #[test]
    fn roundtrip_serde() {
        let req = UserInputRequest {
            header: "H".into(),
            question: "Q?".into(),
            mode: UserInputMode::Single,
            options: vec![UserInputOption {
                label: "A".into(),
                description: None,
            }],
            custom: true,
        };
        assert_eq!(
            serde_json::from_str::<UserInputRequest>(&serde_json::to_string(&req).unwrap())
                .unwrap(),
            req
        );
    }

    /// Ticking an option AND typing a note must surface BOTH — the ticked option used to be
    /// dropped outright once `text` was present.
    #[test]
    fn selection_and_free_text_both_reach_the_model() {
        let r = format_result(&UserInputResponse {
            declined: false,
            selected: vec!["Python".into()],
            text: Some("plus Rust".into()),
            images: vec![],
        });
        assert_eq!(
            r.content,
            r#"User selected: "Python", and User answered: "plus Rust""#
        );
    }

    /// Same in the batch path, which shares `answer_summary`.
    #[test]
    fn batch_keeps_selection_alongside_free_text() {
        let reqs = vec![UserInputRequest {
            header: "Lang".into(),
            question: "Pick".into(),
            mode: UserInputMode::Multiple,
            options: vec![
                UserInputOption {
                    label: "Python".into(),
                    description: None,
                },
                UserInputOption {
                    label: "Rust".into(),
                    description: None,
                },
            ],
            custom: true,
        }];
        let resps = vec![UserInputResponse {
            declined: false,
            selected: vec!["Python".into(), "Rust".into()],
            text: Some("plus Go".into()),
            images: vec![],
        }];
        let r = format_batch_result(&reqs, &resps);
        assert_eq!(
            r.content,
            r#"Q1 (Lang): User selected: "Python", "Rust", and User answered: "plus Go""#
        );
    }

    /// A blank custom field is not an answer: it must not shadow the ticked options.
    #[test]
    fn blank_free_text_does_not_shadow_selection() {
        let r = format_result(&UserInputResponse {
            declined: false,
            selected: vec!["Python".into()],
            text: Some("   ".into()),
            images: vec![],
        });
        assert_eq!(r.content, r#"User selected: "Python""#);
    }
}
