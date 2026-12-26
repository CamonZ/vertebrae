//! Validated, revision-checked shared settings mutation and redacted snapshot
//! handlers for `local-server`, matching `commands/settings.rs` semantics.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use vertebrae_core::{
    DecisionModelConfig, ProviderId, ProviderProfile, ProviderWireApi, StepHarness,
};
use vertebrae_credentials::{OsSecretStore, SecretStore, new_reference};
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory};
use vertebrae_sacrum_client::config::ObservabilityConfig;
use vertebrae_sacrum_client::{
    VertebraeConfigFile, config_path, load_config_file, save_config_file,
};

use crate::local_server::handlers::LocalServerState;
use crate::local_server::protocol::{
    AcpAgentSettingsDto, ApiError, DecisionModelSettingsDto, EnvironmentEditDto, LocalServerResult,
    ProviderSettingsDto, SecretEditDto, SettingsEditDto, SharedSettingsDto,
};

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request(message)
}

fn nonblank(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn env_present(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

pub(super) fn validate_sacrum_url(url: &str) -> Result<(), ApiError> {
    let parsed = url::Url::parse(url)
        .map_err(|_| invalid("Backend URL must be a valid HTTP or HTTPS URL"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(invalid("Backend URL must be a valid HTTP or HTTPS URL"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(invalid("Backend URL must not contain embedded credentials"));
    }
    Ok(())
}

pub(super) fn validate_sacrum_token(token: &str) -> Result<(), ApiError> {
    if token.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return Err(invalid(
            "Backend API token contains characters that cannot be sent in an Authorization header",
        ));
    }
    Ok(())
}

fn endpoint(value: &str) -> Result<(), ApiError> {
    validate_sacrum_url(value)?;
    let parsed = url::Url::parse(value).map_err(|_| invalid("Enter a valid endpoint."))?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(invalid(
            "Endpoints must not contain query parameters or fragments.",
        ));
    }
    Ok(())
}

fn safe_endpoint(value: &str) -> String {
    match url::Url::parse(value) {
        Ok(url)
            if url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none() =>
        {
            value.into()
        }
        _ => String::new(),
    }
}

fn endpoint_hidden(value: Option<&str>) -> bool {
    value.is_some_and(|v| !v.is_empty() && safe_endpoint(v).is_empty())
}

fn validate_endpoint_update(
    new_url: &str,
    stored: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let trimmed = new_url.trim();
    if trimmed.is_empty() && endpoint_hidden(stored) {
        return Err(invalid(
            "The stored endpoint contains sensitive URL components. Enter a safe replacement endpoint before saving.",
        ));
    }
    if !trimmed.is_empty() {
        endpoint(trimmed)?;
    }
    Ok(nonblank(new_url.to_owned()))
}

fn edit_secret(target: &mut Option<String>, edit: SecretEditDto) -> Result<(), ApiError> {
    match edit {
        SecretEditDto::Keep => {}
        SecretEditDto::Clear => *target = None,
        SecretEditDto::Migrate => {
            return Err(invalid(
                "Only provider API keys can be moved to the OS credential store.",
            ));
        }
        SecretEditDto::Replace(value) => {
            let value = nonblank(value)
                .ok_or_else(|| invalid("Enter a nonblank replacement credential."))?;
            validate_sacrum_token(&value)?;
            *target = Some(value);
        }
    }
    Ok(())
}

fn key_storage(literal: Option<&str>, reference: Option<&str>) -> &'static str {
    if reference.is_some() {
        "os"
    } else if literal.is_some() {
        "config"
    } else {
        "none"
    }
}

fn decision_factory(config: &VertebraeConfigFile) -> HarnessRuntimeFactory {
    HarnessRuntimeFactory::new(HarnessFactoryConfig {
        provider_profiles: config.providers.clone(),
        ..Default::default()
    })
}

fn provider_settings(id: &ProviderId, p: &ProviderProfile) -> ProviderSettingsDto {
    let raw_endpoint = p.url.as_deref().or(p.base_url.as_deref());
    ProviderSettingsDto {
        id: id.to_string(),
        harness: p.harness.to_string(),
        endpoint: raw_endpoint.map(safe_endpoint).unwrap_or_default(),
        endpoint_hidden: endpoint_hidden(raw_endpoint),
        models: p.models.clone(),
        default_model: p.default_model.clone().unwrap_or_default(),
        api_key_env: p.api_key_env.clone().unwrap_or_default(),
        has_api_key: p.api_key.is_some() || p.api_key_secret.is_some(),
        key_storage: key_storage(p.api_key.as_deref(), p.api_key_secret.as_deref()).into(),
        credential_override: p
            .api_key_env
            .as_deref()
            .is_some_and(|name| env_present(name.trim())),
        environment_names: p.env.keys().cloned().collect(),
        wire_api: p
            .wire_api
            .map(|v| match v {
                ProviderWireApi::Chat => "chat",
                ProviderWireApi::Responses => "responses",
            })
            .unwrap_or_default()
            .to_owned(),
    }
}

fn decision_model_settings(config: &VertebraeConfigFile) -> DecisionModelSettingsDto {
    let decision = decision_factory(config).resolve_decision_model(&config.decision_model);
    DecisionModelSettingsDto {
        enabled: config.decision_model.enabled,
        provider: config
            .decision_model
            .provider
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        model: config.decision_model.model.clone().unwrap_or_default(),
        harness: decision
            .as_ref()
            .ok()
            .and_then(|r| r.as_ref())
            .map(|r| r.harness.to_string()),
        validation_error: decision.err().map(|error| error.to_string()),
    }
}

fn acp_agent_settings(id: &ProviderId, agent: &ProviderProfile) -> AcpAgentSettingsDto {
    AcpAgentSettingsDto {
        id: id.to_string(),
        name: agent.name.clone().unwrap_or_else(|| id.to_string()),
        executable: agent
            .executable
            .as_deref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        models: agent.models.clone(),
        default_model: agent.default_model.clone().unwrap_or_default(),
        args: agent.args.clone(),
    }
}

fn snapshot(config: &VertebraeConfigFile) -> Result<SharedSettingsDto, ApiError> {
    let obs = serde_json::to_value(&config.observability)
        .map_err(|_| invalid("Could not read observability settings."))?;
    let effective_url = std::env::var("VTB_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| config.sacrum.url.clone());

    Ok(SharedSettingsDto {
        decision_model: decision_model_settings(config),
        revision: config.source_revision.clone().unwrap_or_default(),
        path: config_path()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        connection_url: safe_endpoint(&config.sacrum.url),
        has_connection_token: config.sacrum.token.as_ref().is_some_and(|v| !v.is_empty()),
        effective_connection_url: safe_endpoint(&effective_url),
        connection_url_override: env_present("VTB_URL"),
        connection_token_override: env_present("VTB_TOKEN"),
        typesafe_url: config
            .typesafe
            .url
            .as_deref()
            .map(safe_endpoint)
            .unwrap_or_default(),
        typesafe_endpoint_hidden: endpoint_hidden(config.typesafe.url.as_deref()),
        has_typesafe_key: config.typesafe.api_key.is_some()
            || config.typesafe.api_key_secret.is_some(),
        typesafe_key_storage: key_storage(
            config.typesafe.api_key.as_deref(),
            config.typesafe.api_key_secret.as_deref(),
        )
        .into(),
        credential_warning: None,
        typesafe_key_override: env_present("TYPESAFE_API_KEY"),
        typesafe_url_override: env_present("TYPESAFE_BASE_URL"),
        providers: config
            .providers
            .iter()
            .filter(|(_, p)| p.harness != StepHarness::Acp)
            .map(|(id, p)| provider_settings(id, p))
            .collect(),
        acp_providers: config
            .acp_agents()
            .map(|(id, agent)| acp_agent_settings(id, agent))
            .collect(),
        observability: serde_json::from_value(obs)
            .map_err(|_| invalid("Could not read observability settings."))?,
    })
}

fn apply_acp_agent(
    config: &mut VertebraeConfigFile,
    create: bool,
    settings: AcpAgentSettingsDto,
) -> Result<(), ApiError> {
    let id = ProviderId::new(&settings.id).map_err(invalid)?;
    if create == config.providers.contains_key(&id) {
        return Err(invalid(if create {
            "This provider ID is already in use."
        } else {
            "This provider no longer exists. Reload settings."
        }));
    }
    let mut profile = config
        .providers
        .get(&id)
        .cloned()
        .unwrap_or_else(|| ProviderProfile::new(StepHarness::Acp));
    if profile.harness != StepHarness::Acp {
        return Err(invalid("This provider ID is already in use."));
    }
    profile.name = nonblank(settings.name);
    profile.executable = Some(PathBuf::from(settings.executable.trim()));
    profile.args = settings.args;
    profile.models = settings.models;
    profile.default_model = nonblank(settings.default_model);

    let shell = vertebrae_chat_runtime::shell_environment::user_shell_environment();
    HarnessRuntimeFactory::new(HarnessFactoryConfig {
        search_path: Some(shell.path.into()),
        ..Default::default()
    })
    .create_acp_provider(&id, &profile)
    .map_err(|error| invalid(error.to_string()))?;
    config.providers.insert(id, profile);
    Ok(())
}

fn apply_provider_env(
    env: &mut BTreeMap<String, String>,
    environment: Vec<EnvironmentEditDto>,
) -> Result<(), ApiError> {
    for entry in environment {
        if entry.name.trim().is_empty() || entry.name.contains('=') || entry.name.contains('\0') {
            return Err(invalid("Enter a valid environment variable name."));
        }
        let mut value = env.get(&entry.name).cloned();
        edit_secret(&mut value, entry.secret)?;
        if let Some(value) = value {
            env.insert(entry.name, value);
        } else {
            env.remove(&entry.name);
        }
    }
    Ok(())
}

fn resolve_custom_provider(
    config: &VertebraeConfigFile,
    id: &str,
    create: bool,
    harness: String,
) -> Result<(ProviderId, ProviderProfile), ApiError> {
    let id = ProviderId::new(id).map_err(|_| {
        invalid("Provider ID must use lowercase letters, digits, hyphens or underscores.")
    })?;
    if id.is_builtin() {
        return Err(invalid(
            "Choose a custom provider ID; built-in names are reserved.",
        ));
    }
    if create == config.providers.contains_key(&id) {
        return Err(invalid(if create {
            "A provider with this ID already exists."
        } else {
            "This provider no longer exists. Reload settings."
        }));
    }
    let harness: StepHarness = serde_json::from_value(serde_json::Value::String(harness))
        .map_err(|_| invalid("Select a supported harness."))?;
    if harness == StepHarness::Acp {
        return Err(invalid(
            "Custom ACP profiles are not supported by this form.",
        ));
    }
    let mut provider = config
        .providers
        .get(&id)
        .cloned()
        .unwrap_or_else(|| ProviderProfile::new(harness));
    provider.harness = harness;
    Ok((id, provider))
}

fn apply_decision_model(
    config: &mut VertebraeConfigFile,
    enabled: bool,
    provider: String,
    model: String,
) -> Result<(), ApiError> {
    let selection = DecisionModelConfig {
        enabled,
        provider: nonblank(provider)
            .map(ProviderId::new)
            .transpose()
            .map_err(|_| invalid("Select a valid decision model provider."))?,
        model: nonblank(model),
    };
    decision_factory(config)
        .resolve_decision_model(&selection)
        .map_err(|error| invalid(error.to_string()))?;
    config.decision_model = selection;
    Ok(())
}

fn apply_provider_models_and_wire(
    provider: &mut ProviderProfile,
    models: Vec<String>,
    default_model: String,
    api_key_env: String,
    wire_api: String,
) -> Result<(), ApiError> {
    provider.models = models.into_iter().map(|v| v.trim().to_owned()).collect();
    if provider.models.iter().collect::<BTreeSet<_>>().len() != provider.models.len() {
        return Err(invalid("Model IDs must be unique."));
    }
    provider.default_model = nonblank(default_model);
    provider.api_key_env = nonblank(api_key_env);
    provider.wire_api = match wire_api.as_str() {
        "" => None,
        "chat" => Some(ProviderWireApi::Chat),
        "responses" => Some(ProviderWireApi::Responses),
        _ => return Err(invalid("Select Chat or Responses wire API.")),
    };
    Ok(())
}

fn apply_connection(
    config: &mut VertebraeConfigFile,
    url: &str,
    token: SecretEditDto,
) -> Result<(), ApiError> {
    endpoint(url.trim())?;
    edit_secret(&mut config.sacrum.token, token)?;
    if config.sacrum.token.is_none() && !env_present("VTB_TOKEN") {
        return Err(invalid(
            "A backend token is required. Keep or replace the existing token.",
        ));
    }
    config.sacrum.url = url.trim().into();
    Ok(())
}

fn apply_provider_edit(
    config: &mut VertebraeConfigFile,
    edit: SettingsEditDto,
) -> Result<(), ApiError> {
    let SettingsEditDto::Provider {
        id,
        create,
        harness,
        endpoint: provider_endpoint,
        models,
        default_model,
        api_key_env,
        key,
        environment,
        wire_api,
    } = edit
    else {
        return Ok(());
    };
    let (id, mut provider) = resolve_custom_provider(config, &id, create, harness)?;
    let ep = validate_endpoint_update(
        &provider_endpoint,
        provider.url.as_deref().or(provider.base_url.as_deref()),
    )?;
    provider.url = (provider.harness == StepHarness::Typesafe)
        .then(|| ep.clone())
        .flatten();
    provider.base_url = (provider.harness != StepHarness::Typesafe)
        .then_some(ep)
        .flatten();
    apply_provider_models_and_wire(&mut provider, models, default_model, api_key_env, wire_api)?;
    if !matches!(key, SecretEditDto::Migrate) {
        edit_secret(&mut provider.api_key, key)?;
    }
    apply_provider_env(&mut provider.env, environment)?;
    provider.validate(&id).map_err(|_| {
        invalid("Check the model list, default model and harness-specific options.")
    })?;
    config.providers.insert(id, provider);
    Ok(())
}

fn apply_edit(config: &mut VertebraeConfigFile, edit: SettingsEditDto) -> Result<(), ApiError> {
    match edit {
        SettingsEditDto::AcpAgent { create, settings } => apply_acp_agent(config, create, settings),
        SettingsEditDto::RemoveAcpAgent { id } => {
            let id = ProviderId::new(&id).map_err(invalid)?;
            if !config
                .providers
                .get(&id)
                .is_some_and(|p| p.harness == StepHarness::Acp)
            {
                return Err(invalid("ACP provider does not exist."));
            }
            config.providers.remove(&id);
            Ok(())
        }
        SettingsEditDto::DecisionModel {
            enabled,
            provider,
            model,
        } => apply_decision_model(config, enabled, provider, model),
        SettingsEditDto::Connection { url, token } => apply_connection(config, &url, token),
        SettingsEditDto::Typesafe { url, key } => {
            config.typesafe.url = validate_endpoint_update(&url, config.typesafe.url.as_deref())?;
            if !matches!(key, SecretEditDto::Migrate) {
                edit_secret(&mut config.typesafe.api_key, key)?;
            }
            Ok(())
        }
        edit @ SettingsEditDto::Provider { .. } => apply_provider_edit(config, edit),
        SettingsEditDto::Observability { settings } => {
            endpoint(settings.endpoint.trim())?;
            let val = serde_json::to_value(settings)
                .map_err(|_| invalid("Invalid observability settings."))?;
            config.observability =
                serde_json::from_value::<ObservabilityConfig>(val).map_err(|_| {
                    invalid("Select supported telemetry protocol, signals, subsystems and level.")
                })?;
            Ok(())
        }
    }
}

enum SecretTarget {
    Typesafe,
    Provider(ProviderId),
}

fn secret_target(
    edit: &SettingsEditDto,
) -> Result<Option<(SecretTarget, &SecretEditDto)>, ApiError> {
    match edit {
        SettingsEditDto::Typesafe { key, .. } => Ok(Some((SecretTarget::Typesafe, key))),
        SettingsEditDto::Provider { id, key, .. } => Ok(Some((
            SecretTarget::Provider(
                ProviderId::new(id).map_err(|_| invalid("Invalid provider ID."))?,
            ),
            key,
        ))),
        SettingsEditDto::AcpAgent { .. }
        | SettingsEditDto::RemoveAcpAgent { .. }
        | SettingsEditDto::DecisionModel { .. }
        | SettingsEditDto::Connection { .. }
        | SettingsEditDto::Observability { .. } => Ok(None),
    }
}

fn secret_slot<'a>(
    config: &'a mut VertebraeConfigFile,
    target: &SecretTarget,
) -> Result<(&'a mut Option<String>, &'a mut Option<String>), ApiError> {
    match target {
        SecretTarget::Typesafe => Ok((
            &mut config.typesafe.api_key,
            &mut config.typesafe.api_key_secret,
        )),
        SecretTarget::Provider(id) => {
            let profile = config
                .providers
                .get_mut(id)
                .ok_or_else(|| invalid("Provider no longer exists. Reload Settings."))?;
            Ok((&mut profile.api_key, &mut profile.api_key_secret))
        }
    }
}

fn uses_reference(config: &VertebraeConfigFile, reference: &str) -> bool {
    config.typesafe.api_key_secret.as_deref() == Some(reference)
        || config
            .providers
            .values()
            .any(|profile| profile.api_key_secret.as_deref() == Some(reference))
}

fn stage_secret(
    store: &dyn SecretStore,
    literal: &mut Option<String>,
    reference: &mut Option<String>,
) -> Result<String, ApiError> {
    let value = literal
        .as_deref()
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| {
            invalid("No plaintext API key is available to move. Enter a new API key.")
        })?;
    if value.len() > 16 * 1024 {
        return Err(invalid("The API key is too long (maximum 16 KiB)."));
    }

    let id = new_reference();
    if let Err(error) = store.write(&id, value) {
        let _ = store.delete(&id);
        return Err(invalid(error.to_string()));
    }
    if store.read(&id).ok().as_deref() != Some(value) {
        let cleanup = store.delete(&id);
        return Err(invalid(if cleanup.is_err() {
            "The OS store could not verify the key or remove its staged entry. Settings were not changed; check your OS credential manager."
        } else {
            "The OS store could not verify the API key. Settings were not changed."
        }));
    }

    *reference = Some(id.clone());
    *literal = None;
    Ok(id)
}

fn apply_and_persist(
    config: &mut VertebraeConfigFile,
    edit: SettingsEditDto,
    store: &dyn SecretStore,
) -> Result<Option<String>, ApiError> {
    let change = secret_target(&edit)?;
    let old_reference = change.as_ref().and_then(|(target, _)| {
        secret_slot(config, target)
            .ok()
            .and_then(|(_, reference)| reference.clone())
    });

    apply_edit(config, edit.clone())?;

    let mut created = None;
    let mut retire = false;
    if let Some((target, key_edit)) = change {
        let (literal, reference) = secret_slot(config, &target)?;
        match key_edit {
            SecretEditDto::Keep => {}
            SecretEditDto::Clear => {
                *literal = None;
                *reference = None;
                retire = true;
            }
            SecretEditDto::Replace(_) | SecretEditDto::Migrate => {
                created = Some(stage_secret(store, literal, reference)?);
                retire = true;
            }
        }
    }

    if let Err(_err) = save_config_file(config) {
        if let Some(id) = created
            && load_config_file()
                .ok()
                .as_ref()
                .is_some_and(|saved| !uses_reference(saved, &id))
            && store.delete(&id).is_err()
        {
            return Err(invalid(
                "Settings were not saved and the staged OS credential could not be removed. Reload settings and check your OS credential manager.",
            ));
        }
        return Err(invalid(
            "Could not save settings. The file may have changed or be unwritable. Reload before retrying.",
        ));
    }

    if retire
        && let Some(old) = old_reference.filter(|id| !uses_reference(config, id))
        && store.delete(&old).is_err()
    {
        return Ok(Some(
            "Settings were saved, but the previous OS credential could not be removed. Remove obsolete Vertebrae API-key entries in your OS credential manager."
                .into(),
        ));
    }
    Ok(None)
}

pub(super) async fn get_shared_settings() -> Result<LocalServerResult, ApiError> {
    let settings = tokio::task::spawn_blocking(|| -> Result<SharedSettingsDto, ApiError> {
        let config = load_config_file().map_err(|_| {
            invalid("Could not read config.toml. Check its syntax and permissions, then reload.")
        })?;
        snapshot(&config)
    })
    .await
    .map_err(|_| ApiError::internal("Settings read failed."))??;
    Ok(LocalServerResult::SharedSettingsDetail(settings))
}

pub(super) async fn save_shared_settings(
    state: &LocalServerState,
    revision: String,
    edit: SettingsEditDto,
) -> Result<LocalServerResult, ApiError> {
    let settings = tokio::task::spawn_blocking(move || -> Result<SharedSettingsDto, ApiError> {
        let mut config = load_config_file().map_err(|_| {
            invalid("Could not read config.toml. Check its syntax and permissions, then reload.")
        })?;
        if config.source_revision.as_deref() != Some(&revision) {
            return Err(invalid(
                "Configuration changed on disk. Reload and reapply your edits.",
            ));
        }
        let warning = apply_and_persist(&mut config, edit, &OsSecretStore)?;
        let config = load_config_file().map_err(|_| {
            invalid("Settings were saved, but could not be reread. Reload settings.")
        })?;
        let mut settings = snapshot(&config)?;
        settings.credential_warning = warning;
        Ok(settings)
    })
    .await
    .map_err(|_| ApiError::internal("Settings save failed."))??;

    let _ = state.reload_sacrum_client(None).await;
    Ok(LocalServerResult::SharedSettingsDetail(settings))
}
