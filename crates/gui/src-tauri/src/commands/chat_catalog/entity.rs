//! Typed catalog identity, revision reconciliation, and wire operations.

use super::{delivery, error, Catalog, CommandError};
use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use vertebrae_sacrum_client::GraphqlClient;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ChatId(pub(super) String);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ThreadId(pub(super) Uuid);

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum EntityKey {
    Chat(ChatId),
    Thread(ThreadId),
}

impl EntityKey {
    pub(super) fn chat(id: impl Into<String>) -> Self {
        Self::Chat(ChatId(id.into()))
    }

    pub(super) fn kind(&self) -> EntityKind {
        match self {
            Self::Chat(_) => EntityKind::Chat,
            Self::Thread(_) => EntityKind::Thread,
        }
    }
}

impl std::fmt::Display for EntityKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Chat(id) => id.0.fmt(f),
            Self::Thread(id) => id.0.fmt(f),
        }
    }
}

impl Serialize for EntityKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{}:{self}", self.kind().storage_prefix()))
    }
}

impl<'de> Deserialize<'de> for EntityKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        let (kind, id) = encoded
            .split_once(':')
            .ok_or_else(|| de::Error::custom("missing catalog entity kind"))?;
        match kind {
            "chat" => Ok(Self::chat(id)),
            "thread" => Uuid::parse_str(id)
                .map(|id| Self::Thread(ThreadId(id)))
                .map_err(de::Error::custom),
            _ => Err(de::Error::custom("unknown catalog entity kind")),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub(super) id: EntityKey,
    pub(super) revision: u64,
    pub(super) payload: Value,
}

#[must_use]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Mutation {
    Unchanged,
    Changed,
}

impl Mutation {
    pub(super) fn is_changed(self) -> bool {
        matches!(self, Self::Changed)
    }

    pub(super) fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Changed, _) | (_, Self::Changed) => Self::Changed,
            (Self::Unchanged, Self::Unchanged) => Self::Unchanged,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RejectionCode {
    InvalidPayload,
    NotFound,
}

impl RejectionCode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidPayload => "invalid_payload",
            Self::NotFound => "not_found",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PendingOrigin {
    LocalEdit,
    LegacyImport,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum DeliveryStatus {
    Queued,
    Conflicted,
    Rejected(RejectionCode),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Outbox {
    /// No pending local intent. Retains the last mutation ID so v3 disk
    /// round-trips remain deterministic.
    Synced { last_mutation_id: String },
    Pending {
        desired: Value,
        mutation_id: String,
        origin: PendingOrigin,
        status: DeliveryStatus,
    },
}

impl Default for Outbox {
    fn default() -> Self {
        Self::Synced {
            last_mutation_id: Uuid::new_v4().to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Remote {
    pub(super) revision: u64,
    pub(super) payload: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Record {
    pub(super) remote: Remote,
    pub(super) outbox: Outbox,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireRecord {
    remote: Remote,
    desired: Option<Value>,
    mutation_id: String,
    #[serde(default)]
    conflicted: bool,
    #[serde(default)]
    import_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rejection_code: Option<RejectionCode>,
}

impl Serialize for Record {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire = match &self.outbox {
            Outbox::Synced { last_mutation_id } => WireRecord {
                remote: self.remote.clone(),
                desired: None,
                mutation_id: last_mutation_id.clone(),
                conflicted: false,
                import_only: false,
                rejection_code: None,
            },
            Outbox::Pending {
                desired,
                mutation_id,
                origin,
                status,
            } => WireRecord {
                remote: self.remote.clone(),
                desired: Some(desired.clone()),
                mutation_id: mutation_id.clone(),
                conflicted: matches!(status, DeliveryStatus::Conflicted),
                import_only: matches!(origin, PendingOrigin::LegacyImport),
                rejection_code: match status {
                    DeliveryStatus::Rejected(code) => Some(*code),
                    DeliveryStatus::Queued | DeliveryStatus::Conflicted => None,
                },
            },
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Record {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = WireRecord::deserialize(deserializer)?;
        let outbox = match wire.desired {
            None => Outbox::Synced {
                last_mutation_id: wire.mutation_id,
            },
            Some(desired) => {
                let status = if let Some(code) = wire.rejection_code {
                    DeliveryStatus::Rejected(code)
                } else if wire.conflicted {
                    DeliveryStatus::Conflicted
                } else {
                    DeliveryStatus::Queued
                };
                let origin = if wire.import_only {
                    PendingOrigin::LegacyImport
                } else {
                    PendingOrigin::LocalEdit
                };
                Outbox::Pending {
                    desired,
                    mutation_id: wire.mutation_id,
                    origin,
                    status,
                }
            }
        };
        Ok(Self {
            remote: wire.remote,
            outbox,
        })
    }
}

impl Record {
    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) fn from_wire_parts(
        remote: Remote,
        desired: Option<Value>,
        mutation_id: String,
        conflicted: bool,
        import_only: bool,
        rejection_code: Option<RejectionCode>,
    ) -> Self {
        let outbox = match desired {
            None => Outbox::Synced {
                last_mutation_id: mutation_id,
            },
            Some(desired) => {
                let status = if let Some(code) = rejection_code {
                    DeliveryStatus::Rejected(code)
                } else if conflicted {
                    DeliveryStatus::Conflicted
                } else {
                    DeliveryStatus::Queued
                };
                let origin = if import_only {
                    PendingOrigin::LegacyImport
                } else {
                    PendingOrigin::LocalEdit
                };
                Outbox::Pending {
                    desired,
                    mutation_id,
                    origin,
                    status,
                }
            }
        };
        Self { remote, outbox }
    }

    pub(super) fn visible(&self) -> &Value {
        self.desired().unwrap_or(&self.remote.payload)
    }

    pub(super) fn desired(&self) -> Option<&Value> {
        match &self.outbox {
            Outbox::Synced { .. } => None,
            Outbox::Pending { desired, .. } => Some(desired),
        }
    }

    pub(super) fn is_pending(&self) -> bool {
        matches!(self.outbox, Outbox::Pending { .. })
    }

    pub(super) fn is_conflicted(&self) -> bool {
        matches!(
            self.outbox,
            Outbox::Pending {
                status: DeliveryStatus::Conflicted,
                ..
            }
        )
    }

    pub(super) fn is_import_only(&self) -> bool {
        matches!(
            self.outbox,
            Outbox::Pending {
                origin: PendingOrigin::LegacyImport,
                ..
            }
        )
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub(super) fn rejection_code(&self) -> Option<RejectionCode> {
        match self.outbox {
            Outbox::Pending {
                status: DeliveryStatus::Rejected(code),
                ..
            } => Some(code),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn mutation_id(&self) -> &str {
        match &self.outbox {
            Outbox::Synced { last_mutation_id } => last_mutation_id,
            Outbox::Pending { mutation_id, .. } => mutation_id,
        }
    }

    pub(super) fn tombstoned(&self) -> bool {
        self.remote.payload["deleted"] == true || self.visible()["deleted"] == true
    }

    pub(super) fn clear_intent(&mut self) {
        if let Outbox::Pending { mutation_id, .. } = &mut self.outbox {
            let last_mutation_id = std::mem::take(mutation_id);
            self.outbox = Outbox::Synced { last_mutation_id };
        }
    }

    pub(super) fn mark_conflicted(&mut self, rotate_mutation_id: bool) {
        if let Outbox::Pending {
            mutation_id,
            status,
            ..
        } = &mut self.outbox
        {
            *status = DeliveryStatus::Conflicted;
            if rotate_mutation_id {
                *mutation_id = Uuid::new_v4().to_string();
            }
        }
    }

    pub(super) fn mark_rejected(&mut self, code: RejectionCode) {
        if let Outbox::Pending { status, .. } = &mut self.outbox {
            *status = DeliveryStatus::Rejected(code);
        }
    }

    pub(super) fn clear_rejection(&mut self) -> Mutation {
        if let Outbox::Pending { status, .. } = &mut self.outbox {
            if matches!(status, DeliveryStatus::Rejected(_)) {
                *status = DeliveryStatus::Queued;
                return Mutation::Changed;
            }
        }
        Mutation::Unchanged
    }

    pub(super) fn set_origin(&mut self, next: PendingOrigin) -> Mutation {
        if let Outbox::Pending { origin, .. } = &mut self.outbox {
            if *origin != next {
                *origin = next;
                return Mutation::Changed;
            }
        }
        Mutation::Unchanged
    }
}

pub(super) fn enqueue(
    catalog: &mut Catalog,
    project: &str,
    chat: &str,
    payload: Value,
) -> Mutation {
    enqueue_entity(catalog, project, &EntityKey::chat(chat), payload)
}

pub(super) fn enqueue_entity(
    catalog: &mut Catalog,
    project: &str,
    id: &EntityKey,
    payload: Value,
) -> Mutation {
    if delivery::parent_deleted(catalog, project, id, &payload) {
        return Mutation::Unchanged;
    }

    if catalog
        .record(project, id)
        .is_some_and(|record| record.tombstoned() || record.visible() == &payload)
    {
        return Mutation::Unchanged;
    }

    let record = catalog.upsert(project, id);
    record.outbox = Outbox::Pending {
        desired: payload,
        mutation_id: Uuid::new_v4().to_string(),
        origin: PendingOrigin::LocalEdit,
        status: DeliveryStatus::Queued,
    };
    Mutation::Changed
}

#[derive(Clone, Copy)]
pub(super) enum MergeSource {
    Observed,
    Acknowledged,
}

pub(super) fn merge(catalog: &mut Catalog, project: &str, entry: Entry) -> Mutation {
    merge_entry(catalog, project, entry, MergeSource::Observed)
}

impl Catalog {
    /// The other project holding this chat at the highest revision. Owned, so
    /// the caller can relocate the chat while holding the answer.
    pub(super) fn other_chat_owner(&self, project: &str, id: &EntityKey) -> Option<(String, u64)> {
        if !matches!(id, EntityKey::Chat(_)) {
            return None;
        }

        self.projects
            .iter()
            .filter(|(candidate, _)| candidate.as_str() != project)
            .filter_map(|(candidate, records)| {
                let record = records.get(id)?;
                Some((candidate.as_str(), record.remote.revision))
            })
            .max_by_key(|(_, revision)| *revision)
            .map(|(owner, revision)| (owner.to_owned(), revision))
    }

    fn relocate_chat(&mut self, from: &str, to: &str, chat: &ChatId) {
        let id = EntityKey::Chat(chat.clone());
        let Some(mut record) = self
            .projects
            .get_mut(from)
            .and_then(|rows| rows.remove(&id))
        else {
            return;
        };

        if record.is_import_only() {
            record.clear_intent();
        } else if record.is_pending() {
            record.mark_conflicted(true);
        }
        *self.upsert(to, &id) = record;

        let old = super::key(from, &chat.0);
        let new = super::key(to, &chat.0);
        if let Some(sidecar) = self.sidecars.remove(&old) {
            self.sidecars.insert(new.clone(), sidecar);
        }
        if let Some(inventory) = self.annotations.remove(&old) {
            self.annotations.insert(new.clone(), inventory);
        }

        self.migration.pending.remove(&old);
        if self.migration.verified.remove(&old) {
            self.migration.verified.insert(new);
        }
        for project in [from, to] {
            if let Some(ids) = self.history_exclusions.get_mut(project) {
                ids.retain(|id| id != &chat.0);
            }
        }
    }
}

/// Ignore stale rows and duplicate revisions. A physical delete can arrive
/// with the revision of its last live row and still supersedes that row.
pub(super) fn merge_entry(
    catalog: &mut Catalog,
    project: &str,
    entry: Entry,
    source: MergeSource,
) -> Mutation {
    let key = entry.id;
    let deleted = entry.payload["deleted"] == true;
    if entry.revision == 0 {
        return Mutation::Unchanged;
    }
    if let Some(record) = catalog.record(project, &key) {
        let was_deleted = record.remote.payload["deleted"] == true;
        if entry.revision < record.remote.revision || (was_deleted && !deleted) {
            return Mutation::Unchanged;
        }
    } else if let EntityKey::Chat(chat) = &key {
        if let Some((owner, revision)) = catalog.other_chat_owner(project, &key) {
            if revision >= entry.revision {
                return Mutation::Unchanged;
            }

            catalog.relocate_chat(&owner, project, chat);
        }
    }

    let record = catalog.upsert(project, &key);
    let was_deleted = record.remote.payload["deleted"] == true;
    let should_update = entry.revision > record.remote.revision
        || (entry.revision == record.remote.revision && deleted && !was_deleted);

    let matches_intent = record.desired() == Some(&entry.payload);
    let clears_intent = record.is_pending()
        && (if should_update {
            matches!(source, MergeSource::Acknowledged)
                || deleted
                || record.is_import_only()
                || matches_intent
        } else {
            record.remote.payload == entry.payload
                && (matches!(source, MergeSource::Acknowledged) || matches_intent)
        });
    if clears_intent {
        record.clear_intent();
    }
    if should_update {
        record.remote = Remote {
            revision: entry.revision,
            payload: entry.payload,
        };
    }
    if should_update && deleted && !was_deleted {
        delivery::discard_children(catalog, project, &key);
    }
    if should_update || clears_intent {
        Mutation::Changed
    } else {
        Mutation::Unchanged
    }
}

#[derive(Clone, Copy)]
pub(super) enum EntityKind {
    Chat,
    Thread,
}

impl EntityKind {
    fn storage_prefix(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Thread => "thread",
        }
    }

    pub(super) fn key(self, raw: String) -> Result<EntityKey, CommandError> {
        match self {
            Self::Chat => Ok(EntityKey::chat(raw)),
            Self::Thread => Uuid::parse_str(&raw)
                .map(|uuid| EntityKey::Thread(ThreadId(uuid)))
                .map_err(|_| error()),
        }
    }

    pub(super) fn mutation_operation(self) -> &'static str {
        match self {
            Self::Chat => "PutChatCatalog",
            Self::Thread => "PutReviewThread",
        }
    }

    pub(super) fn mutation(self) -> &'static str {
        match self {
            Self::Chat => "putChatCatalog",
            Self::Thread => "putReviewThread",
        }
    }

    pub(super) fn field(self) -> &'static str {
        match self {
            Self::Chat => "chatId",
            Self::Thread => "threadId",
        }
    }

    pub(super) fn scalar(self) -> &'static str {
        match self {
            Self::Chat => "String",
            Self::Thread => "Uuid4",
        }
    }

    fn query(self) -> &'static str {
        match self {
            Self::Chat => "chatCatalog",
            Self::Thread => "reviewThreads",
        }
    }

    fn snapshot_query(self, include_completed: bool) -> &'static str {
        match self {
            Self::Chat if !include_completed => concat!(
                "query ChatCatalog($p:Uuid4!,$m:Uuid4!,$after:String){",
                "chatCatalog(projectId:$p,installationId:$m,after:$after,limit:100,includeCompleted:false){",
                "entries{id:chatId revision payload} nextCursor}}"
            ),
            Self::Chat => concat!(
                "query ChatCatalog($p:Uuid4!,$m:Uuid4!,$after:String){",
                "chatCatalog(projectId:$p,installationId:$m,after:$after,limit:100,includeCompleted:true){",
                "entries{id:chatId revision payload} nextCursor}}"
            ),
            Self::Thread => concat!(
                "query ReviewThreads($p:Uuid4!,$m:Uuid4!,$after:Uuid4){",
                "reviewThreads(projectId:$p,installationId:$m,after:$after,limit:100){",
                "entries{id:threadId revision payload} nextCursor}}"
            ),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct WireEntry {
    #[serde(rename = "projectId")]
    pub(super) project: Option<String>,
    #[serde(alias = "chatId", alias = "threadId")]
    pub(super) id: String,
    pub(super) revision: u64,
    pub(super) payload: Value,
}

impl WireEntry {
    pub(super) fn into_entry(self, kind: EntityKind) -> Result<Entry, CommandError> {
        Ok(Entry {
            id: kind.key(self.id)?,
            revision: self.revision,
            payload: self.payload,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    entries: Vec<WireEntry>,
    next_cursor: Option<String>,
}

pub(super) async fn fetch_snapshot(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    kind: EntityKind,
) -> Result<BTreeMap<EntityKey, Entry>, CommandError> {
    fetch_pages(client, project, machine, kind, true).await
}

pub(super) async fn fetch_pages(
    client: &GraphqlClient,
    project: &str,
    machine: &str,
    kind: EntityKind,
    include_completed: bool,
) -> Result<BTreeMap<EntityKey, Entry>, CommandError> {
    let mut snapshot = BTreeMap::new();
    let mut seen_cursors = BTreeSet::new();
    let mut after: Option<String> = None;
    let query = kind.snapshot_query(include_completed);

    loop {
        let page: Page = client
            .execute(
                query,
                json!({"p": project, "m": machine, "after": after}),
                kind.query(),
            )
            .await
            .map_err(|_| error())?;

        for entry in page.entries {
            let entry = entry.into_entry(kind)?;
            if snapshot.insert(entry.id.clone(), entry).is_some() {
                return Err(error());
            }
        }

        let Some(cursor) = page.next_cursor else {
            return Ok(snapshot);
        };
        if !seen_cursors.insert(cursor.clone()) {
            return Err(error());
        }
        after = Some(cursor);
    }
}
