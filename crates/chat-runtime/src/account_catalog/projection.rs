use super::*;
use std::collections::HashMap;

#[derive(Serialize, Deserialize)]
struct CatalogPayload {
    #[serde(default)]
    status: LocalChatActivityStatus,
    metadata: Summary,
    task_id: Option<String>,
    parent_chat_id: Option<String>,
    review_thread_id: Option<Uuid>,
    gate_execution_id: Option<String>,
    gate_task_run_id: Option<String>,
    #[serde(default, skip_deserializing)]
    classifications: Value,
    #[serde(default)]
    deleted: bool,
}

#[derive(Serialize, Deserialize)]
struct Summary {
    #[serde(flatten)]
    session: CatalogMetadata,
    #[serde(rename = "entityLevel", skip_serializing_if = "Option::is_none")]
    level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(flatten)]
    pr: Option<PullRequest>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct PullRequest {
    pr_host: String,
    pr_owner: String,
    pr_repo: String,
    pr_number: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatAssociation {
    ticket_id: Option<String>,
    ticket_title: Option<String>,
    entity_level: Option<String>,
    #[serde(flatten)]
    local: serde_json::Map<String, Value>,
}

/// A chat's linked PR as the GUI saves it on the association
/// (`stores/prLinks.ts`). Sacrum keeps its `host`, `owner`, `repo` and
/// `number` as `pr_<field>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkedPrRecord {
    host: String,
    owner: String,
    repo: String,
    number: u64,
    title: String,
    state: Option<String>,
    url: String,
}

/// The association's `pullRequest`: pinned to a worktree branch, or to none
/// for a chat synced from another machine. `pr: None` is an unlink.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrLinkRecord {
    worktree_path: Option<String>,
    branch: Option<String>,
    pr: Option<LinkedPrRecord>,
    changed_at: Option<String>,
}

impl ChatAssociation {
    fn path(&self) -> Option<&str> {
        self.local.get("worktreePath")?.as_str()
    }

    fn branch(&self) -> Option<&str> {
        self.local
            .get("prBranch")
            .and_then(Value::as_str)
            .or_else(|| self.local.get("branch")?.as_str())
    }

    fn linked_pr(&self) -> Option<LinkedPrRecord> {
        let link = PrLinkRecord::deserialize(self.local.get("pullRequest")?).ok()?;
        let current =
            link.worktree_path.as_deref() == self.path() && link.branch.as_deref() == self.branch();
        link.pr.filter(|pr| current && pr.number > 0)
    }

    fn sync_pr(&mut self, remote: Option<PullRequest>) {
        let local = self.linked_pr();
        let Some(remote) = remote.filter(PullRequest::valid) else {
            if local.is_some() {
                self.local.remove("pullRequest");
            }
            return;
        };
        if local.is_some_and(|pr| remote.matches(&pr)) {
            return;
        }

        let PullRequest {
            pr_host: host,
            pr_owner: owner,
            pr_repo: repo,
            pr_number: number,
        } = remote;
        let link = PrLinkRecord {
            worktree_path: self.path().map(str::to_owned),
            branch: self.branch().map(str::to_owned),
            pr: Some(LinkedPrRecord {
                url: format!("https://{host}/{owner}/{repo}/pull/{number}"),
                host,
                owner,
                repo,
                number,
                title: String::new(),
                state: None,
            }),
            changed_at: None,
        };
        self.local.insert("pullRequest".into(), json!(link));
    }
}

impl PullRequest {
    fn valid(&self) -> bool {
        self.pr_number > 0
            && !self.pr_host.is_empty()
            && !self.pr_owner.is_empty()
            && !self.pr_repo.is_empty()
    }

    fn matches(&self, local: &LinkedPrRecord) -> bool {
        self.pr_host == local.host
            && self.pr_number == local.number
            && self.pr_owner.eq_ignore_ascii_case(&local.owner)
            && self.pr_repo.eq_ignore_ascii_case(&local.repo)
    }
}

pub(crate) fn project_session(
    session: &LocalChatSessionIndexEntry,
    current: Option<&Record>,
) -> Value {
    let discussion = session.discussion_binding.as_ref();
    let local = session
        .association
        .as_ref()
        .filter(|_| discussion.is_none());
    let association = local
        .and_then(|value| ChatAssociation::deserialize(value).ok())
        .unwrap_or_default();
    let pr = association.linked_pr().map(|link| PullRequest {
        pr_host: link.host,
        pr_owner: link.owner,
        pr_repo: link.repo,
        pr_number: link.number,
    });
    let metadata = Summary {
        session: session.metadata.clone(),
        level: association.entity_level,
        kind: discussion.map(|_| "discussion".into()),
        pr,
    };

    json!(CatalogPayload {
        status: session.activity_status,
        metadata,
        task_id: association.ticket_id,
        parent_chat_id: discussion
            .map(|binding| &binding.parent_chat_id)
            .or(session.parent_chat_id.as_ref())
            .cloned(),
        review_thread_id: discussion.map(|binding| binding.review_thread_id),
        gate_execution_id: session.gate.as_ref().map(|g| g.execution_id.clone()),
        gate_task_run_id: session.gate.as_ref().map(|g| g.task_run_id.clone()),
        classifications: current
            .map_or_else(|| json!([]), |r| r.visible()["classifications"].clone()),
        deleted: false,
    })
}

pub(crate) fn hydrate_snapshot(
    catalog: &Catalog,
    project_id: &str,
    project_path: &str,
    sessions: &mut Vec<LocalChatSessionIndexEntry>,
) {
    let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
    for (position, session) in sessions.iter().enumerate() {
        positions
            .entry(session.id.clone())
            .or_default()
            .push(position);
    }

    let mut replaced: BTreeSet<usize> = BTreeSet::new();
    let mut hydrated_sessions = Vec::new();
    for (id, record) in catalog.records(project_id) {
        let EntityKey::Chat(chat) = id else {
            continue;
        };
        let current = positions.get(&chat.0).map_or(&[][..], Vec::as_slice);
        let previous = current.first().map(|position| &sessions[*position]);
        let sidecar = catalog.sidecars.get(&key(project_id, &chat.0));
        match hydrate_record(&chat.0, record, project_path, previous, sidecar) {
            Hydrated::Invalid => continue,
            Hydrated::Deleted => {}
            Hydrated::Session(session) => hydrated_sessions.push(*session),
        }
        replaced.extend(current);
    }

    let mut position = 0..;
    sessions.retain(|_| position.next().is_none_or(|at| !replaced.contains(&at)));
    sessions.append(&mut hydrated_sessions);
}

/// How a saved record appears in history, before Sacrum's answer hides any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatState {
    Listed = 0,
    Deleted = 1,
    /// Neither listed nor reported as excluded.
    Unreadable = 2,
}

pub(crate) struct ChatClass {
    pub state: ChatState,
    pub revision: u64,
    /// A discussion is only shown together with this chat.
    pub discussion_parent: Option<String>,
}

/// `None` when the catalog could not load this record or sidecar.
pub(crate) fn classify(
    chat_id: &str,
    record: &Value,
    sidecar: Option<&Value>,
) -> Option<ChatClass> {
    let record = Record::deserialize(record).ok()?;
    if let Some(sidecar) = sidecar {
        Sidecar::deserialize(sidecar).ok()?;
    }

    let (state, discussion_parent) = if record.tombstoned() {
        (ChatState::Deleted, None)
    } else {
        match hydrate_record(chat_id, &record, "", None, None) {
            Hydrated::Session(session) => (
                ChatState::Listed,
                session
                    .discussion_binding
                    .map(|binding| binding.parent_chat_id),
            ),
            Hydrated::Deleted => (ChatState::Deleted, None),
            Hydrated::Invalid => (ChatState::Unreadable, None),
        }
    };
    Some(ChatClass {
        state,
        revision: record.remote.revision,
        discussion_parent,
    })
}

pub(crate) enum Hydrated {
    Deleted,
    Session(Box<LocalChatSessionIndexEntry>),
    Invalid,
}

/// Visible summary of one catalog record. Local-only association and gate
/// details come from the previous visible session or the durable sidecar.
pub(crate) fn hydrate_record(
    chat_id: &str,
    record: &Record,
    project_path: &str,
    previous: Option<&LocalChatSessionIndexEntry>,
    sidecar: Option<&migration::Sidecar>,
) -> Hydrated {
    #[cfg(test)]
    crate::store::chat_visibility::read_stats::hydrated();
    if record.visible()["deleted"] == true {
        return Hydrated::Deleted;
    }
    let Ok(payload) = CatalogPayload::deserialize(record.visible()) else {
        return Hydrated::Invalid;
    };
    let discussion = payload.metadata.kind.as_deref() == Some("discussion");
    let (discussion_binding, association, gate) = if discussion {
        let (Some(parent_chat_id), Some(review_thread_id)) =
            (payload.parent_chat_id.clone(), payload.review_thread_id)
        else {
            return Hydrated::Invalid;
        };
        let worktree_path = previous
            .and_then(|s| s.discussion_binding.as_ref())
            .or_else(|| sidecar.and_then(|s| s.discussion.as_ref()))
            .and_then(|binding| binding.worktree_path.clone());
        (
            Some(LocalChatDiscussionBinding {
                worktree_path,
                parent_chat_id,
                review_thread_id,
            }),
            None,
            None,
        )
    } else {
        let local = previous
            .and_then(|s| s.association.as_ref())
            .filter(|v| v.is_object())
            .or_else(|| sidecar.and_then(|s| s.association.as_ref()));
        let gate = previous
            .and_then(|s| s.gate.as_ref())
            .or_else(|| sidecar.and_then(|s| s.gate.as_ref()));
        let mut association = hydrate_association(
            local,
            payload.task_id,
            payload.metadata.level,
            payload.metadata.pr,
        );
        forget_moved_checkout(&mut association, project_path, previous, sidecar);

        (None, Some(association), gate.cloned())
    };

    Hydrated::Session(Box::new(LocalChatSessionIndexEntry {
        id: chat_id.into(),
        metadata: payload.metadata.session,
        activity_status: payload.status,
        project_path: Some(project_path.into()),
        parent_chat_id: payload.parent_chat_id,
        steering_turn_ids: previous
            .and_then(|s| s.steering_turn_ids.as_ref())
            .or_else(|| sidecar.and_then(|s| s.steering_turn_ids.as_ref()))
            .cloned(),
        queued_messages: None,
        discussion_binding,
        association,
        gate,
    }))
}

/// A chat moved to another project keeps its task link but not the old
/// project's worktree, branch, or pending worktree and ticket requests.
fn forget_moved_checkout(
    association: &mut Value,
    project_path: &str,
    previous: Option<&LocalChatSessionIndexEntry>,
    sidecar: Option<&migration::Sidecar>,
) {
    let previous_path = previous
        .and_then(|session| session.project_path.as_deref())
        .or_else(|| sidecar.and_then(|local| local.project_path.as_deref()));
    if previous_path.is_none_or(|path| path == project_path) {
        return;
    }
    if let Some(fields) = association.as_object_mut() {
        fields.remove("selectedWorktree");
        fields.remove("repositoryRoot");
        fields.remove("freshProvider");
    }
    association["worktreePath"] = Value::Null;
    association["branch"] = Value::Null;
    association["defaultWorktree"] = json!(false);
    association["awaitingWorktree"] = Value::Null;
    association["awaitingTicket"] = Value::Null;
}

pub(crate) fn hydrate_association(
    local: Option<&Value>,
    ticket_id: Option<String>,
    level: Option<String>,
    pr: Option<PullRequest>,
) -> Value {
    let mut association = local
        .and_then(|value| ChatAssociation::deserialize(value).ok())
        .unwrap_or_else(|| ChatAssociation {
            local: serde_json::Map::from_iter([
                ("worktreePath".into(), Value::Null),
                ("branch".into(), Value::Null),
                ("lastProcessedAt".into(), Value::Null),
                ("processedAtCount".into(), json!(0)),
                ("awaitingWorktree".into(), Value::Null),
                ("recentWorktrees".into(), json!([])),
            ]),
            ..ChatAssociation::default()
        });
    association.ticket_id = ticket_id;
    association.ticket_title = None;
    association.entity_level = Some(level.unwrap_or_else(|| "ticket".into()));
    association.sync_pr(pr);
    json!(association)
}
