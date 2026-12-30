//! Call-scoped logical targets shared by policy middlewares.
//!
//! Generic dispatchers such as `mcp_call` keep their model-facing identity while
//! policies need the resolved target. The tracker runs before any gate that may
//! short-circuit the before-chain and is refreshed when a hook rewrites arguments.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jeikcode_kernel::middleware::{AfterOutcome, BeforeOutcome, ToolMiddleware};
use jeikcode_kernel::request::RequestCtx;
use jeikcode_kernel::tool::{Tool, ToolCall};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallTarget {
    pub name: Option<String>,
    pub source_path: Option<String>,
}

#[derive(Clone, Default)]
pub struct CallTargetTracker {
    targets: Arc<Mutex<HashMap<String, CallTarget>>>,
}

impl CallTargetTracker {
    pub fn capture(&self, call: &ToolCall, tool: &dyn Tool) {
        let metadata = CallTarget {
            name: tool.call_target_name(&call.arguments),
            source_path: source_path_from_args(&call.arguments),
        };
        if metadata.name.is_none() && metadata.source_path.is_none() {
            self.targets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&call.id);
            return;
        }
        let mut targets = self
            .targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if targets.len() >= 512 {
            targets.clear();
        }
        targets.insert(call.id.clone(), metadata);
    }

    pub fn get(&self, call_id: &str) -> Option<CallTarget> {
        self.targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(call_id)
            .cloned()
    }

    pub fn take(&self, call_id: &str) -> Option<String> {
        self.take_metadata(call_id)
            .and_then(|metadata| metadata.name)
    }

    pub fn take_metadata(&self, call_id: &str) -> Option<CallTarget> {
        self.targets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(call_id)
    }
}

pub(crate) fn source_path_from_args(args: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(args).ok()?;
    let object = value.as_object()?;
    if let Some(params) = object.get("params").and_then(serde_json::Value::as_object) {
        if let Some(path) = source_path_from_object(params) {
            return Some(path);
        }
    }
    source_path_from_object(object)
}

fn source_path_from_object(object: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    for key in ["path", "file_path", "url", "uri", "image_path"] {
        if let Some(value) = object.get(key).and_then(serde_json::Value::as_str) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

pub struct CallTargetMiddleware {
    pub tracker: CallTargetTracker,
}

#[async_trait]
impl ToolMiddleware for CallTargetMiddleware {
    async fn before(
        &self,
        call: &mut ToolCall,
        tool: &Arc<dyn Tool>,
        _rt: &RequestCtx,
    ) -> BeforeOutcome {
        self.tracker.capture(call, tool.as_ref());
        BeforeOutcome::Proceed
    }
}

pub struct CallTargetCleanupMiddleware {
    pub tracker: CallTargetTracker,
}

#[async_trait]
impl ToolMiddleware for CallTargetCleanupMiddleware {
    async fn after(
        &self,
        result: &mut jeikcode_kernel::tool::ToolResult,
        _tool: Option<&dyn Tool>,
    ) -> AfterOutcome {
        self.tracker.take_metadata(&result.call_id);
        AfterOutcome::Proceed
    }
}
