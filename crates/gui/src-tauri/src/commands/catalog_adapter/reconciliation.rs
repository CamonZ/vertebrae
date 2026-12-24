//! Strictly typed on-demand reconciliation diagnostic projection for the local
//! chat catalog.
//!
//! Routine synchronization never rewrites `chat-catalog-<scope>.expected.json`.
//! Callers and operators that need a reconciliation fixture for
//! `scripts/verify_chat_catalog.py` generate it on demand from the authoritative
//! account-scoped catalog file.

use super::{
    entity::{EntityKey, RejectionCode},
    error, installation, migration, Catalog, CommandError,
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Serialize)]
struct DiagnosticChatEntry<'a> {
    chat_id: &'a str,
    revision: u64,
    payload: &'a Value,
}

#[derive(Serialize)]
struct DiagnosticProject<'a> {
    project_id: &'a str,
    entries: Vec<DiagnosticChatEntry<'a>>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum RejectedEntry<'a> {
    Chat {
        project_id: &'a str,
        chat_id: &'a str,
        code: RejectionCode,
    },
    Thread {
        project_id: &'a str,
        thread_id: String,
        code: RejectionCode,
    },
}

#[derive(Serialize)]
struct ReconciliationDiagnostic<'a> {
    installation_id: String,
    projects: Vec<DiagnosticProject<'a>>,
    pending: Vec<String>,
    conflicted: Vec<String>,
    pending_threads: Vec<String>,
    conflicted_threads: Vec<String>,
    rejected: Vec<RejectedEntry<'a>>,
    unmapped: &'a [String],
    migration_version: u32,
    migration_pending: Vec<&'a str>,
    migration_verified: &'a BTreeSet<String>,
    annotations_retained: &'a BTreeMap<String, migration::AnnotationInventory>,
}

fn record_chat_entry<'a>(
    project: &'a str,
    entry: DiagnosticChatEntry<'a>,
    rejection: Option<RejectionCode>,
    projects: &mut BTreeMap<&'a str, Vec<DiagnosticChatEntry<'a>>>,
    rejected: &mut Vec<RejectedEntry<'a>>,
) -> String {
    let chat_id = entry.chat_id;
    projects.entry(project).or_default().push(entry);

    if let Some(code) = rejection {
        rejected.push(RejectedEntry::Chat {
            project_id: project,
            chat_id,
            code,
        });
    }

    chat_id.to_owned()
}

fn record_thread_entry<'a>(
    project: &'a str,
    thread_id: String,
    rejection: Option<RejectionCode>,
    rejected: &mut Vec<RejectedEntry<'a>>,
) -> String {
    if let Some(code) = rejection {
        rejected.push(RejectedEntry::Thread {
            project_id: project,
            thread_id: thread_id.clone(),
            code,
        });
    }

    thread_id
}

fn build_diagnostic<'a>(
    root: &Path,
    state: &'a Catalog,
) -> Result<ReconciliationDiagnostic<'a>, CommandError> {
    let mut projects: BTreeMap<&'a str, Vec<DiagnosticChatEntry<'a>>> = BTreeMap::new();
    let (mut pending, mut conflicted) = (Vec::new(), Vec::new());
    let (mut pending_threads, mut conflicted_threads) = (Vec::new(), Vec::new());
    let mut rejected = Vec::new();

    for (project, records) in &state.projects {
        for (id, record) in records {
            let (id_str, target_pending, target_conflicted) = match id {
                EntityKey::Chat(chat) => {
                    let entry = DiagnosticChatEntry {
                        chat_id: &chat.0,
                        revision: record.remote.revision,
                        payload: record.visible(),
                    };
                    let id = record_chat_entry(
                        project,
                        entry,
                        record.rejection_code(),
                        &mut projects,
                        &mut rejected,
                    );
                    (id, &mut pending, &mut conflicted)
                }
                EntityKey::Thread(thread) => {
                    let id = record_thread_entry(
                        project,
                        thread.0.to_string(),
                        record.rejection_code(),
                        &mut rejected,
                    );
                    (id, &mut pending_threads, &mut conflicted_threads)
                }
            };

            if record.is_pending() {
                target_pending.push(id_str.clone());
            }
            if record.is_conflicted() {
                target_conflicted.push(id_str);
            }
        }
    }

    Ok(ReconciliationDiagnostic {
        installation_id: installation(root)?,
        projects: projects
            .into_iter()
            .map(|(project_id, entries)| DiagnosticProject {
                project_id,
                entries,
            })
            .collect(),
        pending,
        conflicted,
        pending_threads,
        conflicted_threads,
        rejected,
        unmapped: &state.unmapped,
        migration_version: state.migration.version,
        migration_pending: state.migration.pending.keys().map(String::as_str).collect(),
        migration_verified: &state.migration.verified,
        annotations_retained: &state.annotations,
    })
}

#[cfg(test)]
pub(super) fn expected_diagnostic(root: &Path, state: &Catalog) -> Result<Value, CommandError> {
    serde_json::to_value(build_diagnostic(root, state)?).map_err(|_| error())
}

/// Write `chat-catalog-<scope>.expected.json` beside `catalog_path` on demand.
pub(super) fn write_expected_diagnostic(
    catalog_path: &Path,
    state: &Catalog,
) -> Result<PathBuf, CommandError> {
    let root = catalog_path.parent().ok_or_else(error)?;
    let expected = build_diagnostic(root, state)?;
    let expected_path = catalog_path.with_extension("expected.json");
    crate::private_file::replace(
        &expected_path,
        &serde_json::to_vec(&expected).map_err(|_| error())?,
    )
    .map_err(|_| error())?;
    Ok(expected_path)
}
