//! Transactional CRUD and multi-table operations for [`LocalChatStore`].

use rusqlite::{params, OptionalExtension, Row, TransactionBehavior};
use serde_json::Value;

use super::types::{
    AcpTranscriptEntry, AnnotationRecord, CatalogEntryRecord, ConversationRecord,
    PendingPermissionRecord, QuarantinedRecord, QueuedMessageRecord, StoreError, TurnAttemptRecord,
    TurnAttemptState, ValidationSummary,
};
use super::LocalChatStore;

/// Parameters for atomically dispatching the next queued message as a turn attempt.
pub struct DispatchQueuedTurn<'a> {
    pub conversation_id: &'a str,
    pub generation: u64,
    pub provider_turn_id: Option<&'a str>,
    pub transcript_payload: Option<&'a Value>,
    pub now: &'a str,
}

/// Parameters for atomically transitioning a turn attempt and appending a transcript entry.
pub struct TransitionWithTranscript<'a> {
    pub request_id: &'a str,
    pub next_state: TurnAttemptState,
    pub provider_turn_id: Option<&'a str>,
    pub error_message: Option<&'a str>,
    pub transcript_payload: Option<&'a Value>,
    pub now: &'a str,
}

/// Parameters for recording a quarantined legacy record.
pub struct QuarantineEntry<'a> {
    pub source_file: &'a str,
    pub record_ref: &'a str,
    pub error_message: &'a str,
    pub raw_content: &'a str,
    pub now: &'a str,
}

const UPSERT_CONVERSATION_SQL: &str = "
INSERT INTO conversations (
    id, harness, model, working_dir, project_path,
    provider_resume_id, provider_parent_resume_id, title,
    lifecycle, status, activity_status, message_count,
    has_user_message, thread_total_tokens, parent_chat_id,
    association_json, discussion_binding_json, gate_json,
    steering_turn_ids_json, queue_paused, deleted,
    created_at, updated_at, catalog_metadata_json
) VALUES (
    ?1, ?2, ?3, ?4, ?5,
    ?6, ?7, ?8,
    ?9, ?10, ?11, ?12,
    ?13, ?14, ?15,
    ?16, ?17, ?18,
    ?19, ?20, ?21,
    ?22, ?23, ?24
)
ON CONFLICT(id) DO UPDATE SET
    catalog_metadata_json = COALESCE(excluded.catalog_metadata_json, conversations.catalog_metadata_json),
    harness = excluded.harness,
    model = COALESCE(excluded.model, conversations.model),
    working_dir = COALESCE(excluded.working_dir, conversations.working_dir),
    project_path = COALESCE(excluded.project_path, conversations.project_path),
    provider_resume_id = COALESCE(excluded.provider_resume_id, conversations.provider_resume_id),
    provider_parent_resume_id = COALESCE(excluded.provider_parent_resume_id, conversations.provider_parent_resume_id),
    title = COALESCE(excluded.title, conversations.title),
    lifecycle = excluded.lifecycle,
    status = excluded.status,
    activity_status = excluded.activity_status,
    message_count = excluded.message_count,
    has_user_message = excluded.has_user_message,
    thread_total_tokens = COALESCE(excluded.thread_total_tokens, conversations.thread_total_tokens),
    parent_chat_id = COALESCE(excluded.parent_chat_id, conversations.parent_chat_id),
    association_json = COALESCE(excluded.association_json, conversations.association_json),
    discussion_binding_json = COALESCE(excluded.discussion_binding_json, conversations.discussion_binding_json),
    gate_json = COALESCE(excluded.gate_json, conversations.gate_json),
    steering_turn_ids_json = COALESCE(excluded.steering_turn_ids_json, conversations.steering_turn_ids_json),
    queue_paused = excluded.queue_paused,
    deleted = excluded.deleted,
    updated_at = excluded.updated_at";

impl LocalChatStore {
    /// Ensure a parent `conversations` row exists without overwriting existing
    /// metadata. Used when a live session starts so child rows (`turn_attempts`,
    /// `chat_queue_items`, `acp_transcript_entries`) satisfy foreign keys.
    pub fn ensure_conversation(
        &self,
        id: &str,
        harness: &str,
        now: &str,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO conversations (id, harness, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?3)",
                params![id, harness, now],
            )?;
            Ok(())
        })
    }

    /// Insert or update a conversation metadata row.
    pub fn upsert_conversation(&self, record: &ConversationRecord) -> Result<(), StoreError> {
        let association = encode_opt_json(&record.association_json)?;
        let discussion = encode_opt_json(&record.discussion_binding_json)?;
        let gate = encode_opt_json(&record.gate_json)?;
        let steering = encode_opt_json(&record.steering_turn_ids_json)?;

        self.with_conn(|conn| {
            conn.execute(
                UPSERT_CONVERSATION_SQL,
                params![
                    record.id,
                    record.harness,
                    record.model,
                    record.working_dir,
                    record.project_path,
                    record.provider_resume_id,
                    record.provider_parent_resume_id,
                    record.title,
                    record.lifecycle,
                    record.status,
                    record.activity_status,
                    record.message_count,
                    i64::from(record.has_user_message),
                    record.thread_total_tokens,
                    record.parent_chat_id,
                    association,
                    discussion,
                    gate,
                    steering,
                    i64::from(record.queue_paused),
                    i64::from(record.deleted),
                    record.created_at,
                    record.updated_at,
                    encode_opt_json(&record.catalog_metadata_json)?,
                ],
            )?;
            Ok(())
        })
    }

    /// Fetch a single conversation by ID.
    pub fn get_conversation(&self, id: &str) -> Result<Option<ConversationRecord>, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT id, harness, model, working_dir, project_path,
                        provider_resume_id, provider_parent_resume_id, title,
                        lifecycle, status, activity_status, message_count,
                        has_user_message, thread_total_tokens, parent_chat_id,
                        association_json, discussion_binding_json, gate_json,
                        steering_turn_ids_json, queue_paused, deleted,
                        created_at, updated_at, catalog_metadata_json
                 FROM conversations WHERE id = ?1",
                params![id],
                row_to_conversation,
            )
            .optional()
            .map_err(StoreError::from)
        })
    }

    /// List all conversations ordered by ID.
    pub fn list_conversations(&self) -> Result<Vec<ConversationRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, harness, model, working_dir, project_path,
                        provider_resume_id, provider_parent_resume_id, title,
                        lifecycle, status, activity_status, message_count,
                        has_user_message, thread_total_tokens, parent_chat_id,
                        association_json, discussion_binding_json, gate_json,
                        steering_turn_ids_json, queue_paused, deleted,
                        created_at, updated_at, catalog_metadata_json
                 FROM conversations ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], row_to_conversation)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Update the queue pause flag for a conversation.
    pub fn set_queue_paused(
        &self,
        conversation_id: &str,
        paused: bool,
        now: &str,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE conversations SET queue_paused = ?1, updated_at = ?2 WHERE id = ?3",
                params![i64::from(paused), now, conversation_id],
            )?;
            Ok(())
        })
    }

    /// Enqueue a message at the tail of a conversation's queue (idempotent by `request_id`).
    pub fn enqueue_message(
        &self,
        conversation_id: &str,
        request_id: &str,
        content: &str,
        now: &str,
    ) -> Result<QueuedMessageRecord, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(existing) = tx
                .query_row(
                    "SELECT id, conversation_id, position, request_id, content, created_at
                     FROM queued_messages WHERE request_id = ?1",
                    params![request_id],
                    row_to_queued_message,
                )
                .optional()?
            {
                tx.commit()?;
                return Ok(existing);
            }
            let already_attempted: bool = tx
                .query_row(
                    "SELECT 1 FROM turn_attempts WHERE request_id = ?1",
                    params![request_id],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if already_attempted {
                return Err(StoreError::InvalidInput(format!(
                    "request_id '{request_id}' has already been dispatched"
                )));
            }
            let next_pos: i64 = tx.query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM queued_messages WHERE conversation_id = ?1",
                params![conversation_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "INSERT INTO queued_messages (conversation_id, position, request_id, content, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![conversation_id, next_pos, request_id, content, now],
            )?;
            let id = tx.last_insert_rowid();
            tx.commit()?;
            Ok(QueuedMessageRecord {
                id,
                conversation_id: conversation_id.to_string(),
                position: next_pos,
                request_id: request_id.to_string(),
                content: content.to_string(),
                created_at: now.to_string(),
            })
        })
    }

    /// List queued messages for a conversation in FIFO `position` order.
    pub fn list_queued_messages(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<QueuedMessageRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, conversation_id, position, request_id, content, created_at
                 FROM queued_messages
                 WHERE conversation_id = ?1
                 ORDER BY position ASC",
            )?;
            let rows = stmt.query_map(params![conversation_id], row_to_queued_message)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Remove a single queued message by `request_id` without touching dispatched attempts.
    pub fn remove_queued_message(&self, request_id: &str) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            let deleted = conn.execute(
                "DELETE FROM queued_messages WHERE request_id = ?1",
                params![request_id],
            )?;
            Ok(deleted > 0)
        })
    }

    /// Atomically shift the head of `queued_messages`, record a `dispatched` turn
    /// attempt in `turn_attempts`, and optionally append an incremental ACP
    /// transcript entry in one SQLite `IMMEDIATE` transaction.
    ///
    /// Returns `Ok(None)` if the queue is empty.
    pub fn dispatch_next_queued_turn(
        &self,
        req: &DispatchQueuedTurn<'_>,
    ) -> Result<Option<(TurnAttemptRecord, Option<AcpTranscriptEntry>)>, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if is_queue_paused_in_tx(&tx, req.conversation_id)? {
                tx.commit()?;
                return Ok(None);
            }
            let Some(head) = tx
                .query_row(
                    "SELECT id, conversation_id, position, request_id, content, created_at
                     FROM queued_messages
                     WHERE conversation_id = ?1
                     ORDER BY position ASC
                     LIMIT 1",
                    params![req.conversation_id],
                    row_to_queued_message,
                )
                .optional()?
            else {
                tx.commit()?;
                return Ok(None);
            };

            tx.execute(
                "DELETE FROM queued_messages WHERE id = ?1",
                params![head.id],
            )?;
            let attempt = insert_dispatched_attempt_in_tx(&tx, &head, req)?;
            let transcript = match req.transcript_payload {
                Some(payload) => Some(insert_transcript_in_tx(
                    &tx,
                    req.conversation_id,
                    payload,
                    req.now,
                )?),
                None => None,
            };

            tx.commit()?;
            Ok(Some((attempt, transcript)))
        })
    }

    /// Atomically transition a turn attempt and optionally append an incremental
    /// ACP transcript entry in one SQLite `IMMEDIATE` transaction.
    pub fn transition_attempt_and_append_transcript(
        &self,
        req: &TransitionWithTranscript<'_>,
    ) -> Result<(TurnAttemptRecord, Option<AcpTranscriptEntry>), StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let existing = tx
                .query_row(
                    "SELECT request_id, conversation_id, generation, provider_turn_id,
                            prompt_text, state, error_message, created_at, updated_at
                     FROM turn_attempts WHERE request_id = ?1",
                    params![req.request_id],
                    row_to_turn_attempt,
                )
                .optional()?
                .ok_or_else(|| {
                    StoreError::InvalidInput(format!("turn attempt '{}' not found", req.request_id))
                })?;

            let provider_turn_id = req
                .provider_turn_id
                .map(str::to_string)
                .or(existing.provider_turn_id);
            let error_message = req
                .error_message
                .map(str::to_string)
                .or(existing.error_message);

            tx.execute(
                "UPDATE turn_attempts
                 SET state = ?1, provider_turn_id = ?2, error_message = ?3, updated_at = ?4
                 WHERE request_id = ?5",
                params![
                    req.next_state.as_str(),
                    provider_turn_id,
                    error_message,
                    req.now,
                    req.request_id,
                ],
            )?;

            let transcript = match req.transcript_payload {
                Some(payload) => Some(insert_transcript_in_tx(
                    &tx,
                    &existing.conversation_id,
                    payload,
                    req.now,
                )?),
                None => None,
            };

            tx.commit()?;
            Ok((
                TurnAttemptRecord {
                    request_id: existing.request_id,
                    conversation_id: existing.conversation_id,
                    generation: existing.generation,
                    provider_turn_id,
                    prompt_text: existing.prompt_text,
                    state: req.next_state,
                    error_message,
                    created_at: existing.created_at,
                    updated_at: req.now.to_string(),
                },
                transcript,
            ))
        })
    }

    /// List all turn attempts for a conversation in creation order.
    pub fn list_turn_attempts(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<TurnAttemptRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT request_id, conversation_id, generation, provider_turn_id,
                        prompt_text, state, error_message, created_at, updated_at
                 FROM turn_attempts
                 WHERE conversation_id = ?1
                 ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map(params![conversation_id], row_to_turn_attempt)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Append a single incremental ACP transcript entry with monotonic `seq`.
    pub fn append_acp_transcript_entry(
        &self,
        conversation_id: &str,
        payload: &Value,
        now: &str,
    ) -> Result<AcpTranscriptEntry, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let entry = insert_transcript_in_tx(&tx, conversation_id, payload, now)?;
            tx.commit()?;
            Ok(entry)
        })
    }

    /// List ACP transcript entries for a conversation in `seq` order.
    pub fn list_acp_transcript(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<AcpTranscriptEntry>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, conversation_id, seq, payload_json, created_at
                 FROM acp_transcript_entries
                 WHERE conversation_id = ?1
                 ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![conversation_id], row_to_transcript_entry)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Insert or update a pending permission request.
    pub fn upsert_pending_permission(
        &self,
        record: &PendingPermissionRecord,
    ) -> Result<(), StoreError> {
        let payload = serde_json::to_string(&record.payload_json)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO pending_permissions (
                    permission_id, conversation_id, generation, turn_id,
                    payload_json, status, created_at, resolved_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(permission_id) DO UPDATE SET
                    status = excluded.status,
                    resolved_at = excluded.resolved_at",
                params![
                    record.permission_id,
                    record.conversation_id,
                    record.generation,
                    record.turn_id,
                    payload,
                    record.status,
                    record.created_at,
                    record.resolved_at,
                ],
            )?;
            Ok(())
        })
    }

    /// List pending permissions for a conversation.
    pub fn list_pending_permissions(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<PendingPermissionRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT permission_id, conversation_id, generation, turn_id,
                        payload_json, status, created_at, resolved_at
                 FROM pending_permissions
                 WHERE conversation_id = ?1
                 ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map(params![conversation_id], row_to_permission)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Insert or update an annotation or worktree history record.
    pub fn upsert_annotation(&self, record: &AnnotationRecord) -> Result<(), StoreError> {
        let subject = encode_opt_json(&record.subject_json)?;
        let payload = serde_json::to_string(&record.payload_json)?;
        let record_json = encode_opt_json(&record.record_json)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO annotations (
                    conversation_id, tool_id, kind, subject_json,
                    payload_json, record_json, deleted, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(conversation_id, tool_id, kind) DO UPDATE SET
                    subject_json = COALESCE(excluded.subject_json, annotations.subject_json),
                    payload_json = excluded.payload_json,
                    record_json = COALESCE(excluded.record_json, annotations.record_json),
                    deleted = excluded.deleted,
                    created_at = excluded.created_at",
                params![
                    record.conversation_id,
                    record.tool_id,
                    record.kind,
                    subject,
                    payload,
                    record_json,
                    i64::from(record.deleted),
                    record.created_at,
                ],
            )?;
            Ok(())
        })
    }

    /// List all annotations for a conversation.
    pub fn list_annotations(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<AnnotationRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, conversation_id, tool_id, kind, subject_json,
                        payload_json, record_json, deleted, created_at
                 FROM annotations
                 WHERE conversation_id = ?1
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![conversation_id], row_to_annotation)?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Upsert a catalog outbox entry.
    pub fn upsert_catalog_entry(&self, record: &CatalogEntryRecord) -> Result<(), StoreError> {
        let payload = serde_json::to_string(&record.payload_json)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO catalog_outbox (
                    scope, entity_key, project_id, payload_json, tombstone, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(scope, entity_key) DO UPDATE SET
                    project_id = excluded.project_id,
                    payload_json = excluded.payload_json,
                    tombstone = excluded.tombstone,
                    updated_at = excluded.updated_at",
                params![
                    record.scope,
                    record.entity_key,
                    record.project_id,
                    payload,
                    i64::from(record.tombstone),
                    record.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    /// List all pending catalog outbox entries for `scope` ordered by `updated_at`, `entity_key`.
    pub fn list_catalog_entries(&self, scope: &str) -> Result<Vec<CatalogEntryRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT scope, entity_key, project_id, payload_json, tombstone, updated_at
                 FROM catalog_outbox
                 WHERE scope = ?1
                 ORDER BY updated_at ASC, entity_key ASC",
            )?;
            let rows = stmt.query_map(params![scope], |row| {
                let payload_str: String = row.get(3)?;
                let payload_json =
                    serde_json::from_str(&payload_str).unwrap_or(serde_json::Value::Null);
                Ok(CatalogEntryRecord {
                    scope: row.get(0)?,
                    entity_key: row.get(1)?,
                    project_id: row.get(2)?,
                    payload_json,
                    tombstone: row.get::<_, i64>(4)? != 0,
                    updated_at: row.get(5)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Remove a delivered catalog outbox entry for `(scope, entity_key)`.
    pub fn delete_catalog_entry(&self, scope: &str, entity_key: &str) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM catalog_outbox WHERE scope = ?1 AND entity_key = ?2",
                params![scope, entity_key],
            )?;
            Ok(())
        })
    }

    /// Set a catalog sidecar key/value (`accounts`, `ownership`, etc.).
    pub fn set_catalog_sidecar(
        &self,
        kind: &str,
        key: &str,
        value: &Value,
        now: &str,
    ) -> Result<(), StoreError> {
        let encoded = serde_json::to_string(value)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO catalog_sidecars (kind, sidecar_key, value_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(kind, sidecar_key) DO UPDATE SET
                    value_json = excluded.value_json,
                    updated_at = excluded.updated_at",
                params![kind, key, encoded, now],
            )?;
            Ok(())
        })
    }

    /// List all catalog sidecar entries of a given `kind`.
    pub fn list_catalog_sidecars(&self, kind: &str) -> Result<Vec<(String, Value)>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT sidecar_key, value_json
                 FROM catalog_sidecars
                 WHERE kind = ?1
                 ORDER BY sidecar_key ASC",
            )?;
            let rows = stmt.query_map(params![kind], |row| {
                let key: String = row.get(0)?;
                let raw: String = row.get(1)?;
                let value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                Ok((key, value))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Set a chat-related app-state value.
    pub fn set_app_state(&self, key: &str, value: &Value, now: &str) -> Result<(), StoreError> {
        let encoded = serde_json::to_string(value)?;
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO app_state (state_key, value_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(state_key) DO UPDATE SET
                    value_json = excluded.value_json,
                    updated_at = excluded.updated_at",
                params![key, encoded, now],
            )?;
            Ok(())
        })
    }

    /// Read a chat-related app-state value.
    pub fn get_app_state(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.with_conn(|conn| {
            let raw: Option<String> = conn
                .query_row(
                    "SELECT value_json FROM app_state WHERE state_key = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()?;
            match raw {
                Some(text) => Ok(Some(serde_json::from_str(&text)?)),
                None => Ok(None),
            }
        })
    }

    /// Record a quarantined corrupt legacy record (idempotent by `(source_file, record_ref)`).
    pub fn record_quarantine(&self, entry: &QuarantineEntry<'_>) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO quarantined_records (
                    source_file, record_ref, error_message, raw_content, quarantined_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(source_file, record_ref) DO UPDATE SET
                    error_message = excluded.error_message,
                    raw_content = excluded.raw_content,
                    quarantined_at = excluded.quarantined_at",
                params![
                    entry.source_file,
                    entry.record_ref,
                    entry.error_message,
                    entry.raw_content,
                    entry.now,
                ],
            )?;
            Ok(())
        })
    }

    /// List all quarantined legacy records.
    pub fn list_quarantined_records(&self) -> Result<Vec<QuarantinedRecord>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, source_file, record_ref, error_message, raw_content, quarantined_at
                 FROM quarantined_records
                 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(QuarantinedRecord {
                    id: row.get(0)?,
                    source_file: row.get(1)?,
                    record_ref: row.get(2)?,
                    error_message: row.get(3)?,
                    raw_content: row.get(4)?,
                    quarantined_at: row.get(5)?,
                })
            })?;
            let mut result = Vec::new();
            for row in rows {
                result.push(row?);
            }
            Ok(result)
        })
    }

    /// Delete the annotations that imports took over from the retired turn history.
    pub fn delete_retired_annotations(&self) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            for kind in crate::annotations::RETIRED_KINDS {
                conn.execute("DELETE FROM annotations WHERE kind = ?1", [kind])?;
            }
            Ok(())
        })
    }

    /// Compute aggregate validation counts across all tables.
    pub fn validation_summary(&self) -> Result<ValidationSummary, StoreError> {
        self.with_conn(|conn| {
            Ok(ValidationSummary {
                conversation_count: count_query(conn, "SELECT COUNT(*) FROM conversations")?,
                queued_message_count: count_query(conn, "SELECT COUNT(*) FROM queued_messages")?,
                acp_transcript_entry_count: count_query(
                    conn,
                    "SELECT COUNT(*) FROM acp_transcript_entries",
                )?,
                annotation_count: count_query(conn, "SELECT COUNT(*) FROM annotations")?,
                task_association_count: count_query(
                    conn,
                    "SELECT COUNT(*) FROM conversations WHERE association_json IS NOT NULL",
                )?,
                catalog_entry_count: count_query(conn, "SELECT COUNT(*) FROM catalog_outbox")?,
                quarantined_count: count_query(conn, "SELECT COUNT(*) FROM quarantined_records")?,
            })
        })
    }
}

fn is_queue_paused_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
) -> Result<bool, StoreError> {
    let paused = tx
        .query_row(
            "SELECT queue_paused FROM conversations WHERE id = ?1",
            params![conversation_id],
            |row| Ok(row.get::<_, i64>(0)? != 0),
        )
        .optional()?
        .unwrap_or(false);
    Ok(paused)
}

fn insert_dispatched_attempt_in_tx(
    tx: &rusqlite::Transaction<'_>,
    head: &QueuedMessageRecord,
    req: &DispatchQueuedTurn<'_>,
) -> Result<TurnAttemptRecord, StoreError> {
    tx.execute(
        "INSERT INTO turn_attempts (
            request_id, conversation_id, generation, provider_turn_id,
            prompt_text, state, error_message, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, 'dispatched', NULL, ?6, ?6)",
        params![
            head.request_id,
            req.conversation_id,
            req.generation,
            req.provider_turn_id,
            head.content,
            req.now,
        ],
    )?;
    Ok(TurnAttemptRecord {
        request_id: head.request_id.clone(),
        conversation_id: req.conversation_id.to_string(),
        generation: req.generation,
        provider_turn_id: req.provider_turn_id.map(str::to_string),
        prompt_text: head.content.clone(),
        state: TurnAttemptState::Dispatched,
        error_message: None,
        created_at: req.now.to_string(),
        updated_at: req.now.to_string(),
    })
}

fn insert_transcript_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    payload: &Value,
    now: &str,
) -> Result<AcpTranscriptEntry, StoreError> {
    let next_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), -1) + 1 FROM acp_transcript_entries WHERE conversation_id = ?1",
        params![conversation_id],
        |row| row.get(0),
    )?;
    let encoded = serde_json::to_string(payload)?;
    tx.execute(
        "INSERT INTO acp_transcript_entries (conversation_id, seq, payload_json, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![conversation_id, next_seq, encoded, now],
    )?;
    Ok(AcpTranscriptEntry {
        id: tx.last_insert_rowid(),
        conversation_id: conversation_id.to_string(),
        seq: next_seq,
        payload_json: payload.clone(),
        created_at: now.to_string(),
    })
}

fn count_query(conn: &rusqlite::Connection, sql: &str) -> Result<usize, StoreError> {
    let count: i64 = conn.query_row(sql, [], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

fn encode_opt_json(value: &Option<Value>) -> Result<Option<String>, StoreError> {
    value
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(StoreError::from)
}

fn decode_opt_json(raw: Option<String>) -> rusqlite::Result<Option<Value>> {
    match raw {
        Some(text) => serde_json::from_str(&text).map(Some).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }),
        None => Ok(None),
    }
}

fn decode_json(raw: String) -> rusqlite::Result<Value> {
    serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn row_to_conversation(row: &Row<'_>) -> rusqlite::Result<ConversationRecord> {
    Ok(ConversationRecord {
        id: row.get(0)?,
        harness: row.get(1)?,
        model: row.get(2)?,
        working_dir: row.get(3)?,
        project_path: row.get(4)?,
        provider_resume_id: row.get(5)?,
        provider_parent_resume_id: row.get(6)?,
        title: row.get(7)?,
        lifecycle: row.get(8)?,
        status: row.get(9)?,
        activity_status: row.get(10)?,
        message_count: row.get(11)?,
        has_user_message: row.get::<_, i64>(12)? != 0,
        thread_total_tokens: row.get(13)?,
        parent_chat_id: row.get(14)?,
        association_json: decode_opt_json(row.get(15)?)?,
        discussion_binding_json: decode_opt_json(row.get(16)?)?,
        gate_json: decode_opt_json(row.get(17)?)?,
        steering_turn_ids_json: decode_opt_json(row.get(18)?)?,
        queue_paused: row.get::<_, i64>(19)? != 0,
        deleted: row.get::<_, i64>(20)? != 0,
        created_at: row.get(21)?,
        updated_at: row.get(22)?,
        catalog_metadata_json: decode_opt_json(row.get(23)?)?,
    })
}

fn row_to_queued_message(row: &Row<'_>) -> rusqlite::Result<QueuedMessageRecord> {
    Ok(QueuedMessageRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        position: row.get(2)?,
        request_id: row.get(3)?,
        content: row.get(4)?,
        created_at: row.get(5)?,
    })
}

fn row_to_turn_attempt(row: &Row<'_>) -> rusqlite::Result<TurnAttemptRecord> {
    let raw_state: String = row.get(5)?;
    let state = TurnAttemptState::parse(&raw_state).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(TurnAttemptRecord {
        request_id: row.get(0)?,
        conversation_id: row.get(1)?,
        generation: row.get(2)?,
        provider_turn_id: row.get(3)?,
        prompt_text: row.get(4)?,
        state,
        error_message: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn row_to_transcript_entry(row: &Row<'_>) -> rusqlite::Result<AcpTranscriptEntry> {
    let raw: String = row.get(3)?;
    Ok(AcpTranscriptEntry {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        seq: row.get(2)?,
        payload_json: decode_json(raw)?,
        created_at: row.get(4)?,
    })
}

fn row_to_permission(row: &Row<'_>) -> rusqlite::Result<PendingPermissionRecord> {
    let raw: String = row.get(4)?;
    Ok(PendingPermissionRecord {
        permission_id: row.get(0)?,
        conversation_id: row.get(1)?,
        generation: row.get(2)?,
        turn_id: row.get(3)?,
        payload_json: decode_json(raw)?,
        status: row.get(5)?,
        created_at: row.get(6)?,
        resolved_at: row.get(7)?,
    })
}

fn row_to_annotation(row: &Row<'_>) -> rusqlite::Result<AnnotationRecord> {
    let payload_raw: String = row.get(5)?;
    Ok(AnnotationRecord {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        tool_id: row.get(2)?,
        kind: row.get(3)?,
        subject_json: decode_opt_json(row.get(4)?)?,
        payload_json: decode_json(payload_raw)?,
        record_json: decode_opt_json(row.get(6)?)?,
        deleted: row.get::<_, i64>(7)? != 0,
        created_at: row.get(8)?,
    })
}
