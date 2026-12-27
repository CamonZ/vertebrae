//! Asking a model about a review story: one read-only run outside any chat,
//! answered as data.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;
use vertebrae_chat_runtime::{
    LocalChatHarnessKind, LocalChatSessionError, LocalChatSessionManager, RunActivity, RunProgress,
    RunProgressSink, RunStop, StructuredRunInput,
};
use vertebrae_review_engine::review_story::{
    INSTRUCTIONS, Question, RUN_TIMEOUT, StoryError, StoryRunFailure, StoryRunProgress,
};

/// The discussion model used to write or amend a review story.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiscussionModelDto {
    pub harness: LocalChatHarnessKind,
    #[specta(optional)]
    pub provider_id: Option<String>,
    #[specta(optional)]
    pub model_id: Option<String>,
    #[specta(optional)]
    pub reasoning_effort: Option<String>,
}

/// Who answers, where it may read files, and what stops it.
pub(crate) struct StoryRun<'a> {
    /// Names the run, for stopping it by request.
    pub(crate) request_id: &'a str,
    pub(crate) model: &'a DiscussionModelDto,
    pub(crate) working_dir: PathBuf,
    pub(crate) stop: RunStop,
}

pub(crate) async fn ask(
    manager: &LocalChatSessionManager,
    run: StoryRun<'_>,
    question: Question<RunActivity>,
) -> Result<Value, StoryRunFailure> {
    let sink = question.progress;
    let model = run.model;
    let input = StructuredRunInput {
        working_dir: run.working_dir,
        provider: None,
        model_id: model.model_id.clone(),
        reasoning_effort: model.reasoning_effort.clone(),
        instructions: INSTRUCTIONS.into(),
        prompt: question.prompt,
        output_schema: question.schema,
        timeout: RUN_TIMEOUT,
        progress: RunProgressSink::new(move |progress: RunProgress| {
            sink.report(StoryRunProgress {
                tools: progress.tools,
                activity: progress.activity,
            });
        }),
        stop: run.stop,
    };

    manager
        .run_structured(
            run.request_id,
            model.harness,
            model.provider_id.as_deref(),
            input,
        )
        .await
        .map_err(failure)
}

/// A run that answered badly may be asked again; one that could not run may
/// not.
fn failure(error: LocalChatSessionError) -> StoryRunFailure {
    let message = StoryError {
        message: error.to_string(),
    };
    if matches!(error, LocalChatSessionError::RunFailed(_)) {
        StoryRunFailure::Transient(message)
    } else {
        StoryRunFailure::Final(message)
    }
}
