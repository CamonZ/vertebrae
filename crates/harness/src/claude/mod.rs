//! Claude Code CLI provider adapter.
//!
//! This module owns Claude-specific discovery, launch policy, live stream-json
//! decoding, and process lifetime. It deliberately has no GUI, daemon, actor,
//! persistence, or provider-settings dependencies.

mod child_sessions;
mod config;
mod decoder;
mod login;
mod replay;
mod runtime;

pub(crate) use config::{
    CLAUDE_REASONING_EFFORTS, ClaudeCommandSpec, ClaudeLaunchMode, ClaudeProviderConfig,
    ClaudeProviderEndpoint, ClaudeProviderPrelude, ClaudeRootLocatorResolver,
    DEFAULT_CLAUDE_MODELS, as_cli_value,
};
pub(crate) use decoder::{ClaudeDecodeContext, ClaudeStreamDecoder, opaque_claude_root_locator};
pub(crate) use replay::ClaudeTranscriptReplay;
pub(crate) use runtime::ClaudeRuntime;

#[cfg(test)]
mod tests;
pub use config::ClaudeMcpPolicy;
pub use runtime::builtin_claude_model_capabilities;
