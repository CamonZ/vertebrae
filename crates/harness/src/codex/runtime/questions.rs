use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};
use vertebrae_core::session::{
    ControlDecision, ControlPresentation, ControlRequest, ControlRequestEnvelope, QuestionAnswer,
    QuestionOption, QuestionPresentation, SessionId, ThreadId, TurnId, UserQuestion,
};

pub(super) const REQUEST_USER_INPUT: &str = "item/tool/requestUserInput";
pub(super) const ANSWER_INPUT_PREFIX: &str = "steer:answer:";

#[derive(Deserialize)]
struct UserInputParams {
    questions: Vec<UserInputQuestion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserInputQuestion {
    id: String,
    header: String,
    question: String,
    #[serde(default)]
    is_other: bool,
    options: Option<Vec<UserInputOption>>,
}

#[derive(Deserialize)]
struct UserInputOption {
    label: String,
    description: String,
}

#[derive(Deserialize)]
struct AsyncMessage {
    id: String,
    questions: Vec<AsyncQuestion>,
}

#[derive(Deserialize)]
struct AsyncQuestion {
    title: String,
    options: Option<Vec<String>>,
}

pub(super) fn user_input(params: &Value) -> Result<Vec<UserQuestion>, String> {
    let UserInputParams { questions } = UserInputParams::deserialize(params)
        .map_err(|error| format!("invalid {REQUEST_USER_INPUT} params: {error}"))?;

    let distinct_ids: HashSet<_> = questions.iter().map(|question| &question.id).collect();
    if questions.is_empty() || distinct_ids.len() != questions.len() {
        return Err(format!(
            "{REQUEST_USER_INPUT} requires questions with distinct ids"
        ));
    }

    Ok(questions.into_iter().map(UserQuestion::from).collect())
}

pub(super) fn async_message(
    item: &Value,
    thread_id: &ThreadId,
    turn_id: &TurnId,
) -> Option<ControlRequestEnvelope> {
    if item["type"] != "agentMessage" || item["delivery"] != "async" {
        return None;
    }

    let AsyncMessage { id, questions } = AsyncMessage::deserialize(item).ok()?;
    if questions.is_empty() {
        return None;
    }

    let questions = questions
        .into_iter()
        .enumerate()
        .map(|(index, question)| question.normalize(index))
        .collect();
    let request = ControlRequest::UserQuestion { questions };

    Some(ControlRequestEnvelope {
        request_id: id.into(),
        session_id: Some(SessionId::new(thread_id.as_str())),
        turn_id: Some(turn_id.clone()),
        thread_id: Some(thread_id.clone()),
        is_root: Some(true),
        presentation: question_presentation(&request),
        request,
        timeout_ms: None,
        automatic_resolution: None,
    })
}

pub(super) fn question_presentation(request: &ControlRequest) -> Option<ControlPresentation> {
    let ControlRequest::UserQuestion { questions } = request else {
        return None;
    };
    let fixed_choice = questions.iter().all(|question| !question.free_form);

    Some(ControlPresentation {
        question_presentation: fixed_choice.then_some(QuestionPresentation::FixedChoice),
        message: Some("Codex needs an answer".into()),
        ..Default::default()
    })
}

pub(super) fn encode_answers(decision: Option<&ControlDecision>) -> Value {
    let answers: serde_json::Map<_, _> = answered(decision)
        .iter()
        .map(|answer| {
            let values: Vec<_> = answer_values(answer).collect();
            (answer.question_id.clone(), json!({"answers": values}))
        })
        .collect();

    json!({"answers": answers})
}

pub(super) fn answer_message(
    request: &ControlRequest,
    decision: Option<&ControlDecision>,
) -> Option<String> {
    let ControlRequest::UserQuestion { questions } = request else {
        return None;
    };
    let answers = answered(decision);

    let replies: Vec<_> = questions
        .iter()
        .filter_map(|question| {
            let answer = answers
                .iter()
                .find(|answer| answer.question_id == question.id)?;
            let values = answer_values(answer).collect::<Vec<_>>().join(", ");

            (!values.is_empty()).then(|| format!("{}\n{values}", question.prompt))
        })
        .collect();

    (!replies.is_empty()).then(|| replies.join("\n\n"))
}

fn answered(decision: Option<&ControlDecision>) -> &[QuestionAnswer] {
    match decision {
        Some(ControlDecision::QuestionsAnswered(answers)) => answers,
        _ => &[],
    }
}

fn answer_values(answer: &QuestionAnswer) -> impl Iterator<Item = &str> {
    answer
        .selected_option_ids
        .iter()
        .chain(&answer.free_form)
        .map(String::as_str)
}

fn option(label: String, description: Option<String>) -> QuestionOption {
    QuestionOption {
        id: label.clone(),
        label,
        description,
    }
}

impl From<UserInputQuestion> for UserQuestion {
    fn from(question: UserInputQuestion) -> Self {
        let options: Vec<_> = question
            .options
            .unwrap_or_default()
            .into_iter()
            .map(|choice| option(choice.label, Some(choice.description)))
            .collect();

        Self {
            id: question.id,
            prompt: question.question,
            header: Some(question.header),
            multiple: false,
            free_form: question.is_other || options.is_empty(),
            options,
        }
    }
}

impl AsyncQuestion {
    fn normalize(self, index: usize) -> UserQuestion {
        let options = self.options.unwrap_or_default();

        UserQuestion {
            id: index.to_string(),
            prompt: self.title,
            header: None,
            options: options
                .into_iter()
                .map(|label| option(label, None))
                .collect(),
            multiple: false,
            free_form: true,
        }
    }
}

#[cfg(test)]
mod tests;
