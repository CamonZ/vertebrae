#[derive(serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TraceSource {
    Acp,
    Claude,
    Codex,
}

#[derive(serde::Serialize)]
pub(crate) struct TraceRecord<'a> {
    pub session_id: Option<&'a str>,
    pub kind: &'a str,
    pub direction: &'a str,
    pub turn_id: Option<&'a str>,
    pub state: &'a str,
    pub detail: Option<&'a str>,
    pub payload: Option<&'a str>,
}

impl<'a> TraceRecord<'a> {
    pub fn wire(direction: &str, payload: Option<&'a str>) -> Self {
        let (kind, direction) = match direction {
            "send" => ("wire.send", "harness_to_provider"),
            "recv" => ("wire.recv", "provider_to_harness"),
            _ => ("wire", "internal"),
        };
        Self {
            kind,
            direction,
            state: "transport",
            session_id: None,
            turn_id: None,
            detail: None,
            payload,
        }
    }
}

pub(crate) fn trace(source: TraceSource, record: TraceRecord<'_>) {
    if log::log_enabled!(log::Level::Info) {
        let mut record = serde_json::json!(record);
        record["timestamp_ms"] = chrono::Utc::now().timestamp_millis().into();
        record["source"] = serde_json::json!(source);
        log::info!("[LOCAL_CHAT_TRACE] {record}");
    }
}
