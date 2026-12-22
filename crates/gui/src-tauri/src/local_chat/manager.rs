use crate::local_chat::harnesses::acp::AcpLocalChatHarness;
use std::collections::{BTreeMap, HashMap};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use tokio::sync::RwLock;
use vertebrae_core::{BuiltinProvider, ProviderId, ProviderProfile};

use crate::local_chat::annotations::validate_session_id;
use crate::local_chat::binaries::ProviderBinaries;
use crate::local_chat::harnesses::claude::{ClaudeLocalChatHarness, ClaudeStartupCapabilities};
use crate::local_chat::harnesses::codex::CodexLocalChatHarness;
use crate::local_chat::permissions::{
    LocalPermissionDecision, PermissionBridge, PermissionBridgeError,
};
use crate::local_chat::standby::{Standby, StandbyPool};
use crate::local_chat::{
    CreateLocalChatSessionInput, LocalChatAnnotationStore, LocalChatHarness,
    LocalChatHarnessCatalog, LocalChatHarnessKind, LocalChatProviderSelection, LocalChatRuntime,
    LocalChatSessionError, LocalChatTurnSettings, RunStop, StructuredRunInput,
};
use crate::shell_environment::user_shell_environment;

pub struct LocalChatSessionManager {
    harnesses: HashMap<LocalChatHarnessKind, Arc<dyn LocalChatHarness>>,
    session_registry: Arc<std::sync::RwLock<HashMap<String, LocalChatHarnessKind>>>,
    lifecycle_gate: RwLock<()>,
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
    prewarming: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

type StructuredRuns = std::sync::Mutex<HashMap<String, (RunStop, usize)>>;

/// A structured run known by its request id while it runs: it is forgotten
/// when its last holder drops (the run ended or its caller went away),
/// unless a newer run took the id.
pub(crate) struct RegisteredRun<'a> {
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
        Self::with_harnesses_and_permission_bridge(
            vec![
                Arc::new(ClaudeLocalChatHarness::new()),
                Arc::new(CodexLocalChatHarness::new()),
                Arc::new(AcpLocalChatHarness::new(None)),
            ],
            PermissionBridge::new(),
        )
    }

    pub(crate) fn with_claude_startup_capabilities(
        startup_capabilities: ClaudeStartupCapabilities,
        provider_profiles: BTreeMap<ProviderId, ProviderProfile>,
    ) -> Self {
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
                Arc::new(AcpLocalChatHarness::new(
                    vertebrae_sacrum_client::config_path(),
                )),
            ],
            PermissionBridge::new(),
            binaries,
        );
        manager.provider_profiles = provider_profiles;
        manager.provider_config_path = vertebrae_sacrum_client::config_path();
        manager
    }

    /// Lets every harness get ready for its first session in the
    /// background. Shutting down stops whatever of that is still running.
    pub(crate) fn prewarm(&self) {
        let harnesses: Vec<_> = self.harnesses.values().cloned().collect();
        let prewarming = tauri::async_runtime::spawn(async move {
            futures::future::join_all(harnesses.iter().map(|harness| harness.prewarm())).await;
        });
        if let Some(earlier) = self.lock_prewarming().replace(prewarming) {
            earlier.abort();
        }
    }

    fn lock_prewarming(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<tauri::async_runtime::JoinHandle<()>>> {
        self.prewarming
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn binaries(&self) -> Arc<ProviderBinaries> {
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

    pub(crate) async fn recover_acp_history(
        &self,
        provider_id: String,
        provider_resume_id: String,
        working_dir: std::path::PathBuf,
    ) -> Result<Vec<crate::local_chat::harnesses::acp::RecoveredAcpMessage>, LocalChatSessionError>
    {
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
    pub(crate) async fn with_provider_profiles<T: Send + 'static>(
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

    #[cfg(test)]
    pub(crate) fn with_harnesses_for_tests(harnesses: Vec<Arc<dyn LocalChatHarness>>) -> Self {
        Self::with_harnesses_and_permission_bridge(harnesses, PermissionBridge::new())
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
            session_registry: Arc::new(std::sync::RwLock::new(HashMap::new())),
            lifecycle_gate: RwLock::new(()),
            permission_bridge,
            shutdown_started: AtomicBool::new(false),
            provider_profiles: BTreeMap::new(),
            provider_config_path: None,
            recordings: Recordings::default(),
            structured_runs: StructuredRuns::default(),
            standbys: Arc::default(),
            binaries,
            prewarming: std::sync::Mutex::new(None),
        }
    }

    /// Store that worktree recorders append their annotations to; without
    /// one, recording stays off.
    pub(crate) fn with_annotation_store(mut self, store: LocalChatAnnotationStore) -> Self {
        self.recordings.store = Some(store);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_recorder_config_for_tests(
        mut self,
        config: crate::local_chat::worktree_delta::RecorderConfig,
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

    pub async fn create_session(
        &self,
        input: CreateLocalChatSessionInput,
        app_handle: tauri::AppHandle,
    ) -> Result<(), LocalChatSessionError> {
        let runtime = LocalChatRuntime::new(app_handle, self.permission_bridge.clone());
        self.create_session_with_runtime(input, runtime).await
    }

    pub(crate) async fn create_session_with_runtime(
        &self,
        input: CreateLocalChatSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        if self.shutdown_started.load(Ordering::Acquire) {
            return Err(LocalChatSessionError::StartFailed(
                "cannot create a local chat session while the application is shutting down".into(),
            ));
        }
        let (harness, provider) = self.resolve_launch(&input).await?;
        let harness_kind = input.harness;
        let backend_session_id = input.backend_session_id.clone();
        // Claimed before looking for a standby: an early start for this id
        // either began first, and is waited for and taken, or sees the
        // claim and starts nothing.
        {
            let mut registry = self.write_session_registry();
            if registry.contains_key(&backend_session_id) {
                return Err(LocalChatSessionError::SessionExists(backend_session_id));
            }
            registry.insert(backend_session_id.clone(), harness_kind);
        }
        let started = match self.standbys.take(&input).await {
            Some(standby) => match self.adopt(&input, standby).await {
                Adoption::Taken => Ok(()),
                Adoption::Died(error) => {
                    log::warn!(
                        "[LOCAL_CHAT] standby {backend_session_id} was gone when its chat came; starting anew: {error}"
                    );
                    self.write_session_registry()
                        .insert(backend_session_id.clone(), harness_kind);
                    self.start_session(input, harness, provider, runtime).await
                }
                // Its process may have the first turn: starting another
                // could run that turn twice.
                Adoption::Failed(error) => Err(error),
            },
            None => self.start_session(input, harness, provider, runtime).await,
        };
        if started.is_err() {
            self.remove_registry_entry(&backend_session_id, harness_kind)
                .await;
        }
        started
    }

    pub async fn prewarm_session(
        &self,
        input: CreateLocalChatSessionInput,
        app_handle: tauri::AppHandle,
    ) -> Result<bool, LocalChatSessionError> {
        let runtime = LocalChatRuntime::new(app_handle, self.permission_bridge.clone());
        self.prewarm_session_with_runtime(input, runtime).await
    }

    /// Starts the session `input` describes, without its first turn, to
    /// stand by for `input`'s chat until that chat is created with the same
    /// launch. Returns whether one now stands by: harnesses that gain
    /// nothing from an early start get none, and neither do gate chats,
    /// whose binding is validated against the waiting execution only when
    /// the chat starts.
    pub(crate) async fn prewarm_session_with_runtime(
        &self,
        input: CreateLocalChatSessionInput,
        runtime: LocalChatRuntime,
    ) -> Result<bool, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        if self.shutdown_started.load(Ordering::Acquire)
            || input.gate.is_some()
            || !self.harness(input.harness)?.starts_sessions_ahead()
        {
            return Ok(false);
        }
        let target = self.resolve_launch(&input).await?;
        let backend_session_id = input.backend_session_id.clone();
        let is_live = self.is_registered(&backend_session_id);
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
    async fn adopt(&self, input: &CreateLocalChatSessionInput, standby: Standby) -> Adoption {
        let backend_session_id = &input.backend_session_id;
        self.bind_session(input, &standby.runtime).await;
        let first_turn = input
            .initial_prompt
            .as_deref()
            .filter(|prompt| !prompt.trim().is_empty());
        let taken = match first_turn {
            Some(prompt) => {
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
    async fn start_session(
        &self,
        input: CreateLocalChatSessionInput,
        harness: Arc<dyn LocalChatHarness>,
        provider: Option<LocalChatProviderSelection>,
        runtime: LocalChatRuntime,
    ) -> Result<(), LocalChatSessionError> {
        self.bind_session(&input, &runtime).await;
        harness
            .create_session(input.into_harness_input(provider), runtime)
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
    async fn bind_session(&self, input: &CreateLocalChatSessionInput, runtime: &LocalChatRuntime) {
        let backend_session_id = &input.backend_session_id;
        let permission_bridge = runtime.permission_bridge();
        if let Some(gate) = &input.gate {
            permission_bridge.bind_gate(backend_session_id, gate.clone());
        }
        self.recordings.begin(
            backend_session_id,
            &input.chat_session_id,
            input.working_dir.clone(),
            runtime.recording(),
        );
        let exit_session_id = backend_session_id.clone();
        let exit_harness = input.harness;
        let exit_registry = Arc::clone(&self.session_registry);
        let exit_bridge = self.permission_bridge.clone();
        let exit_end_recording = self.recordings.end_handle();
        runtime.set_on_exit(move || {
            let mut registry = exit_registry
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if registry
                .get(&exit_session_id)
                .is_some_and(|registered| *registered == exit_harness)
            {
                registry.remove(&exit_session_id);
                exit_bridge.unbind_gate(&exit_session_id);
                exit_end_recording(&exit_session_id);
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
        self.read_session_registry()
            .contains_key(backend_session_id)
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
        self.registry_harness(backend_session_id).await?;
        self.recordings
            .retarget(backend_session_id, worktree_path, intended_branch)
            .await
            .inspect_err(|error| {
                log::warn!(
                    "[LOCAL_CHAT] recording stopped for session {backend_session_id}: {error}"
                );
            })
    }

    pub async fn send_message(
        &self,
        backend_session_id: &str,
        content: &str,
        settings: LocalChatTurnSettings,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let harness_kind = self.registry_harness(backend_session_id).await?;
        let harness = self.harness(harness_kind)?;
        let result = harness
            .send_message(backend_session_id, content, settings)
            .await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_registry_entry(backend_session_id, harness_kind)
                .await;
        }
        result
    }

    /// Rebind a live gate chat and deliver a hidden protocol refresh turn.
    /// Returns whether a turn was sent: a refresh for the execution the chat
    /// is already bound to sends nothing, so duplicate realtime updates
    /// inject one turn.
    pub async fn refresh_gate(
        &self,
        backend_session_id: &str,
        gate: crate::local_chat::LocalChatGateBinding,
    ) -> Result<bool, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let harness_kind = self.registry_harness(backend_session_id).await?;
        self.harness(harness_kind)?;
        if !self
            .permission_bridge
            .rebind_gate(backend_session_id, gate.clone())
        {
            return Ok(false);
        }
        self.send_message(
            backend_session_id,
            &crate::local_chat::gate::gate_refresh_turn(&gate),
            LocalChatTurnSettings::default(),
        )
        .await?;
        Ok(true)
    }

    pub async fn compact_session(
        &self,
        backend_session_id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let harness_kind = self.registry_harness(backend_session_id).await?;
        let harness = self.harness(harness_kind)?;
        let result = harness.compact_session(backend_session_id).await;
        if result.is_err() && !harness.has_session(backend_session_id).await {
            self.remove_registry_entry(backend_session_id, harness_kind)
                .await;
        }
        result
    }

    pub async fn close_session(
        &self,
        backend_session_id: &str,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let harness_kind = self.registry_harness(backend_session_id).await?;
        let harness = self.harness(harness_kind)?;
        let result = harness.close_session(backend_session_id).await;
        self.remove_registry_entry(backend_session_id, harness_kind)
            .await;
        result
    }

    pub async fn steer_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: &str,
        content: String,
    ) -> Result<String, LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let harness = self.harness(self.registry_harness(backend_session_id).await?)?;
        drop(_lifecycle);
        harness
            .steer_turn(backend_session_id, expected_turn_id, content)
            .await
    }

    /// Interrupt the in-flight turn of a live session without closing it.
    pub async fn interrupt_turn(
        &self,
        backend_session_id: &str,
        expected_turn_id: Option<&str>,
    ) -> Result<(), LocalChatSessionError> {
        let _lifecycle = self.lifecycle_gate.read().await;
        let harness_kind = self.registry_harness(backend_session_id).await?;
        let harness = self.harness(harness_kind)?;
        let result = harness
            .interrupt_turn(backend_session_id, expected_turn_id)
            .await;
        if matches!(result, Err(LocalChatSessionError::SessionNotFound(_))) {
            self.remove_registry_entry(backend_session_id, harness_kind)
                .await;
        }
        result
    }

    /// One read-only structured run with a chat's harness and provider,
    /// outside any session: the provider is resolved as a new chat's is.
    /// The run is known by `request_id` while it runs, so it can be stopped
    /// ([`Self::stop_structured_run`]); closing every session (a project
    /// switch, shutdown) stops it too. Only its setup holds the lifecycle
    /// gate, so a long run never holds up a switch or shutdown.
    pub(crate) async fn run_structured(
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

    /// Stop the structured run asked as `request_id`; false when none runs.
    pub(crate) fn stop_structured_run(&self, request_id: &str) -> bool {
        let runs = self
            .structured_runs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        runs.get(request_id).map(|(stop, _)| stop.stop()).is_some()
    }

    /// Runs asked while the guard lives must be given the same `stop`.
    pub(crate) fn hold_structured_request(
        &self,
        request_id: &str,
        stop: &RunStop,
    ) -> RegisteredRun<'_> {
        RegisteredRun::new(&self.structured_runs, request_id, stop)
    }

    pub async fn has_session(&self, backend_session_id: &str) -> bool {
        let _lifecycle = self.lifecycle_gate.read().await;
        let Ok(harness_kind) = self.registry_harness(backend_session_id).await else {
            return false;
        };
        let Ok(harness) = self.harness(harness_kind) else {
            return false;
        };
        harness.has_session(backend_session_id).await
    }

    /// Persistent chat session ids that currently own a registered runtime.
    pub(crate) async fn live_chat_session_ids(&self) -> std::collections::HashSet<String> {
        let registry = self.read_session_registry();
        self.recordings
            .chat_session_ids()
            .into_iter()
            .filter(|(backend_session_id, _)| registry.contains_key(backend_session_id))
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

    async fn close_session_with_timeout(
        &self,
        session_id: String,
        harness_kind: LocalChatHarnessKind,
    ) -> bool {
        let Ok(harness) = self.harness(harness_kind) else {
            log::error!(
                "[LOCAL_CHAT] close_all_sessions cannot resolve harness {harness_kind:?} for session {session_id}"
            );
            return true;
        };
        match tokio::time::timeout(
            LOCAL_CHAT_SHUTDOWN_TIMEOUT,
            harness.close_session(&session_id),
        )
        .await
        {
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
        let session_entries = self
            .read_session_registry()
            .iter()
            .map(|(session_id, harness)| (session_id.clone(), *harness))
            .collect::<Vec<_>>();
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

        let results = futures::future::join_all(session_entries.into_iter().map(
            |(session_id, harness_kind)| self.close_session_with_timeout(session_id, harness_kind),
        ))
        .await;
        let failures = results.into_iter().filter(|failed| *failed).count();

        self.write_session_registry().clear();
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
    pub(crate) fn resolve_permission_request(
        &self,
        request_id: &str,
        decision: LocalPermissionDecision,
    ) -> Result<serde_json::Value, PermissionBridgeError> {
        self.permission_bridge
            .resolve_permission_request(request_id, decision)
    }

    #[cfg(test)]
    pub(crate) fn permission_bridge(&self) -> PermissionBridge {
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

    async fn registry_harness(
        &self,
        backend_session_id: &str,
    ) -> Result<LocalChatHarnessKind, LocalChatSessionError> {
        self.read_session_registry()
            .get(backend_session_id)
            .copied()
            .ok_or_else(|| LocalChatSessionError::SessionNotFound(backend_session_id.to_string()))
    }

    async fn remove_registry_entry(
        &self,
        backend_session_id: &str,
        harness_kind: LocalChatHarnessKind,
    ) {
        let mut registry = self.write_session_registry();
        if registry
            .get(backend_session_id)
            .is_some_and(|registered| *registered == harness_kind)
        {
            registry.remove(backend_session_id);
            self.permission_bridge.unbind_gate(backend_session_id);
            self.recordings.end(backend_session_id);
        }
    }

    fn read_session_registry(
        &self,
    ) -> std::sync::RwLockReadGuard<'_, HashMap<String, LocalChatHarnessKind>> {
        self.session_registry
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_session_registry(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, HashMap<String, LocalChatHarnessKind>> {
        self.session_registry
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for LocalChatSessionManager {
    fn default() -> Self {
        Self::new()
    }
}

mod providers;
mod recordings;
#[cfg(test)]
mod tests;

use providers::{provider_catalog, provider_selection_from_profiles};
use recordings::Recordings;
