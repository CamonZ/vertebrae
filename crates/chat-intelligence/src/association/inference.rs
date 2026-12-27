use super::references::{self, EntityLookup, Named};
use super::{AssociationEntity, AssociationSelection, AssociationWorktree};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use vertebrae_core::session::{
    EventSink, HarnessError, HarnessEventV1, RequestConfig, RunId, StreamId,
    StructuredInferenceRequest,
};
use vertebrae_harness::{HarnessFactoryConfig, HarnessRuntimeFactory, HarnessRuntimeInstance};
use vertebrae_sacrum_client::VertebraeConfigFile;

/// A yes/no intent question with the boundary between its answers.
pub(super) struct Intent {
    instructions: &'static str,
    yes: &'static str,
    no: &'static str,
}

const SELECT_ENTITY: Intent = Intent {
    instructions: concat!(
        "Does `message` ask to look at, discuss, implement, create a worktree for, or tie ",
        "this conversation to an epic, ticket or task? An entity may be named only by its ID, without naming its ",
        "level: its full UUID, its short ID (the first 8 characters of the UUID), or its ",
        "readable task key (such as VTB-123)."
    ),
    yes: "`message` asks to work with or about an entity it describes or names by ID.",
    no: concat!(
        "`message` asks nothing about an entity, or an ID in it only appears in passing, ",
        "such as a commit hash, a log line, quoted output, a comparison, a dependency or ",
        "a \"see also\" reference."
    ),
};

/// Asked instead of `SELECT_ENTITY` when the message names exactly one
/// resolvable entity: the judgement is about that entity, not any entity.
const TARGET_NAMED_ENTITY: Intent = Intent {
    instructions: concat!(
        "`named_entities` holds the one epic, ticket or task whose full UUID, 8-character ",
        "short ID, or readable task key appears in `message`. Is that entity itself what `message` asks this ",
        "conversation to be about: to look at, review, discuss, implement, create a worktree ",
        "for, or tie, bind or switch this conversation to? `current_entity` is the entity this ",
        "conversation is already about, if any."
    ),
    yes: concat!(
        "`message` asks to work on or about the named entity: it asks to look at, review, ",
        "discuss or implement it, to create a worktree for it (also \"create a worktree for ",
        "it\" right after naming it), or to tie, bind or switch this conversation to it."
    ),
    no: concat!(
        "The named entity only appears in passing while `message` is about something else: ",
        "a comparison or resemblance (\"similar to X\", \"same bug as X\"), a dependency or ",
        "blocker (\"blocked by X\", \"depends on X\"), background or an example, a \"see also X\" ",
        "reference, a negation (\"not X\", \"unlike X\"), quoted output, a log line or a commit ",
        "hash. A worktree requested for another subject does not make the named entity the target."
    ),
};

/// Above this a yes/no intent is yes; it is also the bar for a first entity binding.
const YES: f64 = 0.5;
/// Replacing an already bound entity with another one needs a stricter answer
/// than binding the first one, so an ambiguous mention keeps the association.
const REPLACE: f64 = 0.8;

const CREATE_TICKET: Intent = Intent {
    instructions: "Does `message` explicitly ask the agent to create a new ticket now?",
    yes: "The user requests creation of a new ticket, including when this chat already has an entity or worktree.",
    no: "Discussing or selecting an existing entity, asking how to create tickets, quoted examples, negation, and hypothetical requests are not creation requests.",
};

const CREATE_WORKTREE: Intent = Intent {
    instructions: "Does `message` ask to create a new worktree?",
    yes: "`message` asks to create a new worktree, for an entity or otherwise.",
    no: concat!(
        "`message` asks for no new worktree: it does not mention one, or it refers to a ",
        "worktree that already exists."
    ),
};

const SELECT_WORKTREE: Intent = Intent {
    instructions: concat!(
        "Does `message` ask to tie this conversation to an existing worktree, named by its ",
        "path, directory name or branch?"
    ),
    yes: concat!(
        "`message` asks to tie, bind, switch or move this conversation to a worktree that ",
        "already exists."
    ),
    no: concat!(
        "`message` asks to create a new worktree, or mentions worktrees without asking to ",
        "tie this conversation to one."
    ),
};

const ENTITY_QUESTION: &str = concat!(
    "Which epic, ticket or task does `message` ask to look at, discuss, implement or create a worktree for, or bind this conversation to? ",
    "Choose unknown if `message` does not identify one of the available entities. ",
    "Respect the requested level; never substitute its parent ticket or epic."
);

/// The association so far; only its missing parts are asked about.
#[derive(Clone, Copy, Default)]
pub(super) struct State<'a> {
    pub current_entity: Option<&'a AssociationEntity>,
    pub worktree_path: Option<&'a str>,
}

/// What a decision may resolve against: cached entities, the project's entity
/// lookup and its Git worktree inventory.
#[derive(Clone, Copy)]
pub(super) struct Scope<'a> {
    pub candidates: &'a [AssociationEntity],
    pub lookup: &'a dyn EntityLookup,
    pub worktrees: &'a [AssociationWorktree],
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Decision {
    pub selection: AssociationSelection,
    /// An existing worktree the user explicitly tied to the conversation.
    pub worktree: Option<AssociationWorktree>,
    pub create_worktree: bool,
    pub create_ticket: bool,
    /// An unresolved or ambiguous explicit reference; nothing was guessed.
    pub diagnostic: Option<String>,
}

struct DiscardEvents;

#[async_trait]
impl EventSink for DiscardEvents {
    async fn emit(&self, _event: HarnessEventV1) -> Result<(), HarnessError> {
        Ok(())
    }
}

/// The intent questions a message warrants. A missing part is always asked
/// about; a known association changes only on an explicit entity ID or a
/// message about a worktree. `named` is the single entity the message names by
/// ID, when known: its binding is judged on that entity alone, and naming the
/// entity that is already bound asks nothing about it.
pub(super) fn questions(
    message: &str,
    state: State<'_>,
    named: Option<&AssociationEntity>,
) -> BTreeMap<&'static str, Intent> {
    let names_entity = !references::entity_tokens(message).is_empty();
    let mut questions = BTreeMap::from([("create_ticket", CREATE_TICKET)]);
    match named {
        Some(entity) if state.current_entity.is_some_and(|c| c.id == entity.id) => (),
        Some(_) => {
            questions.insert("target_named_entity", TARGET_NAMED_ENTITY);
        }
        None if state.current_entity.is_none() || names_entity => {
            questions.insert("select_entity", SELECT_ENTITY);
        }
        None => (),
    }

    if state.worktree_path.is_none() || names_entity {
        questions.insert("create_worktree", CREATE_WORKTREE);
    }

    if references::mentions_worktree(message) {
        questions.insert("select_worktree", SELECT_WORKTREE);
    }
    questions
}

/// Whether a judgement that the named entity is the message's subject binds
/// it: a first binding needs a yes, replacing a different bound entity needs
/// the stricter replacement bar, and the bound entity itself is never rebound.
fn binds_named(named: &AssociationEntity, state: State<'_>, probability: Option<f64>) -> bool {
    let bar = match state.current_entity {
        None => YES,
        Some(current) if current.id == named.id => return false,
        Some(_) => REPLACE,
    };
    probability.is_some_and(|p| p > bar)
}

/// Asks the warranted intent questions in one request, then resolves explicit
/// references deterministically; an entity choice follows only when an entity
/// intent is present, no entity is known and the message names none.
pub(super) async fn decide(
    config: &VertebraeConfigFile,
    message: &str,
    scope: Scope<'_>,
    state: State<'_>,
    attempt: &str,
) -> Result<Decision, HarnessError> {
    let started = std::time::Instant::now();
    let result = decide_inner(config, message, scope, state, attempt).await;

    log::info!(target: "chat_association", "attempt={} phase=decision_finish elapsed_ms={} outcome={} worktree={} unresolved={} reason={}",
        attempt, started.elapsed().as_millis(), match &result {
            Ok(Decision { selection: AssociationSelection::Entity { .. }, .. }) => "entity",
            Ok(Decision { selection: AssociationSelection::Unknown, .. }) => "unknown",
            Ok(_) => "keep", Err(_) => "error",
        },
        result.as_ref().is_ok_and(|d| d.worktree.is_some()),
        result.as_ref().is_ok_and(|d| d.diagnostic.is_some()),
        result.as_ref().err().map(diagnostic).unwrap_or_default());

    result
}

async fn create_decision_instance(
    config: &VertebraeConfigFile,
) -> Result<HarnessRuntimeInstance, HarnessError> {
    let mut factory_config =
        HarnessFactoryConfig::from_environment_with_typesafe_configured_settings(
            config.typesafe.api_key.clone(),
            config.typesafe.url.clone(),
        );
    factory_config
        .typesafe
        .set_secret(config.typesafe.api_key_secret.clone());
    factory_config.provider_profiles = config.providers.clone();

    let instance = HarnessRuntimeFactory::new(factory_config)
        .create_decision_runtime(&config.decision_model, RequestConfig::default())?
        .ok_or_else(|| HarnessError::Unavailable("Decision model disabled.".into()))?;

    if !instance.runtime.capabilities().await?.structured_inference {
        return Err(HarnessError::Unsupported(
            "The decision harness must support structured inference.".into(),
        ));
    }
    Ok(instance)
}

async fn resolve_entity_selection(
    instance: &HarnessRuntimeInstance,
    named: Named<AssociationEntity>,
    message: &str,
    scope: Scope<'_>,
    decision_ctx: (State<'_>, &BTreeMap<&str, f64>, bool, &str),
) -> Result<(AssociationSelection, Option<String>), HarnessError> {
    let (state, probabilities, has_worktree, attempt) = decision_ctx;
    let select_entity = probabilities.get("select_entity").is_some_and(|p| *p > YES);
    match named {
        Named::One(entity)
            if binds_named(
                &entity,
                state,
                probabilities.get("target_named_entity").copied(),
            ) =>
        {
            Ok((
                AssociationSelection::Entity {
                    id: entity.id,
                    title: entity.title,
                    level: entity.level,
                },
                None,
            ))
        }
        Named::One(_) => Ok((AssociationSelection::Keep, None)),
        Named::Unresolved(_) | Named::Nothing if !select_entity => {
            Ok((AssociationSelection::Keep, None))
        }
        Named::Unresolved(reason) => Ok((AssociationSelection::Keep, Some(reason))),
        Named::Nothing if state.current_entity.is_some() || has_worktree => {
            Ok((AssociationSelection::Keep, None))
        }
        Named::Nothing if scope.candidates.is_empty() => Ok((AssociationSelection::Unknown, None)),
        Named::Nothing => Ok((
            choose_entity(instance, message, scope.candidates, state, attempt).await?,
            None,
        )),
    }
}

async fn ask_intent_probabilities(
    instance: &HarnessRuntimeInstance,
    questions: &BTreeMap<&'static str, Intent>,
    context: (&str, State<'_>, Option<&AssociationEntity>),
    attempt: &str,
) -> Result<BTreeMap<&'static str, f64>, HarnessError> {
    let (message, state, named_one) = context;
    let request = questions
        .iter()
        .map(|(name, intent)| {
            (
                name.to_string(),
                json!({
                    "type": "noul",
                    "instructions": intent.instructions,
                    "criteria": { "true": intent.yes, "false": intent.no },
                }),
            )
        })
        .collect();

    let named_entities: Vec<AssociationEntity> = named_one.cloned().into_iter().collect();
    let answers = ask(
        instance,
        request,
        (message, state, &named_entities),
        attempt,
    )
    .await?;

    questions
        .keys()
        .map(|name| {
            answers[*name]["noul"]
                .as_f64()
                .filter(|value| (0.0..=1.0).contains(value))
                .map(|value| (*name, value))
                .ok_or_else(|| HarnessError::Operation("Invalid intent answer.".into()))
        })
        .collect()
}

async fn decide_inner(
    config: &VertebraeConfigFile,
    message: &str,
    scope: Scope<'_>,
    state: State<'_>,
    attempt: &str,
) -> Result<Decision, HarnessError> {
    log::info!(target: "chat_association", "attempt={} phase=decision enabled={}", attempt, config.decision_model.enabled);
    let mut decision = Decision {
        selection: AssociationSelection::Keep,
        worktree: None,
        create_worktree: false,
        create_ticket: false,
        diagnostic: None,
    };

    let named = references::named_entity(message, scope.lookup).await;
    let named_one = match &named {
        Named::One(entity) => Some(entity),
        Named::Unresolved(_) | Named::Nothing => None,
    };

    let questions = questions(message, state, named_one);
    if questions.is_empty() {
        return Ok(decision);
    }

    let instance = create_decision_instance(config).await?;
    let probabilities =
        ask_intent_probabilities(&instance, &questions, (message, state, named_one), attempt)
            .await?;

    let asked = |name: &str| probabilities.get(name).is_some_and(|p| *p > YES);
    decision.create_worktree = asked("create_worktree");
    decision.create_ticket = asked("create_ticket");

    log::info!(target: "chat_association", "attempt={} phase=intent select_entity={} target_named_entity={:?} create_worktree={} select_worktree={} candidates={}",
        attempt, asked("select_entity"), probabilities.get("target_named_entity"), decision.create_worktree, asked("select_worktree"), scope.candidates.len());

    let mut unresolved = vec![];
    if asked("select_worktree") && !decision.create_worktree {
        match references::named_worktree(message, scope.worktrees) {
            Named::One(worktree) => decision.worktree = Some(worktree),
            Named::Unresolved(reason) => unresolved.push(reason),
            Named::Nothing => unresolved.push(
                "No worktree of this project matches the message. Name it by path, directory name or branch."
                    .into(),
            ),
        }
    }

    if !decision.create_ticket {
        let (selection, reason) = resolve_entity_selection(
            &instance,
            named,
            message,
            scope,
            (state, &probabilities, decision.worktree.is_some(), attempt),
        )
        .await?;
        decision.selection = selection;
        if let Some(reason) = reason {
            unresolved.push(reason);
        }
    }

    if !unresolved.is_empty() {
        decision.diagnostic = Some(unresolved.join(" "));
    }
    Ok(decision)
}

async fn choose_entity(
    instance: &HarnessRuntimeInstance,
    message: &str,
    candidates: &[AssociationEntity],
    state: State<'_>,
    attempt: &str,
) -> Result<AssociationSelection, HarnessError> {
    let mut choices = serde_json::Map::new();
    choices.insert("unknown".into(), json!("No identifiable matching entity."));
    for entity in candidates {
        choices.insert(
            entity.id.clone(),
            json!(format!("{}: {}", entity.level_label(), entity.title)),
        );
    }

    let question = json!({
        "type": "choice",
        "instructions": ENTITY_QUESTION,
        "criteria": choices,
    });

    let answers = ask(
        instance,
        BTreeMap::from([("entity".into(), question)]),
        (message, state, &[]),
        attempt,
    )
    .await?;
    let choice = answers["entity"]["choice"]
        .as_str()
        .filter(|c| choices.contains_key(*c));
    match choice {
        Some("unknown") => Ok(AssociationSelection::Unknown),
        Some(id) => Ok(candidates
            .iter()
            .find(|t| t.id == id)
            .map(|t| AssociationSelection::Entity {
                id: t.id.clone(),
                title: t.title.clone(),
                level: t.level.clone(),
            })
            .unwrap_or(AssociationSelection::Unknown)),
        None => Err(HarnessError::Operation("Invalid entity choice.".into())),
    }
}

fn log_diagnostic_payloads(
    attempt: &str,
    request_id: &RunId,
    names: &[String],
    response: &Result<Value, HarnessError>,
) {
    if std::env::var("VTB_ASSOCIATION_DIAGNOSTIC_PAYLOADS").as_deref() != Ok("1") {
        return;
    }
    if let Ok(answers) = response {
        let summary: BTreeMap<_, _> = names
            .iter()
            .map(|name| {
                let answer = &answers[name];
                (
                    name.as_str(),
                    json!({
                        "probability": answer["noul"].as_f64().filter(|p| (0.0..=1.0).contains(p)),
                        "has_choice": answer["choice"].is_string(),
                    }),
                )
            })
            .collect();
        log::info!(target: "chat_association", "attempt={} phase=response_summary request_id={:?} content={}", attempt, request_id, json!(summary));
    }
}

async fn ask(
    instance: &HarnessRuntimeInstance,
    questions: BTreeMap<String, Value>,
    context: (&str, State<'_>, &[AssociationEntity]),
    attempt: &str,
) -> Result<Value, HarnessError> {
    let (message, state, named_entities) = context;
    let names: Vec<String> = questions.keys().cloned().collect();
    let request = StructuredInferenceRequest {
        run_id: RunId::new(uuid::Uuid::new_v4().to_string()),
        stream_id: StreamId::new(uuid::Uuid::new_v4().to_string()),
        state: json!({
            "message": message,
            "current_entity": state.current_entity,
            "current_worktree": state.worktree_path,
            "named_entities": named_entities
                .iter()
                .map(|t| json!({ "id": t.id, "short_id": &t.id[..8.min(t.id.len())], "title": t.title, "level": t.level }))
                .collect::<Vec<_>>(),
        }),
        model: instance.request_config.model.clone(),
        questions,
    };

    let started = std::time::Instant::now();
    let request_id = request.run_id.clone();
    log::info!(target: "chat_association", "attempt={} phase=request request_id={:?} destination=decision_runtime harness={:?} questions={:?} message_bytes={}", attempt, request_id, instance.harness, names, message.len());

    let response = async {
        let run = instance
            .runtime
            .run_structured_inference(request, Arc::new(DiscardEvents))
            .await?;
        let outcome = match tokio::time::timeout(Duration::from_secs(20), run.await_outcome()).await
        {
            Ok(result) => result?,
            Err(_) => {
                let _ = tokio::time::timeout(Duration::from_secs(2), run.cancel()).await;
                return Err(HarnessError::Operation("Decision timed out.".into()));
            }
        };

        let answers = outcome.structured_output.ok_or_else(|| {
            HarnessError::Operation(
                outcome
                    .error
                    .unwrap_or_else(|| "No decision returned.".into()),
            )
        })?;
        if names.iter().any(|name| answers.get(name).is_none()) {
            return Err(HarnessError::Operation(
                "The requested answer is missing.".into(),
            ));
        }
        Ok(answers)
    }
    .await;

    log::info!(target: "chat_association", "attempt={} phase=response request_id={:?} elapsed_ms={} status={} reason={}", attempt, request_id, started.elapsed().as_millis(), if response.is_ok() { "ok" } else { "error" }, response.as_ref().err().map(diagnostic).unwrap_or_default());
    log_diagnostic_payloads(attempt, &request_id, &names, &response);
    response
}

/// Fixed text only: never forward provider payloads, URLs or credentials into chat.
pub(super) fn diagnostic(error: &HarnessError) -> String {
    match error {
        HarnessError::Unavailable(_) => {
            "Cannot prepare the decision provider. Check its saved credential and availability."
        }
        HarnessError::Unsupported(_) => {
            "The configured harness does not support structured decisions."
        }
        HarnessError::InvalidRequest(_)
        | HarnessError::SessionNotFound(_)
        | HarnessError::Operation(_)
        | HarnessError::EventSink(_)
        | HarnessError::Control(_) => {
            if error.to_string().to_lowercase().contains("timed out") {
                "Decision request timed out."
            } else {
                "The decision provider failed or returned an invalid response."
            }
        }
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::super::references::tests::ProjectEntities;
    use super::*;
    use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

    const ID: &str = "f6f6bf5e-2ca1-4e50-bcfa-9e08944eaa78";
    static CURRENT: std::sync::LazyLock<AssociationEntity> =
        std::sync::LazyLock::new(|| entities().remove(0));
    /// A project entity absent from the UI cache.
    const UNCACHED: &str = "f17de40f-4496-4d22-8edf-9c2192f4e860";

    fn project() -> ProjectEntities {
        let mut all = entities();
        all.push(AssociationEntity {
            id: UNCACHED.into(),
            title: "Explicit association intents".into(),
            level: vertebrae_core::Level::Ticket,
        });
        ProjectEntities::new(all).with_keys([
            ("VTB-101", ID),
            ("VTB-123", UNCACHED),
            ("VTB-202", "97a3edab-5e4a-40a8-b580-19708657a222"),
        ])
    }

    fn picked(id: &str) -> AssociationSelection {
        let entity = project().entities.into_iter().find(|t| t.id == id).unwrap();
        AssociationSelection::Entity {
            id: entity.id,
            title: entity.title,
            level: entity.level,
        }
    }

    fn entities() -> Vec<AssociationEntity> {
        vec![
            AssociationEntity {
                id: ID.into(),
                title: "Codex retry status".into(),
                level: vertebrae_core::Level::Epic,
            },
            AssociationEntity {
                id: "97a3edab-5e4a-40a8-b580-19708657a222".into(),
                title: "Conversation associations".into(),
                level: vertebrae_core::Level::Task,
            },
            AssociationEntity {
                id: "32fcee8a-20cd-4301-9d8a-748ab49e95d9".into(),
                title: "Ticket association compatibility".into(),
                level: vertebrae_core::Level::Ticket,
            },
        ]
    }

    /// Runs `decide` against a mock provider; returns the decision and request bodies.
    async fn run(
        message: &str,
        state: State<'_>,
        intents: Value,
        choice: Option<&str>,
    ) -> (Decision, Vec<Value>) {
        run_in(message, state, intents, choice, &[]).await
    }

    async fn run_in(
        message: &str,
        state: State<'_>,
        intents: Value,
        choice: Option<&str>,
        worktrees: &[AssociationWorktree],
    ) -> (Decision, Vec<Value>) {
        let server = MockServer::start().await;
        let mut config = VertebraeConfigFile::default();
        config.decision_model.enabled = true;
        config.decision_model.provider = Some(vertebrae_core::ProviderId::typesafe());
        config.decision_model.model = Some("jev-latest".into());
        config.typesafe.api_key = Some("fixture-key".into());
        config.typesafe.url = Some(format!("{}/v1/systemone", server.uri()));
        let respond = |answers: Value| {
            ResponseTemplate::new(200).set_body_json(json!({
                "model": "jev-1.14.0",
                "answers": answers,
                "usage": { "input_tokens": 1, "output_tokens": 1 },
            }))
        };

        let noul = |p: f64| json!({ "type": "noul", "noul": p });
        let mut answers = serde_json::Map::from_iter([("create_ticket".into(), noul(0.1))]);
        for (name, p) in intents.as_object().unwrap() {
            answers.insert(name.clone(), noul(p.as_f64().unwrap()));
        }

        let first = intents.as_object().unwrap().keys().next().unwrap().clone();
        Mock::given(matchers::body_partial_json(
            json!({ "questions": { first: {} } }),
        ))
        .respond_with(respond(Value::Object(answers)))
        .mount(&server)
        .await;
        if let Some(choice) = choice {
            let mut probabilities = json!({ "unknown": 0.0 });
            for entity in entities() {
                probabilities[entity.id.as_str()] =
                    json!(if entity.id == choice { 1.0 } else { 0.0 });
            }
            Mock::given(matchers::body_partial_json(
                json!({ "questions": { "entity": {} } }),
            ))
            .respond_with(respond(json!({ "entity": {
                "type": "choice", "choice": choice,
                "probabilities": probabilities, "confidence": 1.0,
            }})))
            .mount(&server)
            .await;
        }

        let lookup = project();
        let scope = Scope {
            candidates: &entities(),
            lookup: &lookup,
            worktrees,
        };

        let decision = decide(&config, message, scope, state, "fixture")
            .await
            .unwrap();
        let bodies = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect();
        (decision, bodies)
    }

    struct CapturedLogs(std::sync::Mutex<Vec<String>>);
    static LOGS: CapturedLogs = CapturedLogs(std::sync::Mutex::new(Vec::new()));
    static LOGGER: std::sync::Once = std::sync::Once::new();
    impl log::Log for CapturedLogs {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target() == "chat_association"
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                self.0.lock().unwrap().push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }

    #[tokio::test]
    async fn diagnostic_logs_cover_resolutions_and_response_failures_without_payloads() {
        LOGGER.call_once(|| {
            log::set_logger(&LOGS).unwrap();
            log::set_max_level(log::LevelFilter::Info);
        });

        let noul = |p| json!({ "type": "noul", "noul": p });
        for (template, candidates, expected) in [
            (ResponseTemplate::new(200).set_body_json(json!({ "model": "jev-1.14.0", "answers": {"create_ticket": noul(0.1), "target_named_entity": noul(0.9), "create_worktree": noul(0.1)}, "usage": {"input_tokens": 1, "output_tokens": 1} })), entities(), "entity"),
            (ResponseTemplate::new(200).set_body_json(json!({ "model": "jev-1.14.0", "answers": {"create_ticket": noul(0.1), "select_entity": noul(0.9), "create_worktree": noul(0.1)}, "usage": {"input_tokens": 1, "output_tokens": 1} })), vec![], "keep"),
            (ResponseTemplate::new(503).set_body_string("secret-response"), entities(), "error"),
            (ResponseTemplate::new(200).set_body_string("secret-malformed-json"), entities(), "error"),
            (ResponseTemplate::new(200).set_body_json(json!({"model": "jev-1.14.0", "answers": {}, "usage": {"input_tokens": 1, "output_tokens": 1}})), entities(), "error"),
        ] {
            let server = MockServer::start().await;
            Mock::given(matchers::method("POST")).respond_with(template).mount(&server).await;
            let mut config = VertebraeConfigFile::default();
            config.decision_model.enabled = true;
            config.decision_model.provider = Some(vertebrae_core::ProviderId::typesafe());
            config.decision_model.model = Some("jev-latest".into());
            config.typesafe.api_key = Some("secret-credential".into());
            config.typesafe.url = Some(format!("{}/v1/systemone", server.uri()));
            let attempt = uuid::Uuid::new_v4().to_string();
            let lookup = ProjectEntities::new(candidates.clone());
            let scope = Scope { candidates: &candidates, lookup: &lookup, worktrees: &[] };
            let _ = decide(&config, &format!("implement {ID} secret-prompt"), scope, State::default(), &attempt).await;
            let lines = LOGS.0.lock().unwrap().iter().filter(|line| line.contains(&attempt)).cloned().collect::<Vec<_>>().join("\n");
            let all = LOGS.0.lock().unwrap().join("\n");

            assert!(!all.contains("secret-"), "{all}");
            assert!(all.contains("phase=http_response status="), "{all}");
            assert!(lines.contains("phase=request"), "{lines}");
            assert!(lines.contains("phase=response"), "{lines}");
            assert!(lines.contains(&format!("outcome={expected}")), "{lines}");
            assert!(!lines.contains("secret-"), "{lines}");
            assert!(!lines.contains(ID), "{lines}");
        }
    }

    #[tokio::test]
    async fn connection_failure_returns_a_safe_diagnostic() {
        let mut config = VertebraeConfigFile::default();
        config.decision_model.enabled = true;
        config.decision_model.provider = Some(vertebrae_core::ProviderId::typesafe());
        config.decision_model.model = Some("jev-latest".into());
        config.typesafe.api_key = Some("secret-credential".into());
        // A deliberately invalid port deterministically refuses a connection without a long timeout.
        config.typesafe.url = Some("http://127.0.0.1:0/v1/systemone".into());
        let lookup = project();
        let scope = Scope {
            candidates: &entities(),
            lookup: &lookup,
            worktrees: &[],
        };

        let error = decide(
            &config,
            "secret-prompt",
            scope,
            State::default(),
            "transport-fixture",
        )
        .await
        .unwrap_err();

        assert_eq!(
            diagnostic(&error),
            "The decision provider failed or returned an invalid response."
        );
    }

    #[tokio::test]
    async fn creation_intent_never_selects_a_cached_entity_even_when_already_bound() {
        for state in [
            State::default(),
            State {
                current_entity: Some(&CURRENT),
                worktree_path: Some("/p"),
            },
        ] {
            let (decision, requests) = run(
                "Create a new ticket for retry status",
                state,
                if state.current_entity.is_some() {
                    json!({"create_ticket": 0.9})
                } else {
                    json!({"create_ticket": 0.9, "select_entity": 0.9, "create_worktree": 0.1})
                },
                None,
            )
            .await;
            assert!(decision.create_ticket);
            assert_eq!(decision.selection, AssociationSelection::Keep);
            assert_eq!(requests.len(), 1);
        }
    }

    #[tokio::test]
    async fn non_creation_answers_do_not_arm_creation() {
        for message in [
            "Discuss the existing ticket",
            "How do I create a ticket?",
            "Example: create a ticket",
            "Do not create a ticket",
            "If we created a ticket, what would happen?",
        ] {
            let (decision, _) = run(
                message,
                State::default(),
                json!({"create_ticket": 0.1, "select_entity": 0.1, "create_worktree": 0.1}),
                None,
            )
            .await;
            assert!(!decision.create_ticket);
        }
    }

    #[tokio::test]
    async fn unrelated_messages_keep_the_association_after_one_request() {
        let (decision, requests) = run(
            "what does this function do?",
            State::default(),
            json!({ "create_worktree": 0.1, "select_entity": 0.2 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, AssociationSelection::Keep);
        assert!(!decision.create_worktree);
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0]["state"],
            json!({
                "message": "what does this function do?",
                "current_entity": null,
                "current_worktree": null,
                "named_entities": [],
            })
        );
        let asked = requests[0]["questions"].as_object().unwrap();

        assert!(asked.contains_key("select_entity") && asked.contains_key("create_worktree"));
        assert!(!asked.contains_key("select_worktree"));
    }

    #[tokio::test]
    async fn worktree_request_for_a_named_ticket_selects_it_without_a_choice() {
        let message = format!("Lets check the {ID}, is it clear? Lets create a worktree for it");
        let (decision, requests) = run(
            &message,
            State::default(),
            json!({ "create_worktree": 0.9, "target_named_entity": 0.9, "select_worktree": 0.2 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, picked(ID));
        assert_eq!(decision.worktree, None);
        assert!(decision.create_worktree);
        assert_eq!(requests.len(), 1);
        let asked = requests[0]["questions"].as_object().unwrap();

        assert!(asked.contains_key("target_named_entity"));
        assert!(!asked.contains_key("select_entity"));
    }

    #[tokio::test]
    async fn worktree_request_never_binds_a_passing_mention() {
        let message = format!("Create a worktree for the login fix, see also {UNCACHED}");
        for state in [
            State::default(),
            State {
                current_entity: Some(&CURRENT),
                worktree_path: Some("/p"),
            },
        ] {
            let (decision, requests) = run(
                &message,
                state,
                json!({ "create_worktree": 0.9, "target_named_entity": 0.2, "select_worktree": 0.1 }),
                Some(ID),
            )
            .await;

            assert_eq!(decision.selection, AssociationSelection::Keep);
            assert!(decision.create_worktree);
            assert_eq!(decision.diagnostic, None);
            // No descriptive choice either: the message names its only entity.
            assert_eq!(requests.len(), 1);
        }
    }

    #[tokio::test]
    async fn naming_the_bound_entity_asks_nothing_about_it() {
        let state = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };
        let (decision, requests) = run(
            &format!("is {ID} done yet?"),
            state,
            json!({ "create_worktree": 0.1 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, AssociationSelection::Keep);
        let asked = requests[0]["questions"].as_object().unwrap();

        assert_eq!(
            asked.keys().collect::<Vec<_>>(),
            ["create_ticket", "create_worktree"]
        );
    }

    #[tokio::test]
    async fn unnamed_implementation_request_asks_which_ticket() {
        let (decision, requests) = run(
            "let's implement the retry status entity",
            State::default(),
            json!({ "create_worktree": 0.1, "select_entity": 0.9 }),
            Some(ID),
        )
        .await;

        assert_eq!(decision.selection, picked(ID));
        assert_eq!(requests.len(), 2);
    }

    #[tokio::test]
    async fn known_ticket_only_asks_about_the_worktree() {
        let (decision, requests) = run(
            "ok, let's implement the entity in a new worktree",
            State {
                current_entity: Some(&CURRENT),
                worktree_path: None,
            },
            json!({ "create_worktree": 0.9, "select_worktree": 0.1 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, AssociationSelection::Keep);
        assert!(decision.create_worktree);
        assert_eq!(requests.len(), 1);
        let asked = requests[0]["questions"].as_object().unwrap();

        assert_eq!(
            asked.keys().collect::<Vec<_>>(),
            ["create_ticket", "create_worktree", "select_worktree"]
        );

        assert_eq!(requests[0]["state"]["current_entity"], json!(*CURRENT));
    }

    #[tokio::test]
    async fn discussion_and_binding_select_full_and_short_ids_without_implementation() {
        for id in [ID, &ID[..8], UNCACHED, &UNCACHED[..8]] {
            let full = if id.starts_with("f6") { ID } else { UNCACHED };
            for (message, create) in [
                (format!("Let’s look at {id}, then let’s create a worktree for it and implement it there"), 0.9),
                (format!("Create a worktree for the following entity {id}"), 0.9),
                (format!("Let’s tie this conversation with the following entity {id}"), 0.1),
            ] {
                let mut intents = json!({ "create_worktree": create, "target_named_entity": 0.9 });
                if message.contains("worktree") {
                    intents["select_worktree"] = json!(0.2);
                }

                let (decision, requests) = run(&message, State::default(), intents, None).await;

                assert_eq!(decision.selection, picked(full), "{message}");
                assert_eq!(decision.create_worktree, create > 0.5, "{message}");
                assert_eq!(decision.worktree, None, "{message}");
                assert_eq!(requests.len(), 1, "{message}");
                let asked = requests[0]["questions"].as_object().unwrap();

                assert!(!asked.contains_key("implement"), "{message}");
                // The model sees which entity the ID resolves to, and the ID forms.
                let named = &requests[0]["state"]["named_entities"];

                assert_eq!(named.as_array().unwrap().len(), 1, "{message}");
                assert_eq!(named[0]["id"], json!(full), "{message}");
                assert_eq!(named[0]["short_id"], json!(&full[..8]), "{message}");
                let target = &asked["target_named_entity"];

                assert!(!asked.contains_key("select_entity"), "{message}");
                assert!(target["instructions"].as_str().unwrap().contains("short ID"));
                assert!(target["criteria"]["false"].as_str().unwrap().contains("see also"));
            }
        }
    }

    #[tokio::test]
    async fn explicit_ticket_rebinds_a_complete_association() {
        let state = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };

        assert_eq!(
            questions("what does this function do?", state, None)
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            ["create_ticket"]
        );
        let message = format!("Let’s tie this conversation with the following entity {UNCACHED}");
        let (decision, requests) = run(
            &message,
            state,
            json!({ "create_worktree": 0.1, "target_named_entity": 0.9 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, picked(UNCACHED));
        assert_eq!(requests.len(), 1);
        // A passing mention without association intent keeps the entity.
        let (decision, _) = run(
            &format!("this resembles {UNCACHED}"),
            state,
            json!({ "create_worktree": 0.1, "target_named_entity": 0.2 }),
            None,
        )
        .await;

        assert_eq!(decision.selection, AssociationSelection::Keep);
    }

    #[tokio::test]
    async fn replacing_a_bound_entity_needs_a_stricter_answer_than_a_first_binding() {
        let bound = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };
        let message = format!("look at {UNCACHED}");
        // (state, probability, binds): YES < 0.6 < REPLACE < 0.85.
        for (state, probability, binds) in [
            (State::default(), 0.4, false),
            (State::default(), 0.6, true),
            (bound, 0.6, false),
            (bound, REPLACE, false),
            (bound, 0.85, true),
        ] {
            let (decision, _) = run(
                &message,
                state,
                json!({ "create_worktree": 0.1, "target_named_entity": probability }),
                None,
            )
            .await;

            let expected = if binds {
                picked(UNCACHED)
            } else {
                AssociationSelection::Keep
            };
            assert_eq!(
                decision.selection,
                expected,
                "bound={} p={probability}",
                state.current_entity.is_some()
            );
        }
    }

    #[tokio::test]
    async fn existing_worktree_is_tied_without_inventing_a_ticket() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let path = root.join("scratch");
        std::fs::create_dir(&path).unwrap();
        let scratch = AssociationWorktree {
            path: path.to_string_lossy().into(),
            branch: Some("experiment/retry".into()),
        };

        let inventory = [scratch.clone()];
        for state in [
            State::default(),
            State {
                current_entity: Some(&CURRENT),
                worktree_path: Some("/p"),
            },
        ] {
            for name in [scratch.path.as_str(), "scratch", "experiment/retry"] {
                let message = format!("Let’s tie this conversation with the worktree {name}");
                let intents = if state.current_entity.is_some() {
                    json!({ "select_worktree": 0.9 })
                } else {
                    json!({ "create_worktree": 0.1, "select_entity": 0.6, "select_worktree": 0.9 })
                };

                let (decision, requests) =
                    run_in(&message, state, intents, Some(ID), &inventory).await;

                assert_eq!(decision.worktree.as_ref(), Some(&scratch), "{message}");
                assert_eq!(decision.selection, AssociationSelection::Keep, "{message}");
                assert_eq!(decision.diagnostic, None, "{message}");
                assert_eq!(requests.len(), 1, "no entity choice: {message}");
            }
        }
    }

    #[tokio::test]
    async fn unresolved_references_keep_the_association_with_a_diagnostic() {
        let state = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };

        for (message, intents) in [
            (
                "tie this conversation with the entity 0123abcd".to_string(),
                json!({ "create_worktree": 0.1, "select_entity": 0.9 }),
            ),
            (
                // Same short ID as a project entity, different full ID: a foreign entity.
                "tie this conversation with the entity f6f6bf5e-0000-4000-8000-000000000000".into(),
                json!({ "create_worktree": 0.1, "select_entity": 0.9 }),
            ),
            (
                "tie this conversation with the worktree /elsewhere/other".into(),
                json!({ "select_worktree": 0.9 }),
            ),
        ] {
            let (decision, _) = run(&message, state, intents, None).await;

            assert_eq!(decision.selection, AssociationSelection::Keep, "{message}");
            assert_eq!(decision.worktree, None, "{message}");
            assert!(decision.diagnostic.is_some(), "{message}");
        }
    }

    /// Labelled association fixture against the user's configured decision
    /// model. Evidence only: it prints the message, raw probabilities and the
    /// decision for each case and never asserts model accuracy. Run with
    /// `VTB_ASSOCIATION_DIAGNOSTIC_PAYLOADS=1 cargo test --lib live_decision_model_fixture -- --ignored --nocapture`;
    /// `VTB_ASSOCIATION_FIXTURE_REPEATS=<n>` repeats every case.
    #[tokio::test]
    #[ignore = "calls the configured decision model"]
    async fn live_decision_model_fixture() {
        assert_eq!(
            std::env::var("VTB_ASSOCIATION_DIAGNOSTIC_PAYLOADS").as_deref(),
            Ok("1"),
            "probabilities are read from the payload diagnostic log"
        );
        LOGGER.call_once(|| {
            log::set_logger(&LOGS).unwrap();
            log::set_max_level(log::LevelFilter::Info);
        });
        let config = vertebrae_sacrum_client::load_config_file().expect("config");
        assert!(config.decision_model.enabled, "decision model disabled");
        let repeats = std::env::var("VTB_ASSOCIATION_FIXTURE_REPEATS")
            .ok()
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(1);

        let x = UNCACHED;
        let short = &UNCACHED[..8];
        let named = |label, message: String, binds: bool| {
            let expected = binds.then_some(x);
            (label, message, expected, expected)
        };
        // (label, message, entity selected when unbound, entity selected when
        // CURRENT is bound); None means the association is kept.
        let cases = [
            named(
                "comparison",
                format!("This resembles {x}; why does the retry loop hang?"),
                false,
            ),
            named(
                "dependency",
                format!("Fix the retry hang first, it is blocked by {x}."),
                false,
            ),
            named(
                "see-also",
                format!("Create a worktree for the login fix, see also {x}"),
                false,
            ),
            named(
                "negation",
                format!("Not {short}, the other one. What does this function do?"),
                false,
            ),
            named(
                "quoted-output",
                format!("Why does the log print `failed to load {x}: not found`?"),
                false,
            ),
            named(
                "commit-hash",
                format!("Run git show {short} and explain the diff"),
                false,
            ),
            named(
                "explicit-switch",
                format!("Let's switch this conversation to {short}"),
                true,
            ),
            named("explicit-bind", format!("Let's implement {x}"), true),
            named(
                "worktree-for-named",
                format!("Lets check the {short}, is it clear? Lets create a worktree for it"),
                true,
            ),
            // Without a resolvable ID: `select_entity` and the descriptive choice.
            (
                "descriptive-bind",
                "Let's implement the codex retry status epic".into(),
                Some(ID),
                None,
            ),
            (
                "descriptive-worktree",
                "Create a worktree for the codex retry status epic".into(),
                Some(ID),
                None,
            ),
            (
                "unnamed-worktree",
                "Create a worktree for the login fix".into(),
                None,
                None,
            ),
            (
                "descriptive-comparison",
                "Is this similar to the conversation associations task?".into(),
                None,
                None,
            ),
            (
                "unresolved-id",
                "Tie this conversation to 0123abcd".into(),
                None,
                None,
            ),
        ];
        let lookup = project();
        let candidates = entities();
        let mut runs = 0;
        let mut mismatches = 0;
        for _ in 0..repeats {
            for (label, message, unbound, bound) in &cases {
                for (state, expected) in [
                    (State::default(), unbound),
                    (
                        State {
                            current_entity: Some(&CURRENT),
                            worktree_path: Some("/p"),
                        },
                        bound,
                    ),
                ] {
                    let attempt = uuid::Uuid::new_v4().to_string();
                    let scope = Scope {
                        candidates: &candidates,
                        lookup: &lookup,
                        worktrees: &[],
                    };
                    let decision = decide(&config, message, scope, state, &attempt).await;
                    let probabilities: Vec<Value> = LOGS
                        .0
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|line| {
                            line.contains(&attempt) && line.contains("phase=response_summary")
                        })
                        .filter_map(|line| line.split("content=").nth(1))
                        .filter_map(|content| serde_json::from_str(content).ok())
                        .collect();
                    let selected = match &decision {
                        Ok(Decision {
                            selection: AssociationSelection::Entity { id, .. },
                            ..
                        }) => Some(id.as_str()),
                        _ => None,
                    };
                    runs += 1;
                    mismatches += usize::from(decision.is_err() || selected != *expected);
                    println!(
                        "{}",
                        json!({
                            "case": label,
                            "bound_before": state.current_entity.is_some(),
                            "message": message,
                            "probabilities": probabilities,
                            "expected": expected,
                            "selected": selected,
                            "create_worktree": decision.as_ref().is_ok_and(|d| d.create_worktree),
                            "diagnostic": decision.as_ref().ok().and_then(|d| d.diagnostic.clone()),
                            "error": decision.as_ref().err().map(diagnostic),
                        })
                    );
                }
            }
        }
        println!("mismatches={mismatches} of {runs}");
    }

    #[tokio::test]
    async fn descriptive_choice_and_named_state_distinguish_all_levels() {
        for entity in project().entities {
            let (decision, requests) = run(
                &format!("discuss {}", entity.id),
                State::default(),
                json!({"target_named_entity": 0.9, "create_worktree": 0.1}),
                None,
            )
            .await;

            assert_eq!(decision.selection, picked(&entity.id));
            assert_eq!(
                requests[0]["state"]["named_entities"][0]["level"],
                json!(entity.level)
            );

            assert_eq!(
                requests[0]["state"]["named_entities"][0]["title"],
                entity.title
            );
        }

        for entity in entities() {
            let (decision, requests) = run(
                &format!("implement the {}", entity.title),
                State::default(),
                json!({"select_entity": 0.9, "create_worktree": 0.1}),
                Some(&entity.id),
            )
            .await;

            assert_eq!(decision.selection, picked(&entity.id));
            for candidate in entities() {
                assert_eq!(
                    requests[1]["questions"]["entity"]["criteria"][&candidate.id],
                    format!("{}: {}", candidate.level_label(), candidate.title)
                );
            }
        }
    }

    #[tokio::test]
    async fn readable_keys_drive_initial_binding_and_worktree_requests() {
        let bound = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };
        for message in ["Work on VTB-123", "associate this chat with vtb-123"] {
            let (decision, requests) = run(
                message,
                State::default(),
                json!({ "create_worktree": 0.1, "target_named_entity": 0.6 }),
                None,
            )
            .await;
            assert_eq!(decision.selection, picked(UNCACHED), "{message}");
            assert_eq!(requests.len(), 1);
            assert_eq!(
                requests[0]["state"]["named_entities"][0]["id"],
                json!(UNCACHED)
            );
            assert_eq!(
                requests[0]["state"]["named_entities"][0]["short_id"],
                json!(&UNCACHED[..8])
            );
            assert!(requests[0]["questions"]
                .as_object()
                .unwrap()
                .contains_key("target_named_entity"));
        }

        assert_eq!(
            questions("status of vtb-101?", bound, Some(&CURRENT))
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            ["create_ticket", "create_worktree"]
        );

        let (decision, _) = run(
            "Create a worktree for VTB-123",
            State::default(),
            json!({ "create_worktree": 0.9, "target_named_entity": 0.9, "select_worktree": 0.1 }),
            None,
        )
        .await;
        assert_eq!(decision.selection, picked(UNCACHED));
        assert!(decision.create_worktree);
        assert_eq!(decision.worktree, None);
    }

    #[tokio::test]
    async fn readable_keys_respect_rebind_threshold_and_non_binding_mentions() {
        let bound = State {
            current_entity: Some(&CURRENT),
            worktree_path: Some("/p"),
        };
        let (keep, _) = run(
            "associate this chat with vtb-123",
            bound,
            json!({ "create_worktree": 0.1, "target_named_entity": 0.6 }),
            None,
        )
        .await;
        assert_eq!(keep.selection, AssociationSelection::Keep);

        let (rebind, _) = run(
            "associate this chat with vtb-123",
            bound,
            json!({ "create_worktree": 0.1, "target_named_entity": 0.9 }),
            None,
        )
        .await;
        assert_eq!(rebind.selection, picked(UNCACHED));

        for message in [
            "This is similar to VTB-123",
            "Not vtb-123, keep looking at the other task",
            "The log says `failed to load VTB-123: not found`",
            "Create a worktree for the login fix, see also VTB-123",
        ] {
            let create_wt = if message.contains("worktree") {
                0.9
            } else {
                0.1
            };
            let mut intents = json!({ "create_worktree": create_wt, "target_named_entity": 0.2 });
            if message.contains("worktree") {
                intents["select_worktree"] = json!(0.1);
            }
            let (decision, _) = run(message, bound, intents, None).await;
            assert_eq!(decision.selection, AssociationSelection::Keep, "{message}");
            assert_eq!(decision.create_worktree, create_wt > 0.5, "{message}");
            assert_eq!(decision.worktree, None, "{message}");
        }
    }
}
