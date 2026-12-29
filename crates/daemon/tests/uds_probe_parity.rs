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

#[cfg(unix)]
mod readiness {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::time::Duration;

    use serde_json::{Value, json};
    use vertebrae_chat_runtime::PathAuthorizer;
    use vertebrae_daemon::host::LocalHost;
    use vertebrae_installer::daemon_probe::{
        ProbeError, probe_daemon, probe_readiness, resolve_socket_path,
    };
    use vertebrae_installer::{DaemonRelease, ReleaseIdentity};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn identity() -> ReleaseIdentity {
        ReleaseIdentity {
            version: "9.8.7".to_string(),
            build: "build-1".to_string(),
        }
    }

    async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(work).await.unwrap()
    }

    /// Send `first` as the first frame and return the daemon's answer, or
    /// `None` when it closes the connection.
    fn exchange(socket: &Path, first: &Value) -> Option<Value> {
        let mut stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let payload = first.to_string();
        stream
            .write_all(&u32::try_from(payload.len()).unwrap().to_be_bytes())
            .unwrap();
        stream.write_all(payload.as_bytes()).unwrap();
        let mut length = [0; 4];
        stream.read_exact(&mut length).ok()?;
        let mut reply = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut reply).unwrap();
        Some(serde_json::from_slice(&reply).unwrap())
    }

    #[tokio::test]
    async fn only_the_ready_managed_process_of_the_exact_release_passes() {
        let dir = tempfile::tempdir().unwrap();
        let host = LocalHost::in_data_dir(dir.path()).unwrap();
        let server = host
            .bind_uds(dir.path(), PathAuthorizer::allow_all())
            .unwrap();
        let socket = resolve_socket_path(dir.path());
        let expected = DaemonRelease::current(identity());
        let probe = |pid: u32, expected: DaemonRelease| {
            let socket = socket.clone();
            blocking(move || probe_readiness(&socket, pid, &expected, TIMEOUT))
        };
        let pid = std::process::id();

        let starting = probe(pid, expected.clone()).await;
        assert!(
            matches!(starting, Err(ProbeError::NotReady { .. })),
            "{starting:?}"
        );

        host.mark_ready(identity());
        probe(pid, expected.clone()).await.unwrap();
        assert!(matches!(
            probe(pid + 1, expected.clone()).await,
            Err(ProbeError::Protocol(_))
        ));

        let changes: [fn(&mut DaemonRelease); 4] = [
            |release| release.version = "9.8.6".to_string(),
            |release| release.build = "build-0".to_string(),
            |release| release.chat_protocol += 1,
            |release| release.storage_schema += 1,
        ];
        for change in changes {
            let mut other = expected.clone();
            change(&mut other);
            let result = probe(pid, other).await;
            assert!(
                matches!(result, Err(ProbeError::WrongRelease { .. })),
                "{result:?}"
            );
        }
        server.shutdown().await;
    }

    #[tokio::test]
    async fn the_probe_opens_no_chat_and_a_mismatched_chat_client_stays_refused() {
        let dir = tempfile::tempdir().unwrap();
        let host = LocalHost::in_data_dir(dir.path()).unwrap();
        let server = host
            .bind_uds(dir.path(), PathAuthorizer::allow_all())
            .unwrap();
        host.mark_ready(identity());
        let socket = resolve_socket_path(dir.path());
        blocking(move || {
            let unknown = exchange(&socket, &json!({"readiness_probe": 99})).unwrap();
            assert_eq!(unknown, json!({"readiness": "unsupported", "newest": 1}));
            // Fields that a later probe adds do not change version 1.
            let known = json!({"readiness_probe": 1, "future": true});
            assert_eq!(exchange(&socket, &known).unwrap()["readiness"], "ready");
            assert_eq!(exchange(&socket, &json!({"other": 1})), None);

            let hello = json!({
                "protocol_version": vertebrae_chat_runtime::uds::PROTOCOL_VERSION + 1,
                "storage_schema_version": vertebrae_chat_runtime::store::CURRENT_SCHEMA_VERSION,
                "daemon_version": "9.8.7",
            });
            let refused = exchange(&socket, &hello).unwrap();
            assert_eq!(refused["status"], "incompatible_version");
            probe_daemon(&socket, std::process::id(), TIMEOUT).unwrap();
        })
        .await;
        server.shutdown().await;
    }

    #[test]
    fn a_daemon_without_the_probe_or_with_a_malformed_answer_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        for answer in [None, Some("not json"), Some(r#"{"readiness":"ready"}"#)] {
            let socket = dir.path().join("daemon.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let daemon = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut length = [0; 4];
                stream.read_exact(&mut length).unwrap();
                let mut request = vec![0; u32::from_be_bytes(length) as usize];
                stream.read_exact(&mut request).unwrap();
                if let Some(answer) = answer {
                    let length = u32::try_from(answer.len()).unwrap().to_be_bytes();
                    stream.write_all(&length).unwrap();
                    stream.write_all(answer.as_bytes()).unwrap();
                }
            });
            let expected = DaemonRelease::current(identity());
            let result = probe_readiness(&socket, std::process::id(), &expected, TIMEOUT);
            daemon.join().unwrap();
            assert_eq!(
                matches!(result, Err(ProbeError::NoReadiness)),
                answer.is_none()
            );
            assert!(result.is_err(), "{answer:?}");
            std::fs::remove_file(&socket).unwrap();
        }
    }

    #[test]
    fn the_daemon_binary_describes_its_release_without_starting() {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_vtb-daemon"))
            .arg(vertebrae_installer::release::RELEASE_INFO_COMMAND)
            .env("HOME", home.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let release = DaemonRelease::parse(&output.stdout).unwrap();
        assert_eq!(
            release,
            DaemonRelease::current(vertebrae_installer::release_identity!())
        );
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_updater_reads_the_store_the_daemon_migrates() {
        assert_eq!(
            vertebrae_installer::chat_store::CHAT_STORE_FILENAME,
            vertebrae_chat_runtime::store::LOCAL_CHAT_DB_FILENAME
        );
        let dir = tempfile::tempdir().unwrap();
        let _host = LocalHost::in_data_dir(dir.path()).unwrap();
        assert_eq!(
            vertebrae_installer::chat_store::stored_schema(dir.path()).unwrap(),
            Some(vertebrae_chat_runtime::store::CURRENT_SCHEMA_VERSION)
        );
    }
}
