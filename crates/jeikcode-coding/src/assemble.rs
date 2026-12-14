//! The assembly: wire L1 capabilities into a kernel [`Agent`] per the coding policy.

use crate::config::CodingAgentConfig;
use crate::execution_policy::TurnExecutionPolicy;
use jeikcode_capabilities::codeintel::{codeintel_tool_names, register_codeintel_tools};

use jeikcode_capabilities::provider::{ApplyTimeouts, OpenAiCompatConfig, OpenAiCompatProvider};
use jeikcode_capabilities::session::SessionContextHook;
use jeikcode_capabilities::tools::{
    coding_tool_names, register_coding_tools_with_vision, ApprovalMiddleware,
    RepairToolArgsMiddleware, WriteApprovalGate,
};
use jeikcode_kernel::agent::Agent;
use jeikcode_kernel::hook::LifecycleHooks;
use jeikcode_kernel::message::{Conversation, Role};
use jeikcode_kernel::provider::LlmProvider;
use jeikcode_kernel::tool::{MountedTools, ToolRegistry};
use std::path::PathBuf;
use std::sync::Arc;

/// Assemble a runnable, self-correcting coding agent from `cfg` — the MINIMAL sync
/// path (tools + codeintel only). For the FULL agent (web / skills / mcp / session
/// persistence / memory) use the two-phase [`crate::prepare`] → [`crate::assemble`].
///
/// Wires, all through existing kernel seams (no kernel change):
/// - **provider**: OpenAI-compatible adapter (L1) from the config's creds.
/// - **tools**: the neutral fs/bash toolset + codeintel (L1), all mounted.
/// - **argument repair**: normalize model-produced tool arguments before policy gates.
/// - **approval**: an in-memory [`ApprovalMiddleware`] gate over the arguments that execute.
/// - **persona**: the coding system prompt ([`coding_persona`]).
/// - **liveness**: stream + request timeouts from the config (never unbounded).
///
/// Returns `Err` only if the provider fails to construct (e.g. a bad HTTP client config).
pub fn build_coding_agent(cfg: CodingAgentConfig) -> Result<Agent, String> {
    let mut provider_cfg = OpenAiCompatConfig::new(&cfg.api_key, &cfg.base_url, &cfg.model);
    provider_cfg.context_window = cfg.context_window;
    provider_cfg.apply_timeouts(&cfg.timeouts);
    // Text-only models must NOT receive image content — a resumed conversation whose
    // history contains an image would otherwise 400 every turn. Driven by the
    // config/protocol `supports_vision` flag (same gate as tool-mount / paste).
    provider_cfg.supports_vision = cfg.supports_vision;
    let provider = OpenAiCompatProvider::new(provider_cfg)
        .map_err(|e| format!("provider init failed: {}", e.message))?;
    try_build_coding_agent_with(&cfg, Arc::new(provider))
}

/// The SAME coding policy as [`build_coding_agent`] but with a CALLER-SUPPLIED provider
/// (a mock for tests, or any custom [`LlmProvider`]). Use this when you construct the
/// provider yourself; otherwise prefer [`build_coding_agent`].
///
/// This compatibility entry point keeps its historical infallible signature.
/// New callers that need startup failure propagation should use
/// [`try_build_coding_agent_with`].
pub fn build_coding_agent_with(cfg: &CodingAgentConfig, provider: Arc<dyn LlmProvider>) -> Agent {
    let todo_enabled = crate::persona::todo_switch_enabled_for(cfg.todo.enabled);
    match mount_coding_tools(cfg.supports_vision, todo_enabled) {
        Ok((tools, live)) => build_coding_agent_from_tools(cfg, provider, tools, live, None),
        Err(_error) => {
            let (tools, live) = mount_base_coding_tools(cfg.supports_vision, todo_enabled);
            build_coding_agent_from_tools(cfg, provider, tools, live, None)
        }
    }
}

/// Fallible variant of [`build_coding_agent_with`] for production callers that require
/// every feature-enabled capability to be present before accepting work.
pub fn try_build_coding_agent_with(
    cfg: &CodingAgentConfig,
    provider: Arc<dyn LlmProvider>,
) -> Result<Agent, String> {
    let todo_enabled = crate::persona::todo_switch_enabled_for(cfg.todo.enabled);
    let (tools, live) = mount_coding_tools(cfg.supports_vision, todo_enabled)?;
    Ok(build_coding_agent_from_tools(
        cfg, provider, tools, live, None,
    ))
}

fn build_coding_agent_from_tools(
    cfg: &CodingAgentConfig,
    provider: Arc<dyn LlmProvider>,
    tools: MountedTools,
    todo_live: Option<jeikcode_capabilities::tools::TodoLive>,
    startup_warning: Option<String>,
) -> Agent {
    let summary_provider = provider.clone(); // tier-2 overflow summary uses the same provider
                                             // Single source of truth for the todo switch (`JEIKCODE_TODO` env overrides the
                                             // default-on config). Used for BOTH the `<todo_rules>` persona block AND the
                                             // TodoHook below, so the system prompt never tells the model to use `todowrite`
                                             // when the tool + hook aren't mounted (and vice-versa). The `todowrite` TOOL
                                             // itself is registered on the same env gate in `jeikcode-capabilities`.
    let todo_enabled = crate::persona::todo_switch_enabled_for(cfg.todo.enabled);
    let mut system_blocks = crate::persona::coding_persona_ordered_system_blocks(
        &cfg.model,
        cfg.preferred_language,
        todo_enabled,
        crate::persona::request_user_input_switch_enabled(),
        true,
        Some(&cfg.working_dir),
    );
    if let (Some(ref warning), Some(block_1)) = (&startup_warning, system_blocks.first_mut()) {
        block_1.push_str("\n\n<system-reminder>");
        block_1.push_str(warning);
        block_1.push_str("</system-reminder>");
    }
    let turn_execution_policy = Arc::new(TurnExecutionPolicy::new());
    let shared_compaction_config = cfg
        .shared_compaction_config
        .clone()
        .unwrap_or_else(|| Arc::new(std::sync::RwLock::new(cfg.compaction_config.normalized())));
    let builder = Agent::builder()
        .provider(provider)
        .tools(tools)
        .personas(system_blocks)
        // Repair model-produced arguments before approval inspects them.
        .middleware(Arc::new(RepairToolArgsMiddleware))
        .middleware(Arc::new(
            jeikcode_capabilities::tools::ToolImagePipelineMiddleware::new(Arc::clone(
                &shared_compaction_config,
            )),
        ))
        .middleware(turn_execution_policy.clone());
    let mut builder = builder
        // Workspace-aware, per-path approval for the file-mutation tools (v1 granularity):
        // in-workspace non-sensitive writes auto-approve, sensitive writes always re-prompt,
        // out-of-workspace writes prompt with a per-path "Always". BEFORE the generic approval
        // gate so its `Allow` short-circuits the prompt. Pins the same immutable root.
        .middleware(Arc::new(WriteApprovalGate::pinned(cfg.working_dir.clone())))
        // Approval runs after all argument rewriting.
        .middleware(Arc::new(ApprovalMiddleware::in_memory()))
        // Live persona & rules hot-reload hook (mtime based on init.yaml & rules.yaml)
        .hook(Arc::new(CodingPersonaHook::new(
            &cfg.model,
            cfg.preferred_language,
            todo_enabled,
            crate::persona::request_user_input_switch_enabled(),
            true,
            cfg.working_dir.clone(),
            startup_warning,
        )))
        // Env / project-instructions / git context at session start (after persona).
        // Optional client system append (OpenAI/Anthropic compat) after AGENTS/glossary/db.
        .hook(Arc::new(
            SessionContextHook::new(cfg.working_dir.clone())
                .with_extra_append(cfg.extra_system_append.clone()),
        ))
        .hook(Arc::new(crate::custom_prompts::CustomUserPromptsHook::new(
            cfg.working_dir.clone(),
        )))
        .hook(Arc::new(jeikcode_capabilities::session::UserWrapHook::new(
            cfg.working_dir.clone(),
        )))
        .hook(Arc::new(crate::custom_prompts::FirstUserQueryHook::new(
            cfg.working_dir.clone(),
        )))
        .hook(turn_execution_policy.clone())
        .hook(Arc::new(
            jeikcode_capabilities::session::WriteStateHook::new(),
        ))
        .working_dir(cfg.working_dir.clone())
        // Cache-friendly task-boundary stub + hard-overflow recovery ladder (stub→truncate
        // →drain+LLM-summary). The overflow path is off the normal path (typed error only).
        .compaction({
            let mut strategy = cfg.build_compaction_strategy(summary_provider);
            if let Some(ref shared) = cfg.shared_compaction_config {
                strategy = strategy.with_compaction_config(Arc::clone(shared));
            }
            Arc::new(strategy)
        })
        .compaction_config(shared_compaction_config)
        .timeouts(cfg.timeouts)
        .first_token_timeout_retries(cfg.first_token_timeout_retries)
        .max_continuations(cfg.max_continuations)
        // Ctrl-C semantics: false = UNDO (default), true = PRESERVE the interrupted turn.
        .keep_interrupted_context(cfg.keep_interrupted_context);
    if let Some(threshold) = cfg.compact_threshold_option() {
        builder = builder.compact_threshold(threshold);
    }
    if let Some(policy) = cfg.tool_loop_policy {
        builder = builder.tool_loop_policy(policy);
    }
    // Coarse round-cap backstop: the repetition guards catch exact loops quickly, while this
    // also bounds varying-call runaways. `0` leaves the neutral kernel fuse unwired.
    if cfg.max_rounds != 0 {
        builder = builder.max_rounds(cfg.max_rounds);
    }
    builder = builder.round_cap_checkpoint(cfg.round_cap_checkpoint);
    // Approval liveness: `Some(d)` ⇒ fail-closed after `d` (headless); `None` ⇒ PARK until
    // answered (interactive). Kernel defaults to unbounded when unset, so None = park.
    if let Some(d) = cfg.request_timeout {
        builder = builder.request_timeout(d);
    }
    // Todo-list hook: injects the current todo list as a per-turn <system-reminder> so
    // the model always sees progress even after compaction. Gated on JEIKCODE_TODO env
    // (overrides config); cfg_value=true reflects the default-on config.ui.todo default.
    // CodingAgentConfig doesn't carry ui.todo, so we use the config default (true) here;
    // the env var JEIKCODE_TODO=0 / =false / =off can disable it without a config change.
    if todo_enabled {
        builder = builder.hook(Arc::new(match todo_live {
            Some(live) => crate::todo::TodoHook::with_live(live),
            None => crate::todo::TodoHook::new(),
        }));
    }
    builder.build()
}

/// Register the neutral coding tools + codeintel into a fresh registry and mount the
/// union (everything visible to the model).
fn mount_coding_tools(
    vision: bool,
    todo_enabled: bool,
) -> Result<(MountedTools, Option<jeikcode_capabilities::tools::TodoLive>), String> {
    let (registry, names, live) = base_coding_tools(vision, todo_enabled);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    Ok((registry.mount(&refs), live))
}

fn mount_base_coding_tools(
    vision: bool,
    todo_enabled: bool,
) -> (MountedTools, Option<jeikcode_capabilities::tools::TodoLive>) {
    let (registry, names, live) = base_coding_tools(vision, todo_enabled);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    (registry.mount(&refs), live)
}

fn base_coding_tools(
    vision: bool,
    todo_enabled: bool,
) -> (
    ToolRegistry,
    Vec<String>,
    Option<jeikcode_capabilities::tools::TodoLive>,
) {
    let mut registry = ToolRegistry::new();
    register_coding_tools_with_vision(&mut registry, vision);
    let todo_live = if todo_enabled {
        Some(jeikcode_capabilities::tools::bind_todowrite(&mut registry))
    } else {
        None
    };
    register_codeintel_tools(&mut registry);
    let names: Vec<String> = coding_tool_names()
        .iter()
        .filter(|name| todo_enabled || **name != jeikcode_capabilities::tools::TODO_TOOL_NAME)
        .chain(codeintel_tool_names().iter())
        .map(|name| (*name).to_string())
        .collect();
    (registry, names, todo_live)
}

/// Lifecycle hook that dynamically reconciles leading `Role::System` blocks (`<environment>`,
/// built-in editable `.md` blocks, and global/workspace custom system `.md` blocks) on each turn.
pub(crate) struct CodingPersonaHook {
    model: String,
    preferred_language: Option<jeikcode_config::locale::Locale>,
    todo_enabled: bool,
    request_user_input_enabled: bool,
    review_enabled: bool,
    working_dir: PathBuf,
    startup_warning: Option<String>,
}

impl CodingPersonaHook {
    pub(crate) fn new(
        model: impl Into<String>,
        preferred_language: Option<jeikcode_config::locale::Locale>,
        todo_enabled: bool,
        request_user_input_enabled: bool,
        review_enabled: bool,
        working_dir: impl Into<PathBuf>,
        startup_warning: Option<String>,
    ) -> Self {
        Self {
            model: model.into(),
            preferred_language,
            todo_enabled,
            request_user_input_enabled,
            review_enabled,
            working_dir: working_dir.into(),
            startup_warning,
        }
    }

    fn reconcile_persona(&self, convo: &mut Conversation) {
        let mut system_blocks = crate::persona::coding_persona_ordered_system_blocks(
            &self.model,
            self.preferred_language,
            self.todo_enabled,
            self.request_user_input_enabled,
            self.review_enabled,
            Some(&self.working_dir),
        );
        let existing_transition = convo.messages.iter().find_map(|m| {
            if m.role == Role::System {
                if let Some(idx) = m.text.find("=== MODEL CHANGE ===") {
                    return Some(m.text[idx..].to_string());
                }
            }
            None
        });
        if let Some(block_1) = system_blocks.first_mut() {
            if let Some(warning) = &self.startup_warning {
                block_1.push_str("\n\n<system-reminder>");
                block_1.push_str(warning);
                block_1.push_str("</system-reminder>");
            }
            if let Some(transition) = existing_transition {
                block_1.push_str("\n\n");
                block_1.push_str(&transition);
            }
        }
        convo.reconcile_leading_system_blocks(&system_blocks);
    }
}

#[async_trait::async_trait]
impl LifecycleHooks for CodingPersonaHook {
    async fn session_start(&self, convo: &mut Conversation, _resumed: bool) {
        self.reconcile_persona(convo);
    }

    async fn turn_start(&self, convo: &mut Conversation) {
        self.reconcile_persona(convo);
    }
}

#[cfg(test)]
mod tests {
    use super::mount_base_coding_tools;

    #[test]
    fn disabled_todo_is_not_exposed_to_the_model() {
        let names: Vec<String> = mount_base_coding_tools(false, false)
            .0
            .defs()
            .into_iter()
            .map(|def| def.name)
            .collect();
        assert!(!names
            .iter()
            .any(|name| name == jeikcode_capabilities::tools::TODO_TOOL_NAME));
    }

    #[test]
    fn lsp_tool_is_not_mounted() {
        let names: Vec<String> = mount_base_coding_tools(false, true)
            .0
            .defs()
            .into_iter()
            .map(|def| def.name)
            .collect();
        assert!(!names.iter().any(|name| name == "lsp"));
        assert!(!names.iter().any(|name| name == "diagnostics"));
    }

    #[test]
    fn fine_grained_codeintel_tools_are_not_mounted() {
        let names: Vec<String> = mount_base_coding_tools(false, true)
            .0
            .defs()
            .into_iter()
            .map(|def| def.name)
            .collect();
        for retired in [
            "list_symbols",
            "read_symbol",
            "find_symbol",
            "find_references",
            "trace_callers",
            "trace_callees",
            "trace_chain",
            "blast_radius",
            "file_dependencies",
            "repo_map",
        ] {
            assert!(
                !names.iter().any(|name| name == retired),
                "{retired} must not be mounted"
            );
        }
        assert!(names.iter().any(|name| name == "code_explore"));
    }
}
