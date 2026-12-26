use super::{
    project_shape_metadata, seed_debug_search_db, stable_hash, temp_arcw, temp_dir, workspace_root,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use arcweft_agent_mcp::rpc::{InitializeRequest, InitializeResult, Message, ReplyError, RpcError};
use arcweft_agent_protocol::ids::{AgentRunId, PublicId, SessionId};
use arcweft_core::plan::EntryRuntimeId;
use arcweft_debug_model::script::{DebugScriptRun, DebugScriptRunOutcome};
use arcweft_debug_sqlite::store::DebugStore;
use base64::{Engine as _, engine::general_purpose};

include!("agent_observe_native/shared.rs");
include!("agent_observe_native/native_session.rs");
include!("agent_observe_native/native_script_capture.rs");
include!("agent_observe_native/native_full_grammar.rs");
include!("agent_observe_native/core.rs");
include!("agent_observe_native/native_vertical.rs");
include!("agent_observe_native/native_length_units.rs");
include!("agent_observe_native/published_jlreq_class_mix.rs");
include!("agent_observe_native/published_jlreq_units.rs");
include!("agent_observe_native/native_samples_effects.rs");
include!("agent_observe_native/mcp_native_capture.rs");
include!("agent_observe_native/visual_smoke.rs");
