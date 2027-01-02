use super::*;
use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};

// ===== Test helpers =====

const DAEMON: &str = "33333333-3333-3333-3333-333333333333";
const JOIN_REF: &str = "join-ref";
/// Ends a test that hangs; nothing else depends on it.
const WATCHDOG: Duration = Duration::from_secs(10);

/// Build a PhoenixMessage for testing.
fn msg(topic: &str, event: &str, payload: serde_json::Value) -> PhoenixMessage {
    PhoenixMessage {
        join_ref: None,
        msg_ref: Some(JOIN_REF.to_string()),
        topic: topic.to_string(),
        event: event.to_string(),
        payload,
    }
}

/// Build a known-projects map containing the given project IDs.
/// Uses () as value since classify_channel_message is generic over the value type.
fn known_projects(ids: &[&str]) -> HashMap<String, ()> {
    ids.iter().map(|id| (id.to_string(), ())).collect()
}

fn joining() -> ConnectionPhase {
    ConnectionPhase::Joining {
        join_ref: JOIN_REF.to_string(),
    }
}

fn classify_while_joining(
    msg: &PhoenixMessage,
    known_projects: &HashMap<String, ()>,
) -> ChannelAction {
    classify_channel_message(msg, known_projects, &joining(), DAEMON)
}

// ===== classify_channel_message tests =====

#[test]
fn classify_project_channel_event_is_ignored() {
    let projects = known_projects(&["proj-1"]);
    let m = msg("project:proj-1", "task_created", serde_json::json!({}));
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::NonProjectTopic
    );
}

#[test]
fn classify_project_channel_join_reply_is_ignored() {
    let projects = known_projects(&["proj-1"]);
    let m = msg(
        "project:proj-1",
        "phx_reply",
        serde_json::json!({"status": "ok", "response": {}}),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::NonProjectTopic
    );
}

#[test]
fn classify_daemon_run_step_routes_by_payload_project() {
    let projects = known_projects(&["proj-1"]);
    let m = msg(
        "daemon:33333333-3333-3333-3333-333333333333",
        "run_step",
        serde_json::json!({"project_id": "proj-1", "id": "execution-1", "task_id": "task-1"}),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::RouteDaemonToProject("proj-1".to_string())
    );
}

#[test]
fn classify_run_step_routes_unknown_harness_to_project_for_execution_failure() {
    let projects = known_projects(&["proj-1"]);
    let m = msg(
        "daemon:33333333-3333-3333-3333-333333333333",
        "run_step",
        serde_json::json!({
            "project_id": "proj-1",
            "id": "execution-1",
            "task_id": "task-1",
            "harness": "openai"
        }),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::RouteDaemonToProject("proj-1".to_string())
    );
}

#[test]
fn classify_daemon_cancel_step_routes_by_payload_project() {
    let projects = known_projects(&["proj-1"]);
    let m = msg(
        "daemon:33333333-3333-3333-3333-333333333333",
        "cancel_step",
        serde_json::json!({
            "project_id": "proj-1",
            "step_execution_id": "execution-1",
            "task_id": "task-1"
        }),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::RouteDaemonToProject("proj-1".to_string())
    );
}

#[test]
fn classify_rejects_messages_for_a_different_daemon() {
    let projects = known_projects(&["proj-1"]);
    let m = msg(
        "daemon:44444444-4444-4444-4444-444444444444",
        "run_step",
        serde_json::json!({"project_id": "proj-1", "id": "execution-1", "task_id": "task-1"}),
    );
    assert_eq!(
        classify_channel_message(&m, &projects, &ConnectionPhase::Connected, DAEMON,),
        ChannelAction::RejectedDaemonMessage(
            "message received for unauthenticated daemon 44444444-4444-4444-4444-444444444444"
                .to_string(),
        )
    );
}

#[test]
fn classify_standalone_join_success() {
    let projects = known_projects(&[]);
    let m = msg(
        "daemon:33333333-3333-3333-3333-333333333333",
        "phx_reply",
        serde_json::json!({"status": "ok"}),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::DaemonJoinConfirmed("33333333-3333-3333-3333-333333333333".to_string())
    );
}

/// Every combination of topic, phase, reference and status: only this daemon's
/// topic counts, and a join is answered only by the reply to it.
#[test]
fn only_the_authenticated_reply_that_is_waited_for_counts() {
    let own = format!("daemon:{DAEMON}");
    let topics = [
        own.as_str(),
        "daemon:44444444-4444-4444-4444-444444444444",
        "daemon:",
        DAEMON,
        "project:proj-1",
        "phoenix",
    ];
    let phases = [
        joining(),
        ConnectionPhase::Connected,
        ConnectionPhase::Reconnecting,
        ConnectionPhase::ShuttingDown,
    ];
    let mut counted = Vec::new();

    for topic in topics {
        for phase in &phases {
            for msg_ref in [None, Some("earlier-ref"), Some(JOIN_REF)] {
                for status in ["ok", "error"] {
                    let mut reply = msg(topic, "phx_reply", serde_json::json!({"status": status}));
                    reply.msg_ref = msg_ref.map(str::to_string);

                    let action =
                        classify_channel_message(&reply, &known_projects(&[]), phase, DAEMON);
                    let ignored = matches!(
                        action,
                        ChannelAction::NonProjectTopic
                            | ChannelAction::RejectedDaemonMessage(_)
                            | ChannelAction::UnexpectedDaemonReply
                    );
                    if !ignored {
                        counted.push((topic, action));
                    }
                }
            }
        }
    }

    let mut expected = vec![
        (
            own.as_str(),
            ChannelAction::DaemonJoinConfirmed(DAEMON.to_string()),
        ),
        (
            own.as_str(),
            ChannelAction::DaemonJoinFailed(DAEMON.to_string(), None),
        ),
    ];
    // Once connected, the reference is compared with the requests in flight.
    expected.extend((0..6).map(|_| (own.as_str(), ChannelAction::DaemonReply)));
    assert_eq!(counted, expected);
}

#[test]
fn classify_standalone_credential_rejection_as_permanent() {
    let projects = known_projects(&[]);
    let m = msg(
        "daemon:33333333-3333-3333-3333-333333333333",
        "phx_reply",
        serde_json::json!({
            "status": "error",
            "response": {"reason": "invalid_credentials"}
        }),
    );
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::DaemonJoinFailed(
            "33333333-3333-3333-3333-333333333333".to_string(),
            Some("invalid_credentials".to_string())
        )
    );
}

#[test]
fn classify_standalone_not_found_and_deregistered_as_terminal_retirement() {
    let projects = known_projects(&[]);
    for reason in ["not_found", "deregistered"] {
        let m = msg(
            "daemon:33333333-3333-3333-3333-333333333333",
            "phx_reply",
            serde_json::json!({
                "status": "error",
                "response": {"reason": reason}
            }),
        );
        assert_eq!(
            classify_while_joining(&m, &projects),
            ChannelAction::DaemonJoinFailed(
                "33333333-3333-3333-3333-333333333333".to_string(),
                Some(reason.to_string())
            )
        );
        assert!(matches!(
            daemon_join_recovery(Some(reason)),
            ChannelRecovery::Reenroll(ReenrollmentReason::IdentityRetired)
        ));
    }
}

#[test]
fn classify_non_project_topic() {
    let projects = known_projects(&["proj-1"]);
    let m = msg("phoenix", "heartbeat", serde_json::json!({}));
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::NonProjectTopic
    );
}

#[test]
fn classify_project_topic_with_unknown_project_is_ignored() {
    let projects = known_projects(&["proj-1"]);
    let m = msg("project:unknown", "task_created", serde_json::json!({}));
    assert_eq!(
        classify_while_joining(&m, &projects),
        ChannelAction::NonProjectTopic
    );
}

#[test]
fn channel_interruptions_and_duplicate_connections_are_recoverable() {
    for event in ["phx_close", "phx_error"] {
        assert_eq!(
            classify_while_joining(
                &msg(&format!("daemon:{DAEMON}"), event, serde_json::json!({})),
                &known_projects(&[])
            ),
            ChannelAction::DaemonChannelInterrupted
        );
    }
    for reason in [
        None,
        Some("already_connected"),
        Some("temporarily_unavailable"),
    ] {
        assert_eq!(daemon_join_recovery(reason), ChannelRecovery::Reconnect);
    }
    assert_eq!(
        daemon_join_recovery(Some("invalid_credentials")),
        ChannelRecovery::Reenroll(ReenrollmentReason::CredentialRejected)
    );
    assert!(matches!(
        daemon_join_recovery(Some("not_found")),
        ChannelRecovery::Reenroll(ReenrollmentReason::IdentityRetired)
    ));
    assert!(matches!(
        daemon_join_recovery(Some("identity_mismatch")),
        ChannelRecovery::Stop(_)
    ));
}

#[tokio::test]
async fn standalone_channel_interruption_reconnects_with_the_same_identity() {
    use futures::{SinkExt, StreamExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (rejoined_tx, rejoined_rx) = tokio::sync::oneshot::channel();
    let (reject_tx, reject_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let mut joins = Vec::new();
        for connection in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let join = loop {
                let frame = socket.next().await.unwrap().unwrap();
                let message: serde_json::Value =
                    serde_json::from_str(frame.to_text().unwrap()).unwrap();
                if message[2] == "phoenix" && message[3] == "heartbeat" {
                    continue;
                }
                break message;
            };
            assert_eq!(join[3], "phx_join");
            assert_eq!(join[2], "daemon:33333333-3333-3333-3333-333333333333");
            joins.push(join[2].clone());
            if connection == 0 {
                socket.send(Message::Text(serde_json::json!([join[0], join[1], join[2], "phx_reply", {"status":"ok"}]).to_string().into())).await.unwrap();
                let report = loop {
                    let frame = tokio::time::timeout(WATCHDOG, socket.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap();
                    let message: serde_json::Value =
                        serde_json::from_str(frame.to_text().unwrap()).unwrap();
                    if message[2] == "phoenix" && message[3] == "heartbeat" {
                        continue;
                    }
                    break message;
                };
                assert_eq!(report[3], "report");
                assert_eq!(report[4]["version"], 1);
                socket.send(Message::Text(serde_json::json!([report[0], report[1], report[2], "phx_reply", {"status":"ok"}]).to_string().into())).await.unwrap();
                socket
                    .send(Message::Text(
                        serde_json::json!([join[0], null, join[2], "phx_error", {}])
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                // Keep the TCP connection open until the daemon closes it.
                while let Some(Ok(extra)) = socket.next().await {
                    if let Message::Text(extra) = extra {
                        let extra: serde_json::Value = serde_json::from_str(&extra).unwrap();
                        assert_ne!(extra[3], "report");
                    }
                }
            } else {
                assert_eq!(joins[0], joins[1]);
                rejoined_tx.send(()).unwrap();
                reject_rx.await.unwrap();
                socket.send(Message::Text(serde_json::json!([join[0], join[1], join[2], "phx_reply", {"status":"error", "response":{"reason":"invalid_credentials"}}]).to_string().into())).await.unwrap();
                let _ = socket.next().await;
                break;
            }
        }
    });
    let mut config = sample_daemon_config();
    config.base_url = endpoint.clone();
    config.identity = crate::config::DaemonIdentity {
        endpoint,
        daemon_id: "33333333-3333-3333-3333-333333333333".to_string(),
        access_token: "expiring-secret".to_string(),
        refresh_token: "test-reconnect-token".to_string(),
        refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339(),
        access_token_expires_at: "2099-01-01T00:00:00Z".to_string(),
    };
    let renewer = ScriptedRenewer::new(true);
    renewer.release.notify_one();
    config.renewer = renewer;
    let (actor, mut handle) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();
    tokio::time::timeout(WATCHDOG, rejoined_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(!handle.is_finished());
    reject_tx.send(()).unwrap();
    tokio::time::timeout(WATCHDOG, &mut handle)
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    drop(actor);
}

// ===== DaemonConfig tests =====

pub(super) fn sample_daemon_config() -> DaemonConfig {
    let provider_binaries = crate::helpers::ProviderBinaries {
        anthropic: Some(std::path::PathBuf::from("/usr/local/bin/claude")),
        openai: Some(std::path::PathBuf::from("/usr/local/bin/codex")),
    };
    DaemonConfig::new(
        "http://localhost:4000".to_string(),
        crate::config::DaemonIdentity {
            endpoint: "http://localhost:4000".to_string(),
            daemon_id: "33333333-3333-3333-3333-333333333333".to_string(),
            access_token: "sac_super_secret_token".to_string(),
            refresh_token: "sac_super_secret_token".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            access_token_expires_at: "2099-01-01T00:00:00Z".to_string(),
        },
        Arc::new(crate::capabilities::DaemonCapabilities {
            platform: crate::HostPlatform::current(),
            harnesses: HashMap::new(),
            provider_binaries,
            shell_path: "/usr/bin:/bin".to_string(),
            installed_skills_roots: Vec::new(),
            installed_skills_diagnostic: None,
            claude_plugin_dir: vertebrae_installer::ClaudePluginDirResolution {
                plugin_root: None,
                warning: None,
            },
            typesafe_api_key: None,
            typesafe_api_key_secret: None,
            typesafe_base_url: None,
            typesafe_url: None,
            provider_config_path: None,
            resource_limits: Some(Default::default()),
            capability_checks: Some(Default::default()),
            logins: Arc::default(),
            provider_profiles: Default::default(),
        }),
    )
}

#[test]
fn daemon_config_debug_redacts_access_token() {
    let cfg = sample_daemon_config();
    let dbg = format!("{:?}", cfg);
    assert!(
        !dbg.contains("sac_super_secret_token"),
        "reconnect token leaked in Debug: {dbg}"
    );
    assert!(
        dbg.contains("<redacted>"),
        "expected redaction marker: {dbg}"
    );
    // Other useful fields are still visible for diagnostics.
    assert!(dbg.contains("http://localhost:4000"));
    // Both resolved binaries are reflected in the debug output.
    assert!(dbg.contains("capabilities"));
}

#[test]
fn daemon_config_carries_both_provider_binaries() {
    let cfg = sample_daemon_config();
    assert!(cfg.capabilities.provider_binaries.anthropic.is_some());
    assert!(cfg.capabilities.provider_binaries.openai.is_some());
}

// ===== Credential renewal =====

struct ScriptedRenewer {
    renewals: std::sync::atomic::AtomicUsize,
    reject: bool,
    release: tokio::sync::Notify,
    persisted: std::sync::Mutex<Vec<crate::config::DaemonIdentity>>,
}

impl ScriptedRenewer {
    fn new(reject: bool) -> Arc<Self> {
        Arc::new(Self {
            renewals: std::sync::atomic::AtomicUsize::new(0),
            reject,
            release: tokio::sync::Notify::new(),
            persisted: std::sync::Mutex::new(Vec::new()),
        })
    }
}

#[async_trait::async_trait]
impl CredentialRenewer for ScriptedRenewer {
    async fn renew(
        &self,
        current: &crate::config::DaemonIdentity,
    ) -> Result<crate::renewal::RenewedCredential, crate::renewal::RenewalError> {
        assert_eq!(current.access_token, "expiring-secret");
        self.renewals
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Hold the request open so overlapping triggers can be observed.
        self.release.notified().await;
        if self.reject {
            return Err(crate::renewal::RenewalError::InvalidCredentials);
        }
        Ok(crate::renewal::RenewedCredential {
            access_token: "renewed-secret".to_string(),
            refresh_token: "rotated-refresh-secret".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            access_token_expires_at: (Utc::now() + chrono::Duration::days(30)).to_rfc3339(),
        })
    }

    fn persist(
        &self,
        _previous: &crate::config::DaemonIdentity,
        renewed: &crate::config::DaemonIdentity,
    ) -> Result<(), crate::config::ConfigError> {
        self.persisted.lock().unwrap().push(renewed.clone());
        Ok(())
    }
}

/// A Phoenix peer that confirms every daemon join and reports each
/// connection's reconnect credential.
#[expect(
    clippy::result_large_err,
    reason = "tungstenite fixes the handshake callback's error type"
)]
fn spawn_phoenix_peer(
    listener: tokio::net::TcpListener,
) -> tokio::sync::mpsc::UnboundedReceiver<String> {
    use futures::{SinkExt, StreamExt};
    let (tokens_tx, tokens_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let tokens_tx = tokens_tx.clone();
            tokio::spawn(async move {
                let mut token = String::new();
                let callback =
                    |request: &tokio_tungstenite::tungstenite::handshake::server::Request,
                     response| {
                        token = url::Url::parse(&format!("http://peer{}", request.uri()))
                            .unwrap()
                            .query_pairs()
                            .find(|(key, _)| key == "access_token")
                            .map(|(_, value)| value.into_owned())
                            .unwrap_or_default();
                        Ok(response)
                    };
                let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await
                else {
                    return;
                };
                let _ = tokens_tx.send(token);
                while let Some(Ok(frame)) = socket.next().await {
                    let Ok(text) = frame.to_text() else { continue };
                    let Ok(message) = serde_json::from_str::<serde_json::Value>(text) else {
                        continue;
                    };
                    if message[2] == "phoenix" {
                        continue;
                    }
                    let reply = serde_json::json!([message[0], message[1], message[2], "phx_reply", {"status": "ok"}]);
                    if socket
                        .send(Message::Text(reply.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
    tokens_rx
}

async fn renewal_config(
    renewer: Arc<ScriptedRenewer>,
) -> (DaemonConfig, tokio::sync::mpsc::UnboundedReceiver<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let tokens = spawn_phoenix_peer(listener);
    let mut config = sample_daemon_config();
    config.base_url = endpoint.clone();
    config.identity = crate::config::DaemonIdentity {
        endpoint,
        daemon_id: "33333333-3333-3333-3333-333333333333".to_string(),
        access_token: "expiring-secret".to_string(),
        refresh_token: "refresh-secret".to_string(),
        refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339(),
        // Inside the default five-minute access-token lead window.
        access_token_expires_at: (Utc::now() + chrono::Duration::minutes(2)).to_rfc3339(),
    };
    config.renewer = renewer;
    (config, tokens)
}

async fn next_token(tokens: &mut tokio::sync::mpsc::UnboundedReceiver<String>) -> String {
    tokio::time::timeout(WATCHDOG, tokens.recv())
        .await
        .expect("the daemon connects")
        .expect("peer running")
}

/// Whether a credential check is under way after all messages sent so far.
async fn is_checking_credential(actor: &ActorRef<DaemonMessage>) -> bool {
    let answer = actor.call(DaemonMessage::IsCheckingCredential, None);
    let answer = tokio::time::timeout(WATCHDOG, answer).await;
    answer.unwrap().unwrap().unwrap()
}

async fn credential_checked(actor: &ActorRef<DaemonMessage>) {
    tokio::time::timeout(WATCHDOG, async {
        while is_checking_credential(actor).await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the credential check never ended");
}

async fn renewal_started(renewer: &ScriptedRenewer) {
    tokio::time::timeout(WATCHDOG, async {
        while renewer.renewals.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no renewal started");
}

#[tokio::test]
async fn due_credential_renews_once_persists_and_reconnects_with_the_successor() {
    let renewer = ScriptedRenewer::new(false);
    let (config, mut tokens) = renewal_config(renewer.clone()).await;
    let (actor, handle) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();
    assert_eq!(next_token(&mut tokens).await, "expiring-secret");

    // Join confirmation already started the renewal; extra triggers coalesce.
    renewal_started(&renewer).await;
    for _ in 0..3 {
        actor.cast(DaemonMessage::CheckCredential).unwrap();
    }
    assert!(is_checking_credential(&actor).await);
    renewer.release.notify_one();

    assert_eq!(next_token(&mut tokens).await, "renewed-secret");
    assert_eq!(
        renewer.renewals.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    let persisted = renewer.persisted.lock().unwrap().clone();
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].access_token, "renewed-secret");

    // The renewed credential is outside the lead window: no further renewal.
    credential_checked(&actor).await;
    actor.cast(DaemonMessage::CheckCredential).unwrap();
    credential_checked(&actor).await;
    assert_eq!(
        renewer.renewals.load(std::sync::atomic::Ordering::SeqCst),
        1
    );

    actor.cast(DaemonMessage::Shutdown).unwrap();
    tokio::time::timeout(WATCHDOG, handle)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn rejected_renewal_stops_for_reenrollment_without_reconnecting() {
    let renewer = ScriptedRenewer::new(true);
    let (config, mut tokens) = renewal_config(renewer.clone()).await;
    let signal = config.reenrollment.clone();
    let (_actor, handle) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();
    assert_eq!(next_token(&mut tokens).await, "expiring-secret");
    renewal_started(&renewer).await;
    renewer.release.notify_one();
    tokio::time::timeout(WATCHDOG, handle)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(signal.get(), Some(ReenrollmentReason::CredentialRejected));
    assert!(tokens.try_recv().is_err(), "no reconnect after rejection");
}

#[tokio::test]
async fn expired_credential_fails_startup_without_connecting() {
    let renewer = ScriptedRenewer::new(false);
    let (mut config, mut tokens) = renewal_config(renewer.clone()).await;
    config.identity.access_token_expires_at =
        (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
    config.identity.refresh_token_expires_at = config.identity.access_token_expires_at.clone();
    let signal = config.reenrollment.clone();
    assert!(Actor::spawn(None, DaemonSupervisor, config).await.is_err());
    assert_eq!(signal.get(), Some(ReenrollmentReason::Expired));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(tokens.try_recv().is_err(), "no socket connect attempt");
    assert_eq!(
        renewer.renewals.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

#[tokio::test]
async fn startup_with_rejected_socket_auth_requires_reenrollment() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    });
    let mut config = sample_daemon_config();
    config.base_url = endpoint.clone();
    config.identity.endpoint = endpoint;
    config.identity.access_token = "expiring-secret".into();
    let renewer = ScriptedRenewer::new(true);
    renewer.release.notify_one();
    config.renewer = renewer;
    let signal = config.reenrollment.clone();
    assert!(Actor::spawn(None, DaemonSupervisor, config).await.is_err());
    assert_eq!(signal.get(), Some(ReenrollmentReason::CredentialRejected));
    server.await.unwrap();
}

#[tokio::test]
async fn startup_while_offline_keeps_retrying_with_a_valid_credential() {
    // Reserve a port, then close it so connections are refused.
    let endpoint = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let mut config = sample_daemon_config();
    config.base_url = endpoint.clone();
    config.identity.endpoint = endpoint;
    let signal = config.reenrollment.clone();
    let spawn = tokio::time::timeout(
        Duration::from_millis(500),
        Actor::spawn(None, DaemonSupervisor, config),
    )
    .await;
    assert!(spawn.is_err(), "startup is still retrying");
    assert_eq!(signal.get(), None);
}

#[test]
fn daemon_config_defaults_always_enable_renewal_with_a_five_minute_lead() {
    let config = sample_daemon_config();
    assert_eq!(config.renewal, RenewalPolicy::default());
    assert_eq!(config.renewal.lead, Duration::from_secs(5 * 60));
    assert!(config.renewal.check_interval <= Duration::from_secs(5 * 60));
    assert_eq!(config.reenrollment.get(), None);
}

#[test]
fn enrolled_daemon_toml_without_renewal_settings_is_renewed_automatically() {
    // Exactly the format `vtb-daemon enroll` writes: no renewal keys exist.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("daemon.toml");
    let access_token_expires_at = (Utc::now() + chrono::Duration::minutes(3)).to_rfc3339();
    std::fs::write(
        &path,
        format!(
            "endpoint = \"https://sacrum.example.test\"\ndaemon_id = \"33333333-3333-3333-3333-333333333333\"\naccess_token = \"enrolled-secret\"\nrefresh_token = \"refresh-secret\"\nrefresh_token_expires_at = \"2099-01-01T00:00:00Z\"\naccess_token_expires_at = \"{access_token_expires_at}\"\n"
        ),
    )
    .unwrap();
    let identity = crate::config::load_daemon_identity_for_test(&path);
    let config = DaemonConfig::new(
        identity.endpoint.clone(),
        identity,
        Arc::new(crate::capabilities::DaemonCapabilities::clone(
            &sample_daemon_config().capabilities,
        )),
    );
    assert_eq!(
        credential_status(
            &config.identity.access_token_expires_at,
            Utc::now(),
            config.renewal.lead
        ),
        CredentialStatus::RenewalDue
    );
}

/// Reports the messages a [`CredentialCoordinator`] sends its supervisor.
#[cfg(unix)]
struct RecordingSupervisor;

#[cfg(unix)]
impl Actor for RecordingSupervisor {
    type Msg = DaemonMessage;
    type State = tokio::sync::mpsc::UnboundedSender<DaemonMessage>;
    type Arguments = Self::State;

    async fn pre_start(
        &self,
        _myself: ActorRef<Self::Msg>,
        messages: Self::Arguments,
    ) -> Result<Self::State, ActorProcessingErr> {
        Ok(messages)
    }

    async fn handle(
        &self,
        _myself: ActorRef<Self::Msg>,
        message: Self::Msg,
        messages: &mut Self::State,
    ) -> Result<(), ActorProcessingErr> {
        let _ = messages.send(message);
        Ok(())
    }
}

/// Counts callers as they join the refresh. The count rises in the same poll
/// that starts or queues the caller's refresh, so on a current-thread runtime
/// an observer that sees it knows the caller is already waiting.
#[cfg(unix)]
struct CountedRecovery {
    coordinator: Arc<CredentialCoordinator>,
    arrived: tokio::sync::watch::Sender<usize>,
}

#[cfg(unix)]
impl CountedRecovery {
    async fn tick(&self) -> Result<DaemonIdentity, ReenrollmentReason> {
        self.arrived.send_modify(|arrived| *arrived += 1);
        self.coordinator.refresh(None).await
    }
}

#[cfg(unix)]
#[async_trait::async_trait]
impl vertebrae_sacrum_client::DaemonCredentialRecovery for CountedRecovery {
    async fn recover(
        &self,
        rejected: &str,
    ) -> Result<(), vertebrae_sacrum_client::SacrumClientError> {
        self.arrived.send_modify(|arrived| *arrived += 1);
        self.coordinator.recover(rejected).await
    }
}

/// Serve GraphQL on a Unix socket: only the renewed token is accepted, and
/// every bearer header is recorded.
#[cfg(unix)]
fn spawn_graphql_peer(
    listener: tokio::net::UnixListener,
) -> (
    tokio::task::JoinHandle<()>,
    Arc<std::sync::Mutex<Vec<String>>>,
) {
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;

    let bearers = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = bearers.clone();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let recorded = recorded.clone();
            connections.spawn(async move {
                let service = service_fn(|request: hyper::Request<hyper::body::Incoming>| {
                    let bearer = request.headers()["authorization"]
                        .to_str()
                        .unwrap()
                        .to_string();
                    let status = if bearer == "Bearer renewed-secret" {
                        200
                    } else {
                        401
                    };
                    recorded.lock().unwrap().push(bearer);
                    std::future::ready(
                        hyper::Response::builder()
                            .status(status)
                            .body(r#"{"data":{"value":true}}"#.to_string()),
                    )
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    (server, bearers)
}

/// Hold one refresh open until every request has been answered 401 and every
/// tick has fired, then check that they all shared its outcome.
///
/// The requests go through the real client over a Unix socket. With TCP the
/// wave failed whenever a busy host ran out of loopback ports.
#[cfg(unix)]
async fn concurrent_refresh_wave(requests: usize, ticks: usize, reject: bool) {
    use std::sync::atomic::Ordering::SeqCst;
    use vertebrae_sacrum_client::DaemonCredentialRecovery;

    let renewer = ScriptedRenewer::new(reject);
    let mut identity = sample_daemon_config().identity;
    identity.access_token = "expiring-secret".into();
    // Inside the default five-minute access-token lead window.
    identity.access_token_expires_at = (Utc::now() + chrono::Duration::minutes(2)).to_rfc3339();
    let (messages_tx, mut messages) = tokio::sync::mpsc::unbounded_channel();
    let (actor, handle) = Actor::spawn(None, RecordingSupervisor, messages_tx)
        .await
        .unwrap();
    let token = SharedBearerToken::new("expiring-secret");
    let coordinator = Arc::new(CredentialCoordinator {
        identity: tokio::sync::Mutex::new(identity),
        token: token.clone(),
        renewer: renewer.clone(),
        policy: RenewalPolicy::default(),
        signal: ReenrollmentSignal::default(),
        actor: actor.clone(),
    });
    let recovery = Arc::new(CountedRecovery {
        coordinator: coordinator.clone(),
        arrived: tokio::sync::watch::Sender::new(0),
    });

    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("graphql.sock");
    let (server, bearers) = spawn_graphql_peer(tokio::net::UnixListener::bind(&socket).unwrap());
    let client = GraphqlClient::new_with_daemon_credential(
        SacrumConfig::new("http://sacrum.test".into(), String::new(), "project".into()),
        "daemon",
        token.clone(),
    )
    .with_daemon_credential_recovery(recovery.clone())
    .with_unix_socket(&socket)
    .unwrap();

    let requests_future = join_all((0..requests).map(|_| {
        client.execute::<bool>("query Value { value }", serde_json::Value::Null, "value")
    }));
    let ticks_future = join_all((0..ticks).map(|_| recovery.tick()));
    let release = async {
        let mut arrived = recovery.arrived.subscribe();
        arrived
            .wait_for(|arrived| *arrived == requests + ticks)
            .await
            .unwrap();
        assert_eq!(
            renewer.renewals.load(SeqCst),
            1,
            "waiters share one refresh"
        );
        renewer.release.notify_one();
    };
    let (results, tick_results, ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(requests_future, ticks_future, release)
    })
    .await
    .expect("every caller joins the refresh and finishes");

    for result in &results {
        assert_eq!(result.is_err(), reject, "request result: {result:?}");
    }
    for result in &tick_results {
        assert_eq!(result.is_err(), reject, "tick result: {result:?}");
    }
    let mut expected_bearers = vec!["Bearer expiring-secret"; requests];
    if !reject {
        expected_bearers.extend(vec!["Bearer renewed-secret"; requests]);
    }
    assert_eq!(*bearers.lock().unwrap(), expected_bearers);

    // A 401 for the old token that arrives late reuses the settled outcome.
    let late = coordinator.recover("expiring-secret").await;
    assert_eq!(late.is_err(), reject, "late 401: {late:?}");
    assert_eq!(renewer.renewals.load(SeqCst), 1);

    if reject {
        assert!(token.get().is_empty());
        assert!(
            client
                .execute_void("query Value { value }", serde_json::Value::Null)
                .await
                .is_err()
        );
        assert_eq!(
            bearers.lock().unwrap().len(),
            requests,
            "an invalidated client sends nothing"
        );
    } else {
        assert_eq!(renewer.persisted.lock().unwrap().len(), 1);
        assert_eq!(token.get(), "renewed-secret");
    }

    server.abort();
    actor.drain().unwrap();
    handle.await.unwrap();
    let message = messages.recv().await.unwrap();
    assert!(
        match &message {
            DaemonMessage::CredentialRenewed(next) =>
                !reject && next.access_token == "renewed-secret",
            DaemonMessage::ReenrollmentRequired(reason) =>
                reject && *reason == ReenrollmentReason::CredentialRejected,
            _ => false,
        },
        "supervisor was told {message:?}"
    );
    assert!(messages.recv().await.is_none(), "supervisor is told once");
}

#[cfg(unix)]
#[hegel::test(test_cases = 24)]
fn concurrent_401s_and_timer_ticks_share_one_refresh(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let requests = tc.draw(gs::integers::<usize>().min_value(1).max_value(11));
    let ticks = tc.draw(gs::integers::<usize>().min_value(1).max_value(11));

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(concurrent_refresh_wave(requests, ticks, false));
}

/// The input of a recorded property failure (VTB-2561), kept as a plain test
/// so it does not depend on a saved seed.
#[cfg(unix)]
#[tokio::test]
async fn ten_concurrent_401s_and_three_timer_ticks_share_one_refresh() {
    concurrent_refresh_wave(10, 3, false).await;
}

#[cfg(unix)]
#[tokio::test]
async fn rejected_refresh_invalidates_all_existing_http_clients() {
    concurrent_refresh_wave(4, 4, true).await;
}

#[test]
fn daemon_step_pure_transitions_cover_join_reconnect_renewal_and_shutdown() {
    let mut model = DaemonModel::new("daemon-1".into(), "tok-1".into(), "ref-1".into());
    assert_eq!(
        model.phase,
        ConnectionPhase::Joining {
            join_ref: "ref-1".into()
        }
    );

    // JoinConfirmed -> Connected, starts credential check + telemetry.
    assert_eq!(
        daemon_step(&mut model, DaemonEvent::JoinConfirmed),
        vec![
            DaemonEffect::StartCredentialCheck {
                rejected_token: None
            },
            DaemonEffect::StartTelemetry,
        ]
    );
    assert_eq!(model.phase, ConnectionPhase::Connected);
    // TelemetryFailed resets telemetry_active so PublishHeartbeat is suppressed.
    assert!(daemon_step(&mut model, DaemonEvent::TelemetryFailed).is_empty());
    assert!(daemon_step(&mut model, DaemonEvent::PublishHeartbeat).is_empty());
    // Duplicate CheckCredential while renewal_in_flight is absorbed.
    assert!(daemon_step(&mut model, DaemonEvent::CheckCredential).is_empty());
    daemon_step(&mut model, DaemonEvent::CredentialCheckComplete);

    // ConnectionLost begins backoff reconnect; duplicates absorbed.
    assert_eq!(
        daemon_step(&mut model, DaemonEvent::ConnectionLost),
        vec![DaemonEffect::StartReconnect {
            delay: INITIAL_RECONNECT_DELAY,
            abort_existing: false,
        }]
    );
    assert_eq!(model.phase, ConnectionPhase::Reconnecting);
    assert!(daemon_step(&mut model, DaemonEvent::ConnectionLost).is_empty());

    // CredentialRenewed adopts token and restarts reconnect with initial delay.
    assert_eq!(
        daemon_step(
            &mut model,
            DaemonEvent::CredentialRenewed {
                daemon_id: "daemon-1".into(),
                access_token: "tok-2".into(),
            },
        ),
        vec![
            DaemonEffect::AdoptCredential,
            DaemonEffect::StartReconnect {
                delay: INITIAL_RECONNECT_DELAY,
                abort_existing: true,
            },
        ]
    );
    assert_eq!(model.access_token, "tok-2");

    // Shutdown transitions to ShuttingDown and ignores further ConnectionLost.
    assert_eq!(
        daemon_step(&mut model, DaemonEvent::Shutdown),
        vec![DaemonEffect::Shutdown]
    );
    assert_eq!(model.phase, ConnectionPhase::ShuttingDown);
    assert!(daemon_step(&mut model, DaemonEvent::ConnectionLost).is_empty());
}

/// Sacrum must learn about a lost provider on the next heartbeat, once, and
/// again when it comes back. Resources are in every message, within the limits
/// of the owner, until those cannot be read.
#[cfg(unix)]
#[tokio::test]
async fn heartbeat_reports_provider_changes_once_and_resources_always() {
    use futures::{SinkExt, StreamExt};

    let temp = tempfile::tempdir().unwrap();
    let cli = temp.path().join("claude");
    let install = || vertebrae_test_executables::fake_executable(temp.path(), "claude", "");
    install().unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (config, _tokens) = renewal_config(ScriptedRenewer::new(false)).await;
    let mut config = DaemonConfig {
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        ..config
    };
    config.identity.access_token_expires_at = "2099-01-01T00:00:00Z".into();
    let mut capabilities = (*config.capabilities).clone();
    capabilities.provider_binaries.anthropic = Some(cli.clone());
    let settings = temp.path().join("config.toml");
    std::fs::write(&settings, "[resource_limits]\ncpu_cores = 2\n").unwrap();
    capabilities.provider_config_path = Some(settings.clone());
    config.capabilities = Arc::new(capabilities);
    config.resources = Arc::new(crate::ResourceMonitor::new(|_| {
        let measured = [("cpu_cores", 8), ("memory_mib", 900), ("disk_mib", 70)];
        Ok(measured.map(|(name, it)| (name.to_owned(), it)).into())
    }));
    let resources = serde_json::json!({
        "version": 1,
        "cpu_cores": 2,
        "available_memory_mib": 900,
        "free_disk_mib": 70,
    });

    let (events_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(Ok(frame)) = socket.next().await {
            let Ok(message) = serde_json::from_slice::<serde_json::Value>(&frame.into_data())
            else {
                continue;
            };
            if message[2] == "phoenix" {
                continue;
            }
            let reply = serde_json::json!([message[0], message[1], message[2], "phx_reply", {"status": "ok"}]);
            socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
            if message[3] != "project_locations" {
                events_tx.send(message).unwrap();
            }
        }
    });
    let mut next = async || {
        let message = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        let event = message[3].as_str().unwrap().to_owned();
        let anthropic = message[4]["capabilities"]["providers"]["anthropic"].as_bool();
        (event, anthropic, message[4].get("resources").cloned())
    };
    let (actor, handle) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();
    assert_eq!(next().await.0, "phx_join");
    let known = Some(resources);
    assert_eq!(next().await, ("report".into(), Some(true), known.clone()));

    for available in [false, true] {
        if available {
            install().unwrap();
        } else {
            std::fs::remove_file(&cli).unwrap();
        }

        actor.cast(DaemonMessage::PublishHeartbeat).unwrap();
        actor.cast(DaemonMessage::PublishHeartbeat).unwrap();

        assert_eq!(
            next().await,
            ("report".into(), Some(available), known.clone())
        );
        for _ in 0..2 {
            assert_eq!(next().await, ("heartbeat".into(), None, known.clone()));
        }
    }

    std::fs::write(&settings, "[resource_limits]\ncores = 2\n").unwrap();
    actor.cast(DaemonMessage::PublishHeartbeat).unwrap();
    assert_eq!(next().await, ("heartbeat".into(), None, None));

    actor.cast(DaemonMessage::Shutdown).unwrap();
    handle.await.unwrap();
}

/// Sacrum holds steps back until it hears that their provider is signed in, so
/// the answer does not wait for the next heartbeat.
#[cfg(unix)]
#[tokio::test]
async fn a_confirmed_login_is_reported_at_once() {
    use futures::{SinkExt, StreamExt};

    let temp = tempfile::tempdir().unwrap();
    let claude = vertebrae_test_executables::fake_executable(
        temp.path(),
        "claude",
        r#"case "$*" in
  "auth status --help") echo "Usage: claude auth status [options]" ;;
  "auth status --json") echo '{"loggedIn": true, "email": "someone@example.com"}' ;;
  *) exit 1 ;;
esac"#,
    )
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (config, _tokens) = renewal_config(ScriptedRenewer::new(false)).await;
    let mut config = DaemonConfig {
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        ..config
    };
    config.identity.access_token_expires_at = "2099-01-01T00:00:00Z".into();
    let mut capabilities = (*config.capabilities).clone();
    capabilities.provider_binaries.anthropic = Some(claude);
    config.capabilities = Arc::new(capabilities);

    let (events_tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(Ok(frame)) = socket.next().await {
            let message: serde_json::Value = serde_json::from_slice(&frame.into_data()).unwrap();
            let reply = serde_json::json!([message[0], message[1], message[2], "phx_reply", {"status": "ok"}]);
            socket
                .send(Message::Text(reply.to_string().into()))
                .await
                .unwrap();
            events_tx.send(message).unwrap();
        }
    });
    let mut next = async |wanted: &str| {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .unwrap()
                .unwrap();
            if message[2] != "phoenix" && message[3] == wanted {
                return message[4].clone();
            }
        }
    };
    let (actor, handle) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();

    assert_eq!(next("phx_join").await["inference_version"], 1);
    let claude = |message: &serde_json::Value| message["inference"]["entries"][0].clone();
    assert_eq!(claude(&next("report").await)["status"], "unknown");

    let heartbeat = next("heartbeat").await;
    assert_eq!(
        claude(&heartbeat),
        serde_json::json!({
            "provider": "anthropic", "harness": "claude", "status": "ready",
            "operations": ["llm_inference"],
        })
    );
    assert!(!heartbeat.to_string().contains("someone"));

    actor.cast(DaemonMessage::Shutdown).unwrap();
    handle.await.unwrap();
}
