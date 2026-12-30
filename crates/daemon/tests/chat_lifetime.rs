#![cfg(unix)]

//! What the daemon keeps, in real processes, while chats open and close.
//! Run it with `--nocapture` to read the measurements.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use tokio::sync::broadcast::Receiver;
use vertebrae_chat_runtime::{
    ChatRuntimeClient, ChatRuntimeCommand, ChatRuntimeEvent, CreateLocalChatSessionInput,
    LocalChatEvent, LocalChatHarnessKind, LocalChatTurnSettings, PathAuthorizer,
    UdsChatRuntimeClient,
};
use vertebrae_daemon::LocalHost;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const CHATS: usize = 20;
const AGENT: &str = "session_agent.py";

#[tokio::test]
async fn agent_processes_end_with_their_chats() -> TestResult {
    if let Some(home) = env::var_os("VTB_CHAT_TEST_HOME") {
        return tokio::time::timeout(Duration::from_secs(90), exercise(Path::new(&home))).await?;
    }

    let home = tempfile::tempdir()?;
    let status = Command::new(env::current_exe()?)
        .args(["--exact", "agent_processes_end_with_their_chats"])
        .args(env::args().filter(|arg| arg == "--nocapture"))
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

async fn exercise(home: &Path) -> TestResult {
    let config = vertebrae_sacrum_client::config_path().ok_or("missing config path")?;
    assert!(config.starts_with(home));
    let agent = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../harness/tests/acp/fixtures")
        .join(AGENT);
    fs::create_dir_all(config.parent().ok_or("missing config directory")?)?;
    fs::write(
        config,
        format!(
            "[providers.writer]\nharness = \"acp\"\nexecutable = \"python3\"\nargs = [\"{}\", \"resume\"]\n",
            agent.display()
        ),
    )?;

    let host = LocalHost::in_data_dir(home).expect("boot local host");
    let server = host.bind_uds(home, PathAuthorizer::with_roots(vec![home.to_owned()]))?;
    let client = UdsChatRuntimeClient::connect(server.socket_path()).await?;

    // A chat in the middle of a turn, which nothing below may end.
    let busy = directory(home, "busy")?;
    fs::write(busy.join("hold"), "")?;
    let mut busy_events = client.subscribe_events();
    open(&client, &busy, "busy", None).await?;
    while !busy.join("turn-started").exists() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let place = directory(home, "chats")?;
    let kept = cycles(&client, &place, "kept", false).await?;
    assert_eq!(agents()?.len(), 1 + CHATS);
    for index in 0..CHATS {
        close(&client, &format!("kept-{index}")).await?;
    }
    wait_for_agents(1).await?;

    let closed = cycles(&client, &place, "closed", true).await?;
    wait_for_agents(1).await?;
    println!("without closing: {kept}\nwith closing:    {closed}");

    fs::remove_file(busy.join("hold"))?;
    answered(&mut busy_events, "busy").await?;
    close(&client, "busy").await?;
    wait_for_agents(0).await?;

    drop(client);
    server.shutdown().await;
    host.shutdown().await;
    Ok(())
}

/// Opens each chat, sends to it twice, and measures. A closed chat is opened again too.
async fn cycles(
    client: &UdsChatRuntimeClient,
    place: &Path,
    name: &str,
    closes: bool,
) -> TestResult<String> {
    let (mut opens, mut sends) = (Vec::new(), Vec::new());
    let mut most = 0;
    for index in 0..CHATS {
        let id = format!("{name}-{index}");
        let mut events = client.subscribe_events();
        let started = Instant::now();
        open(client, place, &id, None).await?;
        let resume = answered(&mut events, &id).await?;
        opens.push(started.elapsed());

        let started = Instant::now();
        client
            .send_command(ChatRuntimeCommand::SendMessage {
                backend_session_id: id.clone(),
                content: "again".into(),
                settings: LocalChatTurnSettings::default(),
            })
            .await?;
        answered(&mut events, &id).await?;
        sends.push(started.elapsed());
        most = most.max(agents()?.len());

        if closes {
            close(client, &id).await?;
            wait_for_agents(1).await?;
            open(client, place, &id, resume.clone()).await?;
            assert_eq!(answered(&mut events, &id).await?, resume);
            close(client, &id).await?;
            wait_for_agents(1).await?;
        }
    }
    let left = agents()?;
    let memory: u64 = left.iter().sum::<u64>() / 1024;
    Ok(format!(
        "at most {most} agents, {} left using {memory} MB; first answer {:?}, next answer {:?} (medians)",
        left.len(),
        median(opens),
        median(sends)
    ))
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort_unstable();
    times[times.len() / 2]
}

fn directory(home: &Path, name: &str) -> TestResult<PathBuf> {
    let path = home.join(name);
    fs::create_dir(&path)?;
    Ok(path)
}

/// The memory, in KB, of each agent process this test's daemon runs.
fn agents() -> TestResult<Vec<u64>> {
    let output = Command::new("ps")
        .args(["-axo", "ppid=,rss=,command="])
        .output()?;
    let daemon = std::process::id().to_string();
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains(AGENT))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == daemon).then(|| fields.next()?.parse().ok())?
        })
        .collect())
}

async fn wait_for_agents(count: usize) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(10);
    while agents()?.len() != count {
        assert!(Instant::now() < deadline, "{:?} agents", agents()?);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

async fn open(
    client: &UdsChatRuntimeClient,
    place: &Path,
    id: &str,
    resume: Option<String>,
) -> TestResult {
    let input: CreateLocalChatSessionInput = serde_json::from_value(serde_json::json!({
        "harness": LocalChatHarnessKind::Acp,
        "backend_session_id": id,
        "chat_session_id": format!("chat-{id}"),
        "provider_id": "local:acp:writer",
        "working_dir": place,
        "initial_prompt": "hello",
        "provider_resume_id": resume,
    }))?;
    client
        .send_command(ChatRuntimeCommand::CreateSession(input))
        .await?;
    Ok(())
}

async fn close(client: &UdsChatRuntimeClient, id: &str) -> TestResult {
    client
        .send_command(ChatRuntimeCommand::CloseSession {
            backend_session_id: id.into(),
        })
        .await?;
    Ok(())
}

/// Waits for the turn of `id` to end, and returns its resume ID if it was told.
async fn answered(events: &mut Receiver<ChatRuntimeEvent>, id: &str) -> TestResult<Option<String>> {
    let mut resume = None;
    loop {
        let ChatRuntimeEvent::LocalChat(event) = events.recv().await? else {
            continue;
        };
        match event {
            LocalChatEvent::Init(init) if init.backend_session_id == id => {
                resume = init.provider_resume_id;
            }
            LocalChatEvent::Error(error) if error.backend_session_id == id => {
                return Err(error.error.into());
            }
            LocalChatEvent::End(end) if end.backend_session_id == id => {
                assert!(!end.is_error);
                return Ok(resume);
            }
            _ => {}
        }
    }
}
