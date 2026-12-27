//! Cross-crate contract tests verifying `vertebrae_installer::daemon_probe`
//! stays in lockstep with `vertebrae_chat_runtime::uds` handshake versions.

#[cfg(unix)]
#[test]
fn daemon_probe_versions_match_chat_runtime_uds_constants() {
    assert_eq!(
        vertebrae_installer::daemon_probe::PROTOCOL_VERSION,
        vertebrae_chat_runtime::uds::PROTOCOL_VERSION,
        "update vertebrae_installer::daemon_probe::PROTOCOL_VERSION to match chat-runtime"
    );
    assert_eq!(
        vertebrae_installer::daemon_probe::STORAGE_SCHEMA_VERSION,
        vertebrae_chat_runtime::store::CURRENT_SCHEMA_VERSION,
        "update vertebrae_installer::daemon_probe::STORAGE_SCHEMA_VERSION to match chat-runtime"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn daemon_probe_completes_handshake_against_live_uds_server() {
    use std::sync::Arc;
    use std::time::Duration;
    use vertebrae_chat_runtime::{LocalChatSessionManager, PathAuthorizer};
    use vertebrae_daemon::host::LocalHost;

    let dir = tempfile::tempdir().expect("tempdir");
    let socket_path = vertebrae_installer::daemon_probe::resolve_socket_path(dir.path());
    let manager = Arc::new(LocalChatSessionManager::with_harnesses(Vec::new()));
    let local_host = LocalHost::with_manager(manager);
    let server = local_host
        .bind_uds(dir.path(), PathAuthorizer::allow_all())
        .expect("bind UdsChatRuntimeServer");

    let expected_pid = std::process::id();
    let probe_path = socket_path.clone();
    let result = tokio::task::spawn_blocking(move || {
        vertebrae_installer::daemon_probe::probe_daemon(
            &probe_path,
            expected_pid,
            Duration::from_secs(2),
        )
    })
    .await
    .expect("join probe task");
    assert!(
        result.is_ok(),
        "daemon_probe handshake failed against live UdsChatRuntimeServer: {result:?}"
    );

    let peer_path = socket_path.clone();
    let peer = tokio::task::spawn_blocking(move || {
        vertebrae_installer::daemon_probe::identify_daemon_peer(&peer_path, Duration::from_secs(2))
    })
    .await
    .expect("join identify task")
    .expect("identify daemon peer");
    assert_eq!(peer.pid, expected_pid);

    server.shutdown().await;
}
