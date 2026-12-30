mod background;
mod managed_daemon;
mod notification_backpressure;
mod questions;
mod runtime;

use super::{
    CodexAppServerEndpoint, CodexAppServerLauncher, CodexProviderConfig, CodexRuntime,
    LaunchedCodexAppServer,
};
use async_trait::async_trait;
use std::{sync::Arc, time::Duration};
use vertebrae_core::session::{
    ControlResolution, ControlSink, EventSink, HarnessError, HarnessRuntime, SessionId,
    SessionMode, StartSessionRequest, StreamId,
};

struct TestLauncher {
    url: String,
}

#[async_trait]
impl CodexAppServerLauncher for TestLauncher {
    async fn launch(&self) -> Result<LaunchedCodexAppServer, HarnessError> {
        Ok(LaunchedCodexAppServer {
            endpoint: CodexAppServerEndpoint::WebSocketUrl(self.url.clone()),
        })
    }
}

struct AutomaticControl;

#[async_trait]
impl ControlSink for AutomaticControl {
    async fn request(
        &self,
        request: vertebrae_core::session::ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        Ok(ControlResolution {
            request_id: request.request_id,
            source: vertebrae_core::session::ResolutionSource::Consumer,
            decision: Some(vertebrae_core::session::ControlDecision::AllowOnce),
            message: None,
        })
    }
}

fn runtime_with_timeouts(url: String) -> CodexRuntime {
    CodexRuntime::new(CodexProviderConfig {
        launcher: Some(Arc::new(TestLauncher { url })),
        request_timeout: Duration::from_millis(40),
        terminal_exit_timeout: Duration::from_millis(40),
        launch_attempts: 1,
        ..Default::default()
    })
}

async fn start_test_session(
    runtime: &CodexRuntime,
    sink: Arc<dyn EventSink>,
) -> Arc<dyn vertebrae_core::session::SessionHandle> {
    runtime
        .start_session(
            StartSessionRequest {
                session_id: SessionId::new("surface-session"),
                stream_id: StreamId::new("stream"),
                mode: SessionMode::New,
                config: Default::default(),
            },
            sink,
            Arc::new(AutomaticControl),
        )
        .await
        .unwrap()
}
