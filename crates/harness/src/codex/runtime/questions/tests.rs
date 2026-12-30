use std::collections::BTreeMap;

use hegel::{Hegel, Settings, TestCase, generators as gs};

use super::*;

struct Drawn {
    wire: Value,
    answers: Vec<QuestionAnswer>,
    expected: BTreeMap<String, Vec<String>>,
}

fn draw_exchange(tc: &TestCase) -> Drawn {
    let mut wire = Vec::new();
    let mut answers = Vec::new();
    let mut expected = BTreeMap::new();

    for index in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(5)) {
        let id = format!("question-{index}");
        let option_count = tc.draw(gs::integers::<usize>().max_value(4));
        let is_other = tc.draw(gs::booleans());
        let picks_option = option_count > 0 && (!is_other || tc.draw(gs::booleans()));

        let options: Vec<_> = (0..option_count)
            .map(|option| json!({"label": format!("Option {option}"), "description": "Why"}))
            .collect();
        wire.push(json!({
            "id": id,
            "header": "Header",
            "question": format!("Prompt {index}?"),
            "isOther": is_other,
            "options": if options.is_empty() { Value::Null } else { json!(options) },
        }));

        let value = if picks_option {
            let option = tc.draw(gs::integers::<usize>().max_value(option_count - 1));
            format!("Option {option}")
        } else {
            format!("Own words {index}, é")
        };
        answers.push(QuestionAnswer {
            question_id: id.clone(),
            selected_option_ids: picks_option.then(|| value.clone()).into_iter().collect(),
            free_form: (!picks_option).then(|| value.clone()),
        });
        expected.insert(id, vec![value]);
    }

    Drawn {
        wire: json!({"questions": wire}),
        answers,
        expected,
    }
}

#[test]
fn every_question_keeps_its_choices_and_gets_its_own_answer() {
    Hegel::new(|tc: TestCase| {
        let Drawn {
            wire,
            answers,
            expected,
        } = draw_exchange(&tc);
        let questions = user_input(&wire).unwrap();

        for (question, sent) in questions.iter().zip(wire["questions"].as_array().unwrap()) {
            let labels: Vec<_> = question
                .options
                .iter()
                .map(|option| &option.label)
                .collect();
            let sent_labels: Vec<_> = sent["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| option["label"].as_str().unwrap())
                .collect();

            assert_eq!(sent["id"], question.id);
            assert_eq!(sent["question"], question.prompt);
            assert_eq!(labels, sent_labels);
            assert_eq!(
                question.free_form,
                sent["isOther"] == true || sent_labels.is_empty()
            );
        }

        let decision = ControlDecision::QuestionsAnswered(answers);
        let reply = encode_answers(Some(&decision));
        let received: BTreeMap<String, Vec<String>> = reply["answers"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(id, answer)| {
                let values = serde_json::from_value(answer["answers"].clone()).unwrap();
                (id.clone(), values)
            })
            .collect();
        assert_eq!(received, expected);

        let message =
            answer_message(&ControlRequest::UserQuestion { questions }, Some(&decision)).unwrap();
        let replies: Vec<_> = message.split("\n\n").collect();
        assert_eq!(replies.len(), expected.len());
        for (index, reply) in replies.iter().enumerate() {
            let value = &expected[&format!("question-{index}")][0];
            assert_eq!(*reply, format!("Prompt {index}?\n{value}"));
        }
    })
    .settings(Settings::new().test_cases(80))
    .run();
}

#[test]
fn malformed_requests_are_rejected() {
    let question = json!({"id": "same", "header": "H", "question": "Q?", "options": null});

    for params in [
        json!(null),
        json!({}),
        json!({"questions": []}),
        json!({"questions": [{"id": "missing-text"}]}),
        json!({"questions": [question, question]}),
    ] {
        assert!(user_input(&params).is_err(), "{params}");
    }
}

#[test]
fn only_answered_questions_produce_an_answer() {
    let request = ControlRequest::UserQuestion {
        questions: user_input(
            &json!({"questions": [{"id": "a", "header": "H", "question": "Q?", "options": null}]}),
        )
        .unwrap(),
    };

    for decision in [
        None,
        Some(ControlDecision::Deny),
        Some(ControlDecision::Cancel),
        Some(ControlDecision::AllowOnce),
    ] {
        assert_eq!(encode_answers(decision.as_ref()), json!({"answers": {}}));
        assert_eq!(answer_message(&request, decision.as_ref()), None);
    }
}
