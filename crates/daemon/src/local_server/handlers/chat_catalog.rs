//! Chat intelligence (turn attention, tool activity), account catalog, and
//! review-thread catalog RPC handlers for `local-server`.

use uuid::Uuid;
use vertebrae_chat_intelligence::attention::{self, TurnAttention, TurnAttentionInput, TurnJudge};
use vertebrae_chat_runtime::account_catalog::{
    self as ac, CatalogContext, CatalogProject, CatalogSideEffects, ReviewLineRange,
    ReviewThreadUpdate,
};
use vertebrae_review_engine::review_threads::{
    DiscussionEditRequest, ReviewAnchorError, ReviewAnchorLocation, ReviewAnchorRequest,
    ReviewMappingRequest,
};
use vertebrae_sacrum_client::load_config_file;
use vertebrae_syntax::ActivityInput;

use crate::local_server::handlers::LocalServerState;
use crate::local_server::handlers::chat::data_root;
use crate::local_server::protocol::{
    ApiError, LocalServerResult, ReviewThreadCatalogRecoveredDto, ReviewThreadChangedDto,
    WsEventPayload,
};

fn load_catalog_projects() -> Vec<CatalogProject> {
    load_config_file()
        .map(|cfg| {
            cfg.projects
                .into_iter()
                .map(|(slug, section)| CatalogProject {
                    project_id: section.id,
                    slug,
                    path: section.path,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn catalog_ctx(state: &LocalServerState) -> CatalogContext<'_> {
    CatalogContext {
        client: &state.sacrum_client,
        projects: load_catalog_projects(),
        root: data_root(state).ok(),
    }
}

pub(super) fn emit_side_effects(state: &LocalServerState, fx: CatalogSideEffects) {
    for change in fx.thread_changes {
        state.publish_review_event(WsEventPayload::ReviewThreadChanged(
            ReviewThreadChangedDto {
                project_id: change.project_id,
                thread_id: change.thread_id,
                thread: change.thread,
            },
        ));
    }
    for project_id in fx.recovered_projects {
        state.publish_review_event(WsEventPayload::ReviewThreadCatalogRecovered(
            ReviewThreadCatalogRecoveredDto { project_id },
        ));
    }
}

fn map_catalog_err(err: ac::CommandError) -> ApiError {
    ApiError::internal(err.message)
}

fn map_review_anchor_error(err: ReviewAnchorError) -> ApiError {
    let code = match err {
        ReviewAnchorError::NotRepository => "not_repository",
        ReviewAnchorError::UnbornHead => "unborn_head",
        ReviewAnchorError::InvalidPath => "invalid_path",
        ReviewAnchorError::InvalidRange => "invalid_range",
        ReviewAnchorError::ContentUnavailable => "content_unavailable",
        ReviewAnchorError::CatalogUnavailable => "catalog_unavailable",
        ReviewAnchorError::ParentUnavailable => "parent_unavailable",
        ReviewAnchorError::Git => "git",
    };
    ApiError::new(code, code)
}

pub(super) async fn classify_chat_turn_attention(
    state: &LocalServerState,
    input: TurnAttentionInput,
) -> Result<LocalServerResult, ApiError> {
    attention::validate_turn_key(&input.turn_key).map_err(|e| ApiError::bad_request(e.message))?;
    let config = tokio::task::spawn_blocking(load_config_file)
        .await
        .ok()
        .and_then(Result::ok);
    let Some(config) = config else {
        tracing::warn!(target: attention::LOG_TARGET, event = "fallback", reason = "settings_unavailable");
        let attention = if input.allow_inference {
            TurnAttention::YourTurn
        } else {
            TurnAttention::Undecided
        };
        return Ok(LocalServerResult::TurnAttention(attention));
    };
    let fingerprint = attention::fingerprint(&config).map_err(|e| ApiError::internal(e.message))?;

    let ctx = catalog_ctx(state);
    let persisted = match &input.project_path {
        Some(project_path) => ctx
            .load_classifications(project_path, &input.session_id)
            .await
            .ok(),
        None => None,
    };

    let judge = match attention::decision_judge(&config) {
        Ok(judge) => judge,
        Err(error) => {
            tracing::warn!(target: attention::LOG_TARGET, event = "fallback", reason = %attention::failure(&error));
            None
        }
    };
    let judgement = attention::judge_turn(
        judge.as_ref().map(|j| j as &dyn TurnJudge),
        &fingerprint,
        (&input.turn_key, &input.message),
        persisted
            .as_ref()
            .map_or(&[], |(_, entries)| entries.as_slice()),
        input.allow_inference,
    )
    .await;

    if let (Some(record), Some((target, _))) = (judgement.store, persisted) {
        match target.store(&ctx, vec![record]).await {
            Ok(fx) => emit_side_effects(state, fx),
            Err(_) => {
                tracing::warn!(target: attention::LOG_TARGET, event = "store_failed", chat_id = %input.session_id);
            }
        }
    }
    Ok(LocalServerResult::TurnAttention(judgement.attention))
}

pub(super) async fn analyze_tool_activities(
    calls: Vec<ActivityInput>,
) -> Result<LocalServerResult, ApiError> {
    let analyses = vertebrae_chat_intelligence::tool_activity::analyze_tool_activities(calls)
        .await
        .map_err(|e| ApiError::internal(e.message))?;
    Ok(LocalServerResult::ToolActivityAnalyses(analyses))
}

pub(super) async fn classify_tool_operations(
    state: &LocalServerState,
    commands: Vec<String>,
    project_path: Option<String>,
    session_id: Option<String>,
) -> Result<LocalServerResult, ApiError> {
    vertebrae_chat_intelligence::tool_activity::validate_commands(&commands)
        .map_err(|e| ApiError::bad_request(e.message))?;
    let _admission = vertebrae_chat_intelligence::tool_activity::try_acquire_admission()
        .map_err(|e| ApiError::internal(e.message))?;
    let config = tokio::task::spawn_blocking(load_config_file)
        .await
        .map_err(|_| ApiError::internal("Could not load decision settings."))?
        .map_err(|_| ApiError::internal("Could not load decision settings."))?;

    let (Some(project_path), Some(session_id)) = (project_path, session_id) else {
        let output = vertebrae_chat_intelligence::tool_activity::classify_cached(config, commands)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
        return Ok(LocalServerResult::ToolOperationClassifications(output));
    };

    let ctx = catalog_ctx(state);
    let (target, persisted) = ctx
        .load_classifications(&project_path, &session_id)
        .await
        .map_err(map_catalog_err)?;
    let (output, additions) =
        vertebrae_chat_intelligence::tool_activity::classify_durable(config, commands, persisted)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
    if !additions.is_empty() {
        let fx = target
            .store(&ctx, additions)
            .await
            .map_err(map_catalog_err)?;
        emit_side_effects(state, fx);
    }
    Ok(LocalServerResult::ToolOperationClassifications(output))
}

pub(super) async fn export_catalog_diagnostic(
    state: &LocalServerState,
) -> Result<LocalServerResult, ApiError> {
    let diagnostic = catalog_ctx(state)
        .export_diagnostic()
        .await
        .map_err(map_catalog_err)?;
    Ok(LocalServerResult::String(diagnostic))
}

pub(super) async fn load_project_history(
    state: &LocalServerState,
    project_id: String,
    include_completed: bool,
) -> Result<LocalServerResult, ApiError> {
    let history = catalog_ctx(state)
        .load_history(project_id, include_completed)
        .await
        .map_err(map_catalog_err)?;
    Ok(LocalServerResult::LocalChatProjectHistory(history))
}

pub(super) async fn load_cached_exclusions(
    state: &LocalServerState,
    project_id: String,
) -> Result<LocalServerResult, ApiError> {
    let exclusions = catalog_ctx(state)
        .load_exclusions(project_id)
        .await
        .map_err(map_catalog_err)?;
    Ok(LocalServerResult::StringList(exclusions))
}

pub(super) async fn move_local_chat(
    state: &LocalServerState,
    chat_id: String,
    source_path: String,
    destination_id: String,
    mutation_id: String,
) -> Result<LocalServerResult, ApiError> {
    let sessions = catalog_ctx(state)
        .move_chat(chat_id, source_path, destination_id, mutation_id)
        .await
        .map_err(map_catalog_err)?;
    Ok(LocalServerResult::LocalChatSessionIndex(sessions))
}

pub(super) async fn list_review_threads(
    state: &LocalServerState,
    project_id: String,
) -> Result<LocalServerResult, ApiError> {
    let threads = catalog_ctx(state)
        .list_threads(project_id)
        .await
        .map_err(map_catalog_err)?;
    Ok(LocalServerResult::ReviewThreads(threads))
}

pub(super) async fn put_review_thread(
    state: &LocalServerState,
    project_id: String,
    thread_id: Uuid,
    payload: ReviewThreadUpdate,
) -> Result<LocalServerResult, ApiError> {
    let fx = catalog_ctx(state)
        .put_thread(project_id, thread_id, payload)
        .await
        .map_err(map_catalog_err)?;
    emit_side_effects(state, fx);
    Ok(LocalServerResult::Unit)
}

pub(super) async fn tombstone_review_thread(
    state: &LocalServerState,
    project_id: String,
    thread_id: Uuid,
) -> Result<LocalServerResult, ApiError> {
    let fx = catalog_ctx(state)
        .tombstone_thread(project_id, thread_id)
        .await
        .map_err(map_catalog_err)?;
    emit_side_effects(state, fx);
    Ok(LocalServerResult::Unit)
}

pub(super) async fn check_review_anchor_worktree(
    worktree: String,
) -> Result<LocalServerResult, ApiError> {
    ac::check_review_anchor_worktree(worktree)
        .await
        .map_err(map_review_anchor_error)?;
    Ok(LocalServerResult::Unit)
}

pub(super) async fn capture_review_anchor(
    state: &LocalServerState,
    request: ReviewAnchorRequest,
) -> Result<LocalServerResult, ApiError> {
    let annotations = state
        .local_host
        .manager()
        .annotation_store()
        .cloned()
        .ok_or_else(|| ApiError::internal("Local chat annotation store is unavailable"))?;
    let (anchor, fx) = catalog_ctx(state)
        .capture_anchor(annotations, request)
        .await
        .map_err(map_review_anchor_error)?;
    emit_side_effects(state, fx);
    Ok(LocalServerResult::CapturedReviewAnchor(anchor))
}

pub(super) async fn map_review_threads(
    worktree: String,
    threads: Vec<ReviewMappingRequest>,
) -> Result<LocalServerResult, ApiError> {
    let mapped = ac::map_review_threads(worktree, threads)
        .await
        .map_err(map_review_anchor_error)?;
    Ok(LocalServerResult::MappedReviewThreads(mapped))
}

pub(super) async fn map_review_selection(
    worktree: String,
    from: ReviewAnchorLocation,
    range: ReviewLineRange,
    onto: ReviewAnchorLocation,
) -> Result<LocalServerResult, ApiError> {
    let mapped = ac::map_review_selection(worktree, from, range, onto)
        .await
        .map_err(map_review_anchor_error)?;
    Ok(LocalServerResult::MappedReviewRange(mapped))
}

pub(super) async fn follow_discussion_edit(
    state: &LocalServerState,
    request: DiscussionEditRequest,
) -> Result<LocalServerResult, ApiError> {
    let annotations = state
        .local_host
        .manager()
        .annotation_store()
        .cloned()
        .ok_or_else(|| ApiError::internal("Local chat annotation store is unavailable"))?;
    let (moved, fx) = catalog_ctx(state)
        .follow_edit(annotations, request)
        .await
        .map_err(map_review_anchor_error)?;
    emit_side_effects(state, fx);
    Ok(LocalServerResult::Bool(moved))
}

pub(super) async fn read_review_anchor(
    worktree: String,
    thread_id: Uuid,
    range: ReviewLineRange,
) -> Result<LocalServerResult, ApiError> {
    let text = ac::read_review_anchor(worktree, thread_id, range)
        .await
        .map_err(map_review_anchor_error)?;
    Ok(LocalServerResult::String(text))
}

impl LocalServerState {
    /// Apply account changes in receive order, even while no GUI is attached.
    pub async fn process_realtime(
        &self,
        update: vertebrae_sacrum_realtime::RealtimeUpdate,
        observations: &ac::ReviewThreadObservations,
    ) {
        use vertebrae_sacrum_realtime::{ConnectionState, RealtimeUpdate};
        match &update {
            RealtimeUpdate::StateChanged { state, .. } => self.realtime_connected.store(
                *state == ConnectionState::Connected,
                std::sync::atomic::Ordering::Release,
            ),
            RealtimeUpdate::ResyncRequired { .. } => self.recover_catalog().await,
            RealtimeUpdate::Catalog {
                connection_id,
                event,
                ..
            } => {
                let merged = ac::with_catalog_store(
                    self.local_host.manager().local_store(),
                    self.merge_catalog_event(connection_id, event.clone(), observations),
                )
                .await;
                if merged.is_err() {
                    tracing::warn!("catalog realtime merge failed; recovering");
                    self.recover_catalog().await;
                }
            }
            RealtimeUpdate::Projected { .. } => {}
        }
        let _ = self.realtime_tx.send(update);
    }

    pub async fn recover_catalog(&self) {
        if ac::with_catalog_store(
            self.local_host.manager().local_store(),
            super::chat::recover_session_index(self),
        )
        .await
        .is_err()
        {
            tracing::warn!("catalog recovery failed");
        }
        self.publish_review_event(WsEventPayload::ChatCatalogChanged);
    }

    async fn merge_catalog_event(
        &self,
        connection_id: &str,
        event: vertebrae_sacrum_realtime::types::CatalogEvent,
        observations: &ac::ReviewThreadObservations,
    ) -> Result<(), ac::CommandError> {
        use vertebrae_sacrum_realtime::types::CatalogEvent;
        let ctx = catalog_ctx(self);
        let effects = match event {
            CatalogEvent::Chat(change) => {
                let (entry, effects) = ac::apply_change(
                    &ctx,
                    connection_id,
                    ac::CatalogChange {
                        project_id: change.project_id,
                        installation_id: change.installation_id,
                        chat_id: change.chat_id,
                        revision: change.revision,
                        payload: change.payload,
                    },
                )
                .await?;
                if let Some(entry) = entry {
                    self.publish_review_event(WsEventPayload::ChatCatalogEntryChanged(Box::new(
                        entry,
                    )));
                }
                effects
            }
            CatalogEvent::ReviewThread { change, deleted } => {
                ac::apply_review_thread_change(
                    &ctx,
                    observations,
                    connection_id,
                    ac::ReviewThreadChange {
                        project_id: change.project_id,
                        installation_id: change.installation_id,
                        thread_id: change.thread_id,
                        revision: change.revision,
                        payload: change.payload,
                    },
                    deleted,
                )
                .await?
            }
        };
        emit_side_effects(self, effects);
        Ok(())
    }
}
