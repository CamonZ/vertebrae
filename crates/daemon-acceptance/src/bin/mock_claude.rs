//! mock-claude: deterministic stand-in for the Claude Code CLI used by the
//! daemon-acceptance test suite. Selected via `CLAUDE_CODE_PATH` so the daemon
//! source is unchanged.
//!
//! The prompt (via `-p <envelope>` or `--print <envelope>`) is a JSON envelope:
//! `{ "exit_code": i32, "delay_ms": u64, "stdout_file": string|null, "stderr_file": string|null }`.
//! Fixture paths resolve against `$MOCK_OUTPUT_DIR`; absolute paths and `..`
//! components are rejected. Sleep is interruptible so the daemon's cancel-by-
//! SIGKILL path works.
//!
//! When `MOCK_CAPTURE_DIR` is set, writes `argv.json` (array of strings) and
//! `cwd.txt` to that directory on startup, and appends the argv to
//! `invocations.jsonl` and argv with its directory to `launches.jsonl`, so
//! tests can assert on how the daemon invoked the CLI.
//! A persistent session also appends each stdin turn's text content to
//! `stdin_turns.jsonl`.
//! The envelope prompt is not required for capture, which lets scenarios
//! exercise the daemon's empty-prompt fallback.
//!
//! When invoked without a prompt flag and with `--input-format stream-json`, it
//! runs as a persistent session reading stdin turns. A turn whose content is
//! an envelope plays that envelope, as the daemon sends step prompts to
//! sessions; any other turn gets the GUI local-chat acceptance reply. Envelope
//! records echo the launch's conversation id (`--session-id`, else the
//! `--resume` target) as their `session_id`, and an envelope's `next_file`
//! scripts later runs of the same step (see `daemon_acceptance::scripted_turn`).
//! When `MOCK_STDIN_TURN_FIXTURE_FILE` names a non-empty stream-json fixture,
//! a non-envelope turn plays it instead of the text reply, which lets GUI
//! scenarios script tool calls and results.
//! A title inference (`--output-format json`) names the chat
//! `Local Chat Acceptance` unless a quoted message scripts its outcome (see
//! `daemon_acceptance::scripted_title`).
//! An envelope with `discard_session` forgets its conversation after the turn;
//! like Claude, a later launch resuming or forking it reports
//! `No conversation found with session ID: <id>` and exits 1 before reading
//! any turn.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use daemon_acceptance::{
    MockEnvelope as Envelope, capture_invocation, parse_envelope, resolve_fixture,
    scripted_turn_from_env as scripted,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();

    // The daemon asks this between steps, so it is not a captured launch.
    if args.get(1).is_some_and(|arg| arg == "auth") {
        if args.iter().any(|arg| arg == "--help") {
            println!("Usage: claude auth status [options]");
        } else {
            println!(r#"{{"loggedIn": true}}"#);
        }
        return ExitCode::from(0);
    }

    if let Some(dir) = std::env::var_os("MOCK_CAPTURE_DIR") {
        capture_invocation(Path::new(&dir), &args, true);
    }

    if args.get(1).is_some_and(|arg| arg == "--version") {
        println!("2.0.25 (Claude Code)");
        return ExitCode::from(0);
    }

    if let Some(missing) = resume_target(&args).filter(|id| {
        state_dir().is_some_and(|dir| daemon_acceptance::is_forgotten_session(&dir, id))
    }) {
        let error = format!("No conversation found with session ID: {missing}");
        eprintln!("{error}");
        write_json_line(serde_json::json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "num_turns": 0,
            "session_id": missing,
            "errors": [error]
        }));
        return ExitCode::from(1);
    }

    let prompt = extract_prompt(&args);
    // Empty-prompt fallback sends `-p "Execute step"` — not an envelope. Skip
    // streaming and sleeping in that case; capture alone is enough.
    if let Some(envelope) = prompt.and_then(|raw| parse_envelope(&scripted(raw))) {
        play_envelope(&envelope)
    } else if has_arg_value(&args, "--output-format", "json") {
        infer_title()
    } else if prompt.is_none() && uses_stdin_stream_json(&args) {
        run_stdin_stream_json(&args)
    } else {
        ExitCode::from(0)
    }
}

/// Plays `envelope` as the whole output of a one-shot run.
fn play_envelope(envelope: &Envelope) -> ExitCode {
    let mock_dir = mock_output_dir();

    if let Some(ref rel) = envelope.stdout_file {
        stream_lines(&resolve_fixture(&mock_dir, rel), StreamTarget::Stdout);
    }
    if let Some(ref rel) = envelope.stderr_file {
        stream_lines(&resolve_fixture(&mock_dir, rel), StreamTarget::Stderr);
    }

    if envelope.delay_ms > 0 {
        interruptible_sleep(Duration::from_millis(envelope.delay_ms));
    }

    ExitCode::from(envelope.exit_code as u8)
}

fn infer_title() -> ExitCode {
    let prompt = std::io::read_to_string(std::io::stdin()).expect("read title prompt");
    let title =
        daemon_acceptance::scripted_title(&prompt, &mock_output_dir(), state_dir().as_deref());
    if let Some(envelope) = title {
        return play_envelope(&envelope);
    }
    write_json_line(serde_json::json!({
        "title": "Local Chat Acceptance",
        "confidence": 0.93,
        "sufficient_signal": true
    }));
    ExitCode::from(0)
}

fn state_dir() -> Option<PathBuf> {
    std::env::var_os("MOCK_CAPTURE_DIR").map(PathBuf::from)
}

fn mock_output_dir() -> PathBuf {
    std::env::var_os("MOCK_OUTPUT_DIR").map_or_else(|| PathBuf::from("/mocks"), PathBuf::from)
}

fn extract_prompt(args: &[String]) -> Option<&str> {
    for index in 1..args.len() {
        let arg = &args[index];
        if arg == "-p" || arg == "--prompt" {
            return Some(args.get(index + 1).expect("-p requires a value").as_str());
        }
        if arg == "--print"
            && args
                .get(index + 1)
                .is_some_and(|next| !next.starts_with('-'))
        {
            return Some(args[index + 1].as_str());
        }
        if let Some(rest) = arg.strip_prefix("--prompt=") {
            return Some(rest);
        }
    }
    None
}

/// Returns `None` if the prompt is not a JSON object (e.g. the empty-prompt
/// fallback string "Execute step"). Returns `Some(envelope)` for a valid
/// fixture envelope. Panics on malformed envelopes.
fn uses_stdin_stream_json(args: &[String]) -> bool {
    has_arg_value(args, "--input-format", "stream-json")
        && has_arg_value(args, "--output-format", "stream-json")
}

fn has_arg_value(args: &[String], flag: &str, value: &str) -> bool {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            if iter.next().is_some_and(|next| next == value) {
                return true;
            }
        } else if arg == &format!("{flag}={value}") {
            return true;
        }
    }
    false
}

fn run_stdin_stream_json(args: &[String]) -> ExitCode {
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut initialized = false;
    let mut title_emitted = false;

    // Claude's stream-json process is persistent: it reads one user turn,
    // emits that turn's events, and waits for the next line. Keeping the mock
    // alive mirrors that lifecycle and prevents a successful turn from being
    // followed by a misleading "stdout closed" session error.
    loop {
        let mut message = String::new();
        match input.read_line(&mut message) {
            Ok(0) => break,
            Ok(_) => {}
            Err(err) => {
                eprintln!("mock-claude: failed to read stdin stream-json: {err}");
                return ExitCode::from(1);
            }
        }
        if let (Some(dir), Some(content)) = (state_dir(), turn_content(&message)) {
            daemon_acceptance::append_capture(&dir, "stdin_turns.jsonl", &content.into());
        }
        if let Some(envelope) =
            turn_content(&message).and_then(|content| parse_envelope(&scripted(&content)))
        {
            if let Some(exit) = play_envelope_turn(&envelope, args, &mut initialized) {
                return exit;
            }
            continue;
        }
        if let Some(fixture) = stdin_turn_fixture() {
            let session_id = launch_session_id(args);

            if !initialized {
                write_json_line(serde_json::json!({
                    "type": "system",
                    "subtype": "init",
                    "session_id": session_id,
                    "model": "claude-sonnet-4",
                    "tools": []
                }));
                initialized = true;
            }
            stream_session_lines(&fixture, &session_id);
            continue;
        }
        let session_id = session_id_from_input(&message)
            .or_else(|| std::env::var("VTB_CLAUDE_SESSION_ID").ok())
            .unwrap_or_else(|| "mock-gui-session".to_string());
        let response = std::env::var("MOCK_STDIN_ASSISTANT_MESSAGE_FILE")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|message| message.trim_end().to_string())
            .filter(|message| !message.is_empty())
            .or_else(|| {
                let output_dir = std::env::var_os("MOCK_OUTPUT_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("/mocks"));
                std::fs::read_to_string(output_dir.join("gui-acceptance-chat-response.txt")).ok()
            })
            .map(|message| message.trim_end().to_string())
            .filter(|message| !message.is_empty())
            .or_else(|| std::env::var("MOCK_STDIN_ASSISTANT_MESSAGE").ok())
            .unwrap_or_else(|| "local-chat-acceptance reply".to_string());
        let (first_delta, second_delta) = response
            .split_once(' ')
            .map(|(first, rest)| (format!("{first} "), rest.to_string()))
            .unwrap_or_else(|| (response.clone(), String::new()));

        if !initialized {
            write_json_line(serde_json::json!({
                "type": "system",
                "subtype": "init",
                "session_id": "conv-gui-local",
                "model": "claude-sonnet-4",
                "tools": []
            }));
            initialized = true;
        }
        write_json_line(serde_json::json!({
            "type": "content_block_delta",
            "delta": {
                "type": "text_delta",
                "text": first_delta
            }
        }));
        if !second_delta.is_empty() {
            std::thread::sleep(Duration::from_millis(25));
            write_json_line(serde_json::json!({
                "type": "content_block_delta",
                "delta": {
                    "type": "text_delta",
                    "text": second_delta
                }
            }));
        }
        write_json_line(serde_json::json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "model": "claude-sonnet-4",
                "usage": {
                    "input_tokens": 42,
                    "output_tokens": 7
                },
                "content": [
                    {
                        "type": "text",
                        "text": response
                    }
                ]
            }
        }));
        write_json_line(serde_json::json!({
            "type": "result",
            "subtype": "success",
            "session_id": session_id,
            "duration_ms": 25,
            "total_cost_usd": 0.0,
            "is_error": false,
            "result": "done",
            "num_turns": 1,
            "modelUsage": {
                "claude-sonnet-4": {
                    "inputTokens": 42,
                    "outputTokens": 7,
                    "contextWindow": 200000
                }
            }
        }));
        if !title_emitted {
            write_json_line(serde_json::json!({
                "type": "ai-title",
                "aiTitle": "Local Chat Acceptance"
            }));
            title_emitted = true;
        }
    }

    ExitCode::from(0)
}

/// The scripted stream-json turn a GUI scenario installed, if any.
/// Like the text reply, it falls back to the shared mock output directory,
/// which GUI child processes inherit.
fn stdin_turn_fixture() -> Option<PathBuf> {
    let path = std::env::var_os("MOCK_STDIN_TURN_FIXTURE_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("MOCK_OUTPUT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/mocks"))
                .join("gui-acceptance-chat-turn.jsonl")
        });
    let scripted = std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > 0);

    scripted.then_some(path)
}

/// Plays `envelope` as one stream-json turn. Claude declares the conversation
/// before any other output, so a fixture without its own `system/init` gets
/// one for the launch's session id. The process exits as a one-shot run would
/// when the envelope fails or its fixture never ends the turn with a result;
/// otherwise it waits for the next turn.
fn play_envelope_turn(
    envelope: &Envelope,
    args: &[String],
    initialized: &mut bool,
) -> Option<ExitCode> {
    let mock_dir = mock_output_dir();
    let session_id = launch_session_id(args);
    let stdout_file = envelope
        .stdout_file
        .as_ref()
        .map(|rel| resolve_fixture(&mock_dir, rel));
    let stdout_lines = stdout_file
        .as_ref()
        .map(|path| {
            std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("failed to open fixture {}: {e}", path.display()))
        })
        .unwrap_or_default();
    let records: Vec<serde_json::Value> = stdout_lines
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let declares_session = records
        .first()
        .is_some_and(|record| record["type"] == "system" && record["subtype"] == "init");
    if !*initialized && !declares_session {
        write_json_line(serde_json::json!({
            "type": "system",
            "subtype": "init",
            "session_id": session_id,
        }));
    }
    *initialized = true;

    if let Some(path) = stdout_file {
        stream_session_lines(&path, &session_id);
    }
    if let Some(ref rel) = envelope.stderr_file {
        stream_lines(&resolve_fixture(&mock_dir, rel), StreamTarget::Stderr);
    }
    if envelope.delay_ms > 0 {
        interruptible_sleep(Duration::from_millis(envelope.delay_ms));
    }

    if envelope.discard_session
        && let Some(dir) = state_dir()
    {
        daemon_acceptance::forget_session(&dir, &session_id);
    }

    let ends_turn = records.iter().any(|record| record["type"] == "result");
    (envelope.exit_code != 0 || !ends_turn).then(|| ExitCode::from(envelope.exit_code as u8))
}

fn wait_for_release(path: &Path, line: &str, writer: &mut dyn Write) -> bool {
    let Some(release) = daemon_acceptance::mock_response::stdout_release_path(path, line) else {
        return false;
    };
    writer.flush().expect("fixture flush");
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !release.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {}",
            release.display()
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    true
}

/// Streams a fixture's records with their `session_id` set to the launch's
/// conversation, as Claude echoes the id it was started or resumed with.
/// Non-JSON lines and pause directives behave as in `stream_lines`.
fn stream_session_lines(path: &Path, session_id: &str) {
    let body = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to open fixture {}: {e}", path.display()));
    let mut stdout = std::io::stdout().lock();
    for line in body.lines() {
        if wait_for_release(path, line, &mut stdout) {
            continue;
        }
        if let Some(ms) = daemon_acceptance::stdout_pause_ms(line) {
            stdout.flush().expect("fixture flush");
            interruptible_sleep(Duration::from_millis(ms));
            continue;
        }
        let line = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(mut record) if record.get("session_id").is_some_and(|id| id.is_string()) => {
                record["session_id"] = serde_json::Value::String(session_id.to_string());
                record.to_string()
            }
            _ => line.to_string(),
        };
        stdout.write_all(line.as_bytes()).expect("fixture write");
        stdout.write_all(b"\n").expect("fixture write");
    }
    stdout.flush().expect("fixture flush");
}

/// The text content of a stream-json user turn.
fn turn_content(line: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()?
        .pointer("/message/content")?
        .as_str()
        .map(ToOwned::to_owned)
}

/// The conversation this launch opens: the engine-chosen `--session-id` of a
/// new session or fork, else the `--resume` target.
fn launch_session_id(args: &[String]) -> String {
    flag_value(args, "--session-id")
        .or_else(|| resume_target(args))
        .unwrap_or_else(|| "mock-session".to_string())
}

/// The conversation a `--resume` launch continues or forks from.
fn resume_target(args: &[String]) -> Option<String> {
    flag_value(args, "--resume")
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let prefix = format!("{flag}=");
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            return iter.next().cloned();
        }
        if let Some(rest) = arg.strip_prefix(&prefix) {
            return Some(rest.to_owned());
        }
    }
    None
}

fn session_id_from_input(line: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(line)
        .ok()?
        .get("session_id")?
        .as_str()
        .map(ToOwned::to_owned)
}

fn write_json_line(value: serde_json::Value) {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &value).expect("write stream-json event");
    stdout.write_all(b"\n").expect("write stream-json newline");
    stdout.flush().expect("flush stream-json event");
}

enum StreamTarget {
    Stdout,
    Stderr,
}

fn stream_lines(path: &Path, target: StreamTarget) {
    let file = std::fs::File::open(path)
        .unwrap_or_else(|e| panic!("failed to open fixture {}: {e}", path.display()));
    let reader = BufReader::new(file);
    let mut stdout;
    let mut stderr;
    let writer: &mut dyn Write = match target {
        StreamTarget::Stdout => {
            stdout = std::io::stdout().lock();
            &mut stdout
        }
        StreamTarget::Stderr => {
            stderr = std::io::stderr().lock();
            &mut stderr
        }
    };
    for line in reader.lines() {
        let line = line.expect("fixture read");
        if wait_for_release(path, &line, writer) {
            continue;
        }
        if let Some(ms) = daemon_acceptance::stdout_pause_ms(&line) {
            writer.flush().expect("fixture flush");
            interruptible_sleep(Duration::from_millis(ms));
            continue;
        }
        writer.write_all(line.as_bytes()).expect("fixture write");
        writer.write_all(b"\n").expect("fixture write");
    }
    writer.flush().expect("fixture flush");
}

// Poll in short slices so SIGKILL from the daemon's cancel path terminates us
// promptly even mid-sleep. (SIGKILL bypasses user-space; std::thread::sleep
// loops on EINTR, so we wake ourselves to let the signal land.)
fn interruptible_sleep(total: Duration) {
    let start = Instant::now();
    let slice = Duration::from_millis(50);
    while Instant::now().duration_since(start) < total {
        let remaining = total - Instant::now().duration_since(start);
        std::thread::sleep(remaining.min(slice));
    }
}

#[cfg(test)]
mod tests {
    use super::{extract_prompt, launch_session_id, resume_target};

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn launch_session_id_prefers_the_new_id_over_the_resume_source() {
        let fork = argv(&[
            "mock-claude",
            "--resume=source",
            "--fork-session",
            "--session-id",
            "forked",
        ]);
        assert_eq!(launch_session_id(&fork), "forked");
        assert_eq!(resume_target(&fork).as_deref(), Some("source"));
        let resume = argv(&["mock-claude", "--resume", "source"]);
        assert_eq!(launch_session_id(&resume), "source");
        let new = argv(&["mock-claude", "--session-id", "fresh"]);
        assert_eq!(launch_session_id(&new), "fresh");
        assert_eq!(resume_target(&new), None);
        assert_eq!(launch_session_id(&argv(&["mock-claude"])), "mock-session");
    }

    #[test]
    fn extracts_prompt_from_claude_print_flag() {
        let args = [
            "mock-claude",
            "--print",
            "fixture prompt",
            "--output-format",
            "stream-json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();

        assert_eq!(extract_prompt(&args), Some("fixture prompt"));
    }

    #[test]
    fn does_not_treat_standalone_print_flag_as_a_prompt() {
        let args = [
            "mock-claude",
            "--print",
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();

        assert_eq!(extract_prompt(&args), None);
    }
}
