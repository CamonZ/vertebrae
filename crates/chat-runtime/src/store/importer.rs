//! Staged, idempotent, rollback-safe importer for legacy local chat JSON/JSONL files.
//!
//! Never mutates existing v3 `chat-catalog` or v1 `local-chat-session-index`
//! files in place. Takes a pre-cutover snapshot before importing, quarantines
//! corrupt legacy records with actionable diagnostics without aborting healthy
//! conversations, and tracks stage progress in `migration_state` so interrupted
//! runs can be resumed idempotently.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

use super::ops::QuarantineEntry;
use super::types::{
    AnnotationRecord, CatalogEntryRecord, ConversationRecord, ImportReport, ImportStage, StoreError,
};
use super::LocalChatStore;

const SNAPSHOT_DIR_NAME: &str = "legacy-pre-cutover-snapshot";
const MAX_QUARANTINE_RAW_BYTES: usize = 4096;

/// Configuration for running the staged legacy importer.
#[derive(Debug, Clone)]
pub struct LegacyImportOptions {
    /// Directory containing legacy JSON/JSONL files (normally `vertebrae_installer::data_dir()`).
    pub data_dir: PathBuf,
    /// Optional override for the pre-cutover snapshot directory.
    pub snapshot_dir: Option<PathBuf>,
}

impl LegacyImportOptions {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            snapshot_dir: None,
        }
    }

    fn resolved_snapshot_dir(&self) -> PathBuf {
        self.snapshot_dir
            .clone()
            .unwrap_or_else(|| self.data_dir.join(SNAPSHOT_DIR_NAME))
    }
}

/// Run all legacy import stages against `store` from `options.data_dir`.
pub fn import_legacy_data_dir(
    store: &LocalChatStore,
    options: &LegacyImportOptions,
) -> Result<ImportReport, StoreError> {
    import_legacy_data_dir_with_hook(store, options, |_| Ok(()))
}

/// Run all legacy import stages with a per-stage hook invoked immediately before
/// each stage executes (used by crash/interruption tests to abort at every stage
/// boundary).
pub fn import_legacy_data_dir_with_hook<F>(
    store: &LocalChatStore,
    options: &LegacyImportOptions,
    mut before_stage: F,
) -> Result<ImportReport, StoreError>
where
    F: FnMut(ImportStage) -> Result<(), StoreError>,
{
    let snapshot_dir = options.resolved_snapshot_dir();
    let now = Utc::now().to_rfc3339();

    for stage in ImportStage::ALL {
        before_stage(stage)?;
        if is_stage_completed(store, stage)? && stage != ImportStage::Validate {
            continue;
        }
        mark_stage(store, stage, "in_progress", Some(&snapshot_dir), &now)?;
        match stage {
            ImportStage::Snapshot => snapshot_legacy_files(&options.data_dir, &snapshot_dir)?,
            ImportStage::ImportSessionIndex => {
                import_session_index(store, &options.data_dir, &now)?;
            }
            ImportStage::BackfillCatalogMetadata => {
                backfill_catalog_metadata(store, &snapshot_dir)?
            }
            ImportStage::ImportCatalog => import_catalogs(store, &options.data_dir, &now)?,
            ImportStage::ImportQueues => import_queues(store, &options.data_dir, &now)?,
            ImportStage::ImportAcpTranscripts => {
                import_acp_transcripts(store, &options.data_dir, &now)?;
            }
            ImportStage::ImportAnnotations => {
                import_annotations(store, &options.data_dir, &now)?;
            }
            ImportStage::ImportAppState => import_app_state(store, &options.data_dir, &now)?,
            ImportStage::Validate => {}
        }
        mark_stage(store, stage, "completed", Some(&snapshot_dir), &now)?;
    }

    let validation = store.validation_summary()?;
    let quarantined = store.list_quarantined_records()?;
    Ok(ImportReport {
        snapshot_dir: snapshot_dir.display().to_string(),
        validation,
        quarantined,
    })
}

fn is_stage_completed(store: &LocalChatStore, stage: ImportStage) -> Result<bool, StoreError> {
    store.with_conn(|conn| {
        let status: Option<String> = conn
            .query_row(
                "SELECT status FROM migration_state WHERE stage = ?1",
                params![stage.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(status.as_deref() == Some("completed"))
    })
}

fn mark_stage(
    store: &LocalChatStore,
    stage: ImportStage,
    status: &str,
    snapshot_dir: Option<&Path>,
    now: &str,
) -> Result<(), StoreError> {
    let snap = snapshot_dir.map(|p| p.display().to_string());
    store.with_conn(|conn| {
        conn.execute(
            "INSERT INTO migration_state (stage, status, snapshot_dir, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(stage) DO UPDATE SET
                status = excluded.status,
                snapshot_dir = COALESCE(excluded.snapshot_dir, migration_state.snapshot_dir),
                updated_at = excluded.updated_at",
            params![stage.as_str(), status, snap, now],
        )?;
        Ok(())
    })
}

/// Copy all legacy local chat files into `snapshot_dir` without modifying or
/// deleting any source file.
fn snapshot_legacy_files(data_dir: &Path, snapshot_dir: &Path) -> Result<(), StoreError> {
    fs::create_dir_all(snapshot_dir)?;
    super::set_private_dir_permissions(snapshot_dir)?;
    if !data_dir.exists() {
        return Ok(());
    }

    for name in [
        "local-chat-session-index.json",
        "chat-catalog-accounts.json",
        "chat-catalog-ownership.json",
        "app-state.json",
    ] {
        let src = data_dir.join(name);
        if src.is_file() {
            copy_if_absent(&src, &snapshot_dir.join(name))?;
        }
    }

    for entry in fs::read_dir(data_dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with("chat-catalog-") && name.ends_with(".json") && entry.path().is_file() {
            copy_if_absent(&entry.path(), &snapshot_dir.join(name))?;
        }
    }

    for dir_name in [
        "local-chat-queues",
        "acp-transcripts",
        "local-chat-annotations",
    ] {
        let src_dir = data_dir.join(dir_name);
        if src_dir.is_dir() {
            copy_dir_recursive_if_absent(&src_dir, &snapshot_dir.join(dir_name))?;
        }
    }
    Ok(())
}

fn copy_if_absent(src: &Path, dst: &Path) -> Result<(), StoreError> {
    if dst.exists() {
        return Ok(());
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("snapshot");
    let tmp = dst.with_file_name(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
    if let Err(error) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(error.into());
    }
    if let Err(error) = fs::rename(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(error.into());
    }
    Ok(())
}

fn copy_dir_recursive_if_absent(src: &Path, dst: &Path) -> Result<(), StoreError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive_if_absent(&src_path, &dst_path)?;
        } else if src_path.is_file() {
            copy_if_absent(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

fn import_session_index(
    store: &LocalChatStore,
    data_dir: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let path = data_dir.join("local-chat-session-index.json");
    if !path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(&path)?;
    if raw.trim().is_empty() {
        return Ok(());
    }
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "file",
                error_message: &format!("Invalid JSON in local-chat-session-index.json: {error}"),
                raw_content: truncate_raw(&raw),
                now,
            })?;
            return Ok(());
        }
    };

    let Some(sessions) = extract_session_index_entries(&parsed) else {
        store.record_quarantine(&QuarantineEntry {
            source_file: &path.display().to_string(),
            record_ref: "file",
            error_message: "Unsupported local-chat-session-index.json shape or version (expected legacy array or version 1 object)",
            raw_content: truncate_raw(&raw),
            now,
        })?;
        return Ok(());
    };

    for (idx, item) in sessions.iter().enumerate() {
        match conversation_from_legacy_json(item, now) {
            Ok((record, queued)) => {
                store.upsert_conversation(&record)?;
                for (q_idx, content) in queued.into_iter().enumerate() {
                    let req_id = format!("legacy-index-queue:{}:{q_idx}", record.id);
                    store.enqueue_message(&record.id, &req_id, &content, now)?;
                }
            }
            Err(reason) => {
                store.record_quarantine(&QuarantineEntry {
                    source_file: &path.display().to_string(),
                    record_ref: &format!("sessions[{idx}]"),
                    error_message: &reason,
                    raw_content: truncate_raw(&item.to_string()),
                    now,
                })?;
            }
        }
    }
    Ok(())
}

fn extract_session_index_entries(parsed: &Value) -> Option<&[Value]> {
    if let Value::Array(items) = parsed {
        return Some(items.as_slice());
    }
    if let Value::Object(map) = parsed {
        if map.get("version").and_then(Value::as_u64) == Some(1) {
            return map
                .get("sessions")
                .and_then(Value::as_array)
                .map(Vec::as_slice);
        }
    }
    None
}

fn import_catalogs(store: &LocalChatStore, data_dir: &Path, now: &str) -> Result<(), StoreError> {
    if !data_dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(data_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !name.starts_with("chat-catalog-")
            || !name.ends_with(".json")
            || name.ends_with(".expected.json")
        {
            continue;
        }
        if name == "chat-catalog-accounts.json" {
            import_sidecar_file(store, "accounts", &path, now)?;
        } else if name == "chat-catalog-ownership.json" {
            import_sidecar_file(store, "ownership", &path, now)?;
        } else {
            let scope = name
                .trim_start_matches("chat-catalog-")
                .trim_end_matches(".json");
            import_catalog_scope_file(store, scope, &path, now)?;
        }
    }
    Ok(())
}

fn import_sidecar_file(
    store: &LocalChatStore,
    kind: &str,
    path: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let raw = fs::read_to_string(path)?;
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => {
            for (k, v) in map {
                store.set_catalog_sidecar(kind, &k, &v, now)?;
            }
        }
        Ok(other) => {
            store.set_catalog_sidecar(kind, "default", &other, now)?;
        }
        Err(error) => {
            store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "file",
                error_message: &format!("Invalid JSON in catalog sidecar '{kind}': {error}"),
                raw_content: truncate_raw(&raw),
                now,
            })?;
        }
    }
    Ok(())
}

fn import_catalog_scope_file(
    store: &LocalChatStore,
    scope: &str,
    path: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let raw = fs::read_to_string(path)?;
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "file",
                error_message: &format!("Invalid JSON in catalog scope '{scope}': {error}"),
                raw_content: truncate_raw(&raw),
                now,
            })?;
            return Ok(());
        }
    };

    if let Some(projects) = parsed.get("projects").and_then(Value::as_object) {
        for (project_id, entries) in projects {
            let Some(entries_map) = entries.as_object() else {
                continue;
            };
            for (entity_key, record_val) in entries_map {
                let tombstone = record_val
                    .pointer("/remote/payload/deleted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                store.upsert_catalog_entry(&CatalogEntryRecord {
                    scope: scope.to_string(),
                    entity_key: entity_key.clone(),
                    project_id: project_id.clone(),
                    payload_json: record_val.clone(),
                    tombstone,
                    updated_at: now.to_string(),
                })?;
            }
        }
    }
    Ok(())
}

fn import_queues(store: &LocalChatStore, data_dir: &Path, now: &str) -> Result<(), StoreError> {
    let dir = data_dir.join("local-chat-queues");
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    entries.sort();

    for path in entries {
        import_queue_file(store, &path, now)?;
    }
    Ok(())
}

fn import_queue_file(store: &LocalChatStore, path: &Path, now: &str) -> Result<(), StoreError> {
    let raw = fs::read_to_string(path)?;
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            return store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "file",
                error_message: &format!("Corrupt legacy queue JSON: {error}"),
                raw_content: truncate_raw(&raw),
                now,
            });
        }
    };

    let expected_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (mut record, queued) = match conversation_from_legacy_json(&parsed, now) {
        Ok(pair) => pair,
        Err(reason) => {
            return store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "record",
                error_message: &format!("Corrupt legacy queue record: {reason}"),
                raw_content: truncate_raw(&raw),
                now,
            });
        }
    };

    if record.id != expected_stem || queued.is_empty() {
        return store.record_quarantine(&QuarantineEntry {
            source_file: &path.display().to_string(),
            record_ref: "record",
            error_message: &format!(
                "Legacy queue file mismatch (expected id '{}', found '{}', queued_count={})",
                expected_stem,
                record.id,
                queued.len()
            ),
            raw_content: truncate_raw(&raw),
            now,
        });
    }

    if store.get_conversation(&record.id)?.is_some() {
        store.set_queue_paused(&record.id, true, now)?;
    } else {
        record.queue_paused = true;
        store.upsert_conversation(&record)?;
    }
    for (idx, content) in queued.into_iter().enumerate() {
        let req_id = format!("legacy-queue:{}:{idx}", record.id);
        store.enqueue_message(&record.id, &req_id, &content, now)?;
    }
    Ok(())
}

fn import_acp_transcripts(
    store: &LocalChatStore,
    data_dir: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let dir = data_dir.join("acp-transcripts");
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    entries.sort();

    for path in entries {
        let Some(session_id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let raw = fs::read_to_string(&path)?;
        let messages: Vec<Value> = match serde_json::from_str(&raw) {
            Ok(list) => list,
            Err(error) => {
                store.record_quarantine(&QuarantineEntry {
                    source_file: &path.display().to_string(),
                    record_ref: "file",
                    error_message: &format!("Corrupt legacy ACP transcript JSON: {error}"),
                    raw_content: truncate_raw(&raw),
                    now,
                })?;
                continue;
            }
        };

        ensure_conversation_exists(store, session_id, "acp", now)?;
        store.with_conn(|conn| {
            let tx = conn.transaction()?;
            for (idx, payload) in messages.iter().enumerate() {
                let seq = i64::try_from(idx).unwrap_or(0);
                let encoded = serde_json::to_string(payload)?;
                tx.execute(
                    "INSERT OR IGNORE INTO acp_transcript_entries (
                        conversation_id, seq, payload_json, created_at
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![session_id, seq, encoded, now],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
    }
    Ok(())
}

fn import_annotations(
    store: &LocalChatStore,
    data_dir: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let dir = data_dir.join("local-chat-annotations");
    if !dir.is_dir() {
        return Ok(());
    }

    let mut jsonl_files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
        .collect();
    jsonl_files.sort();

    for path in jsonl_files {
        import_annotation_jsonl_file(store, &path, now)?;
    }

    import_annotation_records(store, &dir, now)?;
    Ok(())
}

fn import_annotation_jsonl_file(
    store: &LocalChatStore,
    path: &Path,
    now: &str,
) -> Result<(), StoreError> {
    let Some(session_id) = path.file_stem().and_then(|s| s.to_str()) else {
        return Ok(());
    };
    let deleted = path.with_extension("deleted").exists();
    let raw = fs::read_to_string(path)?;
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_no = idx + 1;
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(error) => {
                store.record_quarantine(&QuarantineEntry {
                    source_file: &path.display().to_string(),
                    record_ref: &format!("line:{line_no}"),
                    error_message: &format!("Corrupt annotation JSONL at line {line_no}: {error}"),
                    raw_content: truncate_raw(trimmed),
                    now,
                })?;
                continue;
            }
        };

        let tool_id = parsed
            .get("toolId")
            .or_else(|| parsed.get("tool_id"))
            .and_then(Value::as_str);
        let kind = parsed.get("kind").and_then(Value::as_str);
        let (Some(tool_id), Some(kind)) = (tool_id, kind) else {
            store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: &format!("line:{line_no}"),
                error_message: &format!(
                    "Annotation JSONL at line {line_no} is missing required 'toolId' or 'kind'"
                ),
                raw_content: truncate_raw(trimmed),
                now,
            })?;
            continue;
        };

        ensure_conversation_exists(store, session_id, "unknown", now)?;
        store.upsert_annotation(&AnnotationRecord {
            id: 0,
            conversation_id: session_id.to_string(),
            tool_id: tool_id.to_string(),
            kind: kind.to_string(),
            subject_json: parsed.get("subject").cloned(),
            payload_json: parsed,
            record_json: None,
            deleted,
            created_at: now.to_string(),
        })?;
    }
    Ok(())
}

fn import_annotation_records(
    store: &LocalChatStore,
    annotations_dir: &Path,
    now: &str,
) -> Result<(), StoreError> {
    if !annotations_dir.is_dir() {
        return Ok(());
    }
    let mut record_dirs: Vec<(String, PathBuf)> = fs::read_dir(annotations_dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().to_str()?.to_string();
            let session_id = name.strip_suffix(".records")?.to_string();
            Some((session_id, path))
        })
        .collect();
    record_dirs.sort_by(|a, b| a.0.cmp(&b.0));

    for (session_id, session_dir) in record_dirs {
        let deleted = annotations_dir
            .join(format!("{session_id}.deleted"))
            .exists();
        let mut header_files: Vec<(String, PathBuf)> = fs::read_dir(&session_dir)?
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                if !path.is_file() {
                    return None;
                }
                let name = entry.file_name().to_str()?.to_string();
                if name.ends_with(".pending") {
                    return None;
                }
                let key = name.strip_suffix(".header.json")?.to_string();
                Some((key, path))
            })
            .collect();
        header_files.sort_by(|a, b| a.0.cmp(&b.0));

        for (key, header_path) in header_files {
            let body_path = session_dir.join(format!("{key}.body.json"));
            import_annotation_record_pair(
                store,
                &RecordPairRef {
                    session_id: &session_id,
                    key: &key,
                    header_path: &header_path,
                    body_path: &body_path,
                    deleted,
                },
                now,
            )?;
        }
    }
    Ok(())
}

struct RecordPairRef<'a> {
    session_id: &'a str,
    key: &'a str,
    header_path: &'a Path,
    body_path: &'a Path,
    deleted: bool,
}

fn import_annotation_record_pair(
    store: &LocalChatStore,
    pair: &RecordPairRef<'_>,
    now: &str,
) -> Result<(), StoreError> {
    let header_raw = fs::read_to_string(pair.header_path)?;
    let header: Value = match serde_json::from_str(&header_raw) {
        Ok(value) => value,
        Err(error) => {
            return store.record_quarantine(&QuarantineEntry {
                source_file: &pair.header_path.display().to_string(),
                record_ref: "header",
                error_message: &format!("Corrupt worktree_history annotation header: {error}"),
                raw_content: truncate_raw(&header_raw),
                now,
            });
        }
    };

    let body: Option<Value> = if pair.body_path.is_file() {
        let body_raw = fs::read_to_string(pair.body_path)?;
        match serde_json::from_str(&body_raw) {
            Ok(value) => Some(value),
            Err(error) => {
                return store.record_quarantine(&QuarantineEntry {
                    source_file: &pair.body_path.display().to_string(),
                    record_ref: "body",
                    error_message: &format!("Corrupt worktree_history annotation body: {error}"),
                    raw_content: truncate_raw(&body_raw),
                    now,
                });
            }
        }
    } else {
        None
    };

    let tool_id = header
        .get("toolId")
        .or_else(|| header.get("tool_id"))
        .and_then(Value::as_str)
        .unwrap_or(pair.key);
    let kind = header
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("worktree_history");
    ensure_conversation_exists(store, pair.session_id, "unknown", now)?;
    store.upsert_annotation(&AnnotationRecord {
        id: 0,
        conversation_id: pair.session_id.to_string(),
        tool_id: tool_id.to_string(),
        kind: kind.to_string(),
        subject_json: header.get("subject").cloned(),
        payload_json: header,
        record_json: body,
        deleted: pair.deleted,
        created_at: now.to_string(),
    })
}

fn import_app_state(store: &LocalChatStore, data_dir: &Path, now: &str) -> Result<(), StoreError> {
    let path = data_dir.join("app-state.json");
    if !path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(&path)?;
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(map)) => {
            for (k, v) in map {
                store.set_app_state(&k, &v, now)?;
            }
        }
        Ok(other) => {
            store.set_app_state("root", &other, now)?;
        }
        Err(error) => {
            store.record_quarantine(&QuarantineEntry {
                source_file: &path.display().to_string(),
                record_ref: "file",
                error_message: &format!("Invalid JSON in app-state.json: {error}"),
                raw_content: truncate_raw(&raw),
                now,
            })?;
        }
    }
    Ok(())
}

fn ensure_conversation_exists(
    store: &LocalChatStore,
    id: &str,
    default_harness: &str,
    now: &str,
) -> Result<(), StoreError> {
    if store.get_conversation(id)?.is_none() {
        store.upsert_conversation(&ConversationRecord::new(id, default_harness, now))?;
    }
    Ok(())
}

fn conversation_from_legacy_json(
    value: &Value,
    now: &str,
) -> Result<(ConversationRecord, Vec<String>), String> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty string field 'id'".to_string())?;
    let harness = value
        .get("harness")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    let mut record = ConversationRecord::new(id, harness, now);
    apply_legacy_conversation_fields(&mut record, value);

    let queued = value
        .get("queuedMessages")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    Ok((record, queued))
}

fn apply_legacy_conversation_fields(record: &mut ConversationRecord, value: &Value) {
    record.model = get_opt_str(value, "model");
    record.working_dir = get_opt_str(value, "workingDir").or_else(|| get_opt_str(value, "cwd"));
    record.project_path = get_opt_str(value, "projectPath");
    record.provider_resume_id = get_opt_str(value, "providerResumeId")
        .or_else(|| get_opt_str(value, "resumeId"))
        .or_else(|| get_opt_str(value, "sessionId"));
    record.provider_parent_resume_id = get_opt_str(value, "providerParentResumeId");
    record.title = get_opt_str(value, "title");
    if let Some(lifecycle) = get_opt_str(value, "lifecycle") {
        record.lifecycle = lifecycle;
    }
    if let Some(status) = get_opt_str(value, "status") {
        record.status = status;
    }
    if let Some(activity) = get_opt_str(value, "activityStatus") {
        record.activity_status = activity;
    }
    record.message_count = value
        .get("messageCount")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    record.has_user_message = value
        .get("hasUserMessage")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    record.thread_total_tokens = value
        .get("threadTotalTokens")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok());
    record.parent_chat_id = get_opt_str(value, "parentChatId");
    record.catalog_metadata_json = catalog_metadata(value);
    record.association_json = value.get("association").cloned();
    record.discussion_binding_json = value.get("discussionBinding").cloned();
    record.gate_json = value.get("gate").cloned();
    record.steering_turn_ids_json = value.get("steeringTurnIds").cloned();
    if let Some(created_at) = get_opt_str(value, "createdAt") {
        record.created_at = created_at;
    }
    if let Some(updated_at) = get_opt_str(value, "updatedAt") {
        record.updated_at = updated_at;
    }
}

fn get_opt_str(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn truncate_raw(raw: &str) -> &str {
    if raw.len() <= MAX_QUARANTINE_RAW_BYTES {
        return raw;
    }
    let mut end = MAX_QUARANTINE_RAW_BYTES;
    while !raw.is_char_boundary(end) && end > 0 {
        end -= 1;
    }
    &raw[..end]
}

// A v1 database may have finished importing already. Recover only missing
// metadata from the immutable snapshot, without replaying queues or resumes.
fn backfill_catalog_metadata(store: &LocalChatStore, snapshot: &Path) -> Result<(), StoreError> {
    if snapshot.try_exists()? {
        for entry in fs::read_dir(snapshot)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let key = if name == "local-chat-session-index.json" {
                "sessions"
            } else if let Some(scope) = name
                .strip_prefix("chat-catalog-")
                .and_then(|s| s.strip_suffix(".json"))
            {
                if !matches!(scope, "accounts" | "ownership")
                    && !(scope.len() == 64 && scope.bytes().all(|c| c.is_ascii_hexdigit()))
                {
                    continue;
                }
                scope
            } else {
                continue;
            };
            if entry.file_type()?.is_file() && store.catalog_document(key)?.is_none() {
                if let Ok(value) = serde_json::from_slice(&fs::read(entry.path())?) {
                    store.save_catalog_document(key, &value)?;
                }
            }
        }
    }
    let path = snapshot.join("local-chat-session-index.json");
    if !path.try_exists()? {
        return Ok(());
    }
    let raw = fs::read(path)?;
    // Malformed legacy input was quarantined by ImportSessionIndex.
    let Ok(parsed) = serde_json::from_slice::<Value>(&raw) else {
        return Ok(());
    };
    for entry in extract_session_index_entries(&parsed).unwrap_or_default() {
        let (Some(id), Some(metadata)) = (entry["id"].as_str(), catalog_metadata(entry)) else {
            continue;
        };
        store.with_conn(|conn| {
            conn.execute(
                "UPDATE conversations SET catalog_metadata_json = ?1
                 WHERE id = ?2 AND catalog_metadata_json IS NULL",
                params![metadata.to_string(), id],
            )?;
            Ok(())
        })?;
    }
    Ok(())
}

pub(super) fn catalog_metadata(value: &Value) -> Option<Value> {
    let mut metadata = serde_json::Map::new();
    for key in [
        "label",
        "titleStatus",
        "titleConfidence",
        "titleUserMessageCount",
        "providerId",
        "selectedModelId",
        "selectedReasoningEffort",
        "selectedSpeedTier",
        "selectedPersonality",
        "permissionMode",
    ] {
        if let Some(field) = value.get(key) {
            metadata.insert(key.to_owned(), field.clone());
        }
    }
    (!metadata.is_empty()).then_some(Value::Object(metadata))
}
