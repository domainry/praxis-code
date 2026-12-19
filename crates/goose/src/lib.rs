#![recursion_limit = "256"]

#[cfg(all(feature = "rustls-tls", feature = "native-tls"))]
compile_error!("Features `rustls-tls` and `native-tls` are mutually exclusive");

pub mod acp;
mod confined_git;
pub use goose_acp_types::{custom_notifications, custom_requests};
pub use oi_kit_agent::action_required_manager;
pub mod agents;
pub mod builtin_extension;
pub mod checks;
pub mod config;
pub mod context_limit;
pub mod context_mgmt;
pub mod conversation {
    pub use oi_kit_providers::conversation::*;
}
mod database;
pub mod dictation;
pub mod doctor;
pub mod download_manager;
pub mod elicitation;
pub mod gateway;
pub mod goose_apps;
pub mod hints;
pub mod hooks;
pub mod instance_id;
mod live_voice;
pub mod local_service;
pub mod logging;
pub mod mcp_utils;
pub mod message_admission;
#[cfg(feature = "online-model-meta")]
pub mod model_catalog;
pub mod model_config;
pub mod oauth;
#[cfg(feature = "otel")]
pub mod otel;
pub mod output_token_limit;
pub mod permission;
pub mod plugins;
pub mod prompt_template;
pub mod providers;
pub mod recipe;
pub mod recipe_deeplink;
#[cfg(feature = "acp-http")]
pub mod runtime;
#[cfg(feature = "acp-http")]
mod runtime_gateway;
#[cfg(feature = "acp-http")]
mod runtime_git;
#[cfg(feature = "acp-http")]
mod runtime_metadata;
pub(crate) mod runtime_monitoring;
mod runtime_plugins;
pub mod scheduler;
pub mod scheduler_trait;
pub mod security;
pub mod session;
pub mod session_context;
pub mod skills;
pub mod slash_commands;
pub mod source_roots;
pub mod sources;
pub use oi_kit_agent::subprocess;
pub mod token_counter;
mod tool_call_labels;
pub mod tool_inspection;
pub mod tool_monitor;
pub mod tracing;
pub mod utils;
