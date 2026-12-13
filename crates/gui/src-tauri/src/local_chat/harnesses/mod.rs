pub(crate) mod acp;
mod catalog;
pub(crate) mod claude;
pub(crate) mod codex;
mod interactive;
pub(crate) mod shared;
pub(crate) mod structured_run;

use crate::local_chat::LocalChatProviderSelection;
use crate::local_chat::{
    HarnessCreateSessionInput as Input, LocalChatEvent, LocalChatHarnessInfo as Info,
    LocalChatHarnessKind as Kind, LocalChatProviderInfo, LocalChatRuntime as Runtime,
    LocalChatSessionError as Error, LocalChatSessionWarningEvent, LocalChatSpeedTierOption,
    LocalChatTurnSettings as Settings, StructuredRunInput,
};
use async_trait::async_trait;
#[cfg(test)]
pub(crate) use interactive::InteractiveSession;
use interactive::{Launch, Sessions};
use vertebrae_core::session::{SpeedTier, TurnId, TurnSettings};

/// Provider decisions made before entering the shared session lifecycle.
struct Policy {
    kind: Kind,
    default_model: &'static str,
    terminal_window: Option<u32>,
    prestart: bool,
    compaction: bool,
    background_send: bool,
    missing_turn_error: Option<&'static str>,
    turn_id: fn(&str, u32) -> TurnId,
    normalize: fn(Settings) -> Result<TurnSettings, Error>,
}

impl Policy {
    const fn new(
        kind: Kind,
        default_model: &'static str,
        normalize: fn(Settings) -> Result<TurnSettings, Error>,
    ) -> Self {
        Self {
            kind,
            default_model,
            normalize,
            terminal_window: None,
            prestart: false,
            compaction: false,
            background_send: false,
            missing_turn_error: None,
            turn_id: |_, _| TurnId::new(uuid::Uuid::new_v4().to_string()),
        }
    }
}

fn settings(s: Settings) -> TurnSettings {
    TurnSettings {
        speed_tier: s.speed_tier.as_deref().and_then(SpeedTier::parse),
        model: s.model_id,
        reasoning_effort: s.reasoning_effort,
        permission_mode: s.permission_mode,
    }
}

/// A custom provider owns its model list, including its fallback.
fn resolve_model(
    provider: Option<&LocalChatProviderSelection>,
    requested: Option<&str>,
    builtin: impl FnOnce() -> (Option<String>, Option<String>),
) -> (Option<String>, Option<String>) {
    let Some(provider) = provider else {
        return builtin();
    };
    let (model, warning) = provider.resolve_model(requested);
    (Some(model), warning)
}

fn warn(runtime: &Runtime, input: &Input, harness: Kind, warning: String) {
    runtime
        .event_sink()
        .emit(LocalChatEvent::Warning(LocalChatSessionWarningEvent {
            backend_session_id: input.backend_session_id.clone(),
            harness,
            turn_id: None,
            thread_id: None,
            is_root: true,
            warning,
        }));
}

fn speed_tiers(
    models: &[vertebrae_core::session::ModelCapability],
) -> Vec<LocalChatSpeedTierOption> {
    if !models.iter().any(|m| {
        m.supported_speed_tiers
            .contains(&vertebrae_core::session::SpeedTier::Fast)
    }) {
        return Vec::new();
    }

    [("default", "Standard"), ("fast", "Fast")]
        .into_iter()
        .map(|(id, label)| LocalChatSpeedTierOption {
            id: id.into(),
            label: label.into(),
            is_default: id == "default",
        })
        .collect()
}

type Catalog = Result<(Info, Vec<LocalChatProviderInfo>), Error>;

#[async_trait]
trait Provider: Send + Sync {
    fn sessions(&self) -> &Sessions;
    const POLICY: Policy;

    fn kind(&self) -> Kind {
        Self::POLICY.kind
    }

    fn initial_settings(&self, _: &Input) -> Settings {
        Settings::default()
    }

    async fn info(&self) -> Info;

    async fn prewarm(&self) {}

    async fn catalog_entries(&self) -> Catalog {
        Ok((self.info().await, vec![]))
    }

    async fn prepare(&self, input: &Input, runtime: &Runtime) -> Result<Launch, Error>;

    async fn run_structured(&self, _: StructuredRunInput) -> Result<serde_json::Value, Error> {
        Err(Error::UnsupportedHarness(self.kind()))
    }
}

#[async_trait]
impl<P: Provider> crate::local_chat::LocalChatHarness for P {
    fn kind(&self) -> Kind {
        Provider::kind(self)
    }

    fn starts_sessions_ahead(&self) -> bool {
        P::POLICY.prestart
    }

    async fn info(&self) -> Info {
        Provider::info(self).await
    }

    async fn prewarm(&self) {
        Provider::prewarm(self).await
    }

    async fn catalog_entries(&self) -> Catalog {
        Provider::catalog_entries(self).await
    }

    async fn run_structured(&self, input: StructuredRunInput) -> Result<serde_json::Value, Error> {
        Provider::run_structured(self, input).await
    }

    async fn create_session(&self, input: Input, runtime: Runtime) -> Result<(), Error> {
        interactive::start(self, input, runtime).await
    }

    async fn has_session(&self, id: &str) -> bool {
        self.sessions().get(id).is_ok()
    }

    async fn send_message(&self, id: &str, content: &str, settings: Settings) -> Result<(), Error> {
        self.sessions()
            .get(id)?
            .send(content.to_owned(), settings)
            .await
    }

    async fn close_session(&self, id: &str) -> Result<(), Error> {
        self.sessions().get(id)?.close().await
    }

    async fn interrupt_turn(&self, id: &str, expected: Option<&str>) -> Result<(), Error> {
        self.sessions().get(id)?.interrupt(expected).await
    }

    async fn steer_turn(&self, id: &str, expected: &str, content: String) -> Result<String, Error> {
        let handle = self.sessions().get(id)?.handle()?;
        handle
            .steer(&vertebrae_core::session::TurnId::new(expected), content)
            .await
            .map(|id| id.to_string())
            .map_err(|e| interactive::failure(e, Error::SendFailed))
    }

    async fn compact_session(&self, id: &str) -> Result<(), Error> {
        self.sessions().get(id)?.compact().await
    }
}
