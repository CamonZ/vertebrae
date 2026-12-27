use super::*;
use vertebrae_sacrum_client::SacrumConfig;
use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

#[test]
fn thread_ipc_uses_camel_case_and_maps_explicit_nulls_to_sacrum() {
    let ipc = json!({
        "parentChatId": "chat",
        "path": "file.rs",
        "side": "LEFT",
        "homeKind": "tool_call",
        "toolUseId": "tool-call",
        "originalCommitId": "abc",
        "originalBlobId": "def",
        "originalStartLine": 1,
        "originalLine": 2,
        "startLine": null,
        "line": null,
        "status": "outdated",
        "outdatedNoted": true,
        "originKind": "local",
        "originRef": null,
        "links": [{"kind": "context", "threadId": "PRRT_a", "commentId": null}],
    });

    let input: ReviewThreadInput = serde_json::from_value(ipc.clone()).unwrap();
    let wire = input.into_wire();

    assert_eq!(
        wire,
        json!({
            "parent_chat_id": "chat",
            "path": "file.rs",
            "side": "LEFT",
            "home_kind": "tool_call",
            "tool_use_id": "tool-call",
            "original_commit_id": "abc",
            "original_blob_id": "def",
            "original_start_line": 1,
            "original_line": 2,
            "start_line": null,
            "line": null,
            "status": "outdated",
            "outdated_noted": true,
            "origin_kind": "local",
            "origin_ref": null,
            "links": [{"kind": "context", "thread_id": "PRRT_a", "comment_id": null}],
            "deleted": false,
        })
    );

    let decoded: ReviewThreadInput = serde_json::from_value(wire).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), ipc);
}

#[test]
fn edits_only_live_thread_positions_and_notes() {
    let anchor = ReviewThreadInput {
        parent_chat_id: "parent".into(),
        path: "file.rs".into(),
        side: ReviewThreadSide::Right,
        home_kind: ReviewThreadHome::Worktree,
        tool_use_id: None,
        original_commit_id: "commit".into(),
        original_blob_id: "blob".into(),
        original_start_line: 1,
        original_line: 2,
        start_line: Some(1),
        line: Some(2),
        status: ReviewThreadStatus::Open,
        outdated_noted: false,
        origin_kind: ReviewThreadOrigin::Local,
        origin_ref: None,
        links: Vec::new(),
    };
    let position = |start_line, line| ReviewThreadUpdate::Position {
        position: ReviewThreadPosition {
            status: ReviewThreadStatus::Open,
            start_line,
            line,
        },
    };
    let mut record = Record::default();
    record.remote.payload = anchor.clone().into_wire();
    assert!(
        edit_review_thread(Some(&record), position(Some(1), Some(2)))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        edit_review_thread(None, ReviewThreadUpdate::OutdatedNote)
            .unwrap_err()
            .message,
        "Review thread was not found."
    );
    assert_eq!(
        edit_review_thread(Some(&record), ReviewThreadUpdate::Anchor { anchor })
            .unwrap_err()
            .message,
        "The captured review anchor is immutable."
    );

    record.remote.payload = edit_review_thread(Some(&record), ReviewThreadUpdate::OutdatedNote)
        .unwrap()
        .unwrap();
    assert!(
        edit_review_thread(Some(&record), ReviewThreadUpdate::OutdatedNote)
            .unwrap()
            .is_none()
    );
    let moved = edit_review_thread(Some(&record), position(Some(4), Some(5)))
        .unwrap()
        .unwrap();
    assert_eq!(moved["start_line"], 4);
    assert_eq!(moved["line"], 5);
    assert_eq!(moved["original_start_line"], 1);
    assert_eq!(moved["outdated_noted"], true);

    let id = Uuid::new_v4();
    let mut catalog = Catalog::default();
    *catalog.upsert("project", &EntityKey::Thread(ThreadId(id))) = record.clone();
    assert!(thread_views(&catalog, "project")[&id]
        .checkout_path
        .is_none());
    catalog
        .anchor_checkouts
        .entry("project".into())
        .or_default()
        .insert(id, "/checkout".into());
    assert_eq!(
        thread_views(&catalog, "project")[&id]
            .checkout_path
            .as_deref(),
        Some("/checkout")
    );

    let before = thread_changes(&catalog, "project");
    assert_eq!(
        shared_thread_notification(&before, &catalog, "project", id),
        Some(before.visible.get(&id).cloned())
    );
    catalog
        .upsert("project", &EntityKey::Thread(ThreadId(id)))
        .remote
        .payload["deleted"] = json!(true);
    assert_eq!(
        shared_thread_notification(&before, &catalog, "project", id),
        None
    );
    let after = thread_changes(&catalog, "project");
    assert_eq!(
        shared_thread_notification(&after, &catalog, "project", id),
        Some(None)
    );

    // Links join a discussion and GitHub threads without moving either:
    // each is kept once, removal takes only that link, and every ID is a
    // GitHub node ID. A tool call's discussion takes links too.
    let context = ReviewThreadLink::context("PRRT_kwDOAbc".into());
    let posted = ReviewThreadLink {
        kind: ReviewThreadLinkKind::Posted,
        thread_id: "PRRT_kwDOAbc".into(),
        comment_id: Some("PRRC_kwDOAbc".into()),
    };
    let add = |links: Vec<ReviewThreadLink>| ReviewThreadUpdate::AddLinks { links };
    let linked = edit_review_thread(Some(&record), add(vec![posted.clone(), context.clone()]))
        .unwrap()
        .unwrap();
    assert_eq!(
        linked["links"],
        json!([
            {"kind": "posted", "thread_id": "PRRT_kwDOAbc", "comment_id": "PRRC_kwDOAbc"},
            {"kind": "context", "thread_id": "PRRT_kwDOAbc", "comment_id": null},
        ])
    );
    assert_eq!(linked["origin_ref"], Value::Null);
    assert_eq!(linked["original_blob_id"], "blob");
    let mut linked_record = record.clone();
    linked_record.remote.payload = linked;
    assert!(
        edit_review_thread(Some(&linked_record), add(vec![context.clone()]))
            .unwrap()
            .is_none()
    );
    let unlinked = edit_review_thread(
        Some(&linked_record),
        ReviewThreadUpdate::RemoveLink {
            link: context.clone(),
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(unlinked["links"].as_array().unwrap().len(), 1);
    assert_eq!(unlinked["links"][0]["kind"], "posted");
    assert!(edit_review_thread(
        Some(&record),
        ReviewThreadUpdate::RemoveLink {
            link: context.clone()
        }
    )
    .unwrap()
    .is_none());
    let invalid = ReviewThreadLink::context("not a node id".into());
    assert!(edit_review_thread(Some(&record), add(vec![invalid])).is_err());
    let bad_comment = ReviewThreadLink {
        comment_id: Some("github-thread:PRRC".into()),
        ..posted
    };
    assert!(edit_review_thread(Some(&record), add(vec![bad_comment])).is_err());
    let mut tool_record = record.clone();
    tool_record.remote.payload["home_kind"] = json!("tool_call");
    assert!(edit_review_thread(Some(&tool_record), add(vec![context]))
        .unwrap()
        .is_some());

    record.remote.payload["deleted"] = json!(true);
    assert_eq!(
        edit_review_thread(Some(&record), ReviewThreadUpdate::OutdatedNote)
            .unwrap_err()
            .message,
        "Review thread has been deleted."
    );
    record.remote.payload = json!({});
    assert_eq!(
        edit_review_thread(Some(&record), ReviewThreadUpdate::OutdatedNote)
            .unwrap_err()
            .message,
        "The saved review thread is corrupt."
    );
}

#[test]
fn cdc_deduplication_follows_the_cache_and_is_bounded_to_one_observer() {
    let key = ("/test-catalog".into(), "project".into(), Uuid::new_v4());
    let mut observed = RecentThreadRevisions::default();
    assert!(observed.apply(key.clone(), 2, Some(2), || Ok(())).unwrap());
    assert!(!observed
        .apply(key.clone(), 2, Some(2), || panic!(
            "duplicate must not merge"
        ))
        .unwrap());
    assert!(!observed
        .apply(key.clone(), 1, Some(2), || panic!(
            "stale event must not merge"
        ))
        .unwrap());
    assert!(observed.apply(key.clone(), 2, None, || Ok(())).unwrap());
    assert!(observed.apply(key.clone(), 2, Some(1), || Ok(())).unwrap());
    assert!(RecentThreadRevisions::default()
        .apply(key, 2, Some(2), || Ok(()))
        .unwrap());
    for revision in 0..RECENT_THREAD_REVISIONS as u64 {
        let key = ("/test-catalog".into(), "project".into(), Uuid::new_v4());
        assert!(observed.apply(key, revision, None, || Ok(())).unwrap());
    }
    assert_eq!(observed.0.len(), RECENT_THREAD_REVISIONS);
}

#[test]
fn replayed_cdc_recreates_a_reset_catalog_in_the_same_observer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(crate::account_catalog::TEST_DOCUMENT);
    let id = Uuid::new_v4();
    let entity = EntityKey::Thread(ThreadId(id));
    let key = (path.clone(), "project".into(), id);
    let mut observed = RecentThreadRevisions::default();

    for (iteration, expected) in [true, false, true].into_iter().enumerate() {
        if iteration == 2 {
            save(&path, &Catalog::default()).unwrap();
        }
        let mut store = DurableCatalog::load(path.clone()).unwrap();
        let revision = store
            .catalog()
            .record("project", &entity)
            .map(|record| record.remote.revision);
        let applied = observed
            .apply(key.clone(), 2, revision, || {
                apply_entry(
                    &mut store,
                    "project",
                    Entry {
                        id: entity.clone(),
                        revision: 2,
                        payload: json!({"deleted": true}),
                    },
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(applied, expected);
        assert_eq!(
            load(&path)
                .unwrap()
                .record("project", &entity)
                .unwrap()
                .remote
                .revision,
            2
        );
    }
}

#[tokio::test]
async fn only_an_acknowledged_tombstone_releases_an_anchor() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let project_directory = tempfile::tempdir().unwrap();
    let other_repo = git2::Repository::init(project_directory.path()).unwrap();
    let id = Uuid::new_v4();
    let name = format!("refs/vertebrae/threads/{id}");
    let blob = repo.blob(b"selected\n").unwrap();
    repo.reference(&name, blob, false, "fixture anchor")
        .unwrap();

    other_repo
        .reference(
            &name,
            other_repo.blob(b"other repository").unwrap(),
            false,
            "fixture",
        )
        .unwrap();
    let mut catalog = Catalog::default();
    let key = EntityKey::Thread(ThreadId(id));
    catalog
        .anchor_repositories
        .entry("project".into())
        .or_default()
        .insert(id, repo.commondir().to_path_buf());
    catalog
        .anchor_checkouts
        .entry("project".into())
        .or_default()
        .insert(id, "/linked-checkout".into());
    let catalog_path = project_directory
        .path()
        .join(crate::account_catalog::TEST_DOCUMENT);
    let _ = enqueue_entity(&mut catalog, "project", &key, json!({"deleted": true}));
    save(&catalog_path, &catalog).unwrap();
    let mut store = DurableCatalog::load(catalog_path.clone()).unwrap();
    recover_anchor_cleanup(&mut store, "project").await;
    assert_eq!(repo.refname_to_id(&name).unwrap(), blob);

    let mut catalog = storage::decode(&storage::encode(store.catalog()).unwrap()).unwrap();
    assert_eq!(catalog.anchor_checkouts["project"][&id], "/linked-checkout");
    catalog.upsert("project", &key).remote.payload = json!({"deleted": true});
    save(&catalog_path, &catalog).unwrap();
    let mut store = DurableCatalog::load(catalog_path.clone()).unwrap();
    recover_anchor_cleanup(&mut store, "project").await;
    assert!(repo.find_reference(&name).is_err());
    assert!(other_repo.find_reference(&name).is_ok());
    let saved = load(&catalog_path).unwrap();
    assert!(saved.anchor_repositories.is_empty());
    assert!(saved.anchor_checkouts.is_empty());
}

#[tokio::test]
async fn recovery_restores_paginated_threads_and_ignores_stale_or_duplicate_events() {
    let live = Uuid::new_v4();
    let deleted = Uuid::new_v4();
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .respond_with(move |request: &wiremock::Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let query = body["query"].as_str().unwrap();
            if query.contains("chatCatalog(") {
                return ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"chatCatalog": {"entries": [], "nextCursor": null}}
                }));
            }

            assert!(query.contains("reviewThreads(") && query.contains("$after:Uuid4"));
            let (id, cursor, deleted) = match body["variables"]["after"].as_str() {
                None => (live, Some(live), false),
                Some(cursor) if cursor == live.to_string() => (deleted, None, true),
                _ => panic!("unexpected reviewThreads cursor"),
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "data": {"reviewThreads": {"entries": [{
                    "threadId": id,
                    "revision": 2,
                    "payload": {"parent_chat_id": "parent", "deleted": deleted}
                }], "nextCursor": cursor}}
            }))
        })
        .expect(3)
        .mount(&server)
        .await;

    let client = GraphqlClient::new(SacrumConfig {
        base_url: server.uri(),
        api_token: "fixture".into(),
        project_id: "project".into(),
    });
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(crate::account_catalog::TEST_DOCUMENT);
    let mut store = DurableCatalog::load(path.clone()).unwrap();

    exchange(&client, "project", "machine", &mut store)
        .await
        .unwrap();

    let mut recovered = DurableCatalog::load(path.clone()).unwrap();
    let live = EntityKey::Thread(ThreadId(live));
    let deleted = EntityKey::Thread(ThreadId(deleted));
    assert_eq!(
        recovered
            .catalog()
            .record("project", &live)
            .unwrap()
            .remote
            .revision,
        2
    );
    assert!(recovered
        .catalog()
        .record("project", &deleted)
        .unwrap()
        .tombstoned());

    let before = crate::account_catalog::transport_read(&path)
        .unwrap()
        .unwrap();
    for (id, revision) in [(live.clone(), 1), (live, 2), (deleted.clone(), 3)] {
        assert!(!apply_entry(
            &mut recovered,
            "project",
            Entry {
                id,
                revision,
                payload: json!({"parent_chat_id": "parent", "deleted": false, "path": "stale"}),
            },
        )
        .unwrap());
    }
    assert_eq!(
        crate::account_catalog::transport_read(&path)
            .unwrap()
            .unwrap(),
        before
    );

    let _ = recovered
        .apply(|catalog| enqueue_entity(catalog, "project", &deleted, json!({"deleted": false})));
    assert!(recovered
        .catalog()
        .record("project", &deleted)
        .unwrap()
        .desired()
        .is_none());
}

fn linked_anchor(links: Vec<ReviewThreadLink>) -> ReviewThreadInput {
    ReviewThreadInput {
        parent_chat_id: "parent".into(),
        path: "file.rs".into(),
        side: ReviewThreadSide::Right,
        home_kind: ReviewThreadHome::Worktree,
        tool_use_id: None,
        original_commit_id: "commit".into(),
        original_blob_id: "blob".into(),
        original_start_line: 1,
        original_line: 2,
        start_line: Some(1),
        line: Some(2),
        status: ReviewThreadStatus::Open,
        outdated_noted: false,
        origin_kind: ReviewThreadOrigin::Local,
        origin_ref: None,
        links,
    }
}

fn stored_links(payload: &Value) -> Vec<ReviewThreadLink> {
    serde_json::from_value(payload["links"].clone()).unwrap()
}

/// Whichever command writes them (a new anchor, added links, a removed
/// link), the catalog's links are each valid and kept once, in first-seen
/// order; a refused write changes nothing; removing takes exactly that
/// link, comment included.
#[hegel::test(test_cases = 300)]
fn every_link_write_keeps_the_same_invariants(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let push_unique = |model: &mut Vec<ReviewThreadLink>, link: ReviewThreadLink| {
        if !model.contains(&link) {
            model.push(link);
        }
    };
    let first: Vec<(ReviewThreadLink, bool)> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
        .map(|_| draw_link(&tc))
        .collect();
    let mut model = Vec::new();
    let created = edit_review_thread(
        None,
        ReviewThreadUpdate::Anchor {
            anchor: linked_anchor(first.iter().map(|(link, _)| link.clone()).collect()),
        },
    );
    if first.iter().all(|(_, valid)| *valid) {
        first
            .into_iter()
            .for_each(|(link, _)| push_unique(&mut model, link));
    } else {
        assert!(created.is_err());
        model.clear();
    }
    let mut record = Record::default();
    record.remote.payload = match created {
        Ok(payload) => payload.unwrap(),
        Err(_) => linked_anchor(Vec::new()).into_wire(),
    };
    assert_eq!(stored_links(&record.remote.payload), model);

    for _ in 0..tc.draw(gs::integers::<usize>().max_value(6)) {
        let before = model.clone();
        let answer = if tc.draw(gs::booleans()) {
            let added: Vec<_> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
                .map(|_| draw_link(&tc))
                .collect();
            let answer = edit_review_thread(
                Some(&record),
                ReviewThreadUpdate::AddLinks {
                    links: added.iter().map(|(link, _)| link.clone()).collect(),
                },
            );
            if added.iter().all(|(_, valid)| *valid) {
                added
                    .into_iter()
                    .for_each(|(link, _)| push_unique(&mut model, link));
            } else {
                assert!(answer.is_err());
            }
            answer
        } else {
            let (link, _) = draw_link(&tc);
            let answer = edit_review_thread(
                Some(&record),
                ReviewThreadUpdate::RemoveLink { link: link.clone() },
            );
            model.retain(|kept| *kept != link);
            answer
        };
        match answer {
            Ok(Some(payload)) => {
                assert_ne!(model, before);
                record.remote.payload = payload;
            }
            Ok(None) | Err(_) => assert_eq!(model, before),
        }
        assert_eq!(stored_links(&record.remote.payload), model);
    }
}

#[test]
fn links_are_refused_beyond_what_sacrum_keeps_and_name_their_fault() {
    let posted = |n: usize| ReviewThreadLink {
        kind: ReviewThreadLinkKind::Posted,
        thread_id: "PRRT_a".into(),
        comment_id: Some(format!("PRRC_{n}")),
    };
    let full: Vec<_> = (0..MAX_REVIEW_THREAD_LINKS).map(posted).collect();
    let mut record = Record::default();
    record.remote.payload = edit_review_thread(
        None,
        ReviewThreadUpdate::Anchor {
            anchor: linked_anchor(full),
        },
    )
    .unwrap()
    .unwrap();
    let add = |link| ReviewThreadUpdate::AddLinks { links: vec![link] };
    assert_eq!(
        edit_review_thread(Some(&record), add(posted(MAX_REVIEW_THREAD_LINKS)))
            .unwrap_err()
            .message,
        ReviewThreadLinkError::TooMany.message()
    );
    assert!(edit_review_thread(Some(&record), add(posted(0)))
        .unwrap()
        .is_none());
    let context_comment = ReviewThreadLink {
        kind: ReviewThreadLinkKind::Context,
        ..posted(0)
    };
    assert_eq!(
        edit_review_thread(Some(&record), add(context_comment))
            .unwrap_err()
            .message,
        ReviewThreadLinkError::CommentOnContext.message()
    );
    let bad_comment = ReviewThreadLink {
        comment_id: Some("not a node".into()),
        ..posted(0)
    };
    assert_eq!(
        edit_review_thread(Some(&record), add(bad_comment))
            .unwrap_err()
            .message,
        ReviewThreadLinkError::InvalidNodeId.message()
    );
}

/// A rebase replaces exactly the captured anchor and its position, and
/// clears the outdated note so a later outside change is noted again; it
/// applies only to a live thread still anchored on the blob it moved from.
#[hegel::test(test_cases = 200)]
fn a_rebase_moves_only_the_anchor_it_started_from(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let line = |tc: &hegel::TestCase| tc.draw(gs::integers::<u32>().min_value(1).max_value(50));
    let range = |tc: &hegel::TestCase| {
        let start_line = line(tc);
        ReviewLineRange {
            start_line,
            line: start_line + tc.draw(gs::integers::<u32>().max_value(5)),
        }
    };
    let mut stored = linked_anchor(vec![ReviewThreadLink::context("PRRT_kwDOA".into())]);
    stored.status = ReviewThreadStatus::Outdated;
    stored.start_line = None;
    stored.line = None;
    stored.outdated_noted = true;
    let mut record = Record::default();
    record.remote.payload = stored.clone().into_wire();
    let deleted = tc.draw(gs::booleans());
    if deleted {
        record.remote.payload["deleted"] = json!(true);
    }
    let same_blob = tc.draw(gs::booleans());
    let rebase = AnchorRebase {
        from_blob: if same_blob { "blob" } else { "other" }.into(),
        commit: "head".into(),
        blob: "edited".into(),
        range: range(&tc),
        position: tc.draw(gs::booleans()).then(|| range(&tc)),
    };

    let rebased = rebase_anchor(Some(&record), &rebase);
    assert!(rebase_anchor(None, &rebase).is_none());
    if deleted || !same_blob {
        assert!(rebased.is_none());
        return;
    }
    let rebased: ReviewThreadInput = serde_json::from_value(rebased.unwrap()).unwrap();
    assert_eq!(
        rebased,
        ReviewThreadInput {
            original_commit_id: "head".into(),
            original_blob_id: "edited".into(),
            original_start_line: rebase.range.start_line,
            original_line: rebase.range.line,
            start_line: rebase.position.map(|position| position.start_line),
            line: rebase.position.map(|position| position.line),
            status: if rebase.position.is_some() {
                ReviewThreadStatus::Open
            } else {
                ReviewThreadStatus::Outdated
            },
            outdated_noted: false,
            ..stored
        }
    );
}
