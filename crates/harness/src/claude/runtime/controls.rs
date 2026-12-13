use crate::runtime::{
    SequencedEventSink,
    controls::{Completion, ControlBroker, Observed},
};
use vertebrae_core::session::{
    ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution, HarnessError,
    HarnessEventDraftV1, HarnessEventPayloadV1, QuestionAnswer, ResolutionSource,
};

use crate::claude::ClaudeStreamDecoder;

pub(super) type Controls = ControlBroker<Observed<Option<serde_json::Value>>>;
pub(super) type ControlCompletion = Completion<Observed<Option<serde_json::Value>>>;

pub(super) async fn dispatch_provider_draft(
    sink: &SequencedEventSink,
    controls: &mut Controls,
    mut draft: HarnessEventDraftV1,
    decoder: &mut ClaudeStreamDecoder,
) -> Result<(), HarnessError> {
    if let HarnessEventPayloadV1::ControlResolved(resolution) = &draft.payload
        && resolution.source == ResolutionSource::Provider
        && matches!(resolution.decision, Some(ControlDecision::Cancel))
    {
        let request_id = &resolution.request_id;
        if let Some(meta) = controls.cancel(request_id) {
            draft.stream_id = meta.stream_id;
            draft.correlation = meta.correlation;
        } else {
            draft.payload =
                HarnessEventPayloadV1::Warning(vertebrae_core::session::DiagnosticEvent {
                    message: format!(
                        "Claude cancelled unknown or already-resolved control request {request_id}"
                    ),
                    code: Some("claude_unknown_control_cancel".into()),
                });
        }
    }
    let event = sink.emit(draft).await?;
    if let HarnessEventPayloadV1::ControlRequested(request) = event.payload {
        let input = decoder.take_provider_control_input(&request.request_id);
        controls.submit(
            *request,
            Observed {
                input,
                stream_id: event.stream_id,
                correlation: event.correlation,
            },
        )?;
    }
    Ok(())
}

pub(super) fn encode_control_response(
    request: &ControlRequestEnvelope,
    provider_input: Option<&serde_json::Value>,
    resolution: &ControlResolution,
) -> Result<String, String> {
    let original_input = provider_input
        .or_else(|| {
            if let ControlRequest::Approval(approval) = &request.request {
                approval.details.as_ref()?.get("input")
            } else {
                None
            }
        })
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let provider_decision = match resolution.decision.as_ref() {
        Some(ControlDecision::Deny | ControlDecision::Cancel) | None => serde_json::json!({
            "behavior": "deny",
            "message": resolution.message.clone().unwrap_or_else(|| "Denied by consumer".into())
        }),
        Some(ControlDecision::Modified(input)) => serde_json::json!({
            "behavior": "allow",
            "updatedInput": input
        }),
        Some(ControlDecision::QuestionsAnswered(answers)) => {
            let updated_input = answer_questions(&request.request, answers, original_input)?;
            serde_json::json!({
                "behavior": "allow",
                "updatedInput": updated_input
            })
        }
        Some(
            ControlDecision::AllowOnce
            | ControlDecision::AllowForSession
            | ControlDecision::PermissionsGranted { .. },
        ) => serde_json::json!({
            "behavior": "allow",
            "updatedInput": original_input
        }),
    };
    serde_json::to_string(&serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request.request_id.as_str(),
            "response": provider_decision
        }
    }))
    .map_err(|error| format!("failed to encode Claude control response: {error}"))
}

fn answer_questions(
    request: &ControlRequest,
    answers: &[QuestionAnswer],
    mut updated_input: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let ControlRequest::UserQuestion { questions } = request else {
        return Err("Claude question answers were supplied for a non-question control".into());
    };
    let mut provider_answers = serde_json::Map::new();
    for question in questions {
        let answer = answers
            .iter()
            .find(|answer| answer.question_id == question.id)
            .ok_or_else(|| format!("no answer was supplied for question {}", question.id))?;
        for option_id in &answer.selected_option_ids {
            if !question
                .options
                .iter()
                .any(|option| &option.id == option_id)
            {
                return Err(format!(
                    "answer for question {} references unknown option {option_id}",
                    question.id
                ));
            }
        }
        let mut values = answer.selected_option_ids.clone();
        if let Some(free_form) = answer
            .free_form
            .as_deref()
            .map(str::trim)
            .filter(|answer| !answer.is_empty())
        {
            values.push(free_form.to_owned());
        }
        provider_answers.insert(
            question.prompt.clone(),
            serde_json::Value::String(values.join(", ")),
        );
    }

    let updated_input_object = updated_input
        .as_object_mut()
        .ok_or_else(|| "AskUserQuestion original input is not an object".to_string())?;
    updated_input_object.insert("answers".into(), provider_answers.into());
    Ok(updated_input)
}
