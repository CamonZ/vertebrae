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
    let account = client
        .list_daemon_locations()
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
        Some(daemon) => client
            .rotate_credentials(&daemon.id.to_string())
            .await
            .map_err(|error| {
                format!("The backend could not renew this computer's registration: {error}")
            })?,
        None => create_named_daemon(&client, computer)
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
            && let Err(cleanup) = client.unregister_daemon(&daemon_id).await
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
    use super::fake_sacrum::{FakeSacrum, Fault};
    use super::*;
    use hegel::{HealthCheck, TestCase, generators as gs};
    use serde_json::json;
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

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Action {
        Register,
        SwitchAccount,
        LoseCredentials,
        Unregister,
        FailedExchange(Fault),
    }

    /// Whatever happens to its credentials, an installation keeps one location
    /// and each account reuses the daemon it already has for it.
    #[hegel::test(test_cases = 40, suppress_health_check = [HealthCheck::TooSlow])]
    fn an_account_never_gets_a_second_daemon_for_a_location(tc: TestCase) {
        let actions = [
            Action::Register,
            Action::SwitchAccount,
            Action::LoseCredentials,
            Action::Unregister,
            Action::FailedExchange(Fault::Unavailable),
            Action::FailedExchange(Fault::ReplyLost),
        ];
        let history = tc.draw(gs::vecs(gs::sampled_from(actions.to_vec())).max_size(12));

        runtime().block_on(async {
            let sacrum = FakeSacrum::start().await;
            let mut computer = Computer::new();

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
                    }
                    Action::FailedExchange(fault) => {
                        sacrum.fail_next_exchange(fault);
                        assert!(computer.register(&sacrum).await.is_err());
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
                        assert_eq!(owned[0].access, Some(identity.access_token));
                        assert!(matches!(
                            computer.check(&sacrum).await,
                            EnrollmentCheck::Verified { .. }
                        ));
                    }
                }

                for (account, expected) in ACCOUNTS.iter().zip(computer.daemons) {
                    let owned: Vec<_> = sacrum.daemons(account).iter().map(|d| d.id).collect();
                    assert_eq!(
                        owned,
                        Vec::from_iter(expected),
                        "{account} after {action:?}"
                    );
                }
            }
        });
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
