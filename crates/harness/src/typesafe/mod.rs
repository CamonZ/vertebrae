//! TypeSafe-specific models stay in this module; provider-neutral translation
//! belongs in the harness adapter boundary.

mod client;
mod config;
mod error;
mod models;
mod runtime;
mod validation;

pub(crate) use client::TypeSafeClient;
pub(crate) use config::TypeSafeClientConfig;
pub(crate) use error::TypeSafeError;
pub(crate) use models::{
    Answer, ChoiceQuestion, DEFAULT_MODEL, Question, ScoreQuestion, SystemOneRequest,
    SystemOneResponse,
};
#[cfg(test)]
use models::{ChoiceAnswer, ChoiceCriteria, NoulAnswer, NoulQuestion, ScoreAnswer, Usage};
pub(crate) use runtime::TypeSafeRuntime;
pub(crate) use validation::validate_response;

#[cfg(test)]
mod tests;
