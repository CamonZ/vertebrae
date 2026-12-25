//! Tauri-free background chat inference and classification crate.
//!
//! Owns:
//! - Chat association inference and worktree inventory (`association`)
//! - Native tool activity syntax analysis and decision classification (`tool_activity`)
//! - Turn-end attention classification (`attention`)
//! - Verified `ClassifierSubscriber` state machine (`state_machine`)
//! - Decoupled `ChatRuntimeEvent` daemon subscriber (`subscriber`)

pub mod association;
pub mod attention;
pub mod state_machine;
pub mod subscriber;
pub mod tool_activity;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Tauri-free error type returned by chat-intelligence operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntelligenceError {
    pub message: String,
}

impl IntelligenceError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for IntelligenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for IntelligenceError {}
