use hegel::generators as gs;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use vertebrae_sacrum_client::CheckedKind;
use vertebrae_test_executables::fake_executable;

use super::*;

/// A machine with nothing but what a test installs.
struct Machine {
    dir: tempfile::TempDir,
    host: Host,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::for_tests(
            HostPlatform::Other { os: "linux".into() },
            dir.path().to_str().unwrap(),
            dir.path(),
        );
        Self { dir, host }
    }

    fn with(self, name: &str, script: &str) -> Self {
        fake_executable(self.dir.path(), name, script).unwrap();
        self
    }

    async fn service(&self, service: Service) -> Finding {
        Probe::Service(service).run(&self.host, None).await
    }

    async fn custom(&self, command: &[&str]) -> Finding {
        let check = CapabilityCheck {
            kind: CheckedKind::Service,
            name: "redis".into(),
            command: command.iter().map(|it| (*it).to_owned()).collect(),
            project_id: None,
            timeout_seconds: 1,
            cache_seconds: 60,
        };
        Probe::Custom(check).run(&self.host, None).await
    }
}

fn ready(version: &str) -> Finding {
    Finding::Ready(Some(version.into()))
}

#[test]
fn versions_are_read_from_what_tools_print() {
    for (printed, expected) in [
        ("rustc 1.85.0 (4d91de4e4 2025-02-17)", Some("1.85.0")),
        ("rustc 1.93.0-nightly (4d91de4e4 2025-02-17)", None),
        ("forge v0.2.3 (1a743bd24ca2, stable channel)", Some("0.2.3")),
        ("Docker version 27.3.1, build ce12230", Some("27.3.1")),
        (
            "Docker version 20.10.25+dfsg1, build b82b9f3",
            Some("20.10.25"),
        ),
        (
            "psql (PostgreSQL) 16.4 (Debian 16.4-1.pgdg120+1)",
            Some("16.4"),
        ),
        ("17beta1", None),
        ("nats-server: v2.10.22\n", Some("2.10.22")),
        ("Xcode 26.1\nBuild version 17B55", Some("26.1")),
        ("27.3.4.2.1\n", Some("27.3.4.2")),
        ("1.18.0-rc.1", None),
        ("", None),
        ("no version", None),
        ("1234567890", None),
        ("1..2", None),
    ] {
        assert_eq!(printed_version(printed).as_deref(), expected, "{printed}");
    }
}

/// Whatever a check prints, only what Sacrum's pattern for versions matches is
/// kept of it.
#[hegel::test(test_cases = 500)]
fn only_plain_versions_are_kept(tc: hegel::TestCase) {
    let sacrum = regex::Regex::new(r"\A[0-9]{1,9}(?:\.[0-9]{1,9}){0,3}\z").unwrap();
    let pieces = vec![
        "1",
        "20",
        "1234567890",
        ".",
        "v",
        "+",
        "-rc",
        " ",
        "\n",
        "key=s3",
        "é",
    ];
    let length = tc.draw(gs::integers::<usize>().max_value(8));
    let printed: String = (0..length)
        .map(|_| tc.draw(gs::sampled_from(pieces.clone())))
        .collect();

    for kept in [version(&printed), printed_version(&printed)] {
        assert!(
            kept.as_deref().is_none_or(|kept| sacrum.is_match(kept)),
            "{printed:?} became {kept:?}"
        );
    }
    if sacrum.is_match(&printed) {
        assert_eq!(version(&printed), Some(printed));
    }
}

#[tokio::test]
async fn an_installed_client_is_not_a_working_service() {
    let machine = Machine::new()
        .with(
            "docker",
            "[ \"$1\" = --version ] && echo 'Docker version 27.3.1, build x' && exit\n\
             echo 'permission denied: unix:///var/run/docker.sock' >&2\nexit 1",
        )
        .with("podman", "echo 5.2.0");
    let docker = TOOLS.iter().find(|tool| tool.name == "docker").unwrap();

    assert_eq!(
        Probe::Tool(docker).run(&machine.host, None).await,
        ready("27.3.1")
    );
    assert_eq!(machine.service(Service::Docker).await, Finding::Unavailable);
    assert_eq!(machine.service(Service::Podman).await, ready("5.2.0"));

    let empty = Machine::new();
    assert_eq!(
        Probe::Tool(docker).run(&empty.host, None).await,
        Finding::Missing
    );
    assert_eq!(empty.service(Service::Docker).await, Finding::Missing);
}

#[tokio::test]
async fn postgres_is_ready_without_a_login_but_timescaledb_needs_one() {
    use Service::{Postgresql, Timescaledb};

    let missing = Machine::new();
    assert_eq!(missing.service(Postgresql).await, Finding::Missing);

    for (code, expected) in [
        (1, Finding::Unavailable),
        (2, Finding::Unavailable),
        (3, Finding::Unknown),
    ] {
        let machine = Machine::new().with("pg_isready", &format!("exit {code}"));
        assert_eq!(machine.service(Postgresql).await, expected, "{code}");
        assert_eq!(machine.service(Timescaledb).await, expected, "{code}");
    }

    let no_login = Machine::new()
        .with("pg_isready", "")
        .with("psql", "echo 'no password supplied' >&2; exit 2");
    assert_eq!(no_login.service(Postgresql).await, Finding::Ready(None));
    assert_eq!(no_login.service(Timescaledb).await, Finding::Unknown);

    for (extension, expected) in [
        ("2.17.2|loaded", ready("2.17.2")),
        ("2.17.2|not loaded", Finding::Unavailable),
        ("2.17.2|hidden", Finding::Unknown),
        ("", Finding::Unavailable),
    ] {
        let machine = Machine::new().with("pg_isready", "").with(
            "psql",
            &format!(
                "case \"$*\" in *'SHOW server_version'*) echo '16.4 (Homebrew)';; \
                 *) echo '{extension}';; esac"
            ),
        );
        assert_eq!(machine.service(Postgresql).await, ready("16.4"));
        assert_eq!(machine.service(Timescaledb).await, expected, "{extension}");
    }
}

#[tokio::test]
async fn nats_is_ready_once_it_introduces_itself() {
    for (greeting, expected) in [
        (
            "INFO {\"server_name\":\"secret\",\"version\":\"2.10.22\",\"auth_required\":true}\r\n",
            Finding::Ready(Some("2.10.22".into())),
        ),
        ("SSH-2.0-OpenSSH_9.9\r\n", Finding::Unavailable),
        ("", Finding::Unavailable),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = async {
            let (mut client, _) = listener.accept().await.unwrap();
            client.write_all(greeting.as_bytes()).await.unwrap();
        };

        let (finding, ()) = tokio::join!(nats(address), server);
        assert_eq!(finding, Some(expected), "{greeting}");

        drop(listener);
        assert_eq!(nats(address).await, Some(Finding::Unavailable));
    }
}

#[tokio::test]
async fn a_custom_check_reports_its_exit_code_and_at_most_a_version() {
    let machine = Machine::new().with("check", "echo \"$2\"; echo token=s3cret >&2; exit $1");

    for (args, expected) in [
        (["0", "7.4.1"], ready("7.4.1")),
        (["0", "password 123456"], Finding::Ready(None)),
        (["0", "redis 7.4.1 token=s3cret"], Finding::Ready(None)),
        (["1", "7.4.1"], Finding::Unavailable),
    ] {
        let finding = machine.custom(&["check", args[0], args[1]]).await;
        assert_eq!(finding, expected, "{args:?}");
    }

    for absent in ["absent", "/absent/check"] {
        assert_eq!(machine.custom(&[absent]).await, Finding::Unknown);
    }
    let by_path = machine.dir.path().join("check");
    let by_path = by_path.to_str().unwrap();
    assert_eq!(machine.custom(&[by_path, "0", "7"]).await, ready("7"));
}

/// What a check started is gone afterwards, however the check ended.
#[tokio::test]
async fn a_check_ends_in_time_with_all_it_started() {
    let machine = Machine::new()
        .with("hang", "/bin/sleep 60 & echo $! > child; wait")
        .with("leave", "/bin/sleep 60 & echo $! > child; echo 1.2")
        .with("flood", "while :; do echo 1.2; done");

    for (command, expected) in [("hang", Finding::Unknown), ("leave", ready("1.2"))] {
        assert_eq!(machine.custom(&[command]).await, expected, "{command}");

        let child = std::fs::read_to_string(machine.dir.path().join("child")).unwrap();
        wait_until_gone(child.trim()).await;
    }
    assert_eq!(machine.custom(&["flood"]).await, Finding::Unknown);
}

async fn wait_until_gone(pid: &str) {
    let is_running = || {
        let listed = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&listed.stdout).trim().to_owned();
        !state.is_empty() && !state.starts_with('Z')
    };

    let gone = async {
        while is_running() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .expect("the process was killed");
}
