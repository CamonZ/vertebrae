use std::path::Path;

use futures::{SinkExt, StreamExt};
use ractor::Actor;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use vertebrae_test_executables::fake_executable;

use super::*;
use crate::actors::daemon_supervisor::tests::sample_daemon_config;
use crate::actors::daemon_supervisor::{DaemonConfig, DaemonSupervisor};
use crate::config::ProjectEntry;

const PROJECT: &str = "5b1f7c1e-3a55-4c0e-8f0e-6f1d1f0c9b01";
/// Served here, but of no interest to the account of this daemon.
const FOREIGN: &str = "5b1f7c1e-3a55-4c0e-8f0e-6f1d1f0c9aff";

const WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Lists `PROJECT` as the only membership, and refuses all evidence.
async fn serve(listener: tokio::net::TcpListener, received: mpsc::UnboundedSender<Value>) {
    let (stream, _) = listener.accept().await.unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();

    while let Some(Ok(frame)) = socket.next().await {
        let Ok(message) = serde_json::from_slice::<Value>(&frame.into_data()) else {
            continue;
        };
        let result = if message[3] == "project_locations" {
            let location = json!({"project_id": PROJECT, "generation": "g1", "sequence": null});
            json!({"status": "ok", "response": {"locations": [location]}})
        } else if message[4].get("evidence").is_some() {
            json!({"status": "error", "response": {"reason": "unknown_project"}})
        } else {
            json!({"status": "ok", "response": {}})
        };
        let reply = json!([message[0], message[1], message[2], "phx_reply", result]);

        if message[3] == "report" || message[3] == "heartbeat" && message[2] != "phoenix" {
            let _ = received.send(message);
        }
        if socket.send(Message::text(reply.to_string())).await.is_err() {
            return;
        }
    }
}

fn config(dir: &Path, base_url: String) -> DaemonConfig {
    let projects = [(PROJECT, "1.79.0"), (FOREIGN, "1.70.0")].map(|(project_id, toolchain)| {
        let root = dir.join(project_id);
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("toolchain"), format!("{toolchain}\n")).unwrap();
        ProjectEntry {
            slug: project_id.into(),
            project_id: project_id.into(),
            path: root.to_str().unwrap().into(),
        }
    });
    fake_executable(
        dir,
        "rustc",
        "version=1.85.0\n[ -f toolchain ] && read -r version < toolchain\necho \"rustc $version\"",
    )
    .unwrap();

    let mut config = DaemonConfig {
        base_url,
        evidence: Some(Arc::default()),
        ..sample_daemon_config()
    }
    .with_projects(Arc::new(move || Ok(projects.to_vec())));
    let mut capabilities = (*config.capabilities).clone();
    capabilities.platform = crate::HostPlatform::Other { os: "linux".into() };
    capabilities.shell_path = dir.to_str().unwrap().into();
    capabilities.provider_config_path = Some(dir.join("config.toml"));
    config.capabilities = Arc::new(capabilities);
    config.resources = Arc::new(crate::ResourceMonitor::new(|_| {
        let measured = [("cpu_cores", 8), ("memory_mib", 900), ("disk_mib", 70)];
        Ok(measured.map(|(name, it)| (name.to_owned(), it)).into())
    }));
    config
}

/// The next message, which has to have evidence or not.
async fn next(received: &mut mpsc::UnboundedReceiver<Value>, has_evidence: bool) -> Value {
    loop {
        let message = tokio::time::timeout(WAIT, received.recv())
            .await
            .expect("the daemon sends something")
            .expect("the daemon is connected");
        if message[4].get("evidence").is_some() == has_evidence {
            return message[4].clone();
        }
    }
}

/// Refused evidence must not cost the daemon its liveness, resources or
/// providers, so these never share a message.
#[tokio::test]
async fn evidence_is_sent_on_its_own_and_only_for_memberships() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = config(
        dir.path(),
        format!("http://{}", listener.local_addr().unwrap()),
    );
    let (sender, mut received) = mpsc::unbounded_channel();
    tokio::spawn(serve(listener, sender));
    let (daemon, stopped) = Actor::spawn(None, DaemonSupervisor, config).await.unwrap();

    let report = next(&mut received, false).await;
    assert!(report["capabilities"]["providers"].is_object(), "{report}");
    assert_eq!(report["resources"]["cpu_cores"], 8);

    let message = next(&mut received, true).await;
    assert_eq!(message.as_object().unwrap().len(), 1, "{message}");
    let rust: Vec<&Value> = message["evidence"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["name"] == "rust")
        .collect();
    assert_eq!(
        rust,
        [
            &json!({"kind": "tool", "name": "rust", "status": "ready", "version": "1.85.0"}),
            &json!({"kind": "tool", "name": "rust", "status": "ready", "version": "1.79.0", "project_id": PROJECT}),
        ]
    );
    for private in [FOREIGN, dir.path().to_str().unwrap(), "rustc"] {
        assert!(!message.to_string().contains(private), "{private}");
    }

    daemon.cast(DaemonMessage::PublishHeartbeat).unwrap();
    let heartbeat = next(&mut received, false).await;
    assert_eq!(heartbeat["resources"]["cpu_cores"], 8);
    next(&mut received, true).await;

    // The owner's checks may say otherwise, so nothing is claimed without them.
    std::fs::write(dir.path().join("config.toml"), "capability_checks = 1").unwrap();
    for _ in 0..2 {
        daemon.cast(DaemonMessage::PublishHeartbeat).unwrap();
        next(&mut received, false).await;
    }
    daemon.cast(DaemonMessage::Shutdown).unwrap();
    tokio::time::timeout(WAIT, stopped).await.unwrap().unwrap();
    while let Ok(message) = received.try_recv() {
        assert!(message[4].get("evidence").is_none(), "{message}");
    }
}
