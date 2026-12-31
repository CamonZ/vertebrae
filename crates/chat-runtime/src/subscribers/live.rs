use super::{
    CatalogSyncEngine, ConversationAssociation, DefaultTitleInferrer, GateSyncSubscriber,
    HeadlessSubscribers, TitleInferenceSubscriber, TitlePromptContext,
    WorktreeAssociationSubscriber,
};
use crate::{
    store::LocalChatStore, CreateLocalChatSessionInput, InProcessChatRuntimeClient,
    LocalChatHarnessKind,
};
use std::sync::Arc;

pub struct LiveCatalog {
    pub engine: Arc<CatalogSyncEngine>,
    pub subscribers: HeadlessSubscribers,
    sessions: std::sync::Mutex<std::collections::BTreeMap<String, Session>>,
}

#[derive(Clone)]
struct Session {
    conversation: String,
    project: String,
    harness: LocalChatHarnessKind,
    working_dir: Option<String>,
    poll: Option<tokio::task::AbortHandle>,
}

impl LiveCatalog {
    pub fn new(client: &InProcessChatRuntimeClient, store: LocalChatStore) -> Self {
        let projects = store.project_registry();
        let store = Arc::new(store);
        let engine = Arc::new(CatalogSyncEngine::new(store.clone()));
        let subscribers = HeadlessSubscribers::new(
            Arc::new(GateSyncSubscriber::new(
                Arc::new(crate::gate::SacrumGateAuthority { projects }),
                Some(engine.clone()),
            )),
            Arc::new(TitleInferenceSubscriber::new(
                Arc::new(DefaultTitleInferrer::new(client.manager().binaries())),
                Some(engine.clone()),
                Some(client.event_sink()),
            )),
            Arc::new(WorktreeAssociationSubscriber::new(
                Some(store),
                Some(engine.clone()),
            )),
        );
        Self {
            engine,
            subscribers,
            sessions: Default::default(),
        }
    }

    pub async fn register(
        &self,
        input: CreateLocalChatSessionInput,
        client: &InProcessChatRuntimeClient,
    ) {
        let Some(project) = input.project_id else {
            return;
        };
        let backend = input.backend_session_id;
        let conversation = input.chat_session_id;
        self.close(&backend);
        if let Ok(Some(row)) = self.engine.store.get_conversation(&conversation) {
            if let Some(title) = row.title.filter(|_| {
                row.catalog_metadata_json
                    .as_ref()
                    .is_some_and(|meta| meta["titleStatus"] == "manual")
            }) {
                self.subscribers
                    .title_sync
                    .set_manual_title(&conversation, title);
            }
        }
        if input.discussion {
            self.subscribers.title_sync.mark_discussion(&conversation);
        }
        self.subscribers
            .title_sync
            .register_backend_session(&backend, &conversation);
        self.subscribers
            .worktree_sync
            .update_association(
                ConversationAssociation {
                    conversation_id: conversation.clone(),
                    project_id: project.clone(),
                    backend_session_id: Some(backend.clone()),
                    worktree_path: input.recording_worktree,
                    intended_branch: input.recording_branch,
                    ticket_id: None,
                },
                None,
            )
            .await;
        let poll = input
            .gate
            .map(|gate| self.poll_gate(client, &conversation, &backend, gate));
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                backend.clone(),
                Session {
                    conversation,
                    project,
                    harness: input.harness,
                    working_dir: input.working_dir,
                    poll,
                },
            );
        if let Some(prompt) = input.initial_prompt {
            self.prompt(backend, prompt);
        }
    }

    pub fn close(&self, backend: &str) {
        if let Some(session) = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(backend)
        {
            if let Some(handle) = session.poll {
                handle.abort();
            }
            self.subscribers
                .gate_sync
                .set_backend_session(&session.conversation, None);
        }
    }

    pub fn prompt(&self, backend: String, prompt: String) {
        let Some(session) = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&backend)
            .cloned()
        else {
            return;
        };
        let titles = self.subscribers.title_sync.clone();
        tokio::spawn(async move {
            if let Err(error) = titles
                .on_user_prompt(TitlePromptContext {
                    conversation_id: &session.conversation,
                    backend_session_id: &backend,
                    project_id: &session.project,
                    harness: session.harness,
                    working_dir: session.working_dir,
                    prompt: &prompt,
                })
                .await
            {
                tracing::warn!(%error,"headless title inference failed");
            }
        });
    }
}

impl LiveCatalog {
    fn poll_gate(
        &self,
        client: &InProcessChatRuntimeClient,
        conversation: &str,
        backend: &str,
        gate: crate::LocalChatGateBinding,
    ) -> tokio::task::AbortHandle {
        let run = gate.task_run_id.clone();
        let gates = self.subscribers.gate_sync.clone();
        gates.register_gate_chat(conversation, Some(backend.to_owned()), gate);
        let weak = client.weak_catalog();
        let mut transport = client.clone();
        transport.detach_catalog();
        tokio::spawn(async move {
            while weak.strong_count() > 0 {
                gates.sync_run(&run, Some(&transport)).await;
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        })
        .abort_handle()
    }

    pub async fn update_checkout(
        &self,
        backend: &str,
        path: Option<String>,
        branch: Option<String>,
    ) {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(backend)
            .cloned();
        if let Some(session) = session {
            if let Some(mut association) = self
                .subscribers
                .worktree_sync
                .association(&session.conversation)
            {
                association.worktree_path = path;
                association.intended_branch = branch;
                self.subscribers
                    .worktree_sync
                    .update_association(association, None)
                    .await;
            }
        }
    }
}

impl Drop for LiveCatalog {
    fn drop(&mut self) {
        for session in self
            .sessions
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
        {
            if let Some(task) = &session.poll {
                task.abort();
            }
        }
    }
}
