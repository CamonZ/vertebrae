use super::runtime::{
    CapturingSink, await_outcome, item_msg, next_request, runtime, send_json, send_result,
    send_turn_completed, spawn_ws_server, start_req, turn_req,
};
use crate::test_support::WATCHDOG;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::{sync::Semaphore, time::timeout};
use vertebrae_core::session::{
    CompletionStatus, ControlDecision, ControlRequest, ControlRequestEnvelope, ControlResolution,
    ControlSink, EventSink, HarnessError, HarnessEventPayloadV1 as P, HarnessEventV1,
    HarnessRuntime, QuestionAnswer, ResolutionSource, SessionMode, UserQuestion,
};

const ASYNC_MESSAGE: &str =
    include_str!("../../../tests/codex/fixtures/questions/async-message.json");
const REQUEST_USER_INPUT: &str =
    include_str!("../../../tests/codex/fixtures/questions/request-user-input.json");

#[derive(Clone, Copy, PartialEq)]
enum Person {
    PicksLastOption,
    AnswersAfterTheTurn,
    NeverAnswers,
    CannotBeAsked,
    CannotBeAskedAfterTheTurn,
}

struct Asked {
    person: Person,
    requests: Mutex<Vec<ControlRequestEnvelope>>,
    asked: Arc<Semaphore>,
    turn_ended: Arc<Semaphore>,
}

/// Tells when the runtime has handled the end of the turn. It then reports the
/// fixture's open command as background work, before it looks at any answer.
struct QuestionSink {
    events: CapturingSink,
    turn_ended: Arc<Semaphore>,
}

#[async_trait]
impl EventSink for QuestionSink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        let has_turn_ended = matches!(event.payload, P::BackgroundWork(_));
        self.events.emit(event).await?;
        if has_turn_ended {
            self.turn_ended.add_permits(1);
        }
        Ok(())
    }
}

impl Asked {
    fn questions(&self) -> Vec<UserQuestion> {
        let requests = self.requests.lock().unwrap();
        let [request] = requests.as_slice() else {
            panic!("expected one question request, got {}", requests.len());
        };
        let ControlRequest::UserQuestion { questions } = &request.request else {
            panic!("expected a question");
        };
        questions.clone()
    }
}

#[async_trait]
impl ControlSink for Asked {
    async fn request(
        &self,
        request: ControlRequestEnvelope,
    ) -> Result<ControlResolution, HarnessError> {
        self.requests.lock().unwrap().push(request.clone());
        self.asked.add_permits(1);

        if matches!(
            self.person,
            Person::AnswersAfterTheTurn | Person::CannotBeAskedAfterTheTurn
        ) {
            self.turn_ended.acquire().await.unwrap().forget();
        }

        match self.person {
            Person::NeverAnswers => std::future::pending().await,
            Person::CannotBeAsked | Person::CannotBeAskedAfterTheTurn => {
                Err(HarnessError::Control("nobody is here".into()))
            }
            Person::PicksLastOption | Person::AnswersAfterTheTurn => {
                let ControlRequest::UserQuestion { questions } = &request.request else {
                    panic!("expected a question");
                };
                let answers = questions
                    .iter()
                    .map(|question| QuestionAnswer {
                        question_id: question.id.clone(),
                        selected_option_ids: Vec::new(),
                        free_form: question.options.last().map(|option| option.label.clone()),
                    })
                    .collect();

                Ok(ControlResolution {
                    request_id: request.request_id,
                    source: ResolutionSource::Consumer,
                    decision: Some(ControlDecision::QuestionsAnswered(answers)),
                    message: None,
                })
            }
        }
    }
}

struct Exchange {
    status: CompletionStatus,
    asked: Arc<Asked>,
    events: Vec<HarnessEventV1>,
    replies: Vec<Value>,
}

async fn exchange(frame: &str, person: Person) -> Exchange {
    timeout(WATCHDOG, run_exchange(frame, person))
        .await
        .expect("the exchange never ended")
}

async fn run_exchange(frame: &str, person: Person) -> Exchange {
    let frame: Value = serde_json::from_str(frame).unwrap();
    let asked = Arc::new(Asked {
        person,
        requests: Mutex::default(),
        asked: Arc::new(Semaphore::new(0)),
        turn_ended: Arc::new(Semaphore::new(0)),
    });
    let replies = Arc::new(Mutex::new(Vec::new()));
    let (received, was_asked) = (Arc::clone(&replies), Arc::clone(&asked.asked));

    let (url, server) = spawn_ws_server(move |mut socket| async move {
        let mut received_question = false;

        while let Some(message) = next_request(&mut socket).await {
            let id = &message["id"];
            match message["method"].as_str() {
                Some("initialized") => {}
                Some("thread/start") => {
                    let thread = json!({"thread": {"id": "root-thread"}});
                    send_result(&mut socket, id, thread).await;
                }
                Some("turn/start") if !received_question => {
                    received_question = true;
                    let turn = json!({"turn": {"id": "provider-turn"}});
                    send_result(&mut socket, id, turn).await;
                    send_json(&mut socket, frame.clone()).await;

                    if person != Person::PicksLastOption {
                        was_asked.acquire().await.unwrap().forget();
                        let command = json!({"type": "commandExecution", "id": "open-command", "command": "sleep"});
                        send_json(
                            &mut socket,
                            item_msg("item/started", "root-thread", "provider-turn", command),
                        )
                        .await;
                        send_turn_completed(
                            &mut socket,
                            "root-thread",
                            "provider-turn",
                            "completed",
                        )
                        .await;
                    }
                }
                Some("turn/start") => {
                    received.lock().unwrap().push(message.clone());
                    let turn = json!({"turn": {"id": "answer-turn"}});
                    send_result(&mut socket, id, turn).await;
                    send_turn_completed(&mut socket, "root-thread", "answer-turn", "completed")
                        .await;
                }
                Some("turn/steer") => {
                    received.lock().unwrap().push(message.clone());
                    let turn = json!({"turnId": "provider-turn"});
                    send_result(&mut socket, id, turn).await;

                    let params = &message["params"];
                    send_json(
                        &mut socket,
                        json!({"method": "item/completed", "params": {
                            "threadId": "root-thread",
                            "turnId": "provider-turn",
                            "item": {
                                "type": "userMessage",
                                "id": "consumed",
                                "clientId": params["clientUserMessageId"],
                                "content": params["input"],
                            },
                        }}),
                    )
                    .await;
                    send_turn_completed(&mut socket, "root-thread", "provider-turn", "completed")
                        .await;
                }
                Some(_) => send_result(&mut socket, id, json!({})).await,
                None => {
                    received.lock().unwrap().push(message.clone());
                    send_turn_completed(&mut socket, "root-thread", "provider-turn", "completed")
                        .await;
                }
            }
        }
    })
    .await;

    let events = Arc::new(QuestionSink {
        events: CapturingSink::default(),
        turn_ended: Arc::clone(&asked.turn_ended),
    });
    let session = runtime(url)
        .start_session(
            start_req(SessionMode::New, Default::default()),
            events.clone(),
            asked.clone(),
        )
        .await
        .unwrap();
    let turn = session.send(turn_req("turn", "deploy")).await.unwrap();
    if person == Person::NeverAnswers {
        asked.turn_ended.acquire().await.unwrap().forget();
        turn.interrupt().await.unwrap();
    }
    let outcome = await_outcome(turn.as_ref()).await;
    session.close().await.unwrap();
    server.await.unwrap();

    let replies = replies.lock().unwrap().clone();
    Exchange {
        status: outcome.status,
        asked,
        events: events.events.snapshot(),
        replies,
    }
}

fn labels(question: &UserQuestion) -> Vec<&str> {
    question
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect()
}

fn texts(events: &[HarnessEventV1]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match &event.payload {
            P::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn captured_async_question_is_asked_once_and_its_answer_steers_the_turn_once() {
    let Exchange {
        status,
        asked,
        events,
        replies,
    } = exchange(ASYNC_MESSAGE, Person::PicksLastOption).await;
    assert_eq!(status, CompletionStatus::Completed);

    let questions = asked.questions();
    assert_eq!(questions.len(), 2);
    assert_eq!(questions[0].prompt, "Which deployment environment?");
    assert_eq!(labels(&questions[0]), ["Staging", "Production"]);
    assert_eq!(labels(&questions[1]), ["Stable", "Beta"]);
    assert!(questions.iter().all(|question| question.free_form));

    let requests = asked.requests.lock().unwrap();
    assert_eq!(requests[0].turn_id.as_ref().unwrap().as_str(), "turn");
    assert!(texts(&events).is_empty());

    let [steer] = replies.as_slice() else {
        panic!("expected one answer, got {replies:?}");
    };
    assert_eq!(steer["params"]["expectedTurnId"], "provider-turn");
    assert_eq!(
        steer["params"]["input"][0]["text"],
        "Which deployment environment?\nProduction\n\nWhich release channel?\nBeta"
    );

    let echoed_answers = events
        .iter()
        .filter(|event| matches!(&event.payload, P::TurnInput(input) if input.content != "deploy"));
    assert_eq!(echoed_answers.count(), 0);
}

#[tokio::test]
async fn captured_blocking_question_is_answered_on_its_own_request() {
    let Exchange { asked, replies, .. } =
        exchange(REQUEST_USER_INPUT, Person::PicksLastOption).await;

    let questions = asked.questions();
    assert_eq!(questions[0].header.as_deref(), Some("Deployment"));
    assert_eq!(
        labels(&questions[0]),
        ["Staging (Recommended)", "Production"]
    );
    assert_eq!(
        replies,
        [json!({"id": 0, "result": {"answers": {
            "deployment_environment": {"answers": ["Production"]},
            "release_channel": {"answers": ["Beta"]},
        }}})]
    );
}

#[tokio::test]
async fn late_answer_resumes_the_same_turn_once() {
    let Exchange {
        status,
        asked,
        events,
        replies,
    } = exchange(ASYNC_MESSAGE, Person::AnswersAfterTheTurn).await;

    assert_eq!(status, CompletionStatus::Completed);
    assert_eq!(asked.questions().len(), 2);

    let [resumed] = replies.as_slice() else {
        panic!("expected one answer, got {replies:?}");
    };
    assert_eq!(resumed["method"], "turn/start");
    assert_eq!(
        resumed["params"]["input"][0]["text"],
        "Which deployment environment?\nProduction\n\nWhich release channel?\nBeta"
    );

    let finished = events
        .iter()
        .filter(|event| matches!(event.payload, P::TurnFinished(_)));
    assert_eq!(finished.count(), 1);
}

#[tokio::test]
async fn stopping_an_unanswered_question_sends_no_answer() {
    let Exchange {
        status,
        asked,
        events,
        replies,
    } = exchange(ASYNC_MESSAGE, Person::NeverAnswers).await;

    assert_eq!(status, CompletionStatus::Interrupted);
    assert_eq!(asked.questions().len(), 2);
    assert!(replies.is_empty());
    assert!(texts(&events).is_empty());
}

#[tokio::test]
async fn async_question_stays_readable_when_nobody_can_be_asked() {
    for person in [Person::CannotBeAsked, Person::CannotBeAskedAfterTheTurn] {
        let Exchange {
            status,
            events,
            replies,
            ..
        } = exchange(ASYNC_MESSAGE, person).await;
        assert_eq!(status, CompletionStatus::Completed);

        let [text] = texts(&events)[..] else {
            panic!("expected the question as text");
        };
        assert!(text.starts_with("Which deployment environment?\n- Staging"));
        assert!(replies.is_empty());
    }
}
