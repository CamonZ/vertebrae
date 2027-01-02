use std::{collections::BTreeMap, path::Path};

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use vertebrae_core::ProviderProfile;

use super::*;
use crate::{
    actors::step_executor::ExecutionKind,
    helpers::{ProviderBinaries, ProviderDiscoveryDiagnostics},
};

/// A copy of Sacrum's `test/support/fixtures/inference_evidence.json`.
const SACRUM_FIXTURE: &str = include_str!("../../fixtures/inference_evidence.json");

/// An executable every Unix test host has, and one none has.
const PRESENT: &str = "/bin/sh";
const ABSENT: &str = "/nonexistent/agent";

const SECRETS: [&str; 4] = [
    "provider-secret",
    "secret-endpoint",
    "private-argument",
    "private-value",
];

/// Sacrum's side of the contract, after `Sacrum.InferenceEvidence`.
mod sacrum {
    use super::*;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Entry {
        pub provider: String,
        pub harness: String,
        pub status: String,
        pub operations: Vec<String>,
        pub models: Option<Vec<String>>,
    }

    pub fn parse(inference: &Value) -> Option<Vec<Entry>> {
        let fields = inference.as_object()?;
        let ttl = fields.get("ttl_seconds")?.as_u64()?;
        let entries = fields.get("entries")?.as_array()?;
        let well_formed = fields.len() == 3
            && fields.get("version") == Some(&json!(1))
            && (1..=300).contains(&ttl)
            && entries.len() <= 64;
        if !well_formed {
            return None;
        }

        let parsed: Vec<Entry> = entries.iter().map(parse_entry).collect::<Option<_>>()?;
        unique(parsed.iter().map(|entry| (&entry.provider, &entry.harness))).then_some(parsed)
    }

    fn parse_entry(entry: &Value) -> Option<Entry> {
        let fields = entry.as_object()?;
        let known = ["provider", "harness", "status", "operations", "models"];
        if fields.keys().any(|field| !known.contains(&field.as_str())) {
            return None;
        }

        let text = |field: &str| Some(fields.get(field)?.as_str()?.to_owned());
        let provider = text("provider")?.trim().to_lowercase();
        let harness = text("harness")?;
        let status = text("status")?;
        let operations = list(fields.get("operations")?, |operation| {
            ["llm_inference", "structured_inference"].contains(&operation)
        })?;
        let models = match fields.get("models") {
            None | Some(Value::Null) => None,
            Some(models) => Some(list(models, |model| {
                model.len() <= 128
                    && model.starts_with(|first: char| first.is_ascii_alphanumeric())
                    && model
                        .chars()
                        .all(|each| each.is_ascii_alphanumeric() || "._:/@+[]-".contains(each))
                    && !model.contains("://")
                    && !reads_as_credential(model)
            })?),
        };

        let valid = ["claude", "codex", "acp", "typesafe"].contains(&harness.as_str())
            && ["ready", "unavailable", "unknown"].contains(&status.as_str())
            && provider.len() <= 64
            && !reads_as_credential(&provider);
        valid.then_some(Entry {
            provider,
            harness,
            status,
            operations,
            models,
        })
    }

    /// The credentials that [`super::MODELS`] and [`super::IDS`] contain.
    fn reads_as_credential(name: &str) -> bool {
        let long_suffix = |prefix: &str| {
            name.split_once(prefix)
                .is_some_and(|(_, rest)| rest.len() >= 16)
        };
        ["sk-", "hf_", "ghp_", "AKIA"].into_iter().any(long_suffix)
            || name.to_lowercase().contains("token:")
            || name.to_lowercase().contains("api_key:")
    }

    fn list(values: &Value, valid: impl Fn(&str) -> bool) -> Option<Vec<String>> {
        let values: Vec<String> = serde_json::from_value(values.clone()).ok()?;
        let accepted = (1..=64).contains(&values.len())
            && values.iter().all(|value| valid(value))
            && unique(values.iter());
        accepted.then_some(values)
    }

    fn unique<T: Ord>(values: impl Iterator<Item = T>) -> bool {
        let values: Vec<T> = values.collect();
        values.len()
            == values
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
    }

    /// Why the entries cannot launch a step, as `blockingSteps.problem`.
    pub fn problem(
        entries: &[Entry],
        provider: &str,
        harness: StepHarness,
        operation: &str,
        model: Option<&str>,
    ) -> Option<String> {
        let Some(entry) = entries
            .iter()
            .find(|entry| entry.provider == provider && entry.harness == harness.as_str())
        else {
            return Some("missing".into());
        };

        let lists = |model: &str| match &entry.models {
            Some(models) => models.iter().any(|listed| listed == model),
            None => true,
        };
        if entry.status != "ready" {
            Some(entry.status.clone())
        } else if !entry.operations.iter().any(|each| each == operation) {
            Some("operation_unsupported".into())
        } else if !model.is_none_or(lists) {
            Some("model_unsupported".into())
        } else {
            None
        }
    }
}

fn machine(claude: bool, codex: bool) -> DaemonCapabilities {
    DaemonCapabilities::new(
        "/usr/bin:/bin".into(),
        ProviderBinaries {
            anthropic: claude.then(|| PRESENT.into()),
            openai: codex.then(|| PRESENT.into()),
        },
        ProviderDiscoveryDiagnostics::default(),
        Path::new("/"),
    )
}

fn id(name: &str) -> ProviderId {
    ProviderId::new(name).unwrap()
}

fn agent(executable: &str, models: &[&str]) -> ProviderProfile {
    ProviderProfile {
        executable: Some(executable.into()),
        args: vec!["private-argument".into()],
        env: [("SETTING".into(), "private-value".into())].into(),
        models: models.iter().map(|model| (*model).into()).collect(),
        ..ProviderProfile::new(StepHarness::Acp)
    }
}

fn endpoint(harness: StepHarness, models: &[&str]) -> ProviderProfile {
    let address = Some("https://secret-endpoint.example".to_owned());
    let is_typesafe = harness == StepHarness::Typesafe;
    ProviderProfile {
        url: address.clone().filter(|_| is_typesafe),
        base_url: address.filter(|_| !is_typesafe),
        api_key: Some("provider-secret".into()),
        models: models.iter().map(|model| (*model).into()).collect(),
        ..ProviderProfile::new(harness)
    }
}

/// Records the same answer for every provider that has a sign-in of its own.
fn with_login(capabilities: DaemonCapabilities, login: Login) -> DaemonCapabilities {
    for (_, _, provider) in capabilities.providers() {
        if let Ok(provider) = provider {
            capabilities.logins.record(provider, login);
        }
    }
    capabilities
}

fn report(capabilities: &DaemonCapabilities) -> Value {
    serde_json::to_value(capabilities.inference_report()).unwrap()
}

fn step(provider: &str, model: Option<&str>, structured: bool) -> StepConfig {
    let mut agent_config = AgentConfig::new().with_provider(id(provider));
    agent_config.model = model.map(str::to_owned);
    StepConfig {
        harness: None,
        prompt: None,
        state: None,
        questions: None,
        execution_kind: if structured {
            ExecutionKind::StructuredInference
        } else {
            ExecutionKind::LlmInference
        },
        agent_config,
        agents: Vec::new(),
        skills: Vec::new(),
        verbose_daemon_logging: false,
        session: None,
    }
}

async fn launch(capabilities: &DaemonCapabilities, step: &StepConfig) -> Result<(), String> {
    let provider = crate::provider::resolve_provider_from_agent_config(
        step.harness,
        &step.agent_config,
        capabilities,
    )
    .map_err(|error| error.to_string())?;
    capabilities.check_launch(step, &provider).await
}

/// Claude Code and Codex, TypeSafe and two agents behind the same harness.
fn full_machine() -> DaemonCapabilities {
    machine(true, true)
        .with_typesafe_settings(Some("provider-secret".into()), None, None)
        .with_provider_profiles(BTreeMap::from([
            (id("antigravity_wf"), agent(PRESENT, &["gemini-pro"])),
            (id("vibe"), agent(PRESENT, &[])),
        ]))
}

#[test]
fn reports_each_exact_combination_without_private_values() {
    let report = report(&with_login(full_machine(), Login::SignedIn));

    let entry = |provider: &str, harness: &str, operation: &str| {
        json!({
            "provider": provider, "harness": harness, "status": "ready",
            "operations": [operation],
        })
    };
    let mut antigravity = entry("antigravity_wf", "acp", "llm_inference");
    antigravity["models"] = json!(["gemini-pro"]);
    assert_eq!(
        report,
        json!({
            "version": 1,
            "ttl_seconds": 90,
            "entries": [
                entry("anthropic", "claude", "llm_inference"),
                entry("openai", "codex", "llm_inference"),
                entry("typesafe", "typesafe", "structured_inference"),
                antigravity,
                entry("vibe", "acp", "llm_inference"),
            ],
        })
    );
    for private in SECRETS {
        assert!(!report.to_string().contains(private), "{private}");
    }
}

#[test]
fn installed_signed_in_and_unconfirmed_providers_read_differently() {
    let statuses = |capabilities: &DaemonCapabilities| -> Vec<Value> {
        report(capabilities)["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["status"].clone())
            .collect()
    };

    let unasked = full_machine();
    assert_eq!(
        statuses(&unasked),
        ["unknown", "unknown", "ready", "unknown", "unknown"]
    );
    assert_eq!(
        statuses(&with_login(unasked, Login::SignedOut)),
        [
            "unavailable",
            "unavailable",
            "ready",
            "unavailable",
            "unavailable"
        ]
    );

    let bare = with_login(machine(false, false), Login::SignedIn);
    assert_eq!(statuses(&bare), ["unavailable"; 3]);
}

#[tokio::test]
async fn another_agent_on_the_same_harness_does_not_stand_in() {
    let mut capabilities = with_login(full_machine(), Login::SignedIn);
    capabilities.provider_profiles.remove(&id("antigravity_wf"));

    let entries = sacrum::parse(&report(&capabilities)).unwrap();
    let problem = |provider: &str| {
        sacrum::problem(&entries, provider, StepHarness::Acp, "llm_inference", None)
    };
    assert_eq!(problem("vibe"), None);
    assert_eq!(problem("antigravity_wf").as_deref(), Some("missing"));
    assert_eq!(problem("acp").as_deref(), Some("missing"));

    let refused = launch(&capabilities, &step("antigravity_wf", None, false)).await;
    assert!(refused.unwrap_err().contains("is not configured"));
    assert!(
        launch(&capabilities, &step("vibe", None, false))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_launch_is_refused_for_a_lost_sign_in_or_an_unsupported_model() {
    let capabilities = with_login(full_machine(), Login::SignedIn);
    for (provider, model, accepted) in [
        ("anthropic", Some("opus"), true),
        ("anthropic", Some("gpt-5"), false),
        ("openai", Some("gpt-5"), true),
        ("antigravity_wf", Some("gemini-pro"), true),
        ("antigravity_wf", Some("gemini-flash"), false),
        ("antigravity_wf", None, true),
        ("vibe", Some("anything"), true),
    ] {
        let outcome = launch(&capabilities, &step(provider, model, false)).await;
        assert_eq!(
            outcome.is_ok(),
            accepted,
            "{provider} {model:?}: {outcome:?}"
        );
    }

    let signed_out = with_login(full_machine(), Login::SignedOut);
    let refused = launch(&signed_out, &step("anthropic", None, false)).await;
    assert!(refused.unwrap_err().contains("'anthropic' is signed out"));

    // An older server sends steps without waiting for a confirmed sign-in.
    let unconfirmed = full_machine();
    assert!(
        launch(&unconfirmed, &step("anthropic", None, false))
            .await
            .is_ok()
    );

    let mut upstream = step("openai", Some("any/model"), false);
    upstream.agent_config.codex_model_provider = Some("upstream".into());
    assert!(
        launch(&with_login(full_machine(), Login::SignedOut), &upstream)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn signing_in_again_is_noticed_before_a_step_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let claude = vertebrae_test_executables::fake_executable(
        directory.path(),
        "claude",
        r#"case "$*" in
  *--help) echo "Usage: claude auth status [options]" ;;
  *) echo '{"loggedIn": true}' ;;
esac"#,
    )
    .unwrap();
    let mut capabilities = machine(true, false);
    capabilities.provider_binaries.anthropic = Some(claude);
    let capabilities = with_login(capabilities, Login::SignedOut);

    assert!(
        launch(&capabilities, &step("anthropic", None, false))
            .await
            .is_ok()
    );
    assert_eq!(report(&capabilities)["entries"][0]["status"], "ready");
}

#[tokio::test]
async fn an_edited_profile_loses_its_evidence_and_refuses_what_it_dropped() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("config.toml");
    let write = |model: &str| {
        let profile = format!(
            "[providers.antigravity_wf]\nharness = 'acp'\nexecutable = '{PRESENT}'\nmodels = ['{model}']\n"
        );
        std::fs::write(&path, profile).unwrap();
    };
    write("first");
    let startup = machine(false, false).with_provider_config_path(Some(path.clone()));
    let before = startup.latest_provider_metadata().await.unwrap();
    let before = with_login(before, Login::SignedIn);
    assert_eq!(report(&before)["entries"][3]["status"], "ready");

    write("second");
    let after = before.latest_provider_metadata().await.unwrap();

    let edited = &report(&after)["entries"][3];
    assert_eq!(edited["status"], "unknown");
    assert_eq!(edited["models"], json!(["second"]));
    let stale = step("antigravity_wf", Some("first"), false);
    assert!(launch(&after, &stale).await.is_err());
}

/// A launch resolves the built-in provider whatever `config.toml` says.
#[tokio::test]
async fn a_profile_named_like_a_builtin_provider_changes_nothing() {
    let expected = report(&with_login(full_machine(), Login::SignedIn));

    for (name, own) in [
        ("anthropic", StepHarness::Claude),
        ("openai", StepHarness::Codex),
        ("typesafe", StepHarness::Typesafe),
    ] {
        for profile in [endpoint(own, &["stray"]), agent(PRESENT, &["stray"])] {
            let mut capabilities = full_machine();
            capabilities.provider_profiles.insert(id(name), profile);
            let capabilities = with_login(capabilities, Login::SignedIn);

            let report = report(&capabilities);

            assert_eq!(report, expected, "{name}");
            assert!(sacrum::parse(&report).is_some());
            let structured = own == StepHarness::Typesafe;
            assert_eq!(
                launch(&capabilities, &step(name, None, structured)).await,
                Ok(())
            );
        }
    }
}

#[test]
fn nothing_is_launchable_while_the_settings_cannot_be_read() {
    let mut capabilities = with_login(full_machine(), Login::SignedIn);
    capabilities.resource_limits = None;

    assert_eq!(report(&capabilities)["entries"], json!([]));
}

#[tokio::test]
async fn an_answer_is_reused_until_it_is_old() {
    tokio::time::pause();
    let capabilities = with_login(machine(true, false), Login::SignedIn);

    // `/bin/sh` is no Claude Code, so asking it loses the sign-in.
    assert!(!capabilities.refresh_logins().await);
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
    assert!(capabilities.refresh_logins().await);

    assert_eq!(report(&capabilities)["entries"][0]["status"], "unknown");
}

#[test]
fn the_model_of_sacrum_agrees_with_its_fixture() {
    let fixtures: Vec<Value> = serde_json::from_str(SACRUM_FIXTURE).unwrap();

    for fixture in &fixtures {
        let Some(inference) = fixture["report"].get("inference") else {
            continue;
        };
        let accepted = sacrum::parse(inference);
        assert_eq!(
            accepted.is_none(),
            fixture.get("reason").is_some(),
            "{fixture}"
        );

        for (entry, stored) in accepted
            .iter()
            .flatten()
            .zip(fixture["entries"].as_array().into_iter().flatten())
        {
            assert_eq!(json!(entry.provider), stored["provider"]);
            assert_eq!(json!(entry.models), stored["models"]);
        }
    }
}

/// Three of them name built-in providers, which ignore their profile.
const IDS: [&str; 8] = [
    "anthropic",
    "openai",
    "typesafe",
    "antigravity_wf",
    "vibe",
    "local",
    "hf_abcdefghijklmnopqrstuvwx",
    "sk-live-0123456789abcdef",
];
const MODELS: [&str; 12] = [
    "gemini-pro",
    "vendor/second:beta",
    "claude-opus[1m]",
    "https://secret-endpoint.example/v1",
    "/home/me/model",
    "-leading",
    "two words",
    "sk-0123456789abcdefghij",
    "ghp_0123456789abcdefghij",
    "my-token:latest",
    "api_key:value",
    "modèle",
];

fn draw_profile(tc: &TestCase) -> ProviderProfile {
    let index = |max: usize| tc.draw(gs::integers::<usize>().max_value(max));
    let models: Vec<&str> = (0..index(4))
        .map(|_| MODELS[index(MODELS.len() - 1)])
        .collect();
    match index(4) {
        0 => endpoint(StepHarness::Claude, &models),
        1 => endpoint(StepHarness::Codex, &models),
        2 => endpoint(StepHarness::Typesafe, &models),
        3 => agent(ABSENT, &models),
        _ => agent(PRESENT, &models),
    }
}

fn draw_machine(tc: &TestCase) -> DaemonCapabilities {
    let mut capabilities = machine(tc.draw(gs::booleans()), tc.draw(gs::booleans()));
    for name in IDS {
        if tc.draw(gs::booleans()) {
            capabilities
                .provider_profiles
                .insert(id(name), draw_profile(tc));
        }
    }
    if tc.draw(gs::booleans()) {
        capabilities.typesafe_api_key = Some("provider-secret".into());
    }

    for (_, _, provider) in capabilities.providers() {
        let login = tc.draw(gs::sampled_from(vec![
            Login::SignedIn,
            Login::SignedOut,
            Login::Unknown,
        ]));
        if let Ok(provider) = provider {
            capabilities.logins.record(provider, login);
        }
    }
    capabilities
}

/// Sacrum takes every report, and a step it lets through is not refused here
/// for its combination. What it holds back for a known reason is refused here.
#[hegel::test(test_cases = 300)]
fn reports_and_launches_agree(tc: TestCase) {
    let capabilities = draw_machine(&tc);
    let report = report(&capabilities);

    for private in SECRETS {
        assert!(!report.to_string().contains(private), "{report}");
    }
    let entries = sacrum::parse(&report).unwrap_or_else(|| panic!("refused: {report}"));

    let harnesses: Vec<_> = capabilities
        .providers()
        .map(|(id, harness, _)| (id, harness))
        .collect();
    let (provider, harness) = tc.draw(gs::sampled_from(harnesses));
    let structured = tc.draw(gs::booleans());
    let model = tc
        .draw(gs::booleans())
        .then(|| tc.draw(gs::sampled_from(MODELS.to_vec())));
    let mut step = step(provider.as_str(), model, structured);
    step.harness = Some(harness);

    let operation = if structured {
        "structured_inference"
    } else {
        "llm_inference"
    };
    let problem = sacrum::problem(&entries, provider.as_str(), harness, operation, model);
    let launched = Runtime::new()
        .unwrap()
        .block_on(launch(&capabilities, &step));

    match problem.as_deref() {
        // Built-in providers report no list, so their models are checked here.
        None if provider.is_builtin() && model.is_some() => {}
        None => assert_eq!(launched, Ok(()), "{provider} {model:?}: {report}"),
        Some("unavailable" | "operation_unsupported") => {
            assert!(launched.is_err(), "{provider} {model:?}: {report}");
        }
        // Names that Sacrum would refuse are left out, though they would run.
        Some("missing" | "model_unsupported" | "unknown") => {}
        Some(other) => panic!("unexpected problem {other}"),
    }
}

#[test]
fn a_large_configuration_stays_within_the_limits_of_sacrum() {
    let models: Vec<String> = (0..100).map(|n| format!("{n:0>120}")).collect();
    let profiles = (0..100).map(|n| {
        let profile = ProviderProfile {
            models: models.clone(),
            ..agent(PRESENT, &[])
        };
        (id(&format!("agent-{n}")), profile)
    });

    let report = report(&full_machine().with_provider_profiles(profiles.collect()));

    assert!(report.to_string().len() < MAX_BYTES + 256);
    assert_eq!(
        sacrum::parse(&report).unwrap()[3]
            .models
            .as_ref()
            .unwrap()
            .len(),
        64
    );
}
