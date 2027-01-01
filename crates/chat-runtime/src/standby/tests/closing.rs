//! What closing a chat's session leaves behind, on every harness.

use super::*;
use crate::store::LocalChatStore;

const KINDS: [LocalChatHarnessKind; 3] = [
    LocalChatHarnessKind::Claude,
    LocalChatHarnessKind::Codex,
    LocalChatHarnessKind::Acp,
];

fn chat(kind: LocalChatHarnessKind, id: &str, turn: Option<&str>) -> CreateLocalChatSessionInput {
    CreateLocalChatSessionInput {
        harness: kind,
        ..input("chat-1", id, "model-a", turn)
    }
}

async fn create(
    manager: &LocalChatSessionManager,
    input: CreateLocalChatSessionInput,
) -> Result<(), LocalChatSessionError> {
    manager
        .create_session_with_runtime(input, LocalChatRuntime::inert_for_tests())
        .await
}

/// A second chat works through a turn while the first one is closed.
async fn start_other_chat(manager: &LocalChatSessionManager, kind: LocalChatHarnessKind) {
    let other = CreateLocalChatSessionInput {
        chat_session_id: "other".into(),
        ..chat(kind, "other-0", Some("long task"))
    };
    create(manager, other).await.unwrap();
}

fn only(id: &str) -> BTreeSet<String> {
    BTreeSet::from([id.to_string()])
}

async fn assert_only_other_is_live(manager: &LocalChatSessionManager, provider: &Provider) {
    assert_eq!(provider.running(), only("other-0"));
    assert!(!manager.has_session("chat-1-0").await);
    let live: BTreeSet<_> = manager.live_chat_session_ids().await.into_iter().collect();
    assert_eq!(live, only("other"));
}

/// Closing an idle, streaming or queued session ends it alone. What waited
/// stays in the chat's queue, and reopening the chat repeats nothing.
#[tokio::test]
async fn closing_ends_the_session_and_keeps_its_queue_for_the_reopened_chat() {
    for kind in KINDS {
        for turns in [&[][..], &["first"], &["first", "second"]] {
            let dir = tempfile::tempdir().unwrap();
            let store = LocalChatStore::open(dir.path().join("chat.db")).unwrap();
            let provider = Provider::new(kind);
            let manager = manager(&provider).with_store(store.clone());
            start_other_chat(&manager, kind).await;
            create(&manager, chat(kind, "chat-1-0", None))
                .await
                .unwrap();
            for turn in turns {
                manager
                    .submit_turn("chat-1-0", *turn, *turn, LocalChatTurnSettings::default())
                    .await
                    .unwrap();
            }

            manager.close_session("chat-1-0").await.unwrap();
            assert_only_other_is_live(&manager, &provider).await;
            // A repeated close has nothing left to do.
            assert!(matches!(
                manager.close_session("chat-1-0").await,
                Err(LocalChatSessionError::SessionNotFound(_))
            ));
            provider.take_calls();

            create(&manager, chat(kind, "chat-1-1", None))
                .await
                .unwrap();
            manager.conversation_snapshot("chat-1-1").await.unwrap();
            assert!(provider
                .take_calls()
                .iter()
                .all(|call| !matches!(call, Call::Turn { .. })));
            let queued: Vec<_> = store
                .list_queued_messages("chat-1")
                .unwrap()
                .into_iter()
                .map(|row| row.request_id)
                .collect();
            assert_eq!(queued, turns.get(1..).unwrap_or_default(), "{kind:?}");
        }
    }
}

/// The provider has no session to close while it starts one, so whoever
/// started it ends it, and its first turn never runs.
#[tokio::test]
async fn closing_during_the_launch_ends_the_session_once_it_started() {
    for kind in KINDS {
        for stored in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let provider = Provider::new(kind);
            let mut manager = manager(&provider);
            if stored {
                let store = LocalChatStore::open(dir.path().join("chat.db")).unwrap();
                manager = manager.with_store(store);
            }
            let manager = Arc::new(manager);
            start_other_chat(&manager, kind).await;
            let (began, has_begun) = oneshot::channel();
            let (let_on, may_go_on) = oneshot::channel();
            *provider.held_start.lock().unwrap() = Some((began, may_go_on));
            let creating = tokio::spawn({
                let manager = Arc::clone(&manager);
                async move { create(&manager, chat(kind, "chat-1-0", Some("hello"))).await }
            });
            has_begun.await.unwrap();

            let _ = manager.close_session("chat-1-0").await;
            let_on.send(()).unwrap();

            let created = creating.await.unwrap();
            assert!(
                matches!(created, Err(LocalChatSessionError::StartFailed(_))),
                "{kind:?}: {created:?}"
            );
            assert_only_other_is_live(&manager, &provider).await;
            assert!(!provider.take_calls().contains(&Call::Turn {
                id: "chat-1-0".into(),
                content: "hello".into(),
            }));

            create(&manager, chat(kind, "chat-1-1", Some("hello")))
                .await
                .unwrap();
            assert!(manager.has_session("chat-1-1").await);
        }
    }
}

/// A standby closed as its chat takes it is not started again.
#[tokio::test]
async fn closing_a_chat_as_it_takes_its_standby_starts_no_other_session() {
    let provider = Provider::new(LocalChatHarnessKind::Claude);
    let manager = Arc::new(manager(&provider));
    let (began, has_begun) = oneshot::channel();
    let (let_on, may_go_on) = oneshot::channel();
    *provider.held_start.lock().unwrap() = Some((began, may_go_on));
    let early = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            manager
                .prewarm_session_with_runtime(
                    input("chat-1", "chat-1-0", "model-a", None),
                    LocalChatRuntime::inert_for_tests(),
                )
                .await
        }
    });
    has_begun.await.unwrap();
    let creating = tokio::spawn({
        let manager = Arc::clone(&manager);
        async move {
            create(
                &manager,
                input("chat-1", "chat-1-0", "model-a", Some("hello")),
            )
            .await
        }
    });
    tokio::time::timeout(Duration::from_secs(20), async {
        while manager.conversation_snapshot("chat-1-0").await.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the chat never took its standby");
    let _ = manager.close_session("chat-1-0").await;
    let_on.send(()).unwrap();
    early.await.unwrap().unwrap();

    assert!(creating.await.unwrap().is_err());
    manager.standbys_for_tests().settled().await;
    assert_eq!(provider.running(), BTreeSet::new());
    let starts = provider
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, Call::Start { .. }))
        .count();
    assert_eq!(starts, 1);
}

/// However often a chat is opened, used and closed, as many sessions run as
/// before it.
#[tokio::test]
async fn repeated_cycles_return_to_the_baseline() {
    for kind in KINDS {
        let provider = Provider::new(kind);
        let manager = manager(&provider);
        start_other_chat(&manager, kind).await;
        for cycle in 0..20 {
            let id = format!("cycle-{cycle}");
            create(&manager, chat(kind, &id, Some("hello")))
                .await
                .unwrap();
            assert_eq!(provider.running().len(), 2);
            manager.close_session(&id).await.unwrap();
            assert_only_other_is_live(&manager, &provider).await;
        }
    }
}
