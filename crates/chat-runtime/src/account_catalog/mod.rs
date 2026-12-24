//! Account-scoped catalog projection and Sacrum revision reconciliation.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
pub mod delivery;
pub mod entity;
use entity::*;
#[derive(Debug)]
pub struct CommandError;
fn error() -> CommandError {
    CommandError
}
fn key(project: &str, chat: &str) -> String {
    format!("{project}/{chat}")
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct LocalChatDiscussionBinding {
    pub worktree_path: Option<String>,
    pub review_thread_id: uuid::Uuid,
    pub parent_chat_id: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    #[serde(default)]
    pub pending: BTreeMap<String, Value>,
    #[serde(default)]
    pub verified: BTreeSet<String>,
    #[serde(default)]
    pub version: u32,
}

#[derive(Default, Debug, Serialize, Deserialize, PartialEq)]
pub struct AnnotationInventory {
    pub local_only: usize,
    pub unsupported: usize,
    pub malformed: usize,
    #[serde(default)]
    pub unavailable: bool,
}

impl AnnotationInventory {
    pub fn unavailable() -> Self {
        Self {
            unavailable: true,
            ..Self::default()
        }
    }
}

/// Only the local portion of a session. Backend hydration supplies its summary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sidecar {
    pub project_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discussion: Option<LocalChatDiscussionBinding>,
    pub association: Option<Value>,
    pub gate: Option<crate::LocalChatGateBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steering_turn_ids: Option<BTreeMap<String, String>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    #[serde(default)]
    pub projects: BTreeMap<String, BTreeMap<EntityKey, Record>>,
    pub unmapped: Vec<String>,
    #[serde(default)]
    pub sidecars: BTreeMap<String, Sidecar>,
    #[serde(default)]
    pub migration: Migration,
    #[serde(default)]
    pub annotations: BTreeMap<String, AnnotationInventory>,
    // Local-only Git common directories, keyed by project and thread.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchor_repositories: BTreeMap<String, BTreeMap<Uuid, std::path::PathBuf>>,
    // Checkout identity is local and distinct from the shared ref namespace.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchor_checkouts: BTreeMap<String, BTreeMap<Uuid, String>>,
    // Chats the last active-only history read hid, so a reopened sidebar
    // filters cached rows before its next read returns.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub history_exclusions: BTreeMap<String, Vec<String>>,
}

impl Catalog {
    pub fn records(&self, project: &str) -> impl Iterator<Item = (&EntityKey, &Record)> {
        self.projects
            .get(project)
            .into_iter()
            .flat_map(|records| records.iter())
    }

    pub fn record(&self, project: &str, id: &EntityKey) -> Option<&Record> {
        self.projects.get(project)?.get(id)
    }

    pub fn record_mut(&mut self, project: &str, id: &EntityKey) -> Option<&mut Record> {
        self.projects.get_mut(project)?.get_mut(id)
    }

    pub fn upsert(&mut self, project: &str, id: &EntityKey) -> &mut Record {
        self.projects
            .entry(project.into())
            .or_default()
            .entry(id.clone())
            .or_default()
    }

    pub fn chat(&self, project: &str, id: &str) -> Option<&Record> {
        self.record(project, &EntityKey::chat(id))
    }

    pub fn set_unmapped(&mut self, unmapped: Vec<String>) -> Mutation {
        if self.unmapped == unmapped {
            return Mutation::Unchanged;
        }
        self.unmapped = unmapped;
        Mutation::Changed
    }

    pub fn set_history_exclusions(&mut self, project: &str, excluded_ids: Vec<String>) -> Mutation {
        if excluded_ids.is_empty() {
            return if self.history_exclusions.remove(project).is_some() {
                Mutation::Changed
            } else {
                Mutation::Unchanged
            };
        }
        update(
            &mut self.history_exclusions,
            project.to_owned(),
            excluded_ids,
        )
    }

    pub fn offline(&self, project: &str) {
        let pending = self
            .records(project)
            .filter(|(_, r)| r.is_pending())
            .count();
        tracing::info!(
            pending,
            unmapped = self.unmapped.len(),
            "chat_catalog_offline"
        );
    }
}

pub fn update<T: PartialEq>(map: &mut BTreeMap<String, T>, id: String, value: T) -> Mutation {
    if map.get(&id) == Some(&value) {
        return Mutation::Unchanged;
    }
    map.insert(id, value);
    Mutation::Changed
}

mod sync;
