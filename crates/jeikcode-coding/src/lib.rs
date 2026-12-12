//! # jeikcode-coding (L2)
//!
//! The CODING specialization. It assembles the neutral kernel ([`jeikcode_kernel`]) +
//! capabilities ([`jeikcode_capabilities`]) into a runnable coding agent that
//! **self-corrects** — and it does so with ZERO `jeikcode-core` involvement.
//!
//! NOTE: [`build_coding_agent`] is the MINIMAL sync assembly (tools + codeintel
//! only). The FULL agent — web/skills/mcp/session persistence/memory wired — is the
//! two-phase [`prepare`] → [`assemble`] in [`parts`].
//!
//! L2 owns two things, all mounted via existing kernel seams (no new kernel surface):
//! 1. **Assembly** — [`build_coding_agent`]: wires provider + tools + codeintel +
//!    approval + persona into a kernel [`Agent`](jeikcode_kernel::agent::Agent).
//! 2. **Persona** — [`persona::coding_persona`]: the coding system prompt.
//!
//! ```no_run
//! # async fn demo() -> Result<(), String> {
//! use jeikcode_coding::{build_coding_agent, CodingAgentConfig};
//! use jeikcode_kernel::agent::AutoRespond;
//!
//! let agent = build_coding_agent(CodingAgentConfig::new(
//!     "sk-...", "https://api.deepseek.com/v1", "deepseek-v4-pro", ".",
//! ))?;
//! let outcome = agent.run_to_completion("fix the build", AutoRespond::AllowAll).await;
//! println!("{}", outcome.text);
//! # Ok(()) }
//! ```

// Redirect JEIKCODE_HOME to a throwaway temp dir before any unit test runs, so the
// suite can't persist into the developer's real ~/.jeikcode (see
// jeikcode_kernel::test_support).
#[cfg(test)]
#[ctor::ctor]
fn _isolate_jeikcode_home() {
    jeikcode_kernel::test_support::isolate_home();
}

pub mod config;
pub mod config_sync;
pub mod context;
mod controllers;
pub mod custom_prompts;
pub mod parts;
pub mod persona;
pub mod plan_mode;
pub mod plugin_hooks;
pub mod provider_factory;
pub mod provider_swap;
pub mod runtime;
pub mod session_runtime_registry;
pub mod session_title;
pub mod steer_prompt;
pub mod telemetry;
pub mod vision;

mod assemble;
mod code_tools_first;
mod execution_policy;
mod init_prompt;
mod mcp_instructions;
mod next_prompt_suggestion;
mod rate_limit;
pub mod subagent_tiers;
mod todo;

pub(crate) use assemble::CodingPersonaHook;
pub use assemble::{build_coding_agent, build_coding_agent_with, try_build_coding_agent_with};
pub use config::{
    apply_provider_config, effective_compact_threshold_for, resolve_loop_max_rounds,
    resolve_provider_pricing, resolve_resolved_pricing, resolve_timeout_policy,
    resolve_turn_max_rounds, runtime_compaction_config_from_settings,
    settings_from_runtime_compaction_config, watermark_input_budget, CodingAgentConfig,
    CodingRuntimeConfig, SubagentProvider, TierProvider,
};
pub use controllers::{GoalPhase, GoalProgress, GoalTerminal, LoopProgress};
pub use init_prompt::INIT_PROMPT;
/// The image type carried by [`UserInput`] / [`ImagePreprocessor`], re-exported
/// so driver crates can implement the hook without naming `jeikcode_kernel`.
pub use jeikcode_kernel::message::ImageContent;
pub use parts::{
    assemble, prepare, prepare_with_plugin_hook_source, prepare_with_plugin_hooks,
    reconcile_forked_snapshot_for_workspace, subagent_enabled_from_env, CodingParts,
    PrepareOptions, SessionBinding, SessionMode,
};
pub use persona::{coding_persona, coding_persona_with_language, commit_language_guidance};
pub use plan_mode::PlanModeGate;
pub use plugin_hooks::{PluginHookSource, StaticPluginHookSource};
pub use provider_factory::{
    derive_tier_config, install_subagent_tiers, jeikcode_provider_factory, refresh_subagent_tiers,
    resolve_subagent_tier_thunks, tier_provider_builder, CodingProviderFactory,
    DefaultCodingProviderFactory, ProviderAuthenticator, ProviderBuildError,
};
pub use rate_limit::{RateLimitWindow, RateLimitWindowSource};
pub use runtime::{
    CodingRuntime, CodingRuntimeEvent, CodingRuntimeEvents, CodingRuntimeHandle,
    CodingRuntimeStart, DeferredRuntimeState, DriverCommand, ImagePreprocessor, LocalContextInput,
    McpStatusSnapshot, McpToolsSnapshot, ProviderBootstrap, ProviderUnavailableReason,
    ReconfigureKind, ReprepareInput, RewindCatalog, RewindResult, RewindScope, RuntimeContextStats,
    RuntimeError, RuntimeExit, RuntimeExitReason, RuntimeGeneration, RuntimeMode, RuntimePhase,
    RuntimeRequest, RuntimeSessionInfo, RuntimeSnapshotError, RuntimeStartError, RuntimeStatus,
    RuntimeTurnStats, RuntimeUnavailable, SequencedRuntimeEvent, SessionChanged, SubmitReceipt,
    TurnCompletion, UndoResult, UserInput, VisionNotice,
};
pub use session_runtime_registry::{
    OpenOutcome, RegistryError, RuntimeActivity, SequencedSessionEvent, SessionKey,
    SessionRuntimeEntry, SessionRuntimeRegistry, SessionViewEvent, MAX_LIVE_SESSIONS,
};
pub use telemetry::{TelemetryHook, ToolTelemetryMiddleware};
pub use todo::TodoHook;
pub use vision::{run_vl_caption, should_skip, vl_model_display, PreprocessOutcome};

/// Re-export the CC external-hooks types so host adapters that resolve
/// plugin-contributed hooks can name [`cc_hooks::HookConfig`] without a direct
/// `jeikcode-capabilities` dependency or its feature flag.
pub use jeikcode_capabilities::cc_hooks;
