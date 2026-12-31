//! Gate chats: local chats bound to a TaskRun waiting at a `human_input`
//! step. The binding carries the waiting execution's rendered config; it
//! seeds the hidden protocol instructions every harness appends to its
//! developer instructions, and scopes the commands the chat may run without
//! an interactive permission prompt: `vtb gate set|show|submit` for a
//! draftable gate, else the one `vtb artifact add` that resolves it.

use super::LocalChatSessionError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vertebrae_project_registry::ProjectRegistry;

/// Binds a local chat to a waiting `human_input` gate. The chat is identified
/// by `task_run_id` + `step_id`; `execution_id`, `artifact`, `role`, `question`
/// and `output_schema` describe the execution currently waiting there.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatGateBinding {
    /// Sacrum project ID that owns `task_run_id`. Required for gate validation
    /// so validation is independent of the GUI's currently selected project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub project_id: Option<String>,
    pub task_run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<vertebrae_core::StepId>,
    pub step_name: String,
    /// The waiting execution the resolution is attached to.
    pub execution_id: String,
    /// Logical name of the artifact that resolves the gate.
    pub artifact: String,
    /// The author's role for the resolving agent; absent uses the generic
    /// gate role.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub role: Option<String>,
    /// Rendered gate question; what the user must answer and why.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub question: Option<String>,
    /// JSON Schema the resolution must satisfy; absent accepts any JSON.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub output_schema: Option<serde_json::Value>,
    /// Present when the run returned to this step after an earlier
    /// resolution, so the waiting execution is a revision.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub revision: Option<LocalChatGateRevision>,
    /// Whether Sacrum accepts the response field by field; a draftable gate
    /// is answered through `vtb gate` and its draft decides completeness.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub draftable: Option<bool>,
    /// The waiting execution's draft when the chat was bound: the answers so
    /// far and what is still needed, so the agent never re-asks them.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub draft: Option<GateDraft>,
}

/// The response being built on a draftable gate, as Sacrum reports it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GateDraft {
    pub execution_id: String,
    /// Answered fields by `output_schema` property name.
    pub values: serde_json::Value,
    /// Required fields not yet answered.
    pub missing: Vec<String>,
    /// Answers that violate the schema.
    pub invalid: Vec<GateDraftViolation>,
    /// True when nothing required is missing and the whole draft validates.
    pub complete: bool,
    /// When the draft last changed (ISO 8601).
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GateDraftViolation {
    /// JSON pointer to the offending value, such as `/approved`.
    pub path: String,
    pub message: String,
}

impl From<vertebrae_core::HumanInputDraft> for GateDraft {
    fn from(draft: vertebrae_core::HumanInputDraft) -> Self {
        Self {
            execution_id: draft.execution_id.to_string(),
            values: serde_json::Value::Object(draft.values),
            missing: draft.missing,
            invalid: draft
                .invalid
                .into_iter()
                .map(|violation| GateDraftViolation {
                    path: violation.path,
                    message: violation.message,
                })
                .collect(),
            complete: draft.complete,
            updated_at: draft
                .updated_at
                .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)),
        }
    }
}

/// A later visit of a gate: the review rejected the earlier resolution and
/// the route looped back, carrying its reasons as the execution's handoff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct LocalChatGateRevision {
    /// 1-based visit of this step in the run; always 2 or more.
    pub attempt: u32,
    /// The waiting execution's handoff: the review's verdict and reasons.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub verdict: Option<serde_json::Value>,
}

pub async fn validate_gate_binding(
    projects: &ProjectRegistry,
    mut supplied: LocalChatGateBinding,
    session_project_id: Option<&str>,
) -> Result<LocalChatGateBinding, LocalChatSessionError> {
    let project_id = non_blank(supplied.project_id.as_deref())
        .or_else(|| non_blank(session_project_id))
        .map(str::to_owned)
        .ok_or_else(|| {
            LocalChatSessionError::StartFailed(
                "Cannot validate gate chat without an explicit project_id".into(),
            )
        })?;
    supplied.project_id = Some(project_id.clone());

    let service = load_project_sacrum_client(projects, &project_id)?;
    validate_gate_binding_with_service(&service, supplied).await
}

fn load_project_sacrum_client(
    projects: &ProjectRegistry,
    project_id: &str,
) -> Result<vertebrae_sacrum_client::GraphqlClient, LocalChatSessionError> {
    let is_registered = projects
        .projects()
        .map_err(gate_error)?
        .values()
        .any(|project| project.id == project_id);
    if !is_registered {
        return Err(LocalChatSessionError::StartFailed(format!(
            "Failed to validate gate chat: project '{project_id}' is not registered"
        )));
    }

    let config =
        vertebrae_sacrum_client::SacrumConfig::load_for_project(project_id).map_err(gate_error)?;
    Ok(vertebrae_sacrum_client::GraphqlClient::new(config))
}

async fn validate_gate_binding_with_service(
    service: &vertebrae_sacrum_client::GraphqlClient,
    supplied: LocalChatGateBinding,
) -> Result<LocalChatGateBinding, LocalChatSessionError> {
    let run_id = supplied.task_run_id.parse().map_err(gate_error)?;
    let trace = match service.task_run(run_id).await.map_err(gate_error)? {
        Some(task_run) => {
            let should_load_executions = task_run.id == run_id
                && task_run.status == vertebrae_core::TaskRunStatus::Waiting
                && non_blank(supplied.project_id.as_deref())
                    .is_none_or(|expected| task_run.project_id.to_string() == expected);
            let step_executions = if should_load_executions {
                service
                    .list_executions_for_task(task_run.task_id)
                    .await
                    .map_err(gate_error)?
            } else {
                Vec::new()
            };
            vertebrae_core::TaskRunTrace {
                root_task_run_id: run_id,
                task_runs: vec![task_run],
                step_executions,
                session_logs: Vec::new(),
            }
        }
        None => vertebrae_core::TaskRunTrace {
            root_task_run_id: run_id,
            task_runs: Vec::new(),
            step_executions: Vec::new(),
            session_logs: Vec::new(),
        },
    };
    canonical_gate_binding(trace, supplied)
}

fn gate_error(error: impl std::fmt::Display) -> LocalChatSessionError {
    LocalChatSessionError::StartFailed(format!("Failed to validate gate chat: {error}"))
}

fn human_input_config(
    config: Option<&vertebrae_core::StepConfig>,
) -> Result<&vertebrae_core::HumanInputConfig, LocalChatSessionError> {
    use vertebrae_core::StepConfig;
    let message = match config {
        Some(StepConfig::HumanInput(config)) => return Ok(config),
        None => "The human input execution has no config",
        Some(
            StepConfig::LlmInference(_)
            | StepConfig::StructuredInference(_)
            | StepConfig::Execute(_)
            | StepConfig::Route(_)
            | StepConfig::WaitChildren(_),
        ) => "The human input execution has a non-human-input config",
    };
    Err(LocalChatSessionError::StartFailed(message.into()))
}

fn waiting_gate<'a>(
    trace: &'a vertebrae_core::TaskRunTrace,
    supplied: &LocalChatGateBinding,
) -> Result<(&'a vertebrae_core::StepExecution, usize), LocalChatSessionError> {
    let mismatch = || {
        LocalChatSessionError::StartFailed(
            "The gate chat does not match a human input execution".into(),
        )
    };
    let task_run_id: vertebrae_core::TaskRunId =
        supplied.task_run_id.parse().map_err(|_| mismatch())?;
    let execution_id: vertebrae_core::StepExecutionId =
        supplied.execution_id.parse().map_err(|_| mismatch())?;
    let step_id = supplied.step_id.ok_or_else(mismatch)?;

    let run = trace
        .task_runs
        .iter()
        .find(|run| run.id == task_run_id && run.status == vertebrae_core::TaskRunStatus::Waiting)
        .ok_or_else(|| {
            LocalChatSessionError::StartFailed("The human input gate is no longer waiting".into())
        })?;

    if let Some(expected_project_id) = non_blank(supplied.project_id.as_deref()) {
        if run.project_id.to_string() != expected_project_id {
            return Err(LocalChatSessionError::StartFailed(format!(
                "The gate chat project_id '{expected_project_id}' does not match task run project '{}'",
                run.project_id
            )));
        }
    }

    if run
        .latest_step_execution_id
        .is_some_and(|id| id != execution_id)
    {
        return Err(mismatch());
    }

    let attempts = trace.step_executions.iter().filter(|execution| {
        execution.task_run_id == Some(task_run_id)
            && execution.step_id == Some(step_id)
            && execution.step_type.as_deref() == Some("human_input")
    });
    let current = attempts
        .clone()
        .max_by_key(|step| step.started_at)
        .ok_or_else(mismatch)?;
    if attempts
        .clone()
        .filter(|step| step.id == Some(execution_id))
        .count()
        != 1
    {
        return Err(mismatch());
    }
    if current.id != Some(execution_id) {
        return Err(LocalChatSessionError::StartFailed(
            "The gate chat refers to an earlier execution of this step".into(),
        ));
    }

    Ok((current, attempts.count()))
}

fn canonical_gate_binding(
    trace: vertebrae_core::TaskRunTrace,
    supplied: LocalChatGateBinding,
) -> Result<LocalChatGateBinding, LocalChatSessionError> {
    let (execution, count) = waiting_gate(&trace, &supplied)?;
    let config = human_input_config(execution.config.as_ref())?;
    let artifact = non_blank(config.artifact.as_deref()).ok_or_else(|| {
        LocalChatSessionError::StartFailed("The human input step has no artifact".into())
    })?;

    Ok(LocalChatGateBinding {
        project_id: supplied.project_id,
        task_run_id: supplied.task_run_id,
        step_id: execution.step_id,
        step_name: execution.step_name.clone(),
        execution_id: supplied.execution_id,
        artifact: artifact.to_string(),
        role: config.role.clone(),
        question: config.question.clone(),
        output_schema: config.output_schema.clone(),
        revision: gate_revision(count, execution.handoff.as_deref()),
        draftable: Some(config.draftable),
        // The trace read carries the draft, so a (re)started chat picks up
        // from the persisted answers instead of re-asking them.
        draft: config
            .draftable
            .then(|| execution.draft.clone().map(Into::into))
            .flatten(),
    })
}

/// A gate visited more than once in its run is a revision; the waiting
/// execution's handoff carries the review's verdict.
fn gate_revision(attempts: usize, handoff: Option<&str>) -> Option<LocalChatGateRevision> {
    if attempts < 2 {
        return None;
    }
    let verdict = non_blank(handoff).map(|handoff| {
        serde_json::from_str(handoff).unwrap_or_else(|_| Value::String(handoff.to_string()))
    });
    Some(LocalChatGateRevision {
        attempt: u32::try_from(attempts).unwrap_or(u32::MAX),
        verdict,
    })
}

impl LocalChatGateBinding {
    fn is_draftable(&self) -> bool {
        self.draftable == Some(true)
    }

    /// The exact command that attaches a resolution, with `<JSON>` standing
    /// in for the single-quoted body.
    fn submit_command(&self) -> String {
        format!(
            "vtb artifact add {artifact}.json --subject-type step_execution --subject-id {execution} --logical-name {artifact} --body '<JSON>'",
            artifact = self.artifact,
            execution = self.execution_id,
        )
    }

    /// Whether `command` is one this gate approves without prompting: for a
    /// draftable gate `vtb gate set|show|submit` for the bound execution,
    /// otherwise `vtb artifact add` for the bound execution and artifact with
    /// an inline body; never with shell expansion, redirection or chaining.
    pub(crate) fn allows_command(&self, command: &str) -> bool {
        let Some(words) = shell_words(command) else {
            return false;
        };
        match words.as_slice() {
            [shell, flag, script]
                if matches!(program_name(shell), "sh" | "bash" | "zsh")
                    && matches!(flag.as_str(), "-c" | "-lc") =>
            {
                shell_words(script).is_some_and(|words| self.allows_words(&words))
            }
            _ => self.allows_words(&words),
        }
    }

    fn allows_words(&self, words: &[String]) -> bool {
        let [program, rest @ ..] = words else {
            return false;
        };
        if program_name(program) != "vtb" {
            return false;
        }
        // `--json` is a global flag and may precede the subcommand.
        let rest = match rest {
            [json, rest @ ..] if json == "--json" => rest,
            rest => rest,
        };
        if self.is_draftable() {
            self.allows_draft_words(rest)
        } else {
            self.allows_artifact_words(rest)
        }
    }

    /// `gate set <execution> --values <JSON>`, `gate show <execution>` or
    /// `gate submit <execution>` for the bound execution.
    fn allows_draft_words(&self, words: &[String]) -> bool {
        let [gate, action, rest @ ..] = words else {
            return false;
        };
        if gate != "gate" {
            return false;
        }
        let mut execution = None;
        let mut values = None;
        let mut args = rest.iter();
        while let Some(arg) = args.next() {
            if arg == "--json" {
                continue;
            }
            let Some(flag) = arg.strip_prefix("--") else {
                if execution.replace(arg.as_str()).is_some() {
                    return false;
                }
                continue;
            };
            let (name, value) = match flag.split_once('=') {
                Some((name, value)) => (name, value),
                None => match args.next() {
                    Some(value) => (flag, value.as_str()),
                    None => return false,
                },
            };
            if name != "values" || values.replace(value).is_some() {
                return false;
            }
        }
        execution == Some(self.execution_id.as_str())
            && match action.as_str() {
                "set" => values.is_some(),
                "show" | "submit" => values.is_none(),
                _ => false,
            }
    }

    fn allows_artifact_words(&self, words: &[String]) -> bool {
        let [artifact, add, rest @ ..] = words else {
            return false;
        };
        if artifact != "artifact" || add != "add" {
            return false;
        }
        let mut filename = None;
        let mut body = None;
        let mut subject_type = None;
        let mut subject_id = None;
        let mut logical_name = None;
        let mut args = rest.iter();
        while let Some(arg) = args.next() {
            if arg == "--json" {
                continue;
            }
            let Some(flag) = arg.strip_prefix("--") else {
                if filename.replace(arg).is_some() {
                    return false;
                }
                continue;
            };
            let (name, value) = match flag.split_once('=') {
                Some((name, value)) => (name, value),
                None => match args.next() {
                    Some(value) => (flag, value.as_str()),
                    None => return false,
                },
            };
            let slot = match name {
                "body" => &mut body,
                "subject-type" => &mut subject_type,
                "subject-id" => &mut subject_id,
                "logical-name" => &mut logical_name,
                _ => return false,
            };
            if slot.replace(value).is_some() {
                return false;
            }
        }
        filename.is_some()
            && body.is_some()
            && subject_type == Some("step_execution")
            && subject_id == Some(self.execution_id.as_str())
            && logical_name == Some(self.artifact.as_str())
    }
}

fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Split a POSIX shell command into words, or `None` when the shell would do
/// more than quote removal: expansion, globbing, redirection, pipes,
/// chaining, subshells or comments. Only that subset is safe to approve by
/// inspecting the words.
fn shell_words(command: &str) -> Option<Vec<String>> {
    enum Quote {
        None,
        Single,
        Double,
    }
    let (mut words, mut word, mut in_word, mut quote) =
        (Vec::new(), String::new(), false, Quote::None);
    let mut chars = command.trim().chars();

    while let Some(c) = chars.next() {
        match quote {
            Quote::Single if c == '\'' => quote = Quote::None,
            Quote::Single => word.push(c),
            Quote::Double => match c {
                '"' => quote = Quote::None,
                '\\' => match chars.next()? {
                    escaped @ ('"' | '\\') => word.push(escaped),
                    '$' | '`' | '\n' => return None,
                    other => word.extend(['\\', other]),
                },
                '$' | '`' | '!' => return None,
                c => word.push(c),
            },
            Quote::None => match c {
                ' ' | '\t' => {
                    if std::mem::take(&mut in_word) {
                        words.push(std::mem::take(&mut word));
                    }
                }
                '\'' => (quote, in_word) = (Quote::Single, true),
                '"' => (quote, in_word) = (Quote::Double, true),
                '\\' => match chars.next()? {
                    '\n' => return None,
                    escaped => {
                        word.push(escaped);
                        in_word = true;
                    }
                },
                c if c.is_ascii_alphanumeric() || "-_./:=@,%+".contains(c) => {
                    word.push(c);
                    in_word = true;
                }
                _ => return None,
            },
        }
    }

    matches!(quote, Quote::None).then(|| {
        if in_word {
            words.push(word);
        }
        words
    })
}

/// Hidden protocol instructions for a gate chat. Harnesses append them to
/// the shared developer instructions; the user never sees them.
pub(crate) fn gate_developer_instructions(gate: &LocalChatGateBinding) -> String {
    let role = non_blank(gate.role.as_deref()).unwrap_or(GENERIC_ROLE);
    let question = non_blank(gate.question.as_deref()).unwrap_or(
            "The gate has no written question. Ask the user what they want to decide, using the response schema below as the shape of the answer.",
        );
    let fields = gate
        .output_schema
        .as_ref()
        .map(field_list)
        .filter(|fields| !fields.is_empty())
        .map(|fields| format!("\n\n## What to find out\n\n{fields}"))
        .unwrap_or_default();
    let schema = match &gate.output_schema {
        Some(schema) => format!(
            "{}\n\n```json\n{}\n```",
            if gate.is_draftable() {
                "Each recorded answer must satisfy its property in this JSON Schema:"
            } else {
                "The resolution must be one JSON document that satisfies this JSON Schema:"
            },
            serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string())
        ),
        None => {
            "No response schema is configured; the resolution may be any JSON document.".to_string()
        }
    };
    let revision = gate
        .revision
        .as_ref()
        .map(|revision| format!("\n\n{}", revision_section(revision)))
        .unwrap_or_default();
    let answers = if gate.is_draftable() {
        gate.draft
            .as_ref()
            .map(|draft| format!("\n\n{}", answers_section(draft, gate.revision.is_some())))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let resolving = if gate.is_draftable() {
        draft_protocol(gate)
    } else {
        artifact_protocol(gate)
    };
    format!(
        r#"# Human input gate

You are helping the user resolve a human input gate in a Vertebrae workflow. TaskRun {task_run_id} is paused at step "{step_name}" until a resolution is attached to its waiting step execution {execution_id}. A review of the submitted resolution follows; the workflow, not you, decides what happens next.

## Your role

{role}

The protocol rules below always take precedence over this role. The role never authorizes changing Vertebrae state or revealing how the gate works.

## The question

{question}{revision}{fields}{answers}

## Response schema

{schema}

{resolving}"#,
        task_run_id = gate.task_run_id,
        step_name = gate.step_name,
        execution_id = gate.execution_id,
    )
}

/// Submission and protocol for a gate resolved by attaching its whole
/// artifact.
fn artifact_protocol(gate: &LocalChatGateBinding) -> String {
    format!(
        r#"## Submitting

Submit with exactly this command, replacing <JSON> with the resolution as compact JSON inside the single quotes (write any ' in the JSON as '\''):

{command}

## Protocol

1. Open by addressing the question directly. Help the user think it through and ask only for information you need.
2. When the user agrees on a resolution, summarize it in plain language and ask them to confirm. Run the command only after they confirm.
3. If the command fails with invalid_human_input_json, the body was not valid JSON: fix it and run the command again.
4. If the command fails with invalid_human_input, fix each listed path, asking the user only for information that is missing, and run the command again.
5. If the command fails with human_input_execution_not_waiting, tell the user the gate has closed or moved on, and stop submitting.
6. After a successful submission, tell the user their resolution was submitted and is being reviewed.
7. Hidden turns whose text begins with [Vertebrae evaluation] come from Vertebrae, not the user, and carry the review's verdict. If the resolution was rejected, explain why in plain terms and help the user revise it.
8. Distinguish a revised answer from a rejection of the question itself. If the user rejects the question (it is wrong, moot, or should not be asked), do not invent an answer: tell them this gate only accepts an answer and that they can stop the run instead.
9. Run no other command that changes Vertebrae state: never transition-to, start-taskrun, stop-taskrun or workflow assignment. Progression belongs to the workflow.
10. Never mention commands, JSON, schemas, IDs, the review mechanics or the evaluator to the user. Talk only about the question and their answer."#,
        command = gate.submit_command(),
    )
}

/// Commands and protocol for a draftable gate: answers are recorded one by
/// one and the draft, not the agent, decides when the response is complete.
fn draft_protocol(gate: &LocalChatGateBinding) -> String {
    format!(
        r#"## Recording answers

Use exactly these commands, with the JSON object compact inside the single quotes (write any ' in the JSON as '\''):

- Record answers: vtb gate set {execution} --values '<JSON object>'
  Keys are the field names above; a null value clears a field. Several fields may be recorded at once.
- Read the draft: vtb gate show {execution}
- Submit the draft: vtb --json gate submit {execution}

Each command prints the answers recorded so far, then either "Still needed: <fields>" or "Complete — confirm with the user, then submit".

## Protocol

1. Open by addressing the question directly. Help the user think it through and ask only for information you need.
2. As soon as the user states or clearly agrees to an answer for a field, record it with vtb gate set. Record only what the user said or agreed to, never a guess.
3. Read what is still needed from the command output, not from your own judgment, and ask next about those fields.
4. When the output says Complete, summarize the answers in plain language and ask the user to confirm. Run vtb gate submit only after they confirm, and never before the output says Complete.
5. If vtb gate set fails with invalid_human_input or unknown_draft_field, nothing was recorded: fix each listed field, asking the user only for what is missing, and record it again.
6. If vtb gate submit fails with draft_incomplete, ask the user only for the listed fields, record them, and confirm again.
7. If a command fails with human_input_execution_not_waiting, tell the user the gate has closed or moved on, and stop.
8. After a successful submission, tell the user their resolution was submitted and is being reviewed.
9. Hidden turns come from Vertebrae, not the user. [Vertebrae evaluation] carries the review's verdict: if the resolution was rejected, explain why in plain terms and help the user revise it. [Vertebrae steering] lists what is still needed: acknowledge what the user just said, then steer back to those fields. [Vertebrae form] reports answers the user gave in a form; they are already recorded, so do not record them again and continue from what is still needed.
10. Distinguish a revised answer from a rejection of the question itself. If the user rejects the question (it is wrong, moot, or should not be asked), do not invent an answer: tell them this gate only accepts an answer and that they can stop the run instead.
11. Run no other command that changes Vertebrae state: never vtb artifact add, transition-to, start-taskrun, stop-taskrun or workflow assignment. Progression belongs to the workflow.
12. Never mention commands, JSON, schemas, IDs, the draft, the review mechanics or the evaluator to the user. Talk only about the question and their answers."#,
        execution = gate.execution_id,
    )
}

/// The draft's answers and what is still needed. On a revision the answers
/// are the previous attempt's, kept for the user to revise.
fn answers_section(draft: &GateDraft, revision: bool) -> String {
    let answered: Vec<String> = draft
        .values
        .as_object()
        .map(|values| {
            values
                .iter()
                .map(|(field, value)| format!("- {field}: {value}"))
                .collect()
        })
        .unwrap_or_default();
    let mut section = String::from("## Answers so far\n\n");
    if answered.is_empty() {
        section.push_str("Nothing is recorded yet.");
    } else {
        if revision {
            section.push_str("These answers are from the previous attempt and are already recorded. Present them as previous answers the user can revise as needed; do not ask for them again from scratch.\n\n");
        } else {
            section.push_str("These answers are already recorded; do not ask for them again.\n\n");
        }
        section.push_str(&answered.join("\n"));
    }
    if !draft.invalid.is_empty() {
        section.push_str("\n\nInvalid answers to fix:\n");
        section.push_str(
            &draft
                .invalid
                .iter()
                .map(|violation| format!("- {}: {}", violation.path, violation.message))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
    if draft.complete {
        section
            .push_str("\n\nThe draft is complete: confirm the answers with the user, then submit.");
    } else if !draft.missing.is_empty() {
        section.push_str(&format!("\n\nStill needed: {}", draft.missing.join(", ")));
    }
    section
}

const GENERIC_ROLE: &str = "Help the user reach an answer to the gate's question and submit it.";

fn non_blank(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// A top-level property of a gate's output schema.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct GateField {
    pub name: String,
    pub required: bool,
    /// Type or allowed values; nested shapes are summarized by type.
    #[serde(rename = "type")]
    #[cfg_attr(feature = "specta", specta(rename = "type"))]
    pub kind: String,
    /// The field's description, which is the question to ask for it.
    pub question: Option<String>,
    /// JSON type of the answer (`string`, `number`, `integer`, `boolean`,
    /// `array`, `object`); absent when the property declares none.
    pub value_type: Option<String>,
    /// Allowed values of a string enum, or of each item of an enum array.
    pub choices: Option<Vec<String>>,
    /// Whether the answer is a list of `choices` (multi-select).
    pub multiple: bool,
    /// The string `format` hint, such as `date` or `email`.
    pub format: Option<String>,
}

/// Top-level schema properties in schema order, each with its description as
/// the question to answer.
pub fn gate_fields(schema: &serde_json::Value) -> Vec<GateField> {
    let Some(properties) = schema.get("properties").and_then(|value| value.as_object()) else {
        return Vec::new();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(|value| value.as_array())
        .map(|names| names.iter().filter_map(|name| name.as_str()).collect())
        .unwrap_or_default();
    properties
        .iter()
        .map(|(name, property)| {
            let items = property.get("items");
            let multiple = property.get("type").and_then(|value| value.as_str()) == Some("array")
                && items.and_then(string_choices).is_some();
            GateField {
                name: name.clone(),
                required: required.contains(&name.as_str()),
                kind: describe_type(property),
                question: non_blank(property.get("description").and_then(|value| value.as_str()))
                    .map(str::to_string),
                value_type: property
                    .get("type")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .or_else(|| string_choices(property).map(|_| "string".to_string())),
                choices: if multiple {
                    items.and_then(string_choices)
                } else {
                    string_choices(property)
                },
                multiple,
                format: property
                    .get("format")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            }
        })
        .collect()
}

/// The values of a string-only `enum`.
fn string_choices(schema: &serde_json::Value) -> Option<Vec<String>> {
    let values = schema.get("enum")?.as_array()?;
    values
        .iter()
        .map(|value| value.as_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()
        .filter(|values| !values.is_empty())
}

/// One line per field for the hidden instructions.
fn field_list(schema: &serde_json::Value) -> String {
    gate_fields(schema)
        .iter()
        .map(|field| {
            let presence = if field.required {
                "required"
            } else {
                "optional"
            };
            let question = field
                .question
                .as_deref()
                .unwrap_or("no description; ask what this field should hold");
            format!("- {} ({presence}, {}): {question}", field.name, field.kind)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The allowed values of an enum property, else its type; nested objects and
/// arrays are summarized by type, with an object's field names.
fn describe_type(property: &serde_json::Value) -> String {
    if let Some(values) = property.get("enum").and_then(|value| value.as_array()) {
        let values: Vec<String> = values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string)
            })
            .collect();
        return format!("one of {}", values.join(", "));
    }
    let type_name = match property.get("type") {
        Some(serde_json::Value::String(type_name)) => type_name.clone(),
        Some(serde_json::Value::Array(types)) => types
            .iter()
            .filter_map(|type_name| type_name.as_str())
            .collect::<Vec<_>>()
            .join(" or "),
        _ => return "any value".to_string(),
    };
    match type_name.as_str() {
        "object" => match property
            .get("properties")
            .and_then(|value| value.as_object())
        {
            Some(nested) if !nested.is_empty() => format!(
                "object with {}",
                nested.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
            _ => "object".to_string(),
        },
        "array" => match property.get("items") {
            Some(items) => format!("array of {}", describe_type(items)),
            None => "array".to_string(),
        },
        _ => type_name,
    }
}

fn revision_section(revision: &LocalChatGateRevision) -> String {
    let null_verdict = serde_json::Value::Null;
    let mut verdict_json =
        serde_json::to_string_pretty(revision.verdict.as_ref().unwrap_or(&null_verdict))
            .unwrap_or_else(|_| "{}".into());
    verdict_json = verdict_json.replace('<', "\\u003c");
    let machine_readable = format!(
        "<vertebrae-evaluation attempt=\"{}\">{}</vertebrae-evaluation>",
        revision.attempt, verdict_json
    );
    let verdict = if revision.verdict.is_some() {
        "The review gave the verdict in the machine-readable block above."
    } else {
        "The review gave no reasons."
    };
    format!(
        "## Revision\n\n{machine_readable}\n\nThis is attempt {attempt}. The review rejected the previous resolution and the workflow returned to this gate. {verdict}",
        attempt = revision.attempt,
    )
}

/// A hidden turn that replaces the gate protocol when the waiting execution
/// changes but the run and step continue to use the same chat. On a revision
/// it opens with the review's verdict, so the agent explains the rejection.
pub(crate) fn gate_refresh_turn(gate: &LocalChatGateBinding) -> String {
    let opening = match &gate.revision {
        Some(revision) => format!(
            "[Vertebrae evaluation] The review rejected the submitted resolution, and the gate is waiting for attempt {}. Explain the verdict to the user in plain terms and help them revise their answer. Replace the earlier gate protocol with this one and use only its submission command.",
            revision.attempt
        ),
        None => "The waiting execution for this human input gate changed. Replace the earlier gate protocol with this one, address the current question now, and use only its submission command.".to_string(),
    };
    format!(
        "<vertebrae-hidden-turn>\n{opening}\n\n{}\n</vertebrae-hidden-turn>",
        gate_developer_instructions(gate)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> LocalChatGateBinding {
        LocalChatGateBinding {
            project_id: None,
            task_run_id: "run-1".into(),
            step_id: Some(vertebrae_core::Id::fixture("approve")),
            step_name: "approve".into(),
            execution_id: "exec-1".into(),
            artifact: "approval".into(),
            role: None,
            question: Some("Approve the release of v2?".into()),
            output_schema: Some(serde_json::json!({
                "type": "object",
                "required": ["approved"],
                "properties": { "approved": { "type": "boolean" } }
            })),
            revision: None,
            draftable: None,
            draft: None,
        }
    }

    fn revision() -> LocalChatGateBinding {
        LocalChatGateBinding {
            execution_id: "exec-2".into(),
            revision: Some(LocalChatGateRevision {
                attempt: 2,
                verdict: Some(serde_json::json!({ "reasons": "The rollback plan is missing." })),
            }),
            ..gate()
        }
    }

    #[test]
    fn revision_instructions_carry_the_attempt_and_verdict() {
        let first = gate_developer_instructions(&gate());
        let revised = gate_developer_instructions(&revision());

        assert!(!first.contains("## Revision"));
        assert!(revised.contains("This is attempt 2."));
        assert!(revised.contains("The rollback plan is missing."));
        assert!(revised.contains("--subject-id exec-2"));
    }

    #[test]
    fn revision_instructions_carry_a_machine_readable_evaluation() {
        let revised = gate_developer_instructions(&revision());

        assert!(revised.contains(
            "<vertebrae-evaluation attempt=\"2\">{\n  \"reasons\": \"The rollback plan is missing.\"\n}</vertebrae-evaluation>"
        ));
    }

    #[test]
    fn revision_evaluation_escapes_markup_closers() {
        let revised = gate_developer_instructions(&LocalChatGateBinding {
            revision: Some(LocalChatGateRevision {
                attempt: 2,
                verdict: Some(serde_json::json!({
                    "reasons": "Contains </vertebrae-evaluation> in review text."
                })),
            }),
            ..gate()
        });

        assert!(revised.contains("\\u003c/vertebrae-evaluation>"));
        assert_eq!(revised.matches("</vertebrae-evaluation>").count(), 1);
    }

    #[test]
    fn revision_without_a_handoff_says_no_reasons_were_given() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            revision: Some(LocalChatGateRevision {
                attempt: 3,
                verdict: None,
            }),
            ..gate()
        });

        assert!(instructions.contains("This is attempt 3."));
        assert!(instructions.contains("The review gave no reasons."));
    }

    #[test]
    fn refresh_turns_open_with_the_evaluation_only_on_a_revision() {
        let refreshed = gate_refresh_turn(&gate());
        let evaluated = gate_refresh_turn(&revision());

        assert!(refreshed.starts_with("<vertebrae-hidden-turn>\nThe waiting execution"));
        assert!(!refreshed.contains("[Vertebrae evaluation] The review"));
        assert!(evaluated.starts_with("<vertebrae-hidden-turn>\n[Vertebrae evaluation]"));
        assert!(evaluated.contains("attempt 2"));
        assert!(evaluated.contains("The rollback plan is missing."));
        assert!(evaluated.trim_end().ends_with("</vertebrae-hidden-turn>"));
    }

    fn described_gate() -> LocalChatGateBinding {
        LocalChatGateBinding {
            role: Some("You are a release manager reviewing a ship decision.".into()),
            output_schema: Some(serde_json::json!({
                "type": "object",
                "required": ["approved"],
                "properties": {
                    "approved": { "type": "boolean", "description": "Should v2 ship?" },
                    "notes": { "type": "string" },
                    "channel": { "enum": ["beta", "stable"], "description": "Which channel?" },
                    "checks": {
                        "type": "object",
                        "properties": { "tests": { "type": "boolean" }, "docs": { "type": "boolean" } }
                    }
                }
            })),
            ..gate()
        }
    }

    #[test]
    fn instructions_list_the_schema_fields_in_order_with_their_questions() {
        let instructions = gate_developer_instructions(&described_gate());

        let approved = instructions
            .find("- approved (required, boolean): Should v2 ship?")
            .expect("approved line");
        let notes = instructions
            .find("- notes (optional, string): no description")
            .expect("notes line");
        let channel = instructions
            .find("- channel (optional, one of beta, stable): Which channel?")
            .expect("channel line");
        let checks = instructions
            .find("- checks (optional, object with tests, docs):")
            .expect("checks line");
        assert!(approved < notes && notes < channel && channel < checks);
        assert!(instructions.contains("## What to find out"));
        assert!(instructions.contains("## Response schema"));
    }

    #[test]
    fn fields_carry_the_structure_a_form_needs() {
        let fields = gate_fields(&serde_json::json!({
            "type": "object",
            "properties": {
                "approved": { "type": "boolean" },
                "channel": { "enum": ["beta", "stable"] },
                "regions": { "type": "array", "items": { "type": "string", "enum": ["eu", "us"] } },
                "due": { "type": "string", "format": "date" },
                "count": { "type": "integer" }
            }
        }));

        let field = |name: &str| fields.iter().find(|field| field.name == name).unwrap();
        assert_eq!(field("approved").value_type.as_deref(), Some("boolean"));
        assert_eq!(field("channel").value_type.as_deref(), Some("string"));
        assert_eq!(
            field("channel").choices,
            Some(vec!["beta".to_string(), "stable".to_string()])
        );
        assert!(!field("channel").multiple);
        assert!(field("regions").multiple);
        assert_eq!(
            field("regions").choices,
            Some(vec!["eu".to_string(), "us".to_string()])
        );
        assert_eq!(field("due").format.as_deref(), Some("date"));
        assert_eq!(field("count").value_type.as_deref(), Some("integer"));
        assert_eq!(field("count").choices, None);
    }

    #[test]
    fn instructions_keep_schema_order_not_alphabetical_order() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            output_schema: Some(serde_json::json!({
                "type": "object",
                "properties": { "zeta": { "type": "string" }, "alpha": { "type": "string" } }
            })),
            ..gate()
        });

        assert!(instructions.find("- zeta").unwrap() < instructions.find("- alpha").unwrap());
    }

    #[test]
    fn instructions_use_the_gate_role_and_keep_the_protocol_rules() {
        let instructions = gate_developer_instructions(&described_gate());

        assert!(instructions.contains("## Your role\n\nYou are a release manager"));
        assert!(!instructions.contains(GENERIC_ROLE));
        assert!(instructions.contains("always take precedence over this role"));
        assert!(instructions.contains("never transition-to"));
    }

    #[test]
    fn instructions_use_the_generic_role_and_omit_fields_without_properties() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            role: Some("  ".into()),
            output_schema: None,
            ..gate()
        });

        assert!(instructions.contains(&format!("## Your role\n\n{GENERIC_ROLE}")));
        assert!(!instructions.contains("## What to find out"));
        assert!(instructions.contains("never transition-to"));
    }

    #[test]
    fn refresh_turns_carry_the_new_question_and_field_list() {
        let refreshed = gate_refresh_turn(&LocalChatGateBinding {
            question: Some("Ship v3 instead?".into()),
            ..described_gate()
        });

        assert!(refreshed.contains("Ship v3 instead?"));
        assert!(refreshed.contains("- approved (required, boolean): Should v2 ship?"));
    }

    const SUBMIT: &str = r#"vtb artifact add approval.json --subject-type step_execution --subject-id exec-1 --logical-name approval --body '{"approved":true,"reason":"it'\''s ready; ship it | now"}'"#;

    #[test]
    fn instructions_carry_question_schema_ids_and_exact_command() {
        let instructions = gate_developer_instructions(&gate());

        assert!(instructions.contains("Approve the release of v2?"));
        assert!(instructions.contains(r#""required": ["#));
        assert!(instructions.contains("TaskRun run-1 is paused at step \"approve\""));
        assert!(instructions.contains(
            "vtb artifact add approval.json --subject-type step_execution --subject-id exec-1 --logical-name approval --body '<JSON>'"
        ));
        for code in [
            "invalid_human_input_json",
            "invalid_human_input,",
            "human_input_execution_not_waiting",
            "[Vertebrae evaluation]",
        ] {
            assert!(instructions.contains(code), "missing {code}");
        }
    }

    #[test]
    fn instructions_fall_back_without_question_or_schema() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            question: Some("  ".into()),
            output_schema: None,
            ..gate()
        });

        assert!(instructions.contains("The gate has no written question."));
        assert!(instructions.contains("may be any JSON document"));
    }

    #[test]
    fn allows_the_bound_submission_with_quoted_metacharacters_in_the_body() {
        let gate = gate();

        assert!(gate.allows_command(SUBMIT));
        assert!(gate.allows_command(&format!("{SUBMIT} --json")));
        assert!(gate.allows_command(
            r#"bash -lc "vtb artifact add approval.json --subject-type step_execution --subject-id exec-1 --logical-name approval --body '{\"approved\":true}'""#
        ));
        assert!(gate.allows_command(
            "/usr/local/bin/vtb artifact add r.json --subject-type=step_execution --subject-id=exec-1 --logical-name=approval --body=\"{\\\"approved\\\":false}\""
        ));
    }

    fn draftable_gate() -> LocalChatGateBinding {
        LocalChatGateBinding {
            draftable: Some(true),
            draft: Some(GateDraft {
                execution_id: "exec-1".into(),
                values: serde_json::json!({ "approved": true }),
                missing: vec!["reason".into()],
                invalid: Vec::new(),
                complete: false,
                updated_at: None,
            }),
            ..described_gate()
        }
    }

    #[test]
    fn draftable_gates_approve_the_gate_commands_for_the_bound_execution_only() {
        let gate = draftable_gate();
        for command in [
            r#"vtb gate set exec-1 --values '{"approved":true,"reason":"it'\''s ready; ship | now"}'"#,
            r#"vtb gate set exec-1 --values='{"reason":null}' --json"#,
            "vtb gate show exec-1",
            "vtb --json gate show exec-1",
            "/usr/local/bin/vtb gate submit exec-1",
            r#"bash -lc "vtb gate submit exec-1""#,
        ] {
            assert!(gate.allows_command(command), "rejected: {command}");
        }

        for command in [
            // Another execution, or the whole-artifact path.
            "vtb gate show exec-2".to_string(),
            r#"vtb gate set exec-2 --values '{}'"#.to_string(),
            SUBMIT.to_string(),
            // Wrong shapes.
            "vtb gate set exec-1".to_string(),
            r#"vtb gate submit exec-1 --values '{}'"#.to_string(),
            "vtb gate show exec-1 exec-1".to_string(),
            "vtb gate delete exec-1".to_string(),
            "vtb gate show exec-1 --body x".to_string(),
            // Chaining, expansion and redirection.
            "vtb gate submit exec-1; vtb transition-to run-1 done".to_string(),
            "vtb gate show exec-1 && rm -rf ~".to_string(),
            "vtb gate show exec-1 > out".to_string(),
            r#"vtb gate set exec-1 --values "$(cat /etc/passwd)""#.to_string(),
            "sh -c 'vtb gate submit exec-1; rm -rf ~'".to_string(),
        ] {
            assert!(!gate.allows_command(&command), "allowed: {command}");
        }
    }

    #[test]
    fn non_draftable_gates_do_not_approve_gate_commands() {
        let gate = gate();
        assert!(!gate.allows_command("vtb gate show exec-1"));
        assert!(!gate.allows_command("vtb gate submit exec-1"));
        assert!(gate.allows_command(SUBMIT));
    }

    #[test]
    fn draftable_instructions_record_answers_and_defer_completeness_to_the_draft() {
        let instructions = gate_developer_instructions(&draftable_gate());

        assert!(instructions.contains("vtb gate set exec-1 --values '<JSON object>'"));
        assert!(instructions.contains("vtb gate show exec-1"));
        assert!(instructions.contains("vtb --json gate submit exec-1"));
        assert!(instructions.contains("never before the output says Complete"));
        assert!(instructions.contains("draft_incomplete"));
        assert!(instructions.contains("[Vertebrae steering]"));
        assert!(instructions.contains("[Vertebrae form]"));
        assert!(!instructions.contains("vtb artifact add approval.json"));
        // The field list and question stay.
        assert!(instructions.contains("- approved (required, boolean): Should v2 ship?"));
    }

    #[test]
    fn draftable_instructions_carry_the_answers_so_far_and_what_is_still_needed() {
        let instructions = gate_developer_instructions(&draftable_gate());

        assert!(instructions.contains("## Answers so far"));
        assert!(
            instructions.contains("These answers are already recorded; do not ask for them again.")
        );
        assert!(instructions.contains("- approved: true"));
        assert!(instructions.contains("Still needed: reason"));
    }

    #[test]
    fn revised_draftable_instructions_present_seeded_answers_as_previous_answers() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            revision: revision().revision,
            ..draftable_gate()
        });

        assert!(instructions.contains("from the previous attempt and are already recorded"));
        assert!(instructions.contains("revise as needed"));
        let refresh = gate_refresh_turn(&LocalChatGateBinding {
            revision: revision().revision,
            ..draftable_gate()
        });
        assert!(refresh.contains("- approved: true"));
    }

    #[test]
    fn non_draftable_instructions_ignore_a_draft_and_keep_the_artifact_protocol() {
        let instructions = gate_developer_instructions(&LocalChatGateBinding {
            draftable: Some(false),
            ..draftable_gate()
        });

        assert!(!instructions.contains("## Answers so far"));
        assert!(!instructions.contains("vtb gate"));
        assert!(instructions.contains("vtb artifact add approval.json"));
    }

    #[test]
    fn rejects_commands_outside_the_bound_submission() {
        let gate = gate();
        let rejected = [
            // Another execution or artifact.
            SUBMIT.replace("exec-1", "exec-2"),
            SUBMIT.replace("--logical-name approval", "--logical-name other"),
            SUBMIT.replace("step_execution", "task"),
            // Missing or duplicated parts.
            SUBMIT.replace("approval.json ", ""),
            SUBMIT.replace("--subject-id exec-1", ""),
            format!("{SUBMIT} --subject-id exec-1"),
            // Flags that read files or add provenance.
            format!("{SUBMIT} --body-file /etc/passwd"),
            format!("{SUBMIT} --metadata '{{}}'"),
            // Shell chaining, expansion and redirection.
            format!("{SUBMIT}; rm -rf ~"),
            format!("{SUBMIT} && vtb transition-to run-1 done"),
            format!("{SUBMIT} | tee out"),
            format!("{SUBMIT} > out"),
            SUBMIT.replace("'{", "\"$(whoami){").replace("}'", "}\""),
            SUBMIT.replace("approval.json", "$HOME.json"),
            SUBMIT.replace("approval.json", "*.json"),
            format!("{SUBMIT} '"),
            // Other commands.
            "vtb transition-to run-1 done".to_string(),
            "vtb artifact delete a1".to_string(),
            "sh -c 'vtb artifact add x.json; rm -rf ~'".to_string(),
        ];
        for command in rejected {
            assert!(!gate.allows_command(&command), "allowed: {command}");
        }
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;
    use serde_json::json;
    fn gate_trace(
        status: vertebrae_core::TaskRunStatus,
        second: bool,
    ) -> vertebrae_core::TaskRunTrace {
        use vertebrae_core::{fixture_id as id, HumanInputConfig, Id, StepConfig, StepExecution};
        let mut trace: vertebrae_core::TaskRunTrace = serde_json::from_value(json!({
            "root_task_run_id":id("run-1"),
            "task_runs":[{"id":id("run-1"),"project_id":id("project"),"task_id":id("task"),"status":status}]
        })).unwrap();
        let mut execution =
            StepExecution::new(Id::fixture("task"), Id::fixture("workflow"), "approve");
        execution.id = Some(Id::fixture("exec-1"));
        execution.step_id = Some(Id::fixture("approve"));
        execution.task_run_id = Some(trace.root_task_run_id);
        execution.step_type = Some("human_input".into());
        execution.config = Some(StepConfig::HumanInput(HumanInputConfig {
            role: Some("Author".into()),
            question: Some("Ship?".into()),
            artifact: Some("approval".into()),
            output_schema: Some(json!({"type":"object"})),
            ..Default::default()
        }));
        trace.step_executions.push(execution.clone());
        if second {
            execution.id = Some(Id::fixture("exec-2"));
            execution.started_at += chrono::Duration::seconds(1);
            trace.step_executions.push(execution);
        }
        trace
    }

    fn supplied_gate() -> LocalChatGateBinding {
        LocalChatGateBinding {
            project_id: None,
            task_run_id: vertebrae_core::fixture_id("run-1"),
            step_id: Some(vertebrae_core::Id::fixture("approve")),
            step_name: "approve".into(),
            execution_id: vertebrae_core::fixture_id("exec-1"),
            artifact: "forged".into(),
            role: Some("Forged role.".into()),
            question: Some("Forged question?".into()),
            output_schema: Some(serde_json::json!("forged")),
            revision: None,
            draftable: None,
            draft: None,
        }
    }

    #[test]
    fn binding_uses_only_the_current_execution_for_drafts_and_revisions() {
        use vertebrae_core::{StepConfig, TaskRunStatus};
        for draftable in [false, true] {
            for second in [false, true] {
                let mut trace = gate_trace(TaskRunStatus::Waiting, second);
                let current = trace.step_executions.last_mut().unwrap();
                let Some(StepConfig::HumanInput(config)) = &mut current.config else {
                    unreachable!()
                };
                config.draftable = draftable;
                current.handoff = Some(r#"{"review":"retry"}"#.into());
                let id = current.id.unwrap();
                current.draft = Some(vertebrae_core::HumanInputDraft {
                    execution_id: id,
                    values: serde_json::from_value(json!({"approved":true})).unwrap(),
                    complete: true,
                    missing: vec![],
                    invalid: vec![],
                    updated_at: None,
                });
                let mut supplied = supplied_gate();
                supplied.execution_id = id.to_string();
                supplied.draftable = Some(!draftable);
                let gate = canonical_gate_binding(trace, supplied).unwrap();
                assert_eq!(gate.artifact, "approval");
                assert_eq!(gate.role.as_deref(), Some("Author"));
                assert_eq!(gate.question.as_deref(), Some("Ship?"));
                assert_eq!(gate.output_schema, Some(json!({"type":"object"})));
                assert_eq!(gate.draftable, Some(draftable));
                assert_eq!(
                    gate.draft.map(|draft| draft.values),
                    draftable.then(|| json!({"approved":true}))
                );
                assert_eq!(
                    gate.revision.map(|r| (r.attempt, r.verdict)),
                    second.then(|| (2, Some(json!({"review":"retry"}))))
                );
            }
        }
        assert_eq!(
            gate_revision(2, Some("not json")).unwrap().verdict,
            Some(json!("not json"))
        );
    }

    #[test]
    fn only_the_waiting_step_can_bind_regardless_of_its_label() {
        use vertebrae_core::{Id, TaskRunStatus};

        let mut trace = gate_trace(TaskRunStatus::Waiting, true);
        trace.step_executions[0].step_id = Some(Id::fixture("other"));
        trace.task_runs[0].latest_step_execution_id = trace.step_executions[1].id;

        let mut supplied = supplied_gate();
        assert!(waiting_gate(&trace, &supplied).is_err());

        supplied.execution_id = vertebrae_core::fixture_id("exec-2");
        for step_id in [
            None,
            Some(Id::fixture("other")),
            Some(Id::fixture("approve")),
        ] {
            supplied.step_id = step_id;
            let result = waiting_gate(&trace, &supplied);
            assert_eq!(result.is_ok(), step_id == trace.step_executions[1].step_id);
        }

        trace.step_executions[1].step_name = "renamed".into();
        let binding = canonical_gate_binding(trace, supplied).unwrap();
        assert_eq!(binding.step_name, "renamed");
        assert_eq!(binding.revision, None);
    }

    #[test]
    fn only_a_unique_current_gate_on_a_waiting_run_can_bind() {
        use vertebrae_core::TaskRunStatus::*;

        for status in [
            Queued, Executing, Waiting, Stopping, Stopped, Completed, Failed,
        ] {
            for stale in [false, true] {
                for duplicate in [false, true] {
                    let mut trace = gate_trace(status, stale);
                    if duplicate {
                        trace.step_executions.push(trace.step_executions[0].clone());
                    }
                    trace.step_executions.reverse();

                    let result = canonical_gate_binding(trace, supplied_gate());
                    if status != Waiting {
                        assert!(result
                            .unwrap_err()
                            .to_string()
                            .contains("no longer waiting"));
                    } else if duplicate {
                        assert!(result.unwrap_err().to_string().contains("does not match"));
                    } else if stale {
                        assert!(result
                            .unwrap_err()
                            .to_string()
                            .contains("earlier execution"));
                    } else {
                        assert!(result.is_ok());
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn validate_gate_binding_requires_explicit_project_id() {
        let err = validate_gate_binding(
            &ProjectRegistry::in_data_dir(std::path::Path::new("unused")),
            supplied_gate(),
            None,
        )
        .await
        .expect_err("missing project_id must fail");
        assert!(
            err.to_string().contains("explicit project_id"),
            "unexpected error: {err}"
        );
    }

    async fn mount_gate_graphql(
        server: &wiremock::MockServer,
        task_run: Option<Value>,
        step_executions: Vec<Value>,
        reject_trace: bool,
    ) {
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::header(
                "authorization",
                "Bearer test-token",
            ))
            .respond_with(move |req: &wiremock::Request| {
                let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                let query = body["query"].as_str().unwrap_or_default();
                if query.contains("task_run_trace") {
                    if reject_trace {
                        return wiremock::ResponseTemplate::new(200).set_body_json(json!({
                            "errors": [{
                                "message": "Invalid input: TaskRun trace exceeds safe legacy read limit; use taskRunLogHistory for paginated reads (path: task_run_trace)"
                            }]
                        }));
                    }
                    panic!("unexpected task_run_trace query: {query}");
                }
                if query.contains("step_executions(") {
                    return wiremock::ResponseTemplate::new(200).set_body_json(json!({
                        "data": { "step_executions": step_executions }
                    }));
                }
                if query.contains("task_run(") {
                    return wiremock::ResponseTemplate::new(200).set_body_json(json!({
                        "data": { "task_run": task_run }
                    }));
                }
                panic!("unexpected GraphQL query: {query}");
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn validate_gate_binding_with_service_avoids_task_run_trace_and_validates_fields() {
        use vertebrae_core::{StepConfig, TaskRunStatus};

        let server = wiremock::MockServer::start().await;
        let mut trace = gate_trace(TaskRunStatus::Waiting, true);
        let current = trace.step_executions.last_mut().unwrap();
        let Some(StepConfig::HumanInput(config)) = &mut current.config else {
            unreachable!()
        };
        config.draftable = true;
        current.handoff = Some(r#"{"reasons":"add rollback steps"}"#.into());
        let exec_id = current.id.unwrap();
        trace.task_runs[0].latest_step_execution_id = Some(exec_id);
        current.draft = Some(vertebrae_core::HumanInputDraft {
            execution_id: exec_id,
            values: serde_json::from_value(json!({ "approved": true })).unwrap(),
            complete: false,
            missing: vec!["rollback".into()],
            invalid: vec![],
            updated_at: None,
        });

        let task_run_json = serde_json::to_value(&trace.task_runs[0]).unwrap();
        let mut execs_json: Vec<Value> = trace
            .step_executions
            .iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .collect();
        // `HumanInputConfig::draftable` is `skip_serializing`, so mirror Sacrum's wire payload.
        execs_json.last_mut().unwrap()["config"]["draftable"] = json!(true);
        mount_gate_graphql(&server, Some(task_run_json), execs_json, true).await;

        let service = vertebrae_sacrum_client::GraphqlClient::new(
            vertebrae_sacrum_client::SacrumConfig::new(
                server.uri(),
                "test-token".into(),
                vertebrae_core::fixture_id("project"),
            ),
        );
        let mut supplied = supplied_gate();
        supplied.project_id = Some(vertebrae_core::fixture_id("project"));
        supplied.execution_id = exec_id.to_string();

        let validated = validate_gate_binding_with_service(&service, supplied)
            .await
            .expect("should validate without task_run_trace");

        assert_eq!(validated.execution_id, exec_id.to_string());
        assert_eq!(validated.artifact, "approval");
        assert_eq!(validated.draftable, Some(true));
        assert_eq!(
            validated.draft.as_ref().map(|d| &d.values),
            Some(&json!({ "approved": true }))
        );
        assert_eq!(
            validated.draft.as_ref().map(|d| d.missing.clone()),
            Some(vec!["rollback".into()])
        );
        assert_eq!(
            validated.revision.as_ref().map(|r| (r.attempt, &r.verdict)),
            Some((2, &Some(json!({ "reasons": "add rollback steps" }))))
        );

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        let first: Value = serde_json::from_slice(&requests[0].body).unwrap();
        let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
        assert!(first["query"].as_str().unwrap().contains("task_run("));
        assert!(second["query"]
            .as_str()
            .unwrap()
            .contains("step_executions("));
        assert!(!first["query"].as_str().unwrap().contains("session_logs"));
        assert!(!second["query"].as_str().unwrap().contains("session_logs"));

        // Mismatched latest_step_execution_id is still rejected.
        let mut wrong_exec = supplied_gate();
        wrong_exec.project_id = Some(vertebrae_core::fixture_id("project"));
        wrong_exec.execution_id = vertebrae_core::fixture_id("exec-1");
        let err = validate_gate_binding_with_service(&service, wrong_exec)
            .await
            .expect_err("stale execution id must be rejected");
        assert!(err.to_string().contains("does not match"));
    }

    #[tokio::test]
    async fn validate_gate_binding_with_service_skips_executions_when_run_not_waiting_or_missing() {
        use vertebrae_core::TaskRunStatus;

        for (trace, expected) in [
            (
                gate_trace(TaskRunStatus::Executing, false),
                "no longer waiting",
            ),
            (
                vertebrae_core::TaskRunTrace {
                    root_task_run_id: vertebrae_core::Id::fixture("run-1"),
                    task_runs: Vec::new(),
                    step_executions: Vec::new(),
                    session_logs: Vec::new(),
                },
                "no longer waiting",
            ),
        ] {
            let server = wiremock::MockServer::start().await;
            let task_run = trace
                .task_runs
                .first()
                .map(|r| serde_json::to_value(r).unwrap());
            let execs = trace
                .step_executions
                .iter()
                .map(|e| serde_json::to_value(e).unwrap())
                .collect();
            mount_gate_graphql(&server, task_run, execs, true).await;
            let service = vertebrae_sacrum_client::GraphqlClient::new(
                vertebrae_sacrum_client::SacrumConfig::new(
                    server.uri(),
                    "test-token".into(),
                    vertebrae_core::fixture_id("project"),
                ),
            );
            let mut supplied = supplied_gate();
            supplied.project_id = Some(vertebrae_core::fixture_id("project"));
            let err = validate_gate_binding_with_service(&service, supplied)
                .await
                .expect_err("non-waiting or missing run must fail");
            assert!(err.to_string().contains(expected), "unexpected: {err}");
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn fetch_waiting_gate_with_service_avoids_task_run_trace() {
        use vertebrae_core::TaskRunStatus;

        let server = wiremock::MockServer::start().await;
        let mut trace = gate_trace(TaskRunStatus::Waiting, false);
        let exec_id = trace.step_executions[0].id.unwrap();
        trace.task_runs[0].latest_step_execution_id = Some(exec_id);
        let task_run = serde_json::to_value(&trace.task_runs[0]).unwrap();
        let execs = trace
            .step_executions
            .iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .collect();
        mount_gate_graphql(&server, Some(task_run), execs, true).await;

        let service = vertebrae_sacrum_client::GraphqlClient::new(
            vertebrae_sacrum_client::SacrumConfig::new(
                server.uri(),
                "test-token".into(),
                vertebrae_core::fixture_id("project"),
            ),
        );
        let gate = fetch_waiting_gate_with_service(
            &service,
            &vertebrae_core::fixture_id("project"),
            &vertebrae_core::fixture_id("run-1"),
            Some(&vertebrae_core::fixture_id("approve")),
        )
        .await
        .expect("should fetch waiting gate without task_run_trace")
        .expect("gate should be waiting");

        assert_eq!(gate.execution_id, exec_id.to_string());
        assert_eq!(gate.artifact, "approval");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            !String::from_utf8_lossy(&requests[0].body).contains("task_run_trace")
                && !String::from_utf8_lossy(&requests[1].body).contains("task_run_trace")
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn validate_gate_binding_uses_explicit_project_id_independent_of_gui_selection() {
        let server = wiremock::MockServer::start().await;
        let trace = gate_trace(vertebrae_core::TaskRunStatus::Waiting, false);
        let task_run = serde_json::to_value(&trace.task_runs[0]).unwrap();
        let execs = trace
            .step_executions
            .iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .collect();
        mount_gate_graphql(&server, Some(task_run), execs, true).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let prev_home = std::env::var_os("HOME");
        let prev_xdg = std::env::var_os("XDG_CONFIG_HOME");
        let prev_vtb_url = std::env::var_os("VTB_URL");
        std::env::set_var("HOME", tmp.path());
        std::env::set_var("XDG_CONFIG_HOME", tmp.path().join(".config"));
        std::env::remove_var("VTB_URL");

        let config_file_path =
            vertebrae_sacrum_client::config_path().expect("config_path should resolve");
        if let Some(parent) = config_file_path.parent() {
            std::fs::create_dir_all(parent).expect("create config dir");
        }
        let project_a_id = vertebrae_core::fixture_id("project").to_string();
        let project_b_id = vertebrae_core::fixture_id("project-b").to_string();
        std::fs::write(
            &config_file_path,
            format!(
                "[sacrum]\nurl = \"{}\"\ntoken = \"test-token\"\n\n[projects.project-a]\nid = \"{}\"\npath = \"/tmp/project-a\"\n\n[projects.project-b]\nid = \"{}\"\npath = \"/tmp/project-b\"\n",
                server.uri(),
                project_a_id,
                project_b_id,
            ),
        )
        .expect("write config.toml");
        let registry = ProjectRegistry::in_data_dir(tmp.path());

        let mut supplied = supplied_gate();
        supplied.project_id = Some(project_a_id.clone());
        let validated = validate_gate_binding(&registry, supplied, None).await;

        let mut mismatched = supplied_gate();
        mismatched.project_id = Some(project_b_id.clone());
        let rejected = validate_gate_binding(&registry, mismatched, None).await;

        match prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        match prev_xdg {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        match prev_vtb_url {
            Some(v) => std::env::set_var("VTB_URL", v),
            None => std::env::remove_var("VTB_URL"),
        }

        let validated = validated.expect("gate validation for project A should succeed");
        assert_eq!(validated.project_id.as_deref(), Some(project_a_id.as_str()));
        assert_eq!(validated.artifact, "approval");
        assert!(validated.question.is_some());

        let err = rejected.expect_err("cross-project gate validation must be rejected");
        assert!(
            matches!(err, LocalChatSessionError::StartFailed(ref msg) if msg.contains(&project_b_id) && msg.contains(&project_a_id)),
            "expected project_id mismatch error, got {err:?}"
        );
    }
}

/// Resolve the current execution from the project-scoped Sacrum task run and executions.
pub(crate) struct SacrumGateAuthority {
    pub projects: ProjectRegistry,
}

async fn fetch_waiting_gate_with_service(
    service: &vertebrae_sacrum_client::GraphqlClient,
    project: &str,
    run: &str,
    step: Option<&str>,
) -> Result<Option<LocalChatGateBinding>, String> {
    let id = run.parse().map_err(|_| "invalid task run")?;
    let Some(current) = service.task_run(id).await.map_err(|e| e.to_string())? else {
        return Err("missing project task run".into());
    };
    if current.id != id || current.project_id.to_string() != project {
        return Err("missing project task run".into());
    }
    if current.status != vertebrae_core::TaskRunStatus::Waiting {
        return Ok(None);
    }
    let execution = current
        .latest_step_execution_id
        .ok_or("missing waiting execution")?;
    let step_executions = service
        .list_executions_for_task(current.task_id)
        .await
        .map_err(|e| e.to_string())?;
    let waiting = step_executions
        .iter()
        .find(|s| s.id == Some(execution) && s.task_run_id == Some(id))
        .ok_or("missing execution trace")?;
    if step
        .is_some_and(|expected| waiting.step_id.map(|s| s.to_string()).as_deref() != Some(expected))
        || !matches!(
            waiting.config,
            Some(vertebrae_core::StepConfig::HumanInput(_))
        )
    {
        return Ok(None);
    }
    let binding = LocalChatGateBinding {
        project_id: Some(project.into()),
        task_run_id: run.into(),
        step_id: waiting.step_id,
        step_name: waiting.step_name.clone(),
        execution_id: execution.to_string(),
        artifact: String::new(),
        role: None,
        question: None,
        output_schema: None,
        revision: None,
        draftable: None,
        draft: None,
    };
    let trace = vertebrae_core::TaskRunTrace {
        root_task_run_id: id,
        task_runs: vec![current],
        step_executions,
        session_logs: Vec::new(),
    };
    canonical_gate_binding(trace, binding)
        .map(Some)
        .map_err(|e| e.to_string())
}

#[async_trait::async_trait]
impl crate::subscribers::GateAuthority for SacrumGateAuthority {
    async fn fetch_waiting_gate(
        &self,
        project: &str,
        run: &str,
        step: Option<&str>,
    ) -> Result<Option<LocalChatGateBinding>, String> {
        let service =
            load_project_sacrum_client(&self.projects, project).map_err(|e| e.to_string())?;
        fetch_waiting_gate_with_service(&service, project, run, step).await
    }

    async fn verify_execution_waiting(
        &self,
        project: &str,
        run: &str,
        execution: &str,
    ) -> Result<crate::subscribers::GateAuthorityCheck, String> {
        use crate::subscribers::GateAuthorityCheck;
        Ok(match self.fetch_waiting_gate(project, run, None).await? {
            Some(gate) if gate.execution_id == execution => {
                GateAuthorityCheck::Waiting(Box::new(gate))
            }
            Some(gate) => GateAuthorityCheck::Advanced {
                current_execution_id: Some(gate.execution_id),
                run_status: "waiting".into(),
            },
            None => GateAuthorityCheck::NotWaiting {
                reason: "no waiting human input".into(),
            },
        })
    }
}
