//! Background title inference subscriber.
//!
//! Replaces frontend `localChatTitles.ts` triggers so conversation titles are
//! inferred automatically in the headless runtime, persisted to the catalog,
//! and broadcast as `LocalChatEvent::SessionTitle` with zero React mounted.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Map};

use crate::binaries::ProviderBinaries;
use crate::catalog_sync::CatalogSyncEngine;
use crate::client::ChatRuntimeEvent;
use crate::events::{LocalChatEvent, LocalChatEventSink, LocalChatSessionTitleEvent};
use crate::harness::LocalChatHarnessKind;
use crate::subscribers::patch_chat_catalog_record;
use crate::title_inference::{
    infer_session_title, InferLocalChatSessionTitleInput, InferLocalChatSessionTitleOutput,
};

const MAX_TITLE_USER_MESSAGES: usize = 3;

/// Injectable title inference backend.
#[async_trait]
pub trait TitleInferrer: Send + Sync {
    async fn infer_title(
        &self,
        input: InferLocalChatSessionTitleInput,
    ) -> Result<InferLocalChatSessionTitleOutput, String>;
}

/// Default production `TitleInferrer` delegating to `title_inference::infer_session_title`.
pub struct DefaultTitleInferrer {
    binaries: Arc<ProviderBinaries>,
}

impl DefaultTitleInferrer {
    pub fn new(binaries: Arc<ProviderBinaries>) -> Self {
        Self { binaries }
    }
}

#[async_trait]
impl TitleInferrer for DefaultTitleInferrer {
    async fn infer_title(
        &self,
        input: InferLocalChatSessionTitleInput,
    ) -> Result<InferLocalChatSessionTitleOutput, String> {
        infer_session_title(input, None, &self.binaries).await
    }
}

/// Context for triggering background title inference on a user prompt.
#[derive(Debug, Clone)]
pub struct TitlePromptContext<'a> {
    pub conversation_id: &'a str,
    pub backend_session_id: &'a str,
    pub project_id: &'a str,
    pub harness: LocalChatHarnessKind,
    pub working_dir: Option<String>,
    pub prompt: &'a str,
}

#[derive(Debug, Clone, Default)]
struct TitleTrackingState {
    user_messages: Vec<String>,
    generated_title: Option<String>,
    manual_title: bool,
    is_discussion: bool,
    inferred_for_count: usize,
}

/// Decoupled subscriber that infers conversation titles in the background,
/// updates catalog state, and emits `LocalChatEvent::SessionTitle`.
pub struct TitleInferenceSubscriber {
    inferrer: Arc<dyn TitleInferrer>,
    catalog: Option<Arc<CatalogSyncEngine>>,
    event_sink: Option<LocalChatEventSink>,
    state: Mutex<BTreeMap<String, TitleTrackingState>>,
    /// Maps `backend_session_id` -> `conversation_id` for stream event attribution.
    backend_to_conversation: Mutex<BTreeMap<String, String>>,
}

impl TitleInferenceSubscriber {
    pub fn new(
        inferrer: Arc<dyn TitleInferrer>,
        catalog: Option<Arc<CatalogSyncEngine>>,
        event_sink: Option<LocalChatEventSink>,
    ) -> Self {
        Self {
            inferrer,
            catalog,
            event_sink,
            state: Mutex::new(BTreeMap::new()),
            backend_to_conversation: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, TitleTrackingState>> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_backend_map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.backend_to_conversation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Map a `backend_session_id` to its logical `conversation_id` so
    /// provider-emitted `LocalChatEvent::Title` events update the right entry.
    pub fn register_backend_session(
        &self,
        backend_session_id: impl Into<String>,
        conversation_id: impl Into<String>,
    ) {
        self.lock_backend_map()
            .insert(backend_session_id.into(), conversation_id.into());
    }

    /// Mark a conversation as a selection discussion (skipped for automatic title inference).
    pub fn mark_discussion(&self, conversation_id: &str) {
        self.lock_state()
            .entry(conversation_id.to_owned())
            .or_default()
            .is_discussion = true;
    }

    /// Mark a conversation as having a manually set title.
    pub fn set_manual_title(&self, conversation_id: &str, title: String) {
        let mut guard = self.lock_state();
        let entry = guard.entry(conversation_id.to_owned()).or_default();
        entry.generated_title = Some(title);
        entry.manual_title = true;
    }

    /// Current inferred or manual title for a conversation.
    pub fn title(&self, conversation_id: &str) -> Option<String> {
        self.lock_state()
            .get(conversation_id)
            .and_then(|s| s.generated_title.clone())
    }

    /// Record a user prompt for `ctx.conversation_id` and run background title
    /// inference if the conversation is eligible.
    pub async fn on_user_prompt(
        &self,
        ctx: TitlePromptContext<'_>,
    ) -> Result<Option<String>, String> {
        self.register_backend_session(ctx.backend_session_id, ctx.conversation_id);
        let trimmed = ctx.prompt.trim();
        // Gate kickoff and refresh instructions are not user prompts.
        if trimmed.is_empty() || trimmed.starts_with("<vertebrae-hidden-turn>") {
            return Ok(None);
        }

        let Some(prompts_to_infer) =
            self.collect_prompts_for_inference(ctx.conversation_id, trimmed)
        else {
            return Ok(self.title(ctx.conversation_id));
        };

        let output = self
            .inferrer
            .infer_title(InferLocalChatSessionTitleInput {
                harness: ctx.harness,
                initial_prompts: prompts_to_infer,
                working_dir: ctx.working_dir.clone(),
                provider_id: None,
            })
            .await?;

        let Some(title) = output
            .title
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && output.sufficient_signal)
        else {
            return Ok(None);
        };

        Ok(self.commit_inferred_title(&ctx, title, output.confidence))
    }

    fn collect_prompts_for_inference(
        &self,
        conversation_id: &str,
        trimmed_prompt: &str,
    ) -> Option<Vec<String>> {
        let mut guard = self.lock_state();
        let entry = guard.entry(conversation_id.to_owned()).or_default();
        if entry.is_discussion || entry.manual_title || entry.generated_title.is_some() {
            return None;
        }
        if entry.user_messages.len() < MAX_TITLE_USER_MESSAGES {
            entry.user_messages.push(trimmed_prompt.to_owned());
        }
        if entry.user_messages.len() <= entry.inferred_for_count {
            return None;
        }
        entry.inferred_for_count = entry.user_messages.len();
        Some(entry.user_messages.clone())
    }

    fn commit_inferred_title(
        &self,
        ctx: &TitlePromptContext<'_>,
        title: String,
        confidence: f64,
    ) -> Option<String> {
        {
            let mut guard = self.lock_state();
            let entry = guard.entry(ctx.conversation_id.to_owned()).or_default();
            if entry.manual_title {
                return entry.generated_title.clone();
            }
            entry.generated_title = Some(title.clone());
        }

        if let Some(catalog) = &self.catalog {
            let mut patch = Map::new();
            patch.insert("title".to_owned(), json!(title));
            patch.insert("title_status".to_owned(), json!("generated"));
            patch.insert("confidence".to_owned(), json!(confidence));
            patch_chat_catalog_record(
                catalog,
                ctx.project_id,
                ctx.conversation_id,
                patch,
                chrono::Utc::now().to_rfc3339(),
            );
        }

        if let Some(sink) = &self.event_sink {
            sink.emit(LocalChatEvent::Title(LocalChatSessionTitleEvent {
                backend_session_id: ctx.backend_session_id.to_owned(),
                harness: ctx.harness,
                title: title.clone(),
            }));
        }

        Some(title)
    }

    /// React to runtime stream events (e.g. provider-emitted titles).
    pub fn handle_runtime_event(&self, event: &ChatRuntimeEvent) {
        if let ChatRuntimeEvent::LocalChat(LocalChatEvent::Title(title_event)) = event {
            let conversation_id = self
                .lock_backend_map()
                .get(&title_event.backend_session_id)
                .cloned()
                .unwrap_or_else(|| title_event.backend_session_id.clone());
            let mut guard = self.lock_state();
            let entry = guard.entry(conversation_id).or_default();
            if !entry.manual_title {
                entry.generated_title = Some(title_event.title.clone());
            }
        }
    }
}
