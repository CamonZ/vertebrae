//! Log records as a local API client receives them, and the rules that tie
//! live delivery to storage. The rules return errors rather than panicking so
//! scenarios can show that they reject faulty histories.

use std::collections::HashSet;

use serde_json::{Value, json};
use vertebrae_core::session::{HarnessEventPayloadV1, HarnessEventV1, UpdateSemantics};

/// One session log row holding a harness event.
#[derive(Debug, Clone, PartialEq)]
pub struct LogRecord {
    pub log_id: String,
    pub event: HarnessEventV1,
}

impl LogRecord {
    pub fn parse(log_id: impl Into<String>, content: &str) -> Self {
        let log_id = log_id.into();
        let event = serde_json::from_str(content)
            .unwrap_or_else(|error| panic!("log {log_id} is not a harness event: {error}"));
        Self { log_id, event }
    }

    /// `(event type, what the desktop app shows)` for messages and tool calls.
    fn entry(&self) -> Option<(&str, &str)> {
        let shown = match &self.event.payload {
            HarnessEventPayloadV1::Text(text) => &text.text,
            HarnessEventPayloadV1::ToolCall(call) => call.summary.as_deref()?,
            _ => return None,
        };
        Some((self.event.payload.event_type(), shown))
    }

    fn text(&self, semantics: UpdateSemantics) -> Option<&str> {
        match &self.event.payload {
            HarnessEventPayloadV1::Text(text) if self.event.semantics == semantics => {
                Some(&text.text)
            }
            _ => None,
        }
    }

    /// Text deltas are delivered live but never stored.
    fn is_durable(&self) -> bool {
        self.text(UpdateSemantics::Delta).is_none()
    }
}

pub fn texts(records: &[LogRecord], semantics: UpdateSemantics) -> Vec<&str> {
    records
        .iter()
        .filter_map(|record| record.text(semantics))
        .collect()
}

fn check(holds: bool, problem: impl FnOnce() -> String) -> Result<(), String> {
    if holds { Ok(()) } else { Err(problem()) }
}

/// Records arrive in sequence order and none repeats.
fn check_sequence(source: &str, records: &[LogRecord]) -> Result<(), String> {
    let sequences: Vec<_> = records.iter().map(|record| record.event.sequence).collect();
    check(sequences.windows(2).all(|pair| pair[0] < pair[1]), || {
        format!("{source} sequences are not increasing: {sequences:?}")
    })?;
    let distinct = |count: usize, what: &str| {
        check(count == records.len(), || {
            format!("{source} repeats a {what}")
        })
    };
    let logs: HashSet<_> = records.iter().map(|record| &record.log_id).collect();
    distinct(logs.len(), "log ID")?;
    let events: HashSet<_> = records
        .iter()
        .map(|record| record.event.event_id.as_str())
        .collect();
    distinct(events.len(), "event ID")
}

fn by_sequence(records: &[LogRecord]) -> Vec<&LogRecord> {
    let mut sorted: Vec<_> = records.iter().collect();
    sorted.sort_by_key(|record| record.event.sequence);
    sorted
}

/// The log pages and the trace hold the same records, including every durable
/// one already in `live`. Sacrum broadcasts a record before storing it, so
/// reads of an unfinished execution can break this until storage catches up.
/// It stores every record before it reports the execution as finished.
pub fn check_settled(
    live: &[LogRecord],
    paged: &[LogRecord],
    traced: &[LogRecord],
) -> Result<(), String> {
    let (paged, traced) = (by_sequence(paged), by_sequence(traced));
    check(paged == traced, || {
        format!("log pages and trace differ: pages hold {paged:?}, trace holds {traced:?}")
    })?;
    let missing: Vec<_> = live
        .iter()
        .filter(|record| record.is_durable())
        .filter(|record| !paged.iter().any(|row| row.log_id == record.log_id))
        .collect();
    check(missing.is_empty(), || {
        format!("live records are not stored: {missing:?}")
    })
}

/// `live` and `stored` both hold exactly `expected`, as the same records.
pub fn check_delivery(
    live: &[LogRecord],
    stored: &[LogRecord],
    expected: &[(String, String)],
) -> Result<(), String> {
    for (source, records) in [("live", live), ("stored", stored)] {
        check_sequence(source, records)?;
        let entries: Vec<_> = records.iter().filter_map(LogRecord::entry).collect();
        let matches = entries.len() == expected.len()
            && entries
                .iter()
                .zip(expected)
                .all(|(entry, (kind, shown))| *entry == (kind.as_str(), shown.as_str()));
        check(matches, || {
            format!("{source} entries are {entries:?}, expected {expected:?}")
        })?;
    }
    check(live == stored, || {
        "live and stored records differ".to_string()
    })
}

/// The text deltas in `live` are `fragments` in order, followed by one snapshot
/// of the whole text. `stored` holds every other live record, usage included,
/// and no text delta.
pub fn check_stream(
    live: &[LogRecord],
    stored: &[LogRecord],
    fragments: &[String],
) -> Result<(), String> {
    check_sequence("live", live)?;
    let deltas = texts(live, UpdateSemantics::Delta);
    check(deltas == fragments, || {
        format!("live text deltas are {deltas:?}, expected {fragments:?}")
    })?;
    let stored_deltas = texts(stored, UpdateSemantics::Delta);
    check(stored_deltas.is_empty(), || {
        format!("text deltas were stored: {stored_deltas:?}")
    })?;
    for (source, records) in [("live", live), ("stored", stored)] {
        let snapshots = texts(records, UpdateSemantics::Snapshot);
        check(snapshots == [fragments.concat()], || {
            format!("{source} text snapshots are {snapshots:?}, expected the whole text once")
        })?;
    }
    let durable: Vec<_> = live.iter().filter(|record| record.is_durable()).collect();
    check(durable == by_sequence(stored), || {
        "stored records differ from the live ones".to_string()
    })
}

/// `live` without the parts that change between runs: identities are numbered
/// in order of appearance and times follow the sequence. `stored` says whether
/// the record can be read back.
pub fn rendered_records(live: &[LogRecord], stored: &[LogRecord]) -> Value {
    let mut identities: Vec<String> = Vec::new();
    let records: Vec<_> = live
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let mut event = serde_json::to_value(&record.event).expect("events serialize");
            let correlation = event["correlation"].as_object().expect("a correlation");
            for identity in [&event["event_id"], &event["stream_id"]]
                .into_iter()
                .chain(correlation.values())
            {
                let identity = identity.as_str().expect("identities are strings");
                if !identities.iter().any(|seen| seen == identity) {
                    identities.push(identity.to_string());
                }
            }
            event["sequence"] = json!(index);
            event["timestamp"] = json!(format!("2026-01-01T00:00:{index:02}Z"));
            let is_stored = stored.iter().any(|row| row.log_id == record.log_id);
            json!({"stored": is_stored, "event": event})
        })
        .collect();

    // Payloads repeat identities, some inside longer strings, and one identity
    // can start with another.
    let mut numbered: Vec<_> = identities.iter().enumerate().collect();
    numbered.sort_by_key(|(_, identity)| std::cmp::Reverse(identity.len()));
    let mut text = Value::from(records).to_string();
    for (number, identity) in numbered {
        text = text.replace(identity, &format!("id-{number}"));
    }
    serde_json::from_str(&text).expect("numbered records stay JSON")
}
