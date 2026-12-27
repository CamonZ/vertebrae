//! Tauri-free review engine: review threads, Git-blob line anchoring,
//! PR review-story orchestration, GitHub PR queries/placement, and
//! comparison scoring.

pub mod anchor_lifecycle;
pub mod anchor_math;
pub mod comparison_scoring;
pub mod github;
pub mod review_anchors;
pub mod review_findings;
pub mod review_story;
pub mod review_threads;
pub mod story_lifecycle;
