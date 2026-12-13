use std::{
    io::{self, BufRead, Read, Write},
    net::TcpStream,
    path::PathBuf,
    time::Duration,
};

use serde_json::{Value, json};
use vertebrae_core::session::HarnessError;

use crate::acp::protocol::operation;

pub(super) const ARG: &str = "__acp-mcp-bridge";
pub(super) const ENDPOINT_ENV: &str = "VTB_ACP_MCP_ENDPOINT";
pub(super) const AUTHORIZATION_ENV: &str = "VTB_ACP_MCP_AUTHORIZATION";

const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = MAX_MESSAGE_BYTES + 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub fn run_if_requested() {
    if std::env::args_os().nth(1).is_some_and(|arg| arg == ARG) {
        std::process::exit(run());
    }
}

pub fn run() -> i32 {
    let Ok(endpoint) = std::env::var(ENDPOINT_ENV) else {
        let _ = writeln!(io::stderr(), "{ENDPOINT_ENV} is not set");
        return 2;
    };
    let Ok(authorization) = std::env::var(AUTHORIZATION_ENV) else {
        let _ = writeln!(io::stderr(), "{AUTHORIZATION_ENV} is not set");
        return 2;
    };

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    match relay(&mut reader, &mut writer, &endpoint, &authorization) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(io::stderr(), "ACP MCP bridge failed: {error}");
            1
        }
    }
}

pub(super) fn executable() -> Result<PathBuf, HarnessError> {
    let current = std::env::current_exe().map_err(|error| {
        operation(format!(
            "Could not locate the ACP MCP bridge executable: {error}"
        ))
    })?;

    if let Some(deps) = current.parent()
        && deps.file_name().is_some_and(|name| name == "deps")
        && let Some(profile_dir) = deps.parent()
    {
        let companion = profile_dir.join(format!("acp-mcp-bridge{}", std::env::consts::EXE_SUFFIX));
        if companion.is_file() {
            return Ok(companion);
        }
    }

    Ok(current)
}

pub(super) fn relay<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    endpoint: &str,
    authorization: &str,
) -> io::Result<()> {
    let mut line = Vec::new();

    loop {
        line.clear();
        let read = read_bounded_line(reader, &mut line, MAX_MESSAGE_BYTES)?;
        if read == 0 {
            return Ok(());
        }

        if line.len() > MAX_MESSAGE_BYTES {
            write_line(
                writer,
                &jsonrpc_error(&Value::Null, -32600, "Message exceeds size limit").to_string(),
            )?;
            continue;
        }

        let Ok(text) = std::str::from_utf8(&line) else {
            write_line(
                writer,
                &jsonrpc_error(&Value::Null, -32700, "Parse error").to_string(),
            )?;
            continue;
        };

        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }

        let Ok(message) = serde_json::from_str::<Value>(trimmed) else {
            write_line(
                writer,
                &jsonrpc_error(&Value::Null, -32700, "Parse error").to_string(),
            )?;
            continue;
        };

        let id = message.get("id").filter(|id| !id.is_null());

        match post_json(endpoint, authorization, trimmed) {
            Ok(Some(reply)) => write_line(writer, &reply)?,
            Ok(None) => {}
            Err(error) => {
                if let Some(id) = id {
                    write_line(writer, &jsonrpc_error(id, -32603, &error).to_string())?;
                }
            }
        }
    }
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buffer: &mut Vec<u8>,
    limit: usize,
) -> io::Result<usize> {
    let mut total = 0;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }

        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.map_or(available.len(), |index| index + 1);
        let retain = limit.saturating_add(1).saturating_sub(buffer.len());
        buffer.extend_from_slice(&available[..take.min(retain)]);
        reader.consume(take);
        total += take;

        if newline.is_some() {
            return Ok(total);
        }
    }
}

fn post_json(endpoint: &str, authorization: &str, body: &str) -> Result<Option<String>, String> {
    let mut stream = TcpStream::connect(endpoint)
        .map_err(|error| format!("Could not connect to ACP MCP endpoint: {error}"))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {endpoint}\r\nAuthorization: {authorization}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("Could not send ACP MCP request: {error}"))?;
    stream
        .flush()
        .map_err(|error| format!("Could not flush ACP MCP request: {error}"))?;

    let mut raw = Vec::new();
    stream
        .take(MAX_RESPONSE_BYTES as u64)
        .read_to_end(&mut raw)
        .map_err(|error| format!("Could not read ACP MCP response: {error}"))?;

    let response = String::from_utf8(raw)
        .map_err(|error| format!("ACP MCP response was not UTF-8: {error}"))?;
    let Some((head, body)) = response.split_once("\r\n\r\n") else {
        return Err("ACP MCP response was malformed".to_owned());
    };
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "ACP MCP response was missing an HTTP status code".to_owned())?;

    match status {
        200 => {
            let trimmed = body.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        202 => Ok(None),
        _ => Err(format!("ACP MCP endpoint responded with HTTP {status}")),
    }
}

fn write_line<W: Write>(writer: &mut W, line: &str) -> io::Result<()> {
    writer.write_all(line.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn jsonrpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}
