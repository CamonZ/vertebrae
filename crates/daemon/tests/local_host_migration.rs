#![allow(clippy::expect_used)]
use std::fs;
use tempfile::tempdir;
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_daemon::LocalHost;

#[test]
fn boot_imports_once_and_preserves_legacy_chat() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let root = dir.path();
    let files = [
        (
            "local-chat-session-index.json",
            r#"{"version":1,"sessions":[{"id":"chat","harness":"acp","providerResumeId":"resume","association":{"taskId":"ticket"}}]}"#,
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
