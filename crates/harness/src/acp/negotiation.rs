use serde_json::Value;
use vertebrae_core::session::{HarnessError, SessionMode};

use crate::acp::{config, protocol::operation};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AgentCapabilities {
    pub(crate) load: bool,
    pub(crate) resume: bool,
    pub(crate) fork: bool,
    pub(crate) close: bool,
    pub(crate) steering: bool,
    pub(crate) mcp_http: bool,
}

impl AgentCapabilities {
    pub(crate) fn negotiate(initialized: &Value) -> Self {
        let session = |name: &str| {
            initialized
                .pointer(&format!("/agentCapabilities/sessionCapabilities/{name}"))
                .is_some_and(Value::is_object)
        };

        Self {
            load: initialized
                .pointer("/agentCapabilities/loadSession")
                .and_then(Value::as_bool)
                == Some(true),
            resume: session("resume"),
            fork: session("fork"),
            close: session("close"),
            steering: config::supports_steering(initialized),
            mcp_http: initialized
                .pointer("/agentCapabilities/mcpCapabilities/http")
                .and_then(Value::as_bool)
                == Some(true),
        }
    }

    pub(crate) const fn restores(self) -> bool {
        self.resume || self.load
    }

    pub(crate) const fn continues(self) -> bool {
        self.restores() || self.fork
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Attach<'a> {
    #[default]
    New,
    Resume(&'a str),
    Fork(&'a str),
}

impl<'a> From<&'a SessionMode> for Attach<'a> {
    fn from(mode: &'a SessionMode) -> Self {
        match mode {
            SessionMode::New => Self::New,
            SessionMode::Resume(id) => Self::Resume(id.as_str()),
            SessionMode::Fork(id) => Self::Fork(id.as_str()),
        }
    }
}

impl<'a> Attach<'a> {
    pub(crate) const fn source(self) -> Option<&'a str> {
        match self {
            Self::New => None,
            Self::Resume(id) | Self::Fork(id) => Some(id),
        }
    }

    pub(crate) fn method(
        self,
        capabilities: AgentCapabilities,
        replay: bool,
    ) -> Result<&'static str, HarnessError> {
        match (self, replay) {
            (Self::Resume(_), true) if capabilities.load => Ok("session/load"),
            (_, true) => Err(HarnessError::Unsupported(
                "ACP adapter history replay".into(),
            )),
            (Self::New, false) => Ok("session/new"),
            (Self::Resume(_), false) if capabilities.resume => Ok("session/resume"),
            (Self::Resume(_), false) if capabilities.load => Ok("session/load"),
            (Self::Resume(_), false) => Err(HarnessError::Unsupported(
                "This ACP adapter cannot continue the saved conversation. Start a new chat to continue.".into(),
            )),
            (Self::Fork(_), false) if capabilities.fork => Ok("session/fork"),
            (Self::Fork(_), false) => Err(HarnessError::Unsupported(
                "This ACP adapter cannot fork a saved conversation. Resume it or start a new session instead.".into(),
            )),
        }
    }

    pub(crate) fn session_id(self, opened: &Value) -> Result<String, HarnessError> {
        let returned = opened["sessionId"].as_str().filter(|id| !id.is_empty());

        match (self, returned) {
            (Self::New, Some(id)) => Ok(id.to_owned()),
            (Self::New | Self::Fork(_), None) => Err(operation("ACP agent returned no session ID")),
            (Self::Resume(id), Some(returned)) if returned != id => Err(operation(
                "ACP agent returned a different session ID on resume",
            )),
            (Self::Resume(""), _) => Err(operation("ACP agent returned no session ID")),
            (Self::Resume(id), _) => Ok(id.to_owned()),
            (Self::Fork(source), Some(forked)) if forked == source => Err(operation(
                "ACP agent returned the source session ID for a fork",
            )),
            (Self::Fork(_), Some(forked)) => Ok(forked.to_owned()),
        }
    }

    pub(crate) fn reports(self, session_id: &str) -> bool {
        match self {
            Self::Resume(id) => id == session_id,
            Self::New | Self::Fork(_) => true,
        }
    }
}
