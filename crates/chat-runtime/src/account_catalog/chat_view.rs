//! Reads of an account's chats that do not decode its whole document.

use super::*;
use crate::store::chat_visibility::{ChatVisibility, Exclusion, SavedChat};
use crate::store::{LocalChatStore, StoreError};

pub(crate) struct ChatView {
    path: PathBuf,
    store: LocalChatStore,
    scope: String,
}

fn unavailable(err: StoreError) -> CommandError {
    tracing::warn!(error = %err, "chat_catalog_view_failed");
    error()
}

impl ChatView {
    /// The account's saved chats, rebuilt first if another writer changed the
    /// document or no view of it was saved yet.
    pub(crate) fn open(path: &Path) -> Result<Self, CommandError> {
        Self::open_in(transport::store(path)?, path)
    }

    pub(crate) fn open_in(store: LocalChatStore, path: &Path) -> Result<Self, CommandError> {
        let view = Self {
            path: path.to_path_buf(),
            store,
            scope: document_key(path)?,
        };
        if !view.is_current()?
            && !view
                .store
                .rebuild_chat_view(&view.scope)
                .map_err(unavailable)?
        {
            // Loading upgrades an older document, and saving it updates the view.
            let _ = view.load_document()?;
            if !view.is_current()? {
                return Err(error());
            }
        }
        Ok(view)
    }

    fn is_current(&self) -> Result<bool, CommandError> {
        self.store
            .chat_view_is_current(&self.scope)
            .map_err(unavailable)
    }

    pub(crate) fn load_document(&self) -> Result<DurableCatalog, CommandError> {
        DurableCatalog::load(self.path.clone())
    }

    pub(crate) fn has_deliverable_changes(&self, project: &str) -> Result<bool, CommandError> {
        self.store
            .has_deliverable_changes(&self.scope, project)
            .map_err(unavailable)
    }

    pub(crate) fn visibility(&self, project: &str) -> Result<Vec<ChatVisibility>, CommandError> {
        self.store
            .project_chat_visibility(&self.scope, project)
            .map_err(unavailable)
    }

    /// A catalog of only the named chats, in every project that has them.
    pub(crate) fn chats<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<Catalog, CommandError> {
        partial_catalog(
            self.store
                .saved_chats(&self.scope, ids)
                .map_err(unavailable)?,
        )
    }

    /// A catalog of only the project's chats.
    pub(crate) fn project_chats(&self, project: &str) -> Result<Catalog, CommandError> {
        partial_catalog(
            self.store
                .saved_project_chats(&self.scope, project)
                .map_err(unavailable)?,
        )
    }

    pub(crate) fn exclusions(&self, project: &str) -> Result<Vec<String>, CommandError> {
        self.store
            .chat_exclusions(&self.scope, project)
            .map_err(unavailable)
    }

    pub(crate) fn set_exclusions(
        &self,
        project: &str,
        exclusions: &BTreeMap<&str, Exclusion>,
    ) -> Result<(), CommandError> {
        let changed = self
            .store
            .set_chat_exclusions(&self.scope, project, exclusions)
            .map_err(unavailable)?;
        if changed > 0 {
            tracing::info!(project_id = project, changed, "chat_visibility_reconciled");
        }
        Ok(())
    }
}

fn partial_catalog(chats: Vec<SavedChat>) -> Result<Catalog, CommandError> {
    let mut catalog = Catalog::default();
    for chat in chats {
        let record = serde_json::from_str(&chat.record_json).map_err(|_| error())?;
        if let Some(sidecar) = &chat.sidecar_json {
            catalog.sidecars.insert(
                key(&chat.project_id, &chat.chat_id),
                serde_json::from_str(sidecar).map_err(|_| error())?,
            );
        }
        catalog
            .projects
            .entry(chat.project_id)
            .or_default()
            .insert(EntityKey::chat(chat.chat_id), record);
    }
    Ok(catalog)
}
