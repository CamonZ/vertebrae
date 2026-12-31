#![allow(clippy::expect_used)]
use std::fs;
use tempfile::tempdir;
use vertebrae_chat_runtime::store::{LEGACY_INSTALLATION_ID_FILENAME, LocalChatStore};
use vertebrae_daemon::LocalHost;

#[test]
fn boot_imports_once_and_preserves_legacy_chat() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let root = dir.path();
    let files = [
        (
            "local-chat-session-index.json",
            r#"{"version":1,"sessions":[{"id":"chat","harness":"acp","providerResumeId":"resume","association":{"taskId":"ticket"}},
            {"id":"selected","harness":"codex","association":{"selectedWorktree":"/repo/wt","branch":"feature"},
            "providerId":"custom","selectedModelId":"model","titleConfidence":0.75,"label":"Second"}]}"#,
        ),
        (
            "local-chat-queues/chat.json",
            r#"{"id":"chat","harness":"acp","queuedMessages":["next"]}"#,
        ),
        (
            "acp-transcripts/chat.json",
            r#"[{"role":"user","text":"hello"}]"#,
        ),
        (
            "local-chat-annotations/chat.jsonl",
            r#"{"sessionId":"chat","toolId":"edit","kind":"file_edit","payload":{"path":"lib.rs"}}"#,
        ),
    ];
    for (name, data) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("fixture parent"))?;
        fs::write(path, data)?;
    }
    for _ in 0..2 {
        let host = LocalHost::in_data_dir(root)?;
        let store = LocalChatStore::open(root.join("local-chat.db"))?;
        let chat = store.get_conversation("chat")?.expect("conversation");
        assert_eq!(chat.provider_resume_id.as_deref(), Some("resume"));
        assert_eq!(
            chat.association_json.expect("association")["taskId"],
            "ticket"
        );
        assert!(chat.catalog_metadata_json.is_none());
        let selected = store
            .get_conversation("selected")?
            .expect("second conversation");
        let metadata = selected.catalog_metadata_json.expect("catalog metadata");
        assert_eq!(metadata["label"], "Second");
        assert_eq!(metadata["providerId"], "custom");
        assert_eq!(metadata["selectedModelId"], "model");
        assert_eq!(metadata["titleConfidence"], 0.75);
        assert_eq!(
            selected.association_json.expect("checkout")["selectedWorktree"],
            "/repo/wt"
        );
        assert!(store.list_queued_messages("selected")?.is_empty());
        assert!(chat.queue_paused);
        let queue = store.list_queued_messages("chat")?;
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].content, "next");
        let history = host.manager().load_acp_transcript("chat").expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["text"], "hello");
        assert_eq!(store.list_annotations("chat")?.len(), 1);
        for (name, data) in files {
            assert_eq!(fs::read_to_string(root.join(name))?, data);
            assert_eq!(
                fs::read_to_string(root.join("legacy-pre-cutover-snapshot").join(name))?,
                data
            );
        }
    }
    Ok(())
}

#[test]
fn boot_rejects_broken_database_or_snapshot() -> std::io::Result<()> {
    for name in ["local-chat.db", "legacy-pre-cutover-snapshot"] {
        let dir = tempdir()?;
        fs::write(dir.path().join(name), "corrupt")?;
        fs::write(dir.path().join("local-chat-session-index.json"), "[]")?;
        assert!(LocalHost::in_data_dir(dir.path()).is_err(), "{name}");
    }
    Ok(())
}

#[test]
fn a_headless_daemon_creates_its_identity_once() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let started = || -> Result<_, Box<dyn std::error::Error>> {
        let host = LocalHost::in_data_dir(dir.path())?;
        let store = host.manager().local_store().expect("store");
        Ok(store.installation_id()?)
    };

    let id = started()?;

    assert_eq!(started()?, id);
    assert!(!dir.path().join(LEGACY_INSTALLATION_ID_FILENAME).exists());
    Ok(())
}

#[test]
fn boot_rejects_an_invalid_identity_before_it_migrates() -> std::io::Result<()> {
    let dir = tempdir()?;
    let legacy = dir.path().join(LEGACY_INSTALLATION_ID_FILENAME);
    fs::write(&legacy, "corrupt")?;

    let error = LocalHost::in_data_dir(dir.path()).err().expect("refused");

    assert!(error.to_string().contains(LEGACY_INSTALLATION_ID_FILENAME));
    assert_eq!(fs::read_to_string(legacy)?, "corrupt");
    assert!(!dir.path().join("local-chat.db").exists());
    Ok(())
}

#[tokio::test]
async fn catalog_socket_merges_once_and_survives_restart() -> Result<(), Box<dyn std::error::Error>>
{
    use vertebrae_chat_runtime::{
        ChatRuntimeClient, ChatRuntimeCommand as Command, ChatRuntimeCommandOutput as Reply,
        UdsChatRuntimeClient,
        account_catalog::entity::{EntityKey, Entry},
        uds::{PathAuthorizer, resolve_socket_path},
    };
    let dir = tempdir()?;
    let key = "a".repeat(64);
    let path = dir.path().join(format!("chat-catalog-{key}.json"));
    for first in [true, false] {
        let host = LocalHost::in_data_dir(dir.path())?;
        let server = host.bind_uds(dir.path(), PathAuthorizer::allow_all())?;
        let client = UdsChatRuntimeClient::connect(&resolve_socket_path(dir.path())).await?;
        let change = Command::MergeCatalog {
            key: key.clone(),
            project: "project".into(),
            entry: Entry {
                id: EntityKey::chat("chat"),
                revision: 2,
                payload: serde_json::json!({"deleted":true}),
            },
        };
        assert_eq!(client.send_command(change).await?, Reply::Bool(first));
        let Reply::String(raw) = client
            .send_command(Command::ReadCatalog { key: key.clone() })
            .await?
        else {
            return Err("missing account".into());
        };
        let doc: serde_json::Value = serde_json::from_str(&raw)?;
        assert_eq!(
            doc["projects"]["project"]["chat:chat"]["remote"]["payload"]["deleted"],
            true
        );
        assert!(!path.exists());
        drop(client);
        server.shutdown().await;
        host.shutdown().await;
    }
    Ok(())
}
