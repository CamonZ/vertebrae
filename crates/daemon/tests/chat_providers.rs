#![cfg(unix)]

use std::{env, fs, path::Path, process::Command, time::Duration};

use serde_json::{Value, json};
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent, ChatRuntimeSnapshot,
    ChatRuntimeSnapshotQuery, CreateLocalChatSessionInput, LocalChatEvent, LocalChatHarnessCatalog,
    LocalChatHarnessKind, LocalChatSessionError, PathAuthorizer, UdsChatRuntimeClient,
};
use vertebrae_daemon::LocalHost;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[tokio::test]
async fn desktop_providers_survive_daemon_restart() -> TestResult {
    if let Some(home) = env::var_os("VTB_CHAT_TEST_HOME") {
        return tokio::time::timeout(
            Duration::from_secs(45),
            exercise_providers(Path::new(&home)),
        )
        .await?;
    }

    let home = tempfile::tempdir()?;
    let status = Command::new(env::current_exe()?)
        .args([
            "--exact",
            std::thread::current().name().ok_or("missing test name")?,
        ])
        .current_dir(home.path())
        .env_clear()
        .env("VTB_CHAT_TEST_HOME", home.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/false")
        .env("CLAUDE_CODE_PATH", home.path().join("missing-claude"))
        .env("CODEX_PATH", home.path().join("missing-codex"))
        .status()?;
    assert!(status.success());
    Ok(())
}

fn configure_providers(path: &Path) -> TestResult {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../harness/tests/acp/fixtures");
    let settings = format!(
        r#"
[providers.proxy]
harness = "claude"
models = ["proxy-model"]

[providers.lab]
harness = "codex"
models = ["lab-model"]

[providers.archive]
harness = "acp"
executable = "python3"
args = ["{0}/load_agent.py"]

[providers.writer]
harness = "acp"
executable = "python3"
args = ["{0}/session_agent.py", "resume"]
"#,
        fixtures.display()
    );

    fs::create_dir_all(path.parent().ok_or("missing config directory")?)?;
    fs::write(path, settings)?;
    Ok(())
}

async fn exercise_providers(home: &Path) -> TestResult {
    let path = vertebrae_sacrum_client::config_path().ok_or("missing config path")?;
    assert!(path.starts_with(home) && !path.exists());

    let mut resume_id = None;
    let mut expected = Vec::new();

    for prompt in ["first", "follow-up"] {
        let host = LocalHost::in_data_dir(home).expect("boot local host");
        let roots = PathAuthorizer::with_roots(vec![home.to_owned()]);
        let server = host.bind_uds(home, roots)?;
        let client = UdsChatRuntimeClient::connect(server.socket_path()).await?;

        if resume_id.is_none() {
            let builtins = [
                ("anthropic", LocalChatHarnessKind::Claude, None),
                ("openai", LocalChatHarnessKind::Codex, None),
            ];
            let catalog = check_profiles(&client, &builtins).await?;
            assert_eq!(catalog.providers.len(), builtins.len());
            configure_providers(&path)?;
        }

        check_configured_providers(&client).await?;
        expected.push(prompt);
        let id = turn(&client, home, prompt, resume_id.as_deref()).await?;
        if let Some(previous) = resume_id {
            assert_eq!(id, previous);
        }
        check_history(&client, &expected, &id).await?;
        resume_id = Some(id);

        drop(client);
        server.shutdown().await;
        host.shutdown().await;
    }
    Ok(())
}

async fn check_configured_providers(client: &UdsChatRuntimeClient) -> TestResult {
    let profiles = [
        ("proxy", LocalChatHarnessKind::Claude, Some("proxy-model")),
        ("lab", LocalChatHarnessKind::Codex, Some("lab-model")),
    ];
    let configured = check_profiles(client, &profiles).await?;
    let agents: Vec<_> = configured
        .providers
        .iter()
        .filter(|p| p.harness == LocalChatHarnessKind::Acp && p.available)
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(agents, ["local:acp:archive", "local:acp:writer"]);
    Ok(())
}

async fn check_profiles(
    client: &UdsChatRuntimeClient,
    expected: &[(&str, LocalChatHarnessKind, Option<&str>)],
) -> TestResult<LocalChatHarnessCatalog> {
    let ChatRuntimeSnapshot::Catalog(catalog) = client
        .query_snapshot(ChatRuntimeSnapshotQuery::Catalog)
        .await?
    else {
        return Err("expected provider catalog".into());
    };

    for &(id, kind, model) in expected {
        let profile = catalog
            .providers
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("missing provider {id}"))?;
        assert_eq!(profile.harness, kind);
        assert_eq!(profile.custom, model.is_some());
        if let Some(model) = model {
            assert_eq!(profile.default_model_id.as_deref(), Some(model));
        }

        let input = session(kind, id)?;
        let result = client
            .send_command(ChatRuntimeCommand::CreateSession(input))
            .await;
        assert!(
            matches!(result, Err(LocalChatSessionError::UnavailableHarness { harness, .. }) if harness == kind),
            "{id}: {result:?}"
        );
    }
    Ok(catalog)
}

fn session(
    harness: LocalChatHarnessKind,
    provider: &str,
) -> serde_json::Result<CreateLocalChatSessionInput> {
    serde_json::from_value(json!({
        "harness": harness,
        "backend_session_id": "backend",
        "chat_session_id": "chat",
        "provider_id": provider,
    }))
}

async fn turn(
    client: &UdsChatRuntimeClient,
    home: &Path,
    prompt: &str,
    resume_id: Option<&str>,
) -> TestResult<String> {
    let mut events = client.subscribe_events();
    let input = CreateLocalChatSessionInput {
        backend_session_id: prompt.into(),
        working_dir: Some(home.to_string_lossy().into_owned()),
        initial_prompt: Some(prompt.into()),
        provider_resume_id: resume_id.map(str::to_owned),
        ..session(LocalChatHarnessKind::Acp, "local:acp:writer")?
    };
    client
        .send_command(ChatRuntimeCommand::CreateSession(input))
        .await?;

    let mut session = None;
    loop {
        let ChatRuntimeEvent::LocalChat(event) = events.recv().await? else {
            continue;
        };
        if let LocalChatEvent::Init(init) = event {
            session = init.provider_resume_id;
        } else if let LocalChatEvent::Error(error) = event {
            return Err(error.error.into());
        } else if let LocalChatEvent::End(end) = event {
            assert!(!end.is_error);
            return session.ok_or_else(|| "missing ACP resume ID".into());
        }
    }
}

async fn check_history(client: &UdsChatRuntimeClient, expected: &[&str], id: &str) -> TestResult {
    let query = ChatRuntimeSnapshotQuery::AcpTranscript {
        conversation_id: "chat".into(),
    };
    let ChatRuntimeSnapshot::AcpTranscript(history) = client.query_snapshot(query).await? else {
        return Err("expected transcript".into());
    };
    assert_eq!(history.len(), expected.len() * 2);

    for (index, [user, assistant]) in history.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(user["kind"], "user");
        assert_eq!(user["text"], expected[index]);
        assert_eq!(assistant["kind"], "assistant");

        let reply: Value =
            serde_json::from_str(assistant["text"].as_str().ok_or("missing ACP reply")?)?;
        assert_eq!(reply["transcript"], json!(expected[..=index]));
        assert_eq!(reply["session"], id);
    }
    Ok(())
}
