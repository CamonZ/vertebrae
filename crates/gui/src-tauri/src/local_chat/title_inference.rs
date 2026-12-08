use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta::Type;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::helpers::build_augmented_path_from;
use crate::local_chat::binaries::ProviderBinaries;
use crate::local_chat::LocalChatHarnessKind;
use vertebrae_harness::{ClaudeMcpPolicy, CustomProviderProcessLaunch};

const CLAUDE_TITLE_MODEL: &str = "haiku";
const CODEX_TITLE_MODEL: &str = "gpt-5.6-luna";
const TITLE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct InferLocalChatSessionTitleInput {
    pub harness: LocalChatHarnessKind,
    pub initial_prompts: Vec<String>,
    pub working_dir: Option<String>,
    /// Provider the chat runs on. Custom providers infer titles through
    /// their own endpoint and default model.
    #[serde(default)]
    #[specta(optional)]
    pub provider_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq)]
pub struct InferLocalChatSessionTitleOutput {
    pub title: Option<String>,
    pub confidence: f64,
    pub sufficient_signal: bool,
}

/// `custom_provider` carries the translated launch settings when the chat
/// runs on a custom provider; built-in providers pass `None`.
pub async fn infer_session_title(
    input: InferLocalChatSessionTitleInput,
    custom_provider: Option<CustomProviderProcessLaunch>,
    binaries: &ProviderBinaries,
) -> Result<InferLocalChatSessionTitleOutput, String> {
    let prompts = input
        .initial_prompts
        .iter()
        .map(|prompt| prompt.trim())
        .filter(|prompt| !prompt.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    if prompts.is_empty() {
        return Err("Cannot infer a local chat title from empty prompts.".to_string());
    }

    match input.harness {
        LocalChatHarnessKind::Claude => {
            infer_with_claude(&prompts, input.working_dir, custom_provider, binaries).await
        }
        LocalChatHarnessKind::Codex => {
            infer_with_codex(&prompts, input.working_dir, custom_provider, binaries).await
        }
        LocalChatHarnessKind::Acp => Err("ACP title inference is unavailable.".into()),
    }
}

fn title_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "title": {
                "type": ["string", "null"],
                "maxLength": 60,
                "description": "A concise title for the chat session, or null when the messages do not contain enough signal."
            },
            "confidence": {
                "type": "number",
                "minimum": 0,
                "maximum": 1,
                "description": "Confidence from 0 to 1 that this title is specific and useful."
            },
            "sufficient_signal": {
                "type": "boolean",
                "description": "True only when the provided user messages are specific enough to name the session."
            }
        },
        "required": ["title", "confidence", "sufficient_signal"]
    })
}

fn title_prompt(transcript: &[String]) -> String {
    let messages = transcript
        .iter()
        .enumerate()
        .map(|(index, message)| format!("{}. {}", index + 1, message))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Create a concise title for a local coding chat session from the full conversation transcript.\n\
Return only structured output matching the schema.\n\
Rules:\n\
- Use 3 to 7 words when possible.\n\
- Prefer concrete nouns and verbs from the request.\n\
- Do not include quotation marks, trailing punctuation, markdown, or labels.\n\
- If the messages are only greetings, acknowledgements, or vague setup, set title to null, sufficient_signal to false, and confidence below 0.3.\n\
- Set sufficient_signal to true only when the title would help distinguish this session from other local coding chats.\n\
- If the conversation is about implementing a Vertebrae ticket, workflow, or step and provides its ID, prioritize that entity over generic coding topics. Start the title with the entity type and identifier when it fits within the 60-character limit, followed by the concise implementation goal.\n\
- Use confidence at least 0.72 only for specific, actionable session titles.\n\n\
Conversation transcript:\n{messages}"
    )
}

/// Every argument of a Claude title run: a custom provider's own first,
/// then the ones that make it a single isolated completion, which therefore
/// have the last word.
fn claude_title_command_args(
    schema: &str,
    custom_provider: Option<&CustomProviderProcessLaunch>,
) -> Vec<String> {
    let (provider_args, model) = match custom_provider {
        Some(launch) => (launch.args.as_slice(), launch.model.as_str()),
        None => (&[][..], CLAUDE_TITLE_MODEL),
    };
    provider_args
        .iter()
        .cloned()
        .chain(claude_title_args(schema, model))
        .collect()
}

fn claude_title_args(schema: &str, model: &str) -> Vec<String> {
    vec![
        "--print".to_string(),
        "--model".to_string(),
        model.to_string(),
        "--output-format".to_string(),
        "json".to_string(),
        "--json-schema".to_string(),
        schema.to_string(),
        "--no-session-persistence".to_string(),
    ]
    .into_iter()
    .chain(claude_title_isolation_args())
    .collect()
}

/// Title inference is a single structured completion: it needs no MCP
/// servers, hooks, plugins, settings or tools. Loading them is what makes a
/// second cold Claude process contend with the chat session it names.
fn claude_title_isolation_args() -> Vec<String> {
    let no_settings_hooks_or_tools = [
        "--setting-sources",
        "",
        "--tools",
        "",
        "--settings",
        r#"{"disableAllHooks":true}"#,
    ]
    .map(str::to_string);
    ClaudeMcpPolicy::Disabled
        .cli_args(None, false)
        .into_iter()
        .chain(no_settings_hooks_or_tools)
        .collect()
}

/// Overrides the user's configured MCP servers with none. Passed after any
/// provider overrides so it is the last word on `mcp_servers`.
const CODEX_TITLE_ISOLATION_ARGS: [&str; 2] = ["-c", "mcp_servers={}"];

async fn infer_with_claude(
    initial_prompts: &[String],
    working_dir: Option<String>,
    custom_provider: Option<CustomProviderProcessLaunch>,
    binaries: &ProviderBinaries,
) -> Result<InferLocalChatSessionTitleOutput, String> {
    let shell_environment = binaries.shell_environment();
    let binary = binaries.claude().await?;
    let schema = title_schema().to_string();
    let prompt = title_prompt(initial_prompts);
    let mut command = Command::new(binary);
    command
        .envs(&shell_environment.variables)
        .env("PATH", build_augmented_path_from(&shell_environment.path));
    if let Some(launch) = &custom_provider {
        command.envs(&launch.environment);
    }
    command
        .args(claude_title_command_args(&schema, custom_provider.as_ref()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(working_dir) = working_dir.filter(|path| !path.trim().is_empty()) {
        command.current_dir(working_dir);
    }

    let mut child = command
        .spawn()
        .map_err(|err| format!("Failed to run Claude title inference: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt.as_bytes())
            .await
            .map_err(|err| format!("Failed to send Claude title prompt: {err}"))?;
    }

    let output = tokio::time::timeout(TITLE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "Claude title inference timed out.".to_string())?
        .map_err(|err| format!("Failed to run Claude title inference: {err}"))?;
    parse_title_command_output(
        "Claude",
        output.status.success(),
        &output.stdout,
        &output.stderr,
    )
}

async fn infer_with_codex(
    initial_prompts: &[String],
    working_dir: Option<String>,
    custom_provider: Option<CustomProviderProcessLaunch>,
    binaries: &ProviderBinaries,
) -> Result<InferLocalChatSessionTitleOutput, String> {
    let shell_environment = binaries.shell_environment();
    let binary = binaries.codex().await?;
    let schema_path = temp_json_path("vertebrae-local-chat-title-schema");
    let output_path = temp_json_path("vertebrae-local-chat-title-output");
    tokio::fs::write(&schema_path, title_schema().to_string())
        .await
        .map_err(|err| format!("Failed to write Codex title schema: {err}"))?;

    let mut command = Command::new(binary);
    command
        .envs(&shell_environment.variables)
        .env("PATH", build_augmented_path_from(&shell_environment.path));
    let args = match &custom_provider {
        Some(launch) => {
            command.envs(&launch.environment);
            custom_codex_title_args(&schema_path, &output_path, launch)
        }
        None => codex_title_args(&schema_path, &output_path),
    };
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(working_dir) = working_dir.filter(|path| !path.trim().is_empty()) {
        command.current_dir(working_dir);
    }

    let mut child = command
        .spawn()
        .map_err(|err| format!("Failed to run Codex title inference: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(title_prompt(initial_prompts).as_bytes())
            .await
            .map_err(|err| format!("Failed to send Codex title prompt: {err}"))?;
    }

    let output = tokio::time::timeout(TITLE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "Codex title inference timed out.".to_string())?
        .map_err(|err| format!("Failed to wait for Codex title inference: {err}"))?;
    let output_file = tokio::fs::read(&output_path).await.unwrap_or_default();
    let _ = tokio::fs::remove_file(&schema_path).await;
    let _ = tokio::fs::remove_file(&output_path).await;

    if output.status.success() {
        if let Ok(candidate) = parse_title_from_bytes(&output_file) {
            return Ok(candidate);
        }
    }
    parse_title_command_output(
        "Codex",
        output.status.success(),
        &output.stdout,
        &output.stderr,
    )
}

fn codex_title_args(schema_path: &Path, output_path: &Path) -> Vec<String> {
    vec![
        "exec".to_string(),
        "--model".to_string(),
        CODEX_TITLE_MODEL.to_string(),
        // `codex exec --help` exposes config overrides, but no standalone
        // reasoning flag. `none` is the lowest effort supported by the
        // gpt-5.6-luna model.
        "-c".to_string(),
        "model_reasoning_effort=\"none\"".to_string(),
    ]
    .into_iter()
    .chain(codex_title_output_args(schema_path, output_path))
    .collect()
}

/// The flags every Codex title run ends with, built-in or custom provider.
fn codex_title_output_args(schema_path: &Path, output_path: &Path) -> Vec<String> {
    let [config_flag, no_mcp_servers] = CODEX_TITLE_ISOLATION_ARGS;
    vec![
        config_flag.to_string(),
        no_mcp_servers.to_string(),
        "--output-schema".to_string(),
        schema_path.to_string_lossy().into_owned(),
        "--output-last-message".to_string(),
        output_path.to_string_lossy().into_owned(),
        "--ephemeral".to_string(),
        "--sandbox".to_string(),
        "read-only".to_string(),
        "--skip-git-repo-check".to_string(),
        "-".to_string(),
    ]
}

/// `codex exec` title args for a custom provider: the provider's `-c`
/// overrides and default model, without the built-in model's reasoning
/// setting (custom models may not support it).
fn custom_codex_title_args(
    schema_path: &Path,
    output_path: &Path,
    launch: &CustomProviderProcessLaunch,
) -> Vec<String> {
    let mut args = vec![
        "exec".to_string(),
        "--model".to_string(),
        launch.model.clone(),
    ];
    args.extend(launch.args.iter().cloned());
    args.extend(codex_title_output_args(schema_path, output_path));
    args
}

fn temp_json_path(prefix: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{}-{}.json", prefix, uuid::Uuid::new_v4()))
}

fn parse_title_command_output(
    provider: &str,
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<InferLocalChatSessionTitleOutput, String> {
    if success {
        return parse_title_from_bytes(stdout);
    }

    let stderr = String::from_utf8_lossy(stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!(
        "{provider} title inference failed{}",
        if detail.is_empty() {
            ".".to_string()
        } else {
            format!(": {detail}")
        }
    ))
}

fn parse_title_from_bytes(bytes: &[u8]) -> Result<InferLocalChatSessionTitleOutput, String> {
    let text = String::from_utf8_lossy(bytes);
    parse_title_from_text(text.trim())
}

fn parse_title_from_text(text: &str) -> Result<InferLocalChatSessionTitleOutput, String> {
    if text.is_empty() {
        return Err("Title inference returned no output.".to_string());
    }

    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(values) = value.as_array() {
            // Claude can emit a JSON array containing system/control records
            // alongside the actual result. Only title-bearing records are
            // candidates; walk from the end to prefer the final user-facing
            // response and ignore control messages.
            for candidate in values.iter().rev() {
                if let Ok(title) = title_from_value(candidate) {
                    return Ok(title);
                }
            }
        }
        match title_from_value(&value) {
            Ok(title) => return Ok(title),
            Err(error) if is_structured_title_envelope(&value) => return Err(error),
            Err(_) => {}
        }
        if let Some(title) = value.as_str().and_then(sanitize_title) {
            return Ok(confident_title(title));
        }
    }

    for line in text
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            match title_from_value(&value) {
                Ok(title) => return Ok(title),
                Err(error) if is_structured_title_envelope(&value) => return Err(error),
                Err(_) => {}
            }
            if let Some(title) = value.as_str().and_then(sanitize_title) {
                return Ok(confident_title(title));
            }
        }
    }

    sanitize_title(text)
        .map(confident_title)
        .ok_or_else(|| "Title inference did not include a usable title.".to_string())
}

#[expect(
    clippy::too_many_lines,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn title_from_value(value: &Value) -> Result<InferLocalChatSessionTitleOutput, String> {
    // Claude's harness can persist these native title records alongside the
    // normal transcript. Prefer them whenever they reach this boundary.
    if matches!(
        value.get("type").and_then(Value::as_str),
        Some("ai-title" | "custom-title")
    ) {
        let title = value
            .get(
                if value.get("type").and_then(Value::as_str) == Some("ai-title") {
                    "aiTitle"
                } else {
                    "customTitle"
                },
            )
            .or_else(|| value.get("title"))
            .or_else(|| value.get("name"))
            .and_then(Value::as_str)
            .and_then(sanitize_title)
            .ok_or_else(|| "Native title record was empty.".to_string())?;
        return Ok(confident_title(title));
    }
    if value.get("is_error").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "Title inference command returned an error: {}",
            title_error_detail(value)
        ));
    }

    if value.get("title").is_some() {
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .and_then(sanitize_title);
        let confidence = value
            .get("confidence")
            .and_then(Value::as_f64)
            .map(clamp_confidence)
            .unwrap_or(if title.is_some() { 1.0 } else { 0.0 });
        let sufficient_signal = value
            .get("sufficient_signal")
            .and_then(Value::as_bool)
            .unwrap_or(title.is_some());
        return Ok(InferLocalChatSessionTitleOutput {
            title,
            confidence,
            sufficient_signal,
        });
    }

    if let Some(structured_output) = value.get("structured_output") {
        return title_from_value(structured_output);
    }

    if let Some(result) = value.get("result") {
        if result.get("title").is_some() {
            return title_from_value(result);
        }
        if let Some(text) = result.as_str() {
            if let Ok(nested) = serde_json::from_str::<Value>(text) {
                return title_from_value(&nested);
            }
            return sanitize_title(text)
                .map(confident_title)
                .ok_or_else(|| "Structured title output was empty.".to_string());
        }
    }

    Err("Structured title output did not include `title`.".to_string())
}

fn is_structured_title_envelope(value: &Value) -> bool {
    value.get("title").is_some()
        || value.get("result").is_some()
        || value.get("structured_output").is_some()
        || value.get("is_error").is_some()
}

fn title_error_detail(value: &Value) -> String {
    if let Some(result) = value.get("result").and_then(Value::as_str) {
        let result = result.trim();
        if !result.is_empty() {
            return result.to_string();
        }
    }

    if let Some(errors) = value.get("errors").and_then(Value::as_array) {
        let details = errors
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|error| !error.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if !details.is_empty() {
            return details;
        }
    }

    value
        .get("subtype")
        .and_then(Value::as_str)
        .unwrap_or("unknown provider error")
        .to_string()
}

fn confident_title(title: String) -> InferLocalChatSessionTitleOutput {
    InferLocalChatSessionTitleOutput {
        title: Some(title),
        confidence: 1.0,
        sufficient_signal: true,
    }
}

fn clamp_confidence(confidence: f64) -> f64 {
    confidence.clamp(0.0, 1.0)
}

fn sanitize_title(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|ch| matches!(ch, '"' | '\'' | '`'))
        .trim()
        .trim_end_matches(['.', ':'])
        .trim();
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(collapsed.chars().take(60).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value following `flag`, as the CLI resolves it: the last one wins.
    fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .rposition(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    }

    /// Oracle for `codex exec`: `-c key=value` overrides apply in order, a
    /// table assignment replaces the table and a dotted key adds to it.
    /// Returns the names of the MCP servers left configured.
    fn codex_mcp_servers(args: &[String]) -> std::collections::BTreeSet<String> {
        let mut servers = std::collections::BTreeSet::new();
        for pair in args.windows(2) {
            let (flag, value) = (&pair[0], &pair[1]);
            if flag != "-c" {
                continue;
            }
            if value == "mcp_servers={}" {
                servers.clear();
            } else if let Some(rest) = value.strip_prefix("mcp_servers.") {
                let name = rest.split(['.', '=']).next().unwrap_or_default();
                servers.insert(name.to_string());
            }
        }
        servers
    }

    /**
     * Claude title inference is isolated whatever it is asked to name: for
     * any model and schema, and after any custom provider's own arguments,
     * the command the CLI resolves has
     * - no MCP servers, and ignores the user's and project's;
     * - no setting sources, so no plugins or project hooks;
     * - hooks disabled and no tools;
     * - the model and schema it was given, printed without persistence.
     */
    #[hegel::test(test_cases = 100)]
    fn claude_title_command_loads_no_mcp_hooks_settings_or_tools(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let schema = format!("{{{}", tc.draw(gs::text().max_size(20)));
        // A custom provider's arguments come first and may set anything.
        let provider_flags = ["--tools", "--mcp-config", "--settings", "--setting-sources"];
        let custom = tc.draw(gs::booleans()).then(|| {
            let mut args = Vec::new();
            for _ in 0..tc.draw(gs::integers::<usize>().max_value(4)) {
                let flag = provider_flags[tc.draw(gs::integers::<usize>().max_value(3))];
                args.extend([
                    flag.to_string(),
                    format!("v{}", tc.draw(gs::text().max_size(8))),
                ]);
            }
            CustomProviderProcessLaunch {
                environment: Default::default(),
                args,
                // Prefixed so a generated value is never itself a flag.
                model: format!("model-{}", tc.draw(gs::text().max_size(12))),
            }
        });
        let model = custom
            .as_ref()
            .map_or(CLAUDE_TITLE_MODEL, |launch| launch.model.as_str());
        // The arguments the title process is run with.
        let args = claude_title_command_args(&schema, custom.as_ref());
        if let Some(launch) = &custom {
            assert_eq!(args[..launch.args.len()], launch.args);
        }

        assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
        assert_eq!(
            flag_value(&args, "--mcp-config").and_then(|value| serde_json::from_str(value).ok()),
            Some(json!({"mcpServers": {}}))
        );
        assert_eq!(flag_value(&args, "--setting-sources"), Some(""));
        assert_eq!(flag_value(&args, "--tools"), Some(""));
        assert_eq!(
            flag_value(&args, "--settings").and_then(|value| serde_json::from_str(value).ok()),
            Some(json!({"disableAllHooks": true}))
        );
        for enabling in ["--allowedTools", "--allowed-tools", "--plugin-dir"] {
            assert!(!args.iter().any(|arg| arg == enabling), "{enabling}");
        }
        assert_eq!(flag_value(&args, "--model"), Some(model));
        assert_eq!(flag_value(&args, "--json-schema"), Some(schema.as_str()));
        assert_eq!(flag_value(&args, "--output-format"), Some("json"));
        assert!(args.iter().any(|arg| arg == "--print"));
        assert!(args.iter().any(|arg| arg == "--no-session-persistence"));
    }

    /**
     * Codex title inference runs with no MCP servers, built-in or custom
     * provider: whatever `-c` overrides a provider passes, including its
     * own MCP servers, the resolved configuration has none, and
     * - the provider's arguments all survive, in order;
     * - the run is ephemeral, read-only and reads its prompt from stdin;
     * - the schema and output paths are the ones given.
     */
    #[hegel::test(test_cases = 100)]
    fn codex_title_command_configures_no_mcp_servers(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let schema_path = PathBuf::from("/tmp/title-schema.json");
        let output_path = PathBuf::from("/tmp/title-output.json");
        let custom = tc.draw(gs::booleans()).then(|| {
            let mut args = Vec::new();
            for n in 0..tc.draw(gs::integers::<usize>().max_value(5)) {
                let value = match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => format!("mcp_servers.server{n}.command=\"run\""),
                    1 => format!("model_providers.custom.base_url=\"http://host/{n}\""),
                    _ => "model_provider=\"custom\"".to_string(),
                };
                args.extend(["-c".to_string(), value]);
            }
            CustomProviderProcessLaunch {
                environment: Default::default(),
                args,
                model: format!("model-{}", tc.draw(gs::text().max_size(12))),
            }
        });
        let args = match &custom {
            Some(launch) => custom_codex_title_args(&schema_path, &output_path, launch),
            None => codex_title_args(&schema_path, &output_path),
        };

        assert!(codex_mcp_servers(&args).is_empty());
        assert_eq!(args[0], "exec");
        assert_eq!(args.last().map(String::as_str), Some("-"));
        assert_eq!(flag_value(&args, "--sandbox"), Some("read-only"));
        assert!(args.iter().any(|arg| arg == "--ephemeral"));
        assert_eq!(
            flag_value(&args, "--output-schema"),
            Some(schema_path.to_str().unwrap())
        );
        assert_eq!(
            flag_value(&args, "--output-last-message"),
            Some(output_path.to_str().unwrap())
        );
        match &custom {
            Some(launch) => {
                assert_eq!(flag_value(&args, "--model"), Some(launch.model.as_str()));
                assert_eq!(args[3..3 + launch.args.len()], launch.args[..]);
            }
            None => {
                assert_eq!(flag_value(&args, "--model"), Some(CODEX_TITLE_MODEL));
                assert!(args
                    .iter()
                    .any(|arg| arg == "model_reasoning_effort=\"none\""));
            }
        }
    }

    #[test]
    fn parses_claude_native_title_records() {
        let ai = parse_title_from_text(r#"{"type":"ai-title","aiTitle":"Native Claude Title"}"#)
            .unwrap();
        assert_eq!(ai.title.as_deref(), Some("Native Claude Title"));
        let custom =
            parse_title_from_text(r#"{"type":"custom-title","customTitle":"Custom Claude Title"}"#)
                .unwrap();
        assert_eq!(custom.title.as_deref(), Some("Custom Claude Title"));
    }

    #[test]
    fn includes_the_full_transcript_in_the_shared_title_prompt() {
        let prompt = title_prompt(&[
            "User: inspect the title flow".to_string(),
            "Assistant: I will inspect the shared path".to_string(),
            "User: also cover persistence".to_string(),
        ]);

        assert!(prompt.contains("full conversation transcript"));
        assert!(prompt.contains("Conversation transcript:"));
        assert!(prompt.contains("1. User: inspect the title flow"));
        assert!(prompt.contains("2. Assistant: I will inspect the shared path"));
        assert!(prompt.contains("3. User: also cover persistence"));
    }

    #[test]
    fn prioritizes_vertebrae_entities_and_ids_in_title_prompt() {
        let prompt = title_prompt(&[
            "User: implement ticket f9979bf1-1199-455e-8558-9e15aa9b37b6".to_string(),
        ]);

        assert!(prompt.contains("Vertebrae ticket, workflow, or step"));
        assert!(prompt.contains("entity type and identifier"));
        assert!(prompt.contains("60-character limit"));
    }

    #[test]
    fn parses_direct_structured_title() {
        assert_eq!(
            parse_title_from_text(
                r#"{"title":"Fix Local Chat Titles","confidence":0.84,"sufficient_signal":true}"#
            )
            .unwrap(),
            InferLocalChatSessionTitleOutput {
                title: Some("Fix Local Chat Titles".to_string()),
                confidence: 0.84,
                sufficient_signal: true,
            }
        );
    }

    #[test]
    fn parses_claude_json_result_string() {
        assert_eq!(
            parse_title_from_text(
                r#"{"result":"{\"title\":\"Local Chat Naming\",\"confidence\":0.91,\"sufficient_signal\":true}"}"#
            )
            .unwrap(),
            InferLocalChatSessionTitleOutput {
                title: Some("Local Chat Naming".to_string()),
                confidence: 0.91,
                sufficient_signal: true,
            }
        );
    }

    #[test]
    fn parses_claude_structured_output() {
        assert_eq!(
            parse_title_from_text(
                r#"{"type":"result","is_error":false,"structured_output":{"title":"Claude Title Inference","confidence":0.88,"sufficient_signal":true}}"#
            )
            .unwrap(),
            InferLocalChatSessionTitleOutput {
                title: Some("Claude Title Inference".to_string()),
                confidence: 0.88,
                sufficient_signal: true,
            }
        );
    }

    #[test]
    fn parses_claude_result_from_array_with_control_records() {
        assert_eq!(
            parse_title_from_text(
                r#"[{"type":"system","subtype":"init"},{"type":"control_request","request_id":"abc"},{"type":"result","is_error":false,"structured_output":{"title":"Fix Claude Session Names","confidence":0.93,"sufficient_signal":true}}]"#
            )
            .unwrap(),
            InferLocalChatSessionTitleOutput {
                title: Some("Fix Claude Session Names".to_string()),
                confidence: 0.93,
                sufficient_signal: true,
            }
        );
    }

    #[test]
    fn rejects_provider_error_wrappers() {
        assert_eq!(
            parse_title_from_text(
                r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in. Please run /login"}"#
            )
            .unwrap_err(),
            "Title inference command returned an error: Not logged in. Please run /login"
        );
    }

    #[test]
    fn parses_insufficient_signal_output() {
        assert_eq!(
            parse_title_from_text(r#"{"title":null,"confidence":0.12,"sufficient_signal":false}"#)
                .unwrap(),
            InferLocalChatSessionTitleOutput {
                title: None,
                confidence: 0.12,
                sufficient_signal: false,
            }
        );
    }

    #[test]
    fn sanitizes_plain_text_fallback() {
        assert_eq!(
            parse_title_from_text("  \"Implement session title inference.\"  ").unwrap(),
            InferLocalChatSessionTitleOutput {
                title: Some("Implement session title inference".to_string()),
                confidence: 1.0,
                sufficient_signal: true,
            }
        );
    }
}
