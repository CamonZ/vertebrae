//! Local code-unit scoring without the model runtime: callers cut a file
//! into units through [`Source`], which decides the heads each unit gets;
//! [`Job::key`] names what the model reads; [`Heads`] runs a job's passes
//! over embeddings the runtime supplies; [`CATALOG`] says what each probe
//! means; [`pinned`] names the model this version scores with and where
//! it is installed; [`scorer`] sends jobs to the scorer process over
//! [`wire`]. Only `vertebrae-code-scoring-runtime` (`vtb-scorer`) links
//! llama.cpp.
pub mod catalog;
mod head;
mod heads;
pub mod pinned;
mod route;
pub mod scorer;
mod unit;
pub mod wire;
pub use catalog::{Signal, CATALOG};
pub use heads::{Embed, Gates, Heads};
pub use route::{Job, Source};
pub use unit::{ChangeKind, HunkLines, Touched, Unit};

#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, specta::Type)]
pub struct Scores {
    pub gguf_sha256: String,
    pub heads: indexmap::IndexMap<String, indexmap::IndexMap<String, f32>>,
    pub ui_hidden_probes: Vec<String>,
}

/// What scoring one job gave: its scores, or why the model could not run.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Scored(Scores),
    Unavailable(String),
}

#[cfg(test)]
mod tests;
