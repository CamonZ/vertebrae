pub const DAEMON_FIELDS: &str = r#"
    fragment DaemonFields on Daemon {
        id
        status
        name
        display_name
        max_concurrency
        enrolled_at
        inserted_at
        updated_at
        daemon_version
        os
        architecture
        host
        started_at
        last_seen_at
        report_version
        capabilities
        connection_status
        health
        health_reason
    }
"#;

/// Sacrum excludes removed tombstones from this list.
pub const LIST_FLEET: &str = r#"
    query ListDaemonFleet {
        daemons { ...DaemonFields }
    }
"#;

/// Unknown and foreign ids resolve to null without disclosure.
pub const GET_DAEMON: &str = r#"
    query GetDaemon($id: Uuid4!) {
        daemon(id: $id) { ...DaemonFields }
    }
"#;

pub const DAEMON_CREDENTIAL_METADATA_FIELDS: &str = r#"
    fragment DaemonCredentialMetadataFields on DaemonCredentialMetadata {
        id
        credential_kind
        status
        expires_at
        consumed_at
        revoked_at
        inserted_at
        updated_at
    }
"#;

pub const GET_DAEMON_ENROLLMENT_METADATA: &str = r#"
    query GetDaemonEnrollmentMetadata($id: Uuid4!) {
        daemonEnrollmentMetadata(id: $id) {
            daemon_id
            status
            enrolled_at
            credentials { ...DaemonCredentialMetadataFields }
        }
    }
"#;

pub const CREATE_DAEMON: &str = r#"
    mutation CreateDaemon($name: String) {
        createDaemon(name: $name) {
            daemon { ...DaemonFields }
            enrollment_token
            expires_at
        }
    }
"#;

/// Omitted `name` leaves it unchanged; `name: null` clears it.
pub const RENAME_DAEMON: &str = r#"
    mutation RenameDaemon($id: Uuid4!, $name: String) {
        renameDaemon(id: $id, name: $name) { ...DaemonFields }
    }
"#;

pub const SET_DAEMON_MAX_CONCURRENCY: &str = r#"
    mutation SetDaemonMaxConcurrency($id: Uuid4!, $maxConcurrency: Int!) {
        setDaemonMaxConcurrency(id: $id, maxConcurrency: $maxConcurrency) { ...DaemonFields }
    }
"#;

pub const CLEAR_DAEMON_MAX_CONCURRENCY: &str = r#"
    mutation ClearDaemonMaxConcurrency($id: Uuid4!) {
        clearDaemonMaxConcurrency(id: $id) { ...DaemonFields }
    }
"#;

pub const REVOKE_DAEMON: &str = r#"
    mutation RevokeDaemon($id: Uuid4!) {
        revokeDaemon(id: $id) { ...DaemonFields }
    }
"#;

pub const UNREGISTER_DAEMON: &str = r#"
    mutation UnregisterDaemon($id: Uuid4!) {
        unregisterDaemon(id: $id) { ...DaemonFields }
    }
"#;

pub const ROTATE_DAEMON_CREDENTIALS: &str = r#"
    mutation RotateDaemonCredentials($id: Uuid4!) {
        rotateDaemonCredentials(id: $id) {
            daemon { ...DaemonFields }
            enrollment_token
            expires_at
        }
    }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_queries_stay_account_scoped_and_token_free_for_metadata() {
        for op in [
            LIST_FLEET,
            GET_DAEMON,
            GET_DAEMON_ENROLLMENT_METADATA,
            CREATE_DAEMON,
            RENAME_DAEMON,
            SET_DAEMON_MAX_CONCURRENCY,
            CLEAR_DAEMON_MAX_CONCURRENCY,
            REVOKE_DAEMON,
            UNREGISTER_DAEMON,
            ROTATE_DAEMON_CREDENTIALS,
        ] {
            assert!(!op.contains("project_id"));
        }
        assert!(!DAEMON_CREDENTIAL_METADATA_FIELDS.contains("token"));
        assert!(!DAEMON_CREDENTIAL_METADATA_FIELDS.contains("hash"));
        assert!(LIST_FLEET.contains("query ListDaemonFleet"));
        assert!(CREATE_DAEMON.contains("mutation CreateDaemon($name: String)"));
        assert!(RENAME_DAEMON.contains("mutation RenameDaemon($id: Uuid4!, $name: String)"));
    }
}
