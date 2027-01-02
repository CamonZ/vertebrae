//! Reusable Codex App Server runtime.

mod child_sessions;
mod config;
mod endpoint_cache;
mod launcher;
mod login;
mod models;
mod protocol;
mod replay;
mod rollout;
mod runtime;
mod speed_tier;

pub(crate) use config::{CodexCustomModelProvider, CodexPermissionConfig, CodexProviderConfig};
pub use endpoint_cache::EndpointCache;
pub(crate) use launcher::{
    CodexAppServerEndpoint, CodexAppServerLauncher, ManagedCodexAppServerLauncher,
};
pub(crate) use protocol::{
    CodexNotification, CodexRpcMessage, decode_notification, is_known_notification, number,
    optional_string, required_string,
};
pub(crate) use replay::CodexTranscriptReplay;
pub(crate) use runtime::CodexRuntime;

#[cfg(test)]
use launcher::LaunchedCodexAppServer;
#[cfg(test)]
mod tests;
