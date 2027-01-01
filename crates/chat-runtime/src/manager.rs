use crate::harnesses::acp::AcpLocalChatHarness;
use std::collections::{BTreeMap, HashMap};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::Duration;

use tokio::sync::{OwnedRwLockWriteGuard, RwLock};
use vertebrae_core::{BuiltinProvider, ProviderId, ProviderProfile};

use crate::annotations::validate_session_id;
use crate::binaries::ProviderBinaries;
use crate::harnesses::claude::{ClaudeLocalChatHarness, ClaudeStartupCapabilities};
use crate::harnesses::codex::CodexLocalChatHarness;
use crate::permissions::{LocalPermissionDecision, PermissionBridge, PermissionBridgeError};
use crate::review::{edit_turn, ReviewAsk};
use crate::shell_environment::user_shell_environment;
use crate::standby::{Standby, StandbyPool};
use crate::store::{is_review_discussion, ReviewDiscussionAgent};
use crate::worktree_turns::{
    ChatTurns, EditOutcome, EditTurn, ReviewEdits, TurnHold, WorktreeTurns,
};
use crate::{
    CreateLocalChatSessionInput, LocalChatAnnotationStore, LocalChatHarness,
    LocalChatHarnessCatalog, LocalChatHarnessKind, LocalChatProviderSelection, LocalChatRuntime,
    LocalChatSessionError, LocalChatTurnSettings, RunStop, StructuredRunInput,
};

pub struct LocalChatSessionManager {
    harnesses: HashMap<LocalChatHarnessKind, Arc<dyn LocalChatHarness>>,
    lifecycle_gate: Arc<RwLock<()>>,
    permission_bridge: PermissionBridge,
    shutdown_started: AtomicBool,
    provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
    provider_config_path: Option<std::path::PathBuf>,
    /// What each live runtime records, by backend session id.
    recordings: Recordings,
    /// Structured runs in flight, by their caller's request id.
    structured_runs: StructuredRuns,
    /// Sessions started ahead of their first turn, not yet any chat's.
    standbys: Arc<StandbyPool>,
    /// Executables found once for session startup and title inference.
    binaries: Arc<ProviderBinaries>,
    /// The task getting harnesses ready for their first session.
    prewarming: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    // The actor retains its lease through terminal cleanup, even after its
    // backend disappears from the routing table.
    owners: std::sync::Mutex<HashMap<String, std::sync::Weak<AtomicU64>>>,
    /// Single-owner per-conversation Tokio actors, keyed by backend session id.
    actors: Arc<std::sync::RwLock<HashMap<String, crate::actor::ConversationHandle>>>,
    /// Optional SQLite WAL store for Turn Attempt Ledger, queue draining, and
    /// incremental ACP transcript persistence.
    store: Option<crate::store::LocalChatStore>,
    /// Who may change each worktree's files now.
    worktree_turns: WorktreeTurns,
    /// Keeps the record of edits asked for in reviews' discussions.
    review_edits: std::sync::OnceLock<Arc<dyn ReviewEdits>>,
}

type StructuredRuns = std::sync::Mutex<HashMap<String, (RunStop, usize)>>;

/// A structured run known by its request id while it runs: it is forgotten
/// when its last holder drops (the run ended or its caller went away),
/// unless a newer run took the id.
struct RegisteredRun<'a> {
    runs: &'a StructuredRuns,
    request_id: String,
    stop: RunStop,
}

impl<'a> RegisteredRun<'a> {
    fn new(runs: &'a StructuredRuns, request_id: &str, stop: &RunStop) -> Self {
        let mut held = runs.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match held.get_mut(request_id) {
            Some((known, holders)) if known.same(stop) => *holders += 1,
            _ => {
                held.insert(request_id.to_string(), (stop.clone(), 1));
            }
        }
        Self {
            runs,
            request_id: request_id.to_string(),
            stop: stop.clone(),
        }
    }
}

/// What became of a standby its chat came for.
enum Adoption {
    /// It is the chat's live session and has the first turn.
    Taken,
    /// Its process had already gone, so it took nothing.
    Died(LocalChatSessionError),
    /// It was alive and refused; whether it took the turn is unknown.
    Failed(LocalChatSessionError),
}

impl Drop for RegisteredRun<'_> {
    fn drop(&mut self) {
        let mut runs = self
            .runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((stop, holders)) = runs.get_mut(&self.request_id) {
            if stop.same(&self.stop) {
                *holders -= 1;
                if *holders == 0 {
                    runs.remove(&self.request_id);
                }
            }
        }
    }
}

const LOCAL_CHAT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

impl LocalChatSessionManager {
    pub fn new() -> Self {
        Self::with_claude_startup_capabilities(
            ClaudeStartupCapabilities::resolve(),
            BTreeMap::new(),
        )
    }

    pub fn with_claude_startup_capabilities(
        startup_capabilities: ClaudeStartupCapabilities,
        provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
    ) -> Self {
        let config_path = vertebrae_sacrum_client::config_path();
        let binaries = Arc::new(ProviderBinaries::new(
            startup_capabilities.shell_environment.clone(),
        ));
        let mut manager = Self::with_parts(
            vec![
                Arc::new(ClaudeLocalChatHarness::with_startup_capabilities(
                    startup_capabilities,
                    Arc::clone(&binaries),
                )),
                Arc::new(CodexLocalChatHarness::with_binaries(Arc::clone(&binaries))),
                Arc::new(AcpLocalChatHarness::new(config_path.clone())),
            ],
            PermissionBridge::new(),
            binaries,
        );
        manager.provider_profiles = provider_profiles;
        manager.provider_config_path = config_path;
        manager
    }

    /// Lets every harness get ready for its first session in the
    /// background. Shutting down stops whatever of that is still running.
    pub fn prewarm(&self) {
        self.prewarm_on(&tokio::runtime::Handle::current());
    }

    /// Lets every harness get ready for its first session in the
    /// background on the supplied Tokio runtime handle, allowing callers
    /// outside an entered Tokio context (such as Tauri's synchronous
    /// `setup()` hook) to prewarm without panicking.
    pub fn prewarm_on(&self, handle: &tokio::runtime::Handle) {
        let harnesses: Vec<_> = self.harnesses.values().cloned().collect();
        let prewarming = handle.spawn(async move {
            futures::future::join_all(harnesses.iter().map(|harness| harness.prewarm())).await;
        });
        if let Some(earlier) = self.lock_prewarming().replace(prewarming) {
            earlier.abort();
        }
    }

    fn lock_prewarming(&self) -> std::sync::MutexGuard<'_, Option<tokio::task::JoinHandle<()>>> {
        self.prewarming
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn binaries(&self) -> Arc<ProviderBinaries> {
        Arc::clone(&self.binaries)
    }

    #[cfg(test)]
    pub(crate) fn with_provider_profiles_for_tests(
        mut self,
        provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
    ) -> Self {
        self.provider_profiles = provider_profiles;
        self
    }

    pub async fn recover_acp_history(
        &self,
        provider_id: String,
        provider_resume_id: String,
        working_dir: std::path::PathBuf,
    ) -> Result<Vec<crate::harnesses::acp::RecoveredAcpMessage>, LocalChatSessionError> {
        AcpLocalChatHarness::recover_history(
            self.provider_config_path.clone(),
            provider_id,
            provider_resume_id,
            working_dir,
        )
        .await
    }

    /// Run a per-request operation against one locked file snapshot. Active
    /// harness sessions retain their existing owned provider configuration.
    pub async fn with_provider_profiles<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&BTreeMap<ProviderId, ProviderProfile>) -> Result<T, LocalChatSessionError>
            + Send
            + 'static,
    ) -> Result<T, LocalChatSessionError> {
        let path = self.provider_config_path.clone();
        let fixed = self.provider_profiles.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(path) = path {
                let snapshot = vertebrae_sacrum_client::config::lock_config_snapshot_at(&path)
                    .map_err(|_| {
                        LocalChatSessionError::StartFailed(
                            "Could not read provider settings. Check config.toml and retry.".into(),
                        )
                    })?;
                operation(&snapshot.config().providers)
            } else {
                operation(&fixed)
            }
        })
        .await
        .map_err(|_| {
            LocalChatSessionError::StartFailed("Could not load provider settings.".into())
        })?
    }

    #[cfg(test)]
    fn with_provider_config_path_for_tests(mut self, path: std::path::PathBuf) -> Self {
        self.provider_config_path = Some(path);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_standbys_for_tests(mut self, standbys: StandbyPool) -> Self {
        self.standbys = Arc::new(standbys);
        self
    }

    #[cfg(test)]
    pub(crate) fn standbys_for_tests(&self) -> &StandbyPool {
        &self.standbys
    }

    pub fn with_harnesses(harnesses: Vec<Arc<dyn LocalChatHarness>>) -> Self {
        Self::with_harnesses_and_permission_bridge(harnesses, PermissionBridge::new())
    }

    #[cfg(test)]
    pub(crate) fn with_harnesses_for_tests(harnesses: Vec<Arc<dyn LocalChatHarness>>) -> Self {
        Self::with_harnesses(harnesses)
    }

    #[cfg(test)]
    pub(crate) fn with_permission_bridge_for_tests(permission_bridge: PermissionBridge) -> Self {
        Self::with_harnesses_and_permission_bridge(Vec::new(), permission_bridge)
    }

    fn with_harnesses_and_permission_bridge(
        harnesses: Vec<Arc<dyn LocalChatHarness>>,
        permission_bridge: PermissionBridge,
    ) -> Self {
        let binaries = Arc::new(ProviderBinaries::new(user_shell_environment()));
        Self::with_parts(harnesses, permission_bridge, binaries)
    }

    fn with_parts(
        harnesses: Vec<Arc<dyn LocalChatHarness>>,
        permission_bridge: PermissionBridge,
        binaries: Arc<ProviderBinaries>,
    ) -> Self {
        let harnesses = harnesses
            .into_iter()
            .map(|harness| (harness.kind(), harness))
            .collect();
        Self {
            harnesses,
            lifecycle_gate: Arc::default(),
            permission_bridge,
            shutdown_started: AtomicBool::new(false),
            provider_profiles: BTreeMap::new(),
            provider_config_path: None,
            recordings: Recordings::default(),
            structured_runs: StructuredRuns::default(),
            standbys: Arc::default(),
            binaries,
            prewarming: std::sync::Mutex::new(None),
            owners: Default::default(),
            actors: Arc::new(std::sync::RwLock::new(HashMap::new())),
            store: None,
            worktree_turns: WorktreeTurns::default(),
            review_edits: std::sync::OnceLock::new(),
        }
    }

    /// Who may change each worktree's files now.
    pub fn worktree_turns(&self) -> WorktreeTurns {
        self.worktree_turns.clone()
    }

    /// Let discussions of reviews ask for edits, which `edits` keeps the
    /// record of. Only the first one given counts.
    pub fn keep_review_edits(&self, edits: Arc<dyn ReviewEdits>) {
        let _ = self.review_edits.set(edits);
    }

    /// What a chat's turns hold: the worktrees they may change.
    async fn chat_turns(&self, working_dir: Option<String>) -> TurnHold {
        let turns = self.worktree_turns.clone();
        tokio::task::spawn_blocking(move || ChatTurns::new(turns, working_dir.as_deref()))
            .await
            .map_or(TurnHold::Nothing, |chat| TurnHold::Chat(Arc::new(chat)))
    }

    /// Have the edit asked for noted as waiting, and make its request the
    /// agent's.
    async fn edit_turn(
        &self,
        input: &mut CreateLocalChatSessionInput,
    ) -> Result<TurnHold, LocalChatSessionError> {
        let refused = |reason: &str| LocalChatSessionError::StartFailed(reason.into());
        let edits = self
            .review_edits
            .get()
            .ok_or_else(|| refused("Code cannot be edited from a discussion here"))?;
        let request = input
            .initial_prompt
            .as_deref()
            .map(str::trim)
            .filter(|request| !request.is_empty())
            .ok_or_else(|| refused("Say what to change"))?;
        let worktree = input
            .working_dir
            .clone()
            .ok_or_else(|| refused("The branch is not checked out"))?;
        let id = edits
            .asked(&input.chat_session_id, worktree.as_ref(), request)
            .await
            .map_err(LocalChatSessionError::StartFailed)?;
        input.initial_prompt = Some(edit_turn(request));

        Ok(TurnHold::Edit(EditTurn::new(
            Arc::clone(edits),
            self.worktree_turns.clone(),
            &worktree,
            id,
        )))
    }

    /// Attach a SQLite WAL [`crate::store::LocalChatStore`] so conversation
    /// actors persist turn attempts, queued messages, pending permissions, and
    /// incremental ACP transcripts atomically in Rust.
    pub fn with_store(mut self, store: crate::store::LocalChatStore) -> Self {
        self.permission_bridge.set_store(Arc::new(store.clone()));
        self.store = Some(store);
        self
    }

    /// Returns whether a SQLite WAL [`crate::store::LocalChatStore`] is attached.
    #[must_use]
    pub fn local_store(&self) -> Option<crate::store::LocalChatStore> {
        self.store.clone()
    }

    pub fn has_store(&self) -> bool {
        self.store.is_some()
    }

    /// Store that worktree recorders append their annotations to; without
    /// one, recording stays off.
    pub fn with_annotation_store(mut self, store: LocalChatAnnotationStore) -> Self {
        self.recordings.store = Some(store);
        self
    }

    /// Returns whether an annotation store is attached for worktree and
    /// file-history recording.
    #[must_use]
    pub fn has_annotation_store(&self) -> bool {
        self.recordings.store.is_some()
    }

    /// Access the attached annotation store, if configured.
    #[must_use]
    pub fn annotation_store(&self) -> Option<&LocalChatAnnotationStore> {
        self.recordings.store.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn with_recorder_config_for_tests(
        mut self,
        config: crate::worktree_delta::RecorderConfig,
    ) -> Self {
        self.recordings.config = config;
        self
    }

    pub async fn catalog(&self) -> Result<LocalChatHarnessCatalog, LocalChatSessionError> {
        let profiles = self
            .with_provider_profiles(|profiles| Ok(profiles.clone()))
            .await?;
        let mut harnesses = Vec::with_capacity(self.harnesses.len());
        let mut extra_providers = Vec::new();
        for harness in self.harnesses.values() {
            let (info, additional) = harness.catalog_entries().await?;
            extra_providers.extend(additional);
            harnesses.push(info);
        }
        harnesses.sort_by_key(|info| info.harness);
        let default_harness = harnesses
            .iter()
            .find(|info| info.available)
            .map(|info| info.harness)
            .or_else(|| harnesses.first().map(|info| info.harness))
            .unwrap_or(LocalChatHarnessKind::Claude);

        let mut providers = provider_catalog(&harnesses, &profiles);
        providers.extend(extra_providers);
        let default_provider = providers
            .iter()
            .find(|provider| {
                provider.harness == default_harness
                    && if default_harness == LocalChatHarnessKind::Acp {
                        provider.available
                    } else {
                        !provider.custom
                    }
            })
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| BuiltinProvider::Anthropic.as_str().to_string());

        Ok(LocalChatHarnessCatalog {
            default_harness,
            harnesses,
            default_provider,
            providers,
        })
    }

    /// Resolve the picker's provider for a session on `harness`. Built-in IDs
    /// (or none) use the harness's own provider; custom IDs must be valid
    /// profiles bound to the same harness.
    async fn provider_selection(
        &self,
        harness: LocalChatHarnessKind,
        provider_id: Option<&str>,
    ) -> Result<Option<LocalChatProviderSelection>, LocalChatSessionError> {
        if harness == LocalChatHarnessKind::Acp {
            return Ok(None);
        }
        let provider_id = provider_id.map(str::to_owned);
        self.with_provider_profiles(move |profiles| {
            provider_selection_from_profiles(profiles, harness, provider_id.as_deref())
        })
        .await
    }

    pub async fn create_session_with_runtime_sinks(
        &self,
        input: CreateLocalChatSessionInput,
        event_sink: crate::events::LocalChatEventSink,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) -> Result<(), LocalChatSessionError> {
        let runtime = self.session_runtime(&input, event_sink, permission_emitter);
        self.create_session_with_runtime(input, runtime).await
    }

    // Standbys keep their original sinks after adoption, including the route
    // that tells the conversation actor when to drain the next durable turn.
    fn session_runtime(
        &self,
        input: &CreateLocalChatSessionInput,
        event_sink: crate::events::LocalChatEventSink,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) -> LocalChatRuntime {
        let actors = Arc::clone(&self.actors);
        let wrapped_permission_emitter: crate::harness::PermissionEventEmitter =
            Arc::new(move |event| {
                if let Some(session_id) = event.session_id.as_deref() {
                    let handle = registered_actor(&actors, session_id);
                    if let Some(handle) = handle {
                        handle.notify_permission_requested(event.request_id.clone());
                    }
                }
                permission_emitter(event)
            });

        let delivery_owner =
            Arc::new(std::sync::OnceLock::<crate::actor::ConversationHandle>::new());
        let binding = delivery_owner.clone();
        let actors_for_events = Arc::clone(&self.actors);
        let store_for_events = self.store.clone();
        let chat_session_id = input.chat_session_id.clone();
        let harness_kind = input.harness;
        let downstream_sink = event_sink;
        let wrapped_event_sink =
            crate::events::LocalChatEventSink::from_emitter(Arc::new(move |event| {
                // Persist streaming ACP output incrementally in SQLite WAL.
                if harness_kind == LocalChatHarnessKind::Acp {
                    if let Some(store) = &store_for_events {
                        let now = chrono::Utc::now().to_rfc3339();
                        if let Some(payload) = acp_transcript_payload_for_event(&event, &now) {
                            let _ = crate::acp_transcript::append_entry(
                                store,
                                &chat_session_id,
                                &payload,
                                &now,
                            );
                        }
                    }
                }
                name_discussion_conversation(store_for_events.as_ref(), &chat_session_id, &event);
                // Route turn lifecycle events into the owning ConversationActor so
                // Rust drains the next queued turn automatically without React.
                if let Some(owner) = binding.get() {
                    let delivered = registered_actor(&actors_for_events, event.session_id())
                        .and_then(|handle| {
                            route_delivery_event_to_actor(&handle, owner.epoch, &event)
                        });
                    if let Some(delivered) = delivered {
                        downstream_sink.emit(delivered);
                    }
                }
                downstream_sink.emit(event);
                Ok(())
            }));

        let mut runtime = LocalChatRuntime::new(
            wrapped_event_sink,
            wrapped_permission_emitter,
            self.permission_bridge.clone(),
        );
        runtime.delivery_owner = delivery_owner;
        runtime
    }

    pub fn load_acp_transcript(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<serde_json::Value>, LocalChatSessionError> {
        let Some(store) = &self.store else {
            return Ok(Vec::new());
        };
        crate::acp_transcript::load_entries(store, conversation_id)
            .map_err(|error| LocalChatSessionError::StartFailed(error.to_string()))
    }

    pub async fn active_conversations(&self) -> Vec<crate::actor::ConversationSnapshot> {
        let handles: Vec<_> = {
            let actors = self
                .actors
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            actors.values().cloned().collect()
        };
        let mut snapshots = Vec::with_capacity(handles.len());
        for handle in handles {
            if let Some(snap) = handle.snapshot().await {
                snapshots.push(snap);
            }
        }
        snapshots
    }

    pub async fn conversation_snapshot(
        &self,
        backend_session_id: &str,
    ) -> Option<crate::actor::ConversationSnapshot> {
        let handle = {
            let actors = self
                .actors
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            actors.get(backend_session_id).cloned()
        }?;
        handle.snapshot().await
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_conversation_handle(
        &self,
        backend_session_id: &str,
        conversation_id: &str,
        lease: Arc<AtomicU64>,
        harness: Arc<dyn LocalChatHarness>,
        gate: Option<crate::LocalChatGateBinding>,
        recording_worktree: Option<std::path::PathBuf>,
    ) -> crate::actor::ConversationHandle {
        let cleanup_session_id = backend_session_id.to_string();
        let cleanup_bridge = self.permission_bridge.clone();
        let cleanup_end_recording = std::sync::Mutex::new(Some(self.recordings.end_handle()));
        let on_cleanup: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            cleanup_bridge.unbind_gate(&cleanup_session_id);
            if let Some(end_recording) = cleanup_end_recording
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            {
                end_recording(&cleanup_session_id);
            }
        });
        crate::actor::ConversationHandle::spawn(
            backend_session_id.to_string(),
            conversation_id.to_string(),
            lease,
            harness,
            gate,
            recording_worktree,
            self.permission_bridge.clone(),
            self.store.clone(),
            on_cleanup,
        )
    }

    #[allow(clippy::too_many_lines, clippy::cognitive_complexity)]
    pub(crate) async fn create_session_with_runtime(
        &self,
        mut input: CreateLocalChatSessionInput,
        mut runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        if self.shutdown_started.load(Ordering::Acquire) {
            return Err(LocalChatSessionError::StartFailed(
                "cannot create a local chat session while the application is shutting down".into(),
            ));
        }
        let (harness, provider) = self.resolve_launch(&input).await?;
        let backend_session_id = input.backend_session_id.clone();
        let ask = if is_review_discussion(&input.chat_session_id) {
            Some(self.review_ask(&mut input)?)
        } else {
            if let Some(store) = &self.store {
                let harness_name = match input.harness {
                    LocalChatHarnessKind::Claude => "claude",
                    LocalChatHarnessKind::Codex => "codex",
                    LocalChatHarnessKind::Acp => "acp",
                };
                store
                    .ensure_conversation(
                        &input.chat_session_id,
                        harness_name,
                        &chrono::Utc::now().to_rfc3339(),
                    )
                    .map_err(|error| LocalChatSessionError::StartFailed(error.to_string()))?;
            }
            None
        };
        let gate_for_actor = input.gate.clone();
        let recording_worktree_for_actor = input
            .recording_worktree
            .clone()
            .map(std::path::PathBuf::from);
        if self.store.is_some() {
            if self.read_actors().contains_key(&backend_session_id) {
                return Err(LocalChatSessionError::SessionExists(backend_session_id));
            }
            let previous = self
                .read_actors()
                .iter()
                .find(|(backend, actor)| {
                    **backend != backend_session_id
                        && actor.conversation_id == input.chat_session_id
                })
                .map(|(backend, actor)| (backend.clone(), actor.clone()));
            if let Some((backend, actor)) = previous {
                actor.close_for_replacement(true).await?;
                self.remove_actor_entry(&backend, &actor);
            }
        }
        let turn_hold = match &ask {
            Some(ask) if ask.edit => self.edit_turn(&mut input).await?,
            Some(_) => TurnHold::Nothing,
            None => self.chat_turns(input.working_dir.clone()).await,
        };
        runtime.turn_hold = turn_hold.clone();
        // A prompt sent inside harness creation would be invisible to the
        // ledger. Start the session first, then submit it like any other turn.
        let initial_turn = self.store.as_ref().and_then(|_| {
            input
                .initial_prompt
                .take()
                .filter(|text| !text.trim().is_empty())
                .map(|text| {
                    let settings = LocalChatTurnSettings {
                        model_id: input.model_id.clone(),
                        reasoning_effort: input.reasoning_effort.clone(),
                        speed_tier: input.speed_tier.clone(),
                        permission_mode: input.permission_mode.clone(),
                    };
                    (text, settings)
                })
        });
        let lease = Arc::new(AtomicU64::new(0));
        let mut handle = {
            let mut actors = self.write_actors();
            if actors.contains_key(&backend_session_id) {
                return Err(LocalChatSessionError::SessionExists(backend_session_id));
            }
            if self.store.is_some() {
                let mut owners = self
                    .owners
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                owners.retain(|_, owner| owner.strong_count() > 0);
                let current = owners
                    .get(&input.chat_session_id)
                    .and_then(std::sync::Weak::upgrade)
                    .map(|lease| lease.load(Ordering::Acquire));
                if !crate::turn_delivery_core::can_open_delivery(current) {
                    return Err(LocalChatSessionError::SessionExists(input.chat_session_id));
                }
                owners.insert(input.chat_session_id.clone(), Arc::downgrade(&lease));
            }
            let handle = self.spawn_conversation_handle(
                &backend_session_id,
                &input.chat_session_id,
                lease.clone(),
                Arc::clone(&harness),
                gate_for_actor.clone(),
                recording_worktree_for_actor.clone(),
            );
            actors.insert(backend_session_id.clone(), handle.clone());
            handle
        };
        self.permission_bridge
            .bind_session_conversation(&backend_session_id, &input.chat_session_id);
        let started = match self.standbys.take(&input).await {
            Some(standby) => match self.adopt(&input, standby, &handle).await {
                Adoption::Taken => Ok(()),
                // The standby may be gone because its chat was closed.
                Adoption::Died(_) if handle.close_requested() => Err(closed_while_starting()),
                Adoption::Died(error) => {
                    log::warn!(
                        "[LOCAL_CHAT] standby {backend_session_id} was gone when its chat came; starting anew: {error}"
                    );
                    handle.mark_start_failed().await;
                    handle = self
                        .spawn_conversation_handle(
                            &backend_session_id,
                            &input.chat_session_id,
                            lease.clone(),
                            Arc::clone(&harness),
                            gate_for_actor,
                            recording_worktree_for_actor,
                        )
                        .replacing(&handle);
                    self.write_actors()
                        .insert(backend_session_id.clone(), handle.clone());
                    self.start_session(input, Arc::clone(&harness), provider, ask, runtime, &handle)
                        .await
                }
                // Its process may have the first turn: starting another
                // could run that turn twice.
                Adoption::Failed(error) => Err(error),
            },
            None => {
                self.start_session(input, Arc::clone(&harness), provider, ask, runtime, &handle)
                    .await
            }
        };
        // A close that came during the start found no session to end.
        let started = match started {
            Ok(()) if handle.close_requested() => {
                match harness.close_session(&backend_session_id).await {
                    Ok(()) | Err(LocalChatSessionError::SessionNotFound(_)) => {}
                    Err(error) => log::warn!(
                        "[LOCAL_CHAT] session {backend_session_id} was closed while starting and did not end cleanly: {error}"
                    ),
                }
                Err(closed_while_starting())
            }
            started => started,
        };
        if let Err(error) = &started {
            if handle.close_requested() {
                // Its actor cleaned up when it closed, maybe before these began.
                self.recordings.end(&backend_session_id);
                self.permission_bridge.unbind_gate(&backend_session_id);
            }
            turn_hold.end(EditOutcome::Failed(error.to_string()));
            self.remove_actor_entry(&backend_session_id, &handle);
            handle.mark_start_failed().await;
        } else {
            handle.mark_started().await;
            if let Some((prompt, settings)) = initial_turn {
                if let Err(error) = handle
                    .submit_turn(uuid::Uuid::new_v4().to_string(), prompt, settings)
                    .await
                {
                    let _ = handle.close().await;
                    self.remove_actor_entry(&backend_session_id, &handle);
                    return Err(error);
                }
            }
        }
        started
    }

    /// What a review's discussion is about, and `input` as its agent starts:
    /// it goes on where it was, and nothing the caller sent lets it write.
    fn review_ask(
        &self,
        input: &mut CreateLocalChatSessionInput,
    ) -> Result<ReviewAsk, LocalChatSessionError> {
        let failed = |reason: String| LocalChatSessionError::StartFailed(reason);
        let gone = || failed("This discussion was deleted".into());
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| failed("Reviews need the local chat store".into()))?;
        let agent = ReviewDiscussionAgent {
            harness: input.harness,
            provider_id: input.provider_id.clone(),
            model_id: input.model_id.clone(),
            reasoning_effort: input.reasoning_effort.clone(),
            speed_tier: input.speed_tier.clone(),
            working_dir: input.working_dir.clone(),
            provider_resume_id: None,
        };
        let discussion = store
            .start_review_discussion_agent(
                &input.chat_session_id,
                &agent,
                &chrono::Utc::now().to_rfc3339(),
            )
            .map_err(|error| failed(error.to_string()))?
            .ok_or_else(gone)?;
        let review = store
            .review(&discussion.review_id)
            .map_err(|error| failed(error.to_string()))?
            .ok_or_else(gone)?;

        input.provider_resume_id = discussion
            .agent
            .as_ref()
            .and_then(|agent| agent.provider_resume_id.clone());
        input.permission_mode = None;
        input.gate = None;
        input.review = None;
        input.recording_worktree = None;
        input.recording_branch = None;

        Ok(ReviewAsk {
            edit: input.edit,
            review,
            discussion,
        })
    }

    /// Ends a conversation's live session, if it has one.
    pub async fn close_conversation(&self, chat_session_id: &str) {
        let live = self
            .read_actors()
            .iter()
            .find(|(_, actor)| actor.conversation_id == chat_session_id)
            .map(|(backend, _)| backend.clone());
        let Some(backend) = live else {
            return;
        };
        if let Err(error) = self.close_session(&backend).await {
            log::warn!("[LOCAL_CHAT] session {backend} did not close: {error}");
        }
    }

    pub async fn prewarm_session_with_runtime_sinks(
        &self,
        input: CreateLocalChatSessionInput,
        event_sink: crate::events::LocalChatEventSink,
        permission_emitter: crate::harness::PermissionEventEmitter,
    ) -> Result<bool, LocalChatSessionError> {
        let mut runtime = self.session_runtime(&input, event_sink, permission_emitter);
        runtime.turn_hold = self.chat_turns(input.working_dir.clone()).await;
        self.prewarm_session_with_runtime(input, runtime).await
    }

    /// Starts the session `input` describes, without its first turn, to
    /// stand by for `input`'s chat until that chat is created with the same
    /// launch. Returns whether one now stands by: harnesses that gain
    /// nothing from an early start get none, and neither do gate chats,
    /// whose binding is validated against the waiting execution only when
    /// the chat starts, nor discussions of a review, which exist only once
    /// asked.
    pub(crate) async fn prewarm_session_with_runtime(
        &self,
        input: CreateLocalChatSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<bool, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        if self.shutdown_started.load(Ordering::Acquire)
            || input.gate.is_some()
            || is_review_discussion(&input.chat_session_id)
            || !self.harness(input.harness)?.starts_sessions_ahead()
        {
            return Ok(false);
        }
        let target = self.resolve_launch(&input).await?;
        let backend_session_id = input.backend_session_id.clone();
        let conversation_id = input.chat_session_id.clone();
        // Recheck ownership under the standby slot lock after resolving launch.
        let is_live = async {
            self.is_registered(&backend_session_id).await
                || self
                    .owners
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&conversation_id)
                    .and_then(std::sync::Weak::upgrade)
                    .is_some()
        };
        self.standbys
            .stand_by(input, target, runtime, is_live)
            .await
    }

    /// Gives up the session standing by for a chat whose draft went away.
    pub async fn release_standby(&self, chat_session_id: &str) {
        self.standbys.release(chat_session_id).await;
    }

    /// Makes `standby` the live session `input` asks for and gives it the
    /// first turn. Only then are the events it kept back shown: a standby
    /// that cannot take the turn is closed, and nothing of it was seen.
    async fn adopt(
        &self,
        input: &CreateLocalChatSessionInput,
        standby: Standby,
        handle: &crate::actor::ConversationHandle,
    ) -> Adoption {
        let backend_session_id = &input.backend_session_id;
        self.bind_session(input, &standby.runtime, handle).await;
        let first_turn = input
            .initial_prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty());
        let taken = match first_turn {
            Some(prompt) => {
                if input.harness == LocalChatHarnessKind::Acp {
                    if let Some(store) = &self.store {
                        let now = chrono::Utc::now().to_rfc3339();
                        let _ = crate::acp_transcript::append_user_message(
                            store,
                            &input.chat_session_id,
                            prompt,
                            &now,
                        );
                    }
                }
                standby
                    .harness
                    .send_message(backend_session_id, prompt, LocalChatTurnSettings::default())
                    .await
            }
            None if standby.harness.has_session(backend_session_id).await => Ok(()),
            None => Err(LocalChatSessionError::SessionNotFound(
                backend_session_id.clone(),
            )),
        };
        let error = match taken {
            Ok(()) => {
                standby.runtime.event_sink().release();
                return Adoption::Taken;
            }
            Err(error) => error,
        };
        // Only retry if the standby was already gone before prompt bytes were
        // written to the provider transport. Any post-write failure (including
        // a crash or timeout after stdin write) must fail without retrying.
        let died = matches!(error, LocalChatSessionError::SessionNotFound(_));
        self.recordings.end(backend_session_id);
        standby.runtime.clear_on_exit();
        standby.close().await;
        if died {
            Adoption::Died(error)
        } else {
            Adoption::Failed(error)
        }
    }

    /// Starts the session `input` asks for on a provider process of its own.
    #[allow(clippy::too_many_arguments)]
    async fn start_session(
        &self,
        input: CreateLocalChatSessionInput,
        harness: Arc<dyn LocalChatHarness>,
        provider: Option<LocalChatProviderSelection>,
        ask: Option<ReviewAsk>,
        runtime: LocalChatRuntime,
        handle: &crate::actor::ConversationHandle,
    ) -> Result<(), LocalChatSessionError> {
        self.bind_session(&input, &runtime, handle).await;
        if input.harness == LocalChatHarnessKind::Acp {
            if let (Some(store), Some(prompt)) = (
                &self.store,
                input
                    .initial_prompt
                    .as_deref()
                    .filter(|prompt| !prompt.trim().is_empty()),
            ) {
                let now = chrono::Utc::now().to_rfc3339();
                let _ = crate::acp_transcript::append_user_message(
                    store,
                    &input.chat_session_id,
                    prompt,
                    &now,
                );
            }
        }
        harness
            .create_session(input.into_harness_input(provider, ask), runtime)
            .await
    }

    /// The harness and provider `input` would start on, once both are known
    /// to be usable.
    async fn resolve_launch(
        &self,
        input: &CreateLocalChatSessionInput,
    ) -> Result<
        (
            Arc<dyn LocalChatHarness>,
            Option<LocalChatProviderSelection>,
        ),
        LocalChatSessionError,
    > {
        validate_session_id(&input.chat_session_id).map_err(|_| {
            LocalChatSessionError::InvalidChatSessionId(input.chat_session_id.clone())
        })?;
        let provider = self
            .provider_selection(input.harness, input.provider_id.as_deref())
            .await?;
        let harness = self.harness(input.harness)?;
        let info = harness.info().await;
        if !info.available {
            return Err(LocalChatSessionError::UnavailableHarness {
                harness: input.harness,
                reason: info.unavailable_reason,
            });
        }
        Ok((harness, provider))
    }

    /// Binds the permissions of `input`'s claimed session and has
    /// `runtime` record for it. Done before the first turn, which may
    /// already submit the gate's resolution or run tools worth recording.
    async fn bind_session(
        &self,
        input: &CreateLocalChatSessionInput,
        runtime: &LocalChatRuntime,
        handle: &crate::actor::ConversationHandle,
    ) {
        let backend_session_id = &input.backend_session_id;
        let _ = runtime.delivery_owner.set(handle.clone());
        let permission_bridge = runtime.permission_bridge();
        if let Some(gate) = &input.gate {
            permission_bridge.bind_gate(backend_session_id, gate.clone());
        }
        self.recordings.begin(
            backend_session_id,
            &input.chat_session_id,
            input.working_dir.clone(),
            (runtime.recording(), runtime.turn_hold.clone()),
        );
        let exit_session_id = backend_session_id.clone();
        let exit_actors = Arc::clone(&self.actors);
        let exit_handle = handle.clone();
        let exit_bridge = self.permission_bridge.clone();
        let exit_end_recording = self.recordings.end_handle();
        runtime.set_on_exit(move || {
            let removed = {
                let mut actors = exit_actors
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if actors
                    .get(&exit_session_id)
                    .is_some_and(|registered| registered.same_actor(&exit_handle))
                {
                    actors.remove(&exit_session_id);
                    true
                } else {
                    false
                }
            };
            if removed {
                exit_bridge.unbind_gate(&exit_session_id);
                exit_end_recording(&exit_session_id);
                exit_handle.notify_runtime_exited();
            }
        });
        if let Some(worktree) = input.recording_worktree.clone() {
            if let Err(error) = self
                .recordings
                .retarget(
                    backend_session_id,
                    Some(worktree),
                    input.recording_branch.clone(),
                )
                .await
            {
                log::warn!(
                    "[LOCAL_CHAT] recording stays off for session {backend_session_id}: {error}"
                );
            }
        }
    }

    async fn is_registered(&self, backend_session_id: &str) -> bool {
        self.read_actors().contains_key(backend_session_id)
    }

    /// Set, replace or clear the worktree a live runtime records into. A
    /// changed target stops the old recorder (dropping its open windows) and
    /// starts a fresh one; an invalid target leaves recording off.
    pub async fn set_recording_worktree(
        &self,
        backend_session_id: &str,
        worktree_path: Option<String>,
        intended_branch: Option<String>,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        let result = self
            .recordings
            .retarget(backend_session_id, worktree_path.clone(), intended_branch)
            .await
            .inspect_err(|error| {
                log::warn!(
                    "[LOCAL_CHAT] recording stopped for session {backend_session_id}: {error}"
                );
            });
        let updated_worktree = if result.is_ok() {
            worktree_path.map(std::path::PathBuf::from)
        } else {
            None
        };
        let _ = handle.set_recording_worktree(updated_worktree).await;
        result
    }

    pub async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        let result = handle.send_message(content.to_string(), settings).await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_actor_entry(backend_session_id, &handle);
            handle.notify_runtime_exited();
        }
        result
    }

    /// Submit a turn request keyed by client `request_id` through the owning
    /// `ConversationActor`'s [`crate::turn_delivery::TurnDeliveryCoordinator`].
    ///
    /// Commits atomically to SQLite WAL before returning [`crate::turn_delivery::Accepted`].
    /// Retrying with the same `request_id` returns the recorded outcome without
    /// re-dispatching. Mid-turn submissions are queued in strict FIFO order and
    /// drained automatically in Rust when the active turn ends.
    pub async fn submit_turn(
        &self,
        backend_session_id: &str,
        request_id: impl Into<String>,
        content: impl Into<String>,
        settings: LocalChatTurnSettings,
    ) -> Result<crate::turn_delivery::Accepted, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        let result = handle
            .submit_turn(request_id.into(), content.into(), settings)
            .await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_actor_entry(backend_session_id, &handle);
            handle.notify_runtime_exited();
        }
        result
    }

    pub async fn queue(
        &self,
        backend_session_id: &str,
        action: crate::turn_delivery::QueueAction,
    ) -> Result<crate::turn_delivery::QueueView, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        self.conversation_handle(backend_session_id)?
            .queue(action)
            .await
    }

    /// Discard an unsent queued message by `request_id` without ever writing it
    /// to the ACP transcript or dispatching it to a provider.
    pub async fn discard_queued_turn(
        &self,
        backend_session_id: &str,
        request_id: impl Into<String>,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        handle.discard_queued(request_id.into()).await
    }

    /// Rebind a live gate chat and deliver a hidden protocol refresh turn.
    /// Returns whether a turn was sent: a refresh for the execution the chat
    /// is already bound to sends nothing, so duplicate realtime updates
    /// inject one turn.
    pub async fn refresh_gate(
        &self,
        backend_session_id: &str,
        gate: crate::LocalChatGateBinding,
    ) -> Result<bool, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        if !self
            .permission_bridge
            .rebind_gate(backend_session_id, gate.clone())
        {
            return Ok(false);
        }
        let result = handle.refresh_gate(gate).await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_actor_entry(backend_session_id, &handle);
            handle.notify_runtime_exited();
        }
        result
    }

    pub async fn compact_session(
        &self,
        backend_session_id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let handle = self.conversation_handle(backend_session_id)?;
        let harness = self.harness(handle.harness_kind())?;
        let result = handle.compact().await;
        if result.is_err() && !harness.has_session(backend_session_id).await {
            self.remove_actor_entry(backend_session_id, &handle);
            handle.notify_runtime_exited();
        }
        result
    }

    pub async fn close_session(
        &self,
        backend_session_id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        self.remove_actor_entry(backend_session_id, &handle);
        handle.close().await
    }

    pub async fn steer_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: &str,
        content: String,
    ) -> Result<String, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        drop(_lifecycle);
        handle.steer(expected_turn_id.to_string(), content).await
    }

    /// Interrupt the in-flight turn of a live session without closing it.
    pub async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let handle = self.conversation_handle(backend_session_id)?;
        let result = handle.interrupt(expected_turn_id.map(str::to_owned)).await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_actor_entry(backend_session_id, &handle);
            handle.notify_runtime_exited();
        }
        result
    }

    /// One read-only structured run with a chat's harness and provider,
    /// outside any session: the provider is resolved as a new chat's is.
    /// The run is known by `request_id` while it runs, so closing every
    /// session (a project switch, shutdown) stops it. Only its setup holds
    /// the lifecycle gate, so a long run never holds up a switch or shutdown.
    pub async fn run_structured(
        &self,
        request_id: &str,
        harness_kind: LocalChatHarnessKind,
        provider_id: Option<&str>,
        input: StructuredRunInput,
    ) -> Result<serde_json::Value, LocalChatSessionError> {
        let (harness, input, _registered) = {
            let _lifecycle = self.lifecycle_gate.read().await;
            if self.shutdown_started.load(Ordering::Acquire) {
                return Err(LocalChatSessionError::StartFailed(
                    "cannot run a model while the application is shutting down".into(),
                ));
            }
            let provider = self.provider_selection(harness_kind, provider_id).await?;
            let harness = self.harness(harness_kind)?;
            let info = harness.info().await;
            if !info.available {
                return Err(LocalChatSessionError::UnavailableHarness {
                    harness: harness_kind,
                    reason: info.unavailable_reason,
                });
            }
            let registered = RegisteredRun::new(&self.structured_runs, request_id, &input.stop);
            (
                harness,
                StructuredRunInput { provider, ..input },
                registered,
            )
        };
        harness.run_structured(input).await
    }

    pub async fn has_session(&self, backend_session_id: &str) -> bool {
        let _lifecycle = self.lifecycle_gate.read().await;
        let Ok(handle) = self.conversation_handle(backend_session_id) else {
            return false;
        };
        let Ok(harness) = self.harness(handle.harness_kind()) else {
            return false;
        };
        harness.has_session(backend_session_id).await
    }

    /// Persistent chat session ids that currently own a registered runtime.
    pub async fn live_chat_session_ids(&self) -> std::collections::HashSet<String> {
        let actors = self.read_actors();
        self.recordings
            .chat_session_ids()
            .into_iter()
            .filter(|(backend_session_id, _)| actors.contains_key(backend_session_id))
            .map(|(_, chat_session_id)| chat_session_id)
            .collect()
    }

    pub async fn close_all_sessions(&self) {
        self.close_all_sessions_with_reason(
            "Local chat session ended because the application is closing sessions",
        )
        .await;
    }

    async fn close_all_sessions_with_reason(&self, permission_message: &str) {
        let _lifecycle = self.lifecycle_gate.write().await;
        self.close_all_sessions_locked(permission_message).await;
    }

    /// Hold back all new work, unless there is work now. Calls that start some
    /// wait until the result is dropped, and so does [`Self::shutdown`].
    pub(crate) async fn pause_if_idle(&self) -> Option<OwnedRwLockWriteGuard<()>> {
        let paused = Arc::clone(&self.lifecycle_gate).try_write_owned().ok()?;
        let runs = self
            .structured_runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        let busy = self.active_conversations().await.iter().any(|chat| {
            chat.phase != crate::actor::ConversationPhase::Active
                || chat.turn_in_flight
                || chat.pending_permission_count > 0
        });
        (runs == 0 && !busy).then_some(paused)
    }

    async fn close_session_with_timeout(
        session_id: String,
        handle: crate::actor::ConversationHandle,
    ) -> bool {
        let harness_kind = handle.harness_kind();
        match tokio::time::timeout(LOCAL_CHAT_SHUTDOWN_TIMEOUT, handle.close()).await {
            Ok(Ok(())) | Ok(Err(LocalChatSessionError::SessionNotFound(_))) => {
                log::debug!(
                    "[LOCAL_CHAT] close_all_sessions closed session {session_id} via {harness_kind:?}"
                );
                false
            }
            Ok(Err(error)) => {
                log::warn!(
                    "[LOCAL_CHAT] close_all_sessions failed for session {session_id} via {harness_kind:?}: {error}"
                );
                true
            }
            Err(_) => {
                log::error!(
                    "[LOCAL_CHAT] close_all_sessions timed out closing session {session_id} via {harness_kind:?}"
                );
                true
            }
        }
    }

    async fn close_all_sessions_locked(&self, permission_message: &str) {
        for (stop, _) in self
            .structured_runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
        {
            stop.stop();
        }
        self.standbys.drain().await;
        let session_entries: Vec<(String, crate::actor::ConversationHandle)> = {
            let mut actors = self.write_actors();
            actors.drain().collect()
        };
        let session_count = session_entries.len();

        if session_entries.is_empty() {
            log::debug!("[LOCAL_CHAT] close_all_sessions: no live sessions");
            return;
        }

        for (session_id, _) in &session_entries {
            self.permission_bridge
                .fail_pending_permissions_for_session(session_id, permission_message);
            self.permission_bridge.unbind_gate(session_id);
        }
        self.recordings.end_all();

        let results = futures::future::join_all(
            session_entries
                .into_iter()
                .map(|(session_id, handle)| Self::close_session_with_timeout(session_id, handle)),
        )
        .await;
        let failures = results.into_iter().filter(|failed| *failed).count();

        log::info!(
            "[LOCAL_CHAT] close_all_sessions finished: {} session(s), {} close failure(s)",
            session_count,
            failures
        );
    }

    /// Gracefully close all provider sessions before the Tauri process exits.
    ///
    /// Tauri can deliver more than one exit-related event while a shutdown is
    /// in progress, so this operation is intentionally idempotent.
    pub async fn shutdown(&self) {
        if self.shutdown_started.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(prewarming) = self.lock_prewarming().take() {
            prewarming.abort();
        }
        self.close_all_sessions_with_reason(
            "Local chat session ended because the application is shutting down",
        )
        .await;
    }

    /// Resolve a permission request through the neutral permission bridge.
    pub fn resolve_permission_request(
        &self,
        request_id: &str,
        decision: LocalPermissionDecision,
    ) -> Result<serde_json::Value, PermissionBridgeError> {
        let result = self
            .permission_bridge
            .resolve_permission_request(request_id, decision);
        if result.is_ok() {
            let actors = self.read_actors();
            for handle in actors.values() {
                handle.notify_permission_resolved(request_id.to_string());
            }
        }
        result
    }

    /// Resolve a permission request using the typed [`crate::permissions::PermissionResolution`]
    /// discriminated union with optional generation check.
    pub fn resolve_permission_decision(
        &self,
        request_id: &str,
        expected_generation: Option<u64>,
        resolution: crate::permissions::PermissionResolution,
    ) -> Result<crate::permissions::PermissionResolution, PermissionBridgeError> {
        let result = self.permission_bridge.resolve_permission_decision(
            request_id,
            expected_generation,
            resolution,
        );
        if result.is_ok() {
            let actors = self.read_actors();
            for handle in actors.values() {
                handle.notify_permission_resolved(request_id.to_string());
            }
        }
        result
    }

    /// List currently pending permissions for `conversation_id` at the active
    /// generation so reconnecting clients can discover unapproved prompts.
    pub fn list_pending_permissions(
        &self,
        conversation_id: &str,
    ) -> Vec<crate::permissions::PendingPermissionEntry> {
        self.permission_bridge
            .list_pending_permissions(conversation_id)
    }

    pub fn permission_bridge(&self) -> PermissionBridge {
        self.permission_bridge.clone()
    }

    fn harness(
        &self,
        harness: LocalChatHarnessKind,
    ) -> Result<Arc<dyn LocalChatHarness>, LocalChatSessionError> {
        self.harnesses
            .get(&harness)
            .cloned()
            .ok_or(LocalChatSessionError::UnsupportedHarness(harness))
    }

    fn conversation_handle(
        &self,
        backend_session_id: &str,
    ) -> Result<crate::actor::ConversationHandle, LocalChatSessionError> {
        self.read_actors()
            .get(backend_session_id)
            .cloned()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.to_string()))
    }

    fn remove_actor_entry(
        &self,
        backend_session_id: &str,
        handle: &crate::actor::ConversationHandle,
    ) {
        let mut actors = self.write_actors();
        if actors
            .get(backend_session_id)
            .is_some_and(|registered| registered.same_actor(handle))
        {
            actors.remove(backend_session_id);
        }
    }

    fn read_actors(
        &self,
    ) -> std::sync::RwLockReadGuard<'_, HashMap<String, crate::actor::ConversationHandle>> {
        self.actors
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_actors(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, HashMap<String, crate::actor::ConversationHandle>> {
        self.actors
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn closed_while_starting() -> LocalChatSessionError {
    LocalChatSessionError::StartFailed("The chat was closed while its agent was starting".into())
}

impl Default for LocalChatSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

fn registered_actor(
    actors: &std::sync::RwLock<HashMap<String, crate::actor::ConversationHandle>>,
    session_id: &str,
) -> Option<crate::actor::ConversationHandle> {
    actors
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(session_id)
        .cloned()
}

/// Returns the delivery of the message whose turn `event` starts, to be shown
/// before anything that turn says.
fn route_delivery_event_to_actor(
    handle: &crate::actor::ConversationHandle,
    epoch: u64,
    event: &crate::events::LocalChatEvent,
) -> Option<crate::events::LocalChatEvent> {
    use crate::events::LocalChatEvent;
    use crate::turn_delivery::TurnCompletionOutcome;

    match event {
        LocalChatEvent::TurnStarted(e) if e.is_root => {
            let input = handle.route(epoch, Some(&e.turn_id), crate::actor::Lifecycle::Started)?;
            return Some(delivered_input(&e.backend_session_id, &e.turn_id, input));
        }
        LocalChatEvent::End(e) if e.is_root => {
            let outcome = if e.is_error {
                TurnCompletionOutcome::Failed
            } else if matches!(
                e.completion_status.as_deref(),
                Some("interrupted" | "cancelled")
            ) {
                TurnCompletionOutcome::Interrupted
            } else {
                TurnCompletionOutcome::Succeeded
            };
            // An end can overtake the start of its own turn.
            let input = handle.route(
                epoch,
                Some(&e.turn_id),
                crate::actor::Lifecycle::Ended(outcome),
            )?;
            return Some(delivered_input(&e.backend_session_id, &e.turn_id, input));
        }
        LocalChatEvent::Error(e) if e.is_root => {
            handle.route(
                epoch,
                e.turn_id.as_deref(),
                crate::actor::Lifecycle::Crashed(e.error.clone()),
            );
        }
        LocalChatEvent::Init(_)
        | LocalChatEvent::Title(_)
        | LocalChatEvent::Text(_)
        | LocalChatEvent::SteeringInput(_)
        | LocalChatEvent::DeliveredInput(_)
        | LocalChatEvent::TurnStarted(_)
        | LocalChatEvent::ToolCall(_)
        | LocalChatEvent::ToolResult(_)
        | LocalChatEvent::FileChange(_)
        | LocalChatEvent::Warning(_)
        | LocalChatEvent::Compaction(_)
        | LocalChatEvent::BackgroundWork(_)
        | LocalChatEvent::BackgroundRoster(_)
        | LocalChatEvent::Usage(_)
        | LocalChatEvent::End(_)
        | LocalChatEvent::Error(_)
        | LocalChatEvent::Annotation(_) => {}
    }
    None
}

fn delivered_input(
    backend_session_id: &str,
    turn_id: &str,
    input: crate::actor::DispatchedInput,
) -> crate::events::LocalChatEvent {
    crate::events::LocalChatEvent::DeliveredInput(crate::events::LocalChatDeliveredInputEvent {
        backend_session_id: backend_session_id.to_owned(),
        request_id: input.request_id,
        turn_id: turn_id.to_owned(),
        content: input.content,
        queued: input.queued,
        observed_at: chrono::Utc::now().to_rfc3339(),
    })
}

fn insert_opt(map: &mut serde_json::Map<String, serde_json::Value>, key: &str, val: Option<&str>) {
    if let Some(v) = val {
        map.insert(key.into(), serde_json::Value::String(v.into()));
    }
}

/// Keep the provider's name for a review discussion's conversation, by which it
/// goes on after a restart.
fn name_discussion_conversation(
    store: Option<&crate::store::LocalChatStore>,
    id: &str,
    event: &crate::events::LocalChatEvent,
) {
    let crate::events::LocalChatEvent::Init(init) = event else {
        return;
    };
    let (Some(store), Some(resume), true) =
        (store, &init.provider_resume_id, is_review_discussion(id))
    else {
        return;
    };
    if let Err(error) = store.name_review_discussion_conversation(id, resume) {
        log::warn!("[LOCAL_CHAT] discussion {id} cannot go on after a restart: {error}");
    }
}

fn acp_transcript_payload_for_event(
    event: &crate::events::LocalChatEvent,
    timestamp: &str,
) -> Option<serde_json::Value> {
    use crate::events::LocalChatEvent;
    let (mut val, parent) = match event {
        LocalChatEvent::SteeringInput(e) => (
            serde_json::json!({ "kind": "user", "text": e.content, "timestamp": timestamp, "inputId": e.input_id, "turnId": e.turn_id }),
            None,
        ),
        LocalChatEvent::Text(e) if !e.is_partial => {
            let mut v =
                serde_json::json!({ "kind": "assistant", "text": e.text, "timestamp": timestamp });
            if let Some(m) = v.as_object_mut() {
                insert_opt(m, "turnId", e.turn_id.as_deref());
                insert_opt(m, "itemId", e.item_id.as_deref());
            }
            (v, e.parent_tool_use_id.as_deref())
        }
        LocalChatEvent::ToolCall(e) => {
            let mut v = serde_json::json!({ "kind": "tool_call", "toolId": e.tool_id, "toolName": e.tool_name, "input": e.input, "timestamp": timestamp });
            if let Some(m) = v.as_object_mut() {
                insert_opt(m, "summary", e.summary.as_deref());
            }
            (v, e.parent_tool_use_id.as_deref())
        }
        LocalChatEvent::ToolResult(e) => (
            serde_json::json!({ "kind": "tool_result", "toolId": e.tool_id, "result": e.result, "isError": e.is_error, "timestamp": timestamp }),
            e.parent_tool_use_id.as_deref(),
        ),
        LocalChatEvent::FileChange(e) => (
            serde_json::json!({ "kind": "file_edit", "toolId": e.tool_id, "status": e.status, "changes": serde_json::to_value(&e.changes).ok()?, "timestamp": timestamp }),
            e.parent_tool_use_id.as_deref(),
        ),
        LocalChatEvent::Init(_)
        | LocalChatEvent::Title(_)
        | LocalChatEvent::TurnStarted(_)
        | LocalChatEvent::DeliveredInput(_)
        | LocalChatEvent::Text(_)
        | LocalChatEvent::Usage(_)
        | LocalChatEvent::End(_)
        | LocalChatEvent::Error(_)
        | LocalChatEvent::Warning(_)
        | LocalChatEvent::Compaction(_)
        | LocalChatEvent::BackgroundWork(_)
        | LocalChatEvent::BackgroundRoster(_)
        | LocalChatEvent::Annotation(_) => return None,
    };
    if let Some(m) = val.as_object_mut() {
        insert_opt(m, "parentToolUseId", parent);
    }
    Some(val)
}

mod providers;
mod recordings;
#[cfg(test)]
mod tests;

use providers::{provider_catalog, provider_selection_from_profiles};
use recordings::Recordings;
