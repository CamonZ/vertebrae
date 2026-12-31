//! Daemon registration and enrollment checks owned by `vtb-daemon`.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_installer::daemon_control::{self, EnrollmentCheck};
use vertebrae_sacrum_client::{
    DaemonBootstrap, DaemonLocation, DaemonServiceError, GraphqlClient, SacrumConfig,
};

use crate::enrollment::REQUEST_TIMEOUT;
use crate::{DaemonEnrollmentClient, DaemonEnrollmentStorage, DaemonIdentity, EnrolledDaemon};

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Summary printed by `vtb-daemon register`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDaemon {
    pub daemon_id: String,
    pub endpoint: String,
    pub display_name: String,
    /// Absent when the backend predates locations and could not bind one.
    pub location_id: Option<Uuid>,
}

/// Create a daemon record in Sacrum, retrying with numbered suffixes when the
/// machine name is already taken.
pub async fn create_named_daemon(
    client: &GraphqlClient,
    computer: &str,
) -> Result<DaemonBootstrap, DaemonServiceError> {
    let mut names = daemon_control::name_candidates(computer);
    let Some(first) = names.next() else {
        return client.create_daemon(None).await;
    };
    let mut result = client.create_daemon(Some(&first)).await;
    for name in names {
        if !matches!(&result, Err(DaemonServiceError::InvalidName(m)) if m.contains("taken")) {
            break;
        }
        result = client.create_daemon(Some(&name)).await;
    }
    result
}

/// Enroll the installation in `data_dir` with the configured Sacrum account.
///
/// An account has at most one daemon per installation. If it already has this
/// one, that daemon gets new credentials, so registering again after losing
/// them or after using another account never adds a second one. A backend that
/// predates locations can only recognise the daemon enrolled here last. Only a
/// daemon that this call created is removed again when enrollment fails.
pub async fn register_local_daemon(
    data_dir: &Path,
    computer: &str,
    replace_existing: bool,
) -> Result<RegisteredDaemon, Box<dyn std::error::Error>> {
    let config = SacrumConfig::load_account()
        .map_err(|error| format!("No backend is configured: {error}"))?;
    // Rotating revokes the credentials in use, so take the lock before that.
    let storage = DaemonEnrollmentStorage::begin(replace_existing)?;
    register_installation(config, storage, data_dir, computer).await
}

async fn register_installation(
    config: SacrumConfig,
    storage: DaemonEnrollmentStorage,
    data_dir: &Path,
    computer: &str,
) -> Result<RegisteredDaemon, Box<dyn std::error::Error>> {
    let location_id = LocalChatStore::ensure_installation_id(data_dir)?;

    let client = GraphqlClient::new(config.clone());
    let account = answer_in_time(client.list_daemon_locations())
        .await
        .map_err(|error| format!("The backend could not list this account's daemons: {error}"))?;
    let existing = daemon_of_location(
        &account.daemons,
        location_id,
        storage
            .previous()
            .filter(|previous| same_endpoint(&previous.endpoint, &config.base_url)),
    );
    let bound_location = account.supports_locations.then_some(location_id);

    let bootstrap = match existing {
        Some(daemon) => answer_in_time(client.rotate_credentials(&daemon.id.to_string()))
            .await
            .map_err(|error| {
                format!("The backend could not renew this computer's registration: {error}")
            })?,
        None => answer_in_time(create_named_daemon(&client, computer))
            .await
            .map_err(|error| format!("The backend could not register this computer: {error}"))?,
    };
    let daemon_id = bootstrap.daemon.id;

    let enrolled = complete_enrollment(
        storage,
        &config.base_url,
        &daemon_id,
        &bootstrap.enrollment_token,
        bound_location,
    )
    .await;
    if let Err(error) = enrolled {
        if existing.is_none()
            && let Err(cleanup) = answer_in_time(client.unregister_daemon(&daemon_id)).await
        {
            tracing::warn!(
                daemon_id = %daemon_id,
                error = %cleanup,
                "Could not remove unenrolled daemon"
            );
        }
        return Err(error);
    }

    Ok(RegisteredDaemon {
        daemon_id,
        endpoint: config.base_url,
        display_name: bootstrap.daemon.display_name,
        location_id: bound_location,
    })
}

/// Give up on a backend that stalls, because the caller may hold the enrollment
/// lock. The backend may still apply a request that was given up on.
async fn answer_in_time<T>(
    operation: impl Future<Output = Result<T, DaemonServiceError>>,
) -> Result<T, String> {
    match tokio::time::timeout(REQUEST_TIMEOUT, operation).await {
        Ok(answer) => answer.map_err(|error| error.to_string()),
        Err(_) => Err(format!(
            "no answer within {} seconds; the backend may still be processing the request",
            REQUEST_TIMEOUT.as_secs()
        )),
    }
}

/// Exchange a one-time credential and store the resulting identity.
pub async fn complete_enrollment(
    storage: DaemonEnrollmentStorage,
    endpoint: &str,
    daemon_id: &str,
    enrollment_token: &str,
    location: Option<Uuid>,
) -> Result<(), Box<dyn std::error::Error>> {
    let result = DaemonEnrollmentClient::new()?
        .exchange(endpoint, daemon_id, enrollment_token, location)
        .await?;

    storage.save(&DaemonIdentity {
        endpoint: endpoint.to_string(),
        daemon_id: result.daemon_id,
        access_token: result.access_token,
        refresh_token: result.refresh_token,
        refresh_token_expires_at: result.refresh_token_expires_at,
        access_token_expires_at: result.access_token_expires_at,
    })?;
    Ok(())
}

/// The account's daemon for `location`: the one bound to it, or else the one
/// this computer was enrolled as before daemons had locations.
fn daemon_of_location<'a>(
    daemons: &'a [DaemonLocation],
    location: Uuid,
    previous: Option<&EnrolledDaemon>,
) -> Option<&'a DaemonLocation> {
    let bound = daemons
        .iter()
        .find(|daemon| daemon.location_id == Some(location));

    bound.or_else(|| {
        let previous = Uuid::parse_str(&previous?.daemon_id).ok()?;
        daemons
            .iter()
            .find(|daemon| daemon.id == previous && daemon.location_id.is_none())
    })
}

fn same_endpoint(left: &str, right: &str) -> bool {
    left.trim_end_matches('/') == right.trim_end_matches('/')
}

/// Ask the configured account's backend whether `daemon_id` is its daemon for
/// `location`, giving up after a short timeout.
pub async fn check_enrollment(
    config: SacrumConfig,
    daemon_id: &str,
    location: Option<Uuid>,
) -> EnrollmentCheck {
    let client = GraphqlClient::new(config);
    let Ok(Ok(account)) = tokio::time::timeout(CHECK_TIMEOUT, client.list_daemon_locations()).await
    else {
        return EnrollmentCheck::Unverified;
    };

    let daemon_id = Uuid::parse_str(daemon_id).ok();
    let Some(daemon) = account
        .daemons
        .into_iter()
        .find(|daemon| Some(daemon.id) == daemon_id)
    else {
        return EnrollmentCheck::OtherAccount;
    };

    let registered_name = daemon.display_name;
    match daemon.location_id {
        None => EnrollmentCheck::Unlinked {
            registered_name,
            can_link: account.supports_locations,
        },
        bound if bound == location => EnrollmentCheck::Verified { registered_name },
        Some(_) => EnrollmentCheck::OtherLocation,
    }
}

#[cfg(test)]
#[path = "../tests/support/fake_sacrum.rs"]
mod fake_sacrum;

#[cfg(test)]
mod tests {
    use super::fake_sacrum::{FakeSacrum, Fault, Operation, Stall};
    use super::*;
    use hegel::{HealthCheck, TestCase, generators as gs};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn a_taken_name_falls_back_to_the_next_numbered_name() {
        let server = MockServer::start().await;
        let taken = json!({ "errors": [{
            "message": "name: has already been taken",
            "path": ["createDaemon"],
            "field": "name"
        }]});
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(taken))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio 2""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "createDaemon": {
                    "daemon": {
                        "id": "d-2", "status": "pending", "name": "Studio 2",
                        "display_name": "Studio 2", "inserted_at": "2026-09-05T10:00:00Z",
                        "updated_at": "2026-09-05T10:00:00Z"
                    },
                    "enrollment_token": "one-time",
                    "expires_at": "2026-09-05T12:00:00Z"
                }}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let client = GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "account".into(),
            "project".into(),
        ));
        let bootstrap = create_named_daemon(&client, " Studio ").await.unwrap();
        assert_eq!(bootstrap.daemon.name.as_deref(), Some("Studio 2"));
        server.verify().await;
    }

    const COMPUTER: &str = "Studio";
    const ACCOUNTS: [&str; 2] = ["account-a", "account-b"];

    /// One computer's files, beside the enrollments it should have.
    struct Computer {
        dir: tempfile::TempDir,
        location: Option<Uuid>,
        /// Per account, the daemon that must be reused.
        daemons: [Option<Uuid>; 2],
        signed_in: usize,
    }

    impl Computer {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().unwrap(),
                location: None,
                daemons: [None; 2],
                signed_in: 0,
            }
        }

        fn config_file(&self) -> std::path::PathBuf {
            self.dir.path().join("config/daemon.toml")
        }

        fn account(&self, sacrum: &FakeSacrum) -> SacrumConfig {
            let token = ACCOUNTS[self.signed_in].to_string();
            SacrumConfig::new(sacrum.url(), token, String::new())
        }

        async fn register(&self, sacrum: &FakeSacrum) -> Result<RegisteredDaemon, String> {
            let storage = DaemonEnrollmentStorage::begin_at(&self.config_file(), true).unwrap();
            let config = self.account(sacrum);
            register_installation(config, storage, self.dir.path(), COMPUTER)
                .await
                .map_err(|error| error.to_string())
        }

        fn saved(&self) -> Option<Vec<u8>> {
            std::fs::read(self.config_file()).ok()
        }

        /// Register while the backend withholds one answer. The deadline must
        /// release the enrollment lock and leave the saved credentials alone.
        async fn register_stalled(&self, sacrum: &FakeSacrum, stall: Stall) {
            let before = self.saved();
            let stalled = sacrum.stall_next(stall);

            give_up_after_deadline(self.register(sacrum), stalled).await;

            assert_eq!(self.saved(), before, "{stall:?}");
            DaemonEnrollmentStorage::begin_at(&self.config_file(), true)
                .unwrap_or_else(|error| panic!("{stall:?} kept the lock: {error}"));
        }

        /// Enroll like releases before locations, leaving the daemon unbound.
        async fn enroll_without_location(&self, sacrum: &FakeSacrum) -> Uuid {
            let (id, token) = sacrum.issue(ACCOUNTS[self.signed_in], "Before locations");
            let storage = DaemonEnrollmentStorage::begin_at(&self.config_file(), true).unwrap();
            complete_enrollment(storage, &sacrum.url(), &id.to_string(), &token, None)
                .await
                .unwrap();
            id
        }

        async fn check(&self, sacrum: &FakeSacrum) -> EnrollmentCheck {
            let identity = crate::config::load_daemon_identity_for_test(&self.config_file());
            let location = LocalChatStore::find_installation_id(self.dir.path()).unwrap();
            check_enrollment(self.account(sacrum), &identity.daemon_id, location).await
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    /// Run `operation` until the peer reports a stall, then move the clock to
    /// the deadline. Only the clock is simulated: sockets and timeouts are real.
    async fn give_up_after_deadline<T: std::fmt::Debug, E>(
        operation: impl Future<Output = Result<T, E>>,
        stalled: oneshot::Receiver<()>,
    ) {
        const WATCHDOG: Duration = Duration::from_secs(5);
        tokio::pin!(operation);

        tokio::select! {
            result = &mut operation => panic!("finished before the stall: {:?}", result.ok()),
            reached = tokio::time::timeout(WATCHDOG, stalled) => reached.unwrap().unwrap(),
        }

        tokio::time::pause();
        tokio::time::advance(REQUEST_TIMEOUT).await;
        tokio::time::resume();

        let result = tokio::time::timeout(WATCHDOG, operation)
            .await
            .expect("still waiting after the deadline");
        assert!(result.is_err());
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Action {
        Register,
        SwitchAccount,
        LoseCredentials,
        Unregister,
        FailedExchange(Fault),
        Stalled(Stall),
    }

    /// Whatever happens to its credentials or to the backend's answers, an
    /// installation keeps one location and each account reuses the daemon it
    /// already has for it. Only a create or cleanup without an answer can leave
    /// a daemon behind, which never has the location.
    #[hegel::test(test_cases = 40, suppress_health_check = [HealthCheck::TooSlow])]
    fn an_account_never_gets_a_second_daemon_for_a_location(tc: TestCase) {
        let mut actions = vec![
            Action::Register,
            Action::SwitchAccount,
            Action::LoseCredentials,
            Action::Unregister,
            Action::FailedExchange(Fault::Unavailable),
            Action::FailedExchange(Fault::ReplyLost),
        ];
        for operation in Operation::ALL {
            for applied in [false, true] {
                actions.push(Action::Stalled(Stall { operation, applied }));
            }
        }
        let history = tc.draw(gs::vecs(gs::sampled_from(actions)).max_size(12));

        runtime().block_on(async {
            let sacrum = FakeSacrum::start().await;
            let mut computer = Computer::new();
            let mut abandoned = [0; 2];

            for action in history {
                let account = computer.signed_in;
                match action {
                    Action::SwitchAccount => computer.signed_in = 1 - account,
                    Action::LoseCredentials => {
                        let _ = std::fs::remove_file(computer.config_file());
                    }
                    Action::Unregister => {
                        sacrum.unregister_all(ACCOUNTS[account]);
                        computer.daemons[account] = None;
                        abandoned[account] = 0;
                    }
                    Action::FailedExchange(fault) => {
                        sacrum.fail_next_exchange(fault);
                        assert!(computer.register(&sacrum).await.is_err());
                    }
                    Action::Stalled(stall) => {
                        let is_new = computer.daemons[account].is_none();
                        match stall.operation {
                            Operation::Rotate if is_new => continue,
                            Operation::Create | Operation::Unregister if !is_new => continue,
                            Operation::Unregister => sacrum.fail_next_exchange(Fault::Unavailable),
                            _ => {}
                        }
                        computer.register_stalled(&sacrum, stall).await;

                        let left_behind = match stall.operation {
                            // The backend refuses a name that a daemon left behind has.
                            Operation::Create => stall.applied && abandoned[account] == 0,
                            Operation::Unregister => !stall.applied,
                            _ => false,
                        };
                        abandoned[account] += usize::from(left_behind);
                    }
                    Action::Register => {
                        let registered = computer.register(&sacrum).await.unwrap();
                        let id = Uuid::parse_str(&registered.daemon_id).unwrap();

                        assert_eq!(*computer.daemons[account].get_or_insert(id), id);
                        let location = registered.location_id.unwrap();
                        assert_eq!(*computer.location.get_or_insert(location), location);

                        let identity =
                            crate::config::load_daemon_identity_for_test(&computer.config_file());
                        let owned = sacrum.daemons(ACCOUNTS[account]);
                        let daemon = owned.iter().find(|daemon| daemon.id == id).unwrap();
                        assert_eq!(daemon.access, Some(identity.access_token));
                        assert!(matches!(
                            computer.check(&sacrum).await,
                            EnrollmentCheck::Verified { .. }
                        ));
                    }
                }

                for (index, account) in ACCOUNTS.iter().enumerate() {
                    let (bound, unbound): (Vec<_>, Vec<_>) = sacrum
                        .daemons(account)
                        .into_iter()
                        .partition(|daemon| daemon.location.is_some());
                    let bound: Vec<_> = bound.iter().map(|daemon| daemon.id).collect();
                    let expected = Vec::from_iter(computer.daemons[index]);
                    assert_eq!(bound, expected, "{account} after {action:?}");
                    assert_eq!(
                        unbound.len(),
                        abandoned[index],
                        "{account} after {action:?}"
                    );
                }
            }
        });
    }

    /// Every operation, with its request ignored or applied, on a new and on an
    /// enrolled computer where the operation occurs.
    #[tokio::test]
    async fn a_stalled_operation_releases_the_lock_for_the_next_registration() {
        for operation in Operation::ALL {
            for applied in [false, true] {
                for enrolled in [false, true] {
                    let unreachable = match operation {
                        Operation::Rotate => !enrolled,
                        Operation::Create | Operation::Unregister => enrolled,
                        Operation::List | Operation::Exchange => false,
                    };
                    if unreachable {
                        continue;
                    }

                    let sacrum = FakeSacrum::start().await;
                    let computer = Computer::new();
                    if enrolled {
                        computer.register(&sacrum).await.unwrap();
                    }
                    if operation == Operation::Unregister {
                        sacrum.fail_next_exchange(Fault::Unavailable);
                    }
                    let stall = Stall { operation, applied };
                    computer.register_stalled(&sacrum, stall).await;

                    computer.register(&sacrum).await.unwrap();
                    assert!(matches!(
                        computer.check(&sacrum).await,
                        EnrollmentCheck::Verified { .. }
                    ));
                }
            }
        }
    }

    /// Answer one request with everything but the last byte of `body`, which
    /// follows once the returned sender is used.
    async fn withhold_last_byte(
        body: String,
    ) -> (
        String,
        oneshot::Receiver<()>,
        oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (stalled, reached) = oneshot::channel();
        let (release, released) = oneshot::channel();

        let peer = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 8192]).await.unwrap();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            let (partial, last) = body.split_at(body.len() - 1);
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(partial.as_bytes()).await.unwrap();
            stalled.send(()).unwrap();

            released.await.unwrap();
            // The client has hung up, so the write may fail.
            let _ = socket.write_all(last.as_bytes()).await;
        });
        (url, reached, release, peer)
    }

    #[tokio::test]
    async fn an_answer_completed_after_the_deadline_changes_nothing() {
        let sacrum = FakeSacrum::start().await;
        let computer = Computer::new();
        let first = computer.register(&sacrum).await.unwrap();
        let before = computer.saved();

        let list = json!({ "data": { "daemons": [] } }).to_string();
        let (url, stalled, release, peer) = withhold_last_byte(list).await;
        let storage = DaemonEnrollmentStorage::begin_at(&computer.config_file(), true).unwrap();
        let config = SacrumConfig::new(url, ACCOUNTS[0].into(), String::new());
        let listing = register_installation(config, storage, computer.dir.path(), COMPUTER);
        give_up_after_deadline(listing, stalled).await;
        release.send(()).unwrap();
        peer.await.unwrap();
        assert_eq!(computer.saved(), before);

        let tokens = json!({
            "daemon_id": first.daemon_id,
            "access_token": "late-access",
            "access_token_expires_at": "2099-01-01T00:00:00Z",
            "refresh_token": "late-refresh",
            "refresh_token_expires_at": "2099-01-01T00:00:00Z",
        });
        let (url, stalled, release, peer) = withhold_last_byte(tokens.to_string()).await;
        let storage = DaemonEnrollmentStorage::begin_at(&computer.config_file(), true).unwrap();
        let exchange = complete_enrollment(storage, &url, &first.daemon_id, "one-time", None);
        give_up_after_deadline(exchange, stalled).await;
        release.send(()).unwrap();
        peer.await.unwrap();
        assert_eq!(computer.saved(), before);

        let again = computer.register(&sacrum).await.unwrap();
        assert_eq!(again, first);
    }

    #[tokio::test]
    async fn the_same_endpoint_does_not_make_another_accounts_daemon_verified() {
        let sacrum = FakeSacrum::start().await;
        let mut computer = Computer::new();
        computer.register(&sacrum).await.unwrap();

        computer.signed_in = 1;
        assert_eq!(computer.check(&sacrum).await, EnrollmentCheck::OtherAccount);
    }

    #[tokio::test]
    async fn a_daemon_enrolled_before_locations_is_adopted_only_by_registering() {
        let sacrum = FakeSacrum::start().await;
        let computer = Computer::new();
        let id = computer.enroll_without_location(&sacrum).await;

        assert!(matches!(
            computer.check(&sacrum).await,
            EnrollmentCheck::Unlinked { can_link: true, .. }
        ));
        assert_eq!(sacrum.daemons(ACCOUNTS[0])[0].location, None);

        let registered = computer.register(&sacrum).await.unwrap();
        assert_eq!(registered.daemon_id, id.to_string());
        let daemons = sacrum.daemons(ACCOUNTS[0]);
        assert_eq!(daemons.len(), 1);
        assert_eq!(daemons[0].location, registered.location_id);
    }

    #[tokio::test]
    async fn a_copied_enrollment_does_not_take_the_original_computers_daemon() {
        let sacrum = FakeSacrum::start().await;
        let (original, copy) = (Computer::new(), Computer::new());
        let first = original.register(&sacrum).await.unwrap();
        std::fs::create_dir_all(copy.config_file().parent().unwrap()).unwrap();
        std::fs::copy(original.config_file(), copy.config_file()).unwrap();
        assert_eq!(copy.check(&sacrum).await, EnrollmentCheck::OtherLocation);

        let second = copy.register(&sacrum).await.unwrap();
        assert_ne!(second.daemon_id, first.daemon_id);
        assert_ne!(second.location_id, first.location_id);
        assert!(matches!(
            original.check(&sacrum).await,
            EnrollmentCheck::Verified { .. }
        ));
    }

    #[tokio::test]
    async fn a_backend_without_locations_registers_and_later_binds_the_same_daemon() {
        let sacrum = FakeSacrum::start().await;
        sacrum.support_locations(false);
        let mut computer = Computer::new();
        let unbound = EnrollmentCheck::Unlinked {
            registered_name: COMPUTER.into(),
            can_link: false,
        };

        let first = computer.register(&sacrum).await.unwrap();
        assert_eq!(first.location_id, None);
        assert_eq!(computer.check(&sacrum).await, unbound);

        let renewed = computer.register(&sacrum).await.unwrap();
        assert_eq!(renewed, first);
        assert_eq!(computer.check(&sacrum).await, unbound);

        computer.signed_in = 1;
        assert_eq!(computer.check(&sacrum).await, EnrollmentCheck::OtherAccount);
        computer.signed_in = 0;

        sacrum.support_locations(true);
        let bound = computer.register(&sacrum).await.unwrap();
        assert_eq!(bound.daemon_id, first.daemon_id);
        let daemons = sacrum.daemons(ACCOUNTS[0]);
        assert_eq!(daemons.len(), 1);
        assert!(daemons[0].location.is_some());
        assert_eq!(daemons[0].location, bound.location_id);
    }

    #[tokio::test]
    async fn an_unreachable_backend_leaves_the_enrollment_unverified() {
        let sacrum = FakeSacrum::start().await;
        let computer = Computer::new();
        computer.register(&sacrum).await.unwrap();
        let before = std::fs::read(computer.config_file()).unwrap();

        let offline = SacrumConfig::new("http://127.0.0.1:1".into(), "account-a".into(), "".into());
        let check = check_enrollment(offline, &Uuid::new_v4().to_string(), None).await;
        assert_eq!(check, EnrollmentCheck::Unverified);
        assert_eq!(std::fs::read(computer.config_file()).unwrap(), before);
    }
}
