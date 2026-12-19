mod types;

pub use types::{
    DaemonBootstrap, DaemonBootstrapResponse, DaemonCredentialMetadata,
    DaemonCredentialMetadataResponse, DaemonEnrollmentMetadata, DaemonEnrollmentMetadataResponse,
    DaemonRefusal, DaemonRename, DaemonResponse, DaemonServiceError, DaemonStatus, DaemonSummary,
};
pub(crate) use types::{DaemonTransport, map_client_error};

use crate::client::GraphqlClient;
use crate::queries::daemons;
use crate::queries::daemons::DAEMON_CREDENTIAL_METADATA_FIELDS;
use serde::de::DeserializeOwned;
use serde_json::Value;

impl GraphqlClient {
    fn daemon_id(id: &str) -> Result<String, DaemonServiceError> {
        uuid::Uuid::parse_str(id)
            .map(|_| id.to_owned())
            .map_err(|error| DaemonServiceError::InvalidInput {
                field: "daemon id",
                message: error.to_string(),
            })
    }

    async fn execute_daemon<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        field: &str,
        transport: DaemonTransport,
    ) -> Result<T, DaemonServiceError> {
        self.execute(query, variables, field)
            .await
            .map_err(|error| map_client_error(error, transport))
    }

    pub async fn list_fleet(&self) -> Result<Vec<DaemonSummary>, DaemonServiceError> {
        let query = with_daemon_fields(daemons::LIST_FLEET);
        let response: Vec<DaemonResponse> = self
            .execute_daemon(
                &query,
                serde_json::json!({}),
                "daemons",
                DaemonTransport::Read,
            )
            .await?;
        response
            .into_iter()
            .map(DaemonResponse::into_summary)
            .collect()
    }

    pub async fn get_daemon(&self, id: &str) -> Result<Option<DaemonSummary>, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        let query = with_daemon_fields(daemons::GET_DAEMON);
        let response: Option<DaemonResponse> = self
            .execute_daemon(
                &query,
                serde_json::json!({ "id": id }),
                "daemon",
                DaemonTransport::Read,
            )
            .await?;
        response.map(DaemonResponse::into_summary).transpose()
    }

    pub async fn get_enrollment_metadata(
        &self,
        id: &str,
    ) -> Result<Option<DaemonEnrollmentMetadata>, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        let query = crate::client::with_fragments(
            daemons::GET_DAEMON_ENROLLMENT_METADATA,
            &[DAEMON_CREDENTIAL_METADATA_FIELDS],
        );
        let response: Option<DaemonEnrollmentMetadataResponse> = self
            .execute_daemon(
                &query,
                serde_json::json!({ "id": id }),
                "daemonEnrollmentMetadata",
                DaemonTransport::Read,
            )
            .await?;
        response
            .map(DaemonEnrollmentMetadataResponse::into_metadata)
            .transpose()
    }

    pub async fn create_daemon(
        &self,
        name: Option<&str>,
    ) -> Result<DaemonBootstrap, DaemonServiceError> {
        let query = with_daemon_fields(daemons::CREATE_DAEMON);
        let variables = crate::client::Vars::new().opt("name", name).into_value();
        let response: DaemonBootstrapResponse = self
            .execute_daemon(&query, variables, "createDaemon", DaemonTransport::Write)
            .await?;
        response.into_bootstrap()
    }

    pub async fn rename_daemon(
        &self,
        id: &str,
        name: DaemonRename,
    ) -> Result<DaemonSummary, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        let mut vars = crate::client::Vars::new().set("id", id);

        vars = match name {
            DaemonRename::Unchanged => vars,
            DaemonRename::Clear => vars.set("name", Value::Null),
            DaemonRename::Set(value) => vars.set("name", value),
        };

        self.daemon_mutation_with_variables(
            daemons::RENAME_DAEMON,
            "renameDaemon",
            vars.into_value(),
        )
        .await
    }

    pub async fn set_max_concurrency(
        &self,
        id: &str,
        max_concurrency: i32,
    ) -> Result<DaemonSummary, DaemonServiceError> {
        if max_concurrency <= 0 {
            return Err(DaemonServiceError::InvalidInput {
                field: "max concurrency",
                message: "must be greater than zero".to_string(),
            });
        }

        let id = Self::daemon_id(id)?;
        self.daemon_mutation_with_variables(
            daemons::SET_DAEMON_MAX_CONCURRENCY,
            "setDaemonMaxConcurrency",
            serde_json::json!({ "id": id, "maxConcurrency": max_concurrency }),
        )
        .await
    }

    pub async fn clear_max_concurrency(
        &self,
        id: &str,
    ) -> Result<DaemonSummary, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        self.daemon_mutation_with_variables(
            daemons::CLEAR_DAEMON_MAX_CONCURRENCY,
            "clearDaemonMaxConcurrency",
            serde_json::json!({ "id": id }),
        )
        .await
    }

    pub async fn revoke_daemon(&self, id: &str) -> Result<DaemonSummary, DaemonServiceError> {
        Self::daemon_mutation(self, id, daemons::REVOKE_DAEMON, "revokeDaemon").await
    }

    pub async fn unregister_daemon(&self, id: &str) -> Result<DaemonSummary, DaemonServiceError> {
        Self::daemon_mutation(self, id, daemons::UNREGISTER_DAEMON, "unregisterDaemon").await
    }

    pub async fn rotate_credentials(
        &self,
        id: &str,
    ) -> Result<DaemonBootstrap, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        let query = with_daemon_fields(daemons::ROTATE_DAEMON_CREDENTIALS);
        let response: DaemonBootstrapResponse = self
            .execute_daemon(
                &query,
                serde_json::json!({ "id": id }),
                "rotateDaemonCredentials",
                DaemonTransport::Write,
            )
            .await?;
        response.into_bootstrap()
    }

    async fn daemon_mutation(
        &self,
        id: &str,
        document: &str,
        field: &'static str,
    ) -> Result<DaemonSummary, DaemonServiceError> {
        let id = Self::daemon_id(id)?;
        self.daemon_mutation_with_variables(document, field, serde_json::json!({ "id": id }))
            .await
    }

    async fn daemon_mutation_with_variables(
        &self,
        document: &str,
        field: &'static str,
        variables: Value,
    ) -> Result<DaemonSummary, DaemonServiceError> {
        let query = with_daemon_fields(document);
        let response: Option<DaemonResponse> = self
            .execute_daemon(&query, variables, field, DaemonTransport::Write)
            .await?;
        response
            .map(DaemonResponse::into_summary)
            .transpose()?
            .ok_or(DaemonServiceError::Refused(DaemonRefusal::NotFound))
    }
}

fn with_daemon_fields(document: &str) -> String {
    crate::client::with_fragments(document, &[daemons::DAEMON_FIELDS])
}

#[cfg(test)]
mod tests;
