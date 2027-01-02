//! Asks the Codex App Server that runs the steps whether it is signed in.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::session::ControlSink;

use super::{
    CodexRuntime,
    models::DiscoveryControlSink,
    runtime::{OwnedThreads, attach},
};
use crate::Login;

/// `account` is null when signed out, which a Codex configured for an upstream
/// without OpenAI sign-in does not mind.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    account: Option<Value>,
    requires_openai_auth: bool,
}

impl CodexRuntime {
    pub(crate) async fn check_login(&self) -> Login {
        let control_sink: Arc<dyn ControlSink> = Arc::new(DiscoveryControlSink);
        let owned_threads = Arc::new(OwnedThreads::default());
        let Ok((connection, _, _)) =
            attach(&self.config, &control_sink, &owned_threads, None).await
        else {
            return Login::Unknown;
        };

        let answer = connection
            .request("account/read", json!({"refreshToken": false}))
            .await;
        connection.close().await;
        answer.map_or(Login::Unknown, parse_account)
    }
}

fn parse_account(answer: Value) -> Login {
    match serde_json::from_value(answer) {
        Ok(Account {
            account: None,
            requires_openai_auth: true,
        }) => Login::SignedOut,
        Ok(_) => Login::SignedIn,
        Err(_) => Login::Unknown,
    }
}
