//! Generated new, resume and fork routes against a reference model of the agent's session store.

use std::{sync::Arc, time::Duration};

use hegel::{Hegel, Settings, TestCase, generators as gs};
use serde::Deserialize;
use vertebrae_core::session::{
    CompletionStatus, HarnessError, HarnessRuntime, ProviderResumeId, RequestConfig,
    SessionCloseStatus, SessionMode, StartSessionRequest,
};

use super::super::{AcpRuntime, Events, NoWorkflowControls, turn};

#[derive(Clone, Copy, Debug)]
struct Capabilities {
    load: bool,
    resume: bool,
    fork: bool,
}

impl Capabilities {
    fn wire(self) -> String {
        [
            ("load", self.load),
            ("resume", self.resume),
            ("fork", self.fork),
        ]
        .into_iter()
        .filter_map(|(name, advertised)| advertised.then_some(name))
        .collect::<Vec<_>>()
        .join(",")
    }

    const fn restores(self) -> bool {
        self.load || self.resume
    }
}

#[derive(Clone, Copy, Debug)]
enum Route {
    New,
    Resume(Option<usize>),
    Fork(Option<usize>),
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
struct Reply {
    session: String,
    model: String,
    transcript: Vec<String>,
}

#[derive(Default)]
struct Store {
    sessions: Vec<(String, Vec<String>)>,
}

impl Store {
    fn source(&self, target: Option<usize>) -> Option<usize> {
        target
            .filter(|_| !self.sessions.is_empty())
            .map(|index| index % self.sessions.len())
    }

    fn mode(&self, route: Route) -> SessionMode {
        let id = |target| match self.source(target) {
            Some(index) => ProviderResumeId::new(self.sessions[index].0.clone()),
            None => ProviderResumeId::new("missing-session"),
        };
        match route {
            Route::New => SessionMode::New,
            Route::Resume(target) => SessionMode::Resume(id(target)),
            Route::Fork(target) => SessionMode::Fork(id(target)),
        }
    }
}

enum Expected {
    Unsupported,
    Missing,
    Continues { source: Option<usize>, forked: bool },
}

fn expected(store: &Store, capabilities: Capabilities, route: Route) -> Expected {
    match route {
        Route::New => Expected::Continues {
            source: None,
            forked: false,
        },
        Route::Resume(_) if !capabilities.restores() => Expected::Unsupported,
        Route::Fork(_) if !capabilities.fork => Expected::Unsupported,
        Route::Resume(target) | Route::Fork(target) => match store.source(target) {
            None => Expected::Missing,
            Some(index) => Expected::Continues {
                source: Some(index),
                forked: matches!(route, Route::Fork(_)),
            },
        },
    }
}

#[test]
fn generated_session_routes_match_the_agent_store_model() {
    Hegel::new(|tc: TestCase| {
        let capabilities = Capabilities {
            load: tc.draw(gs::booleans()),
            resume: tc.draw(gs::booleans()),
            fork: tc.draw(gs::booleans()),
        };
        let routes: Vec<_> = (0..tc.draw(gs::integers::<usize>().min_value(1).max_value(6)))
            .map(|_| {
                let target = tc
                    .draw(gs::booleans())
                    .then(|| tc.draw(gs::integers::<usize>().max_value(5)));
                match tc.draw(gs::integers::<u8>().max_value(2)) {
                    0 => Route::New,
                    1 => Route::Resume(target),
                    _ => Route::Fork(target),
                }
            })
            .collect();
        tc.note(&format!("{capabilities:?} {routes:?}"));

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(20), check_routes(capabilities, &routes))
                    .await
                    .expect("ACP session route trace timed out");
            });
    })
    .settings(Settings::new().test_cases(25))
    .run();
}

async fn check_routes(capabilities: Capabilities, routes: &[Route]) {
    let fixture = format!(
        "{}/tests/acp/fixtures/session_agent.py",
        env!("CARGO_MANIFEST_DIR")
    );
    let agent = AcpRuntime::new(
        "/usr/bin/env".into(),
        vec!["python3".into(), fixture, capabilities.wire()],
        Default::default(),
    );
    let workspace = tempfile::tempdir().unwrap();
    let mut store = Store::default();

    for (index, route) in routes.iter().copied().enumerate() {
        let prompt = format!("prompt-{index}");
        let events = Arc::new(Events::default());
        let started = agent
            .start_session(
                StartSessionRequest {
                    session_id: format!("local-{index}").into(),
                    stream_id: format!("stream-{index}").into(),
                    mode: store.mode(route),
                    config: RequestConfig {
                        working_directory: Some(workspace.path().into()),
                        model: Some("chosen".into()),
                        ..Default::default()
                    },
                },
                events.clone(),
                Arc::new(NoWorkflowControls),
            )
            .await;

        match (expected(&store, capabilities, route), started) {
            (Expected::Unsupported, Err(HarnessError::Unsupported(_))) => {
                assert!(events.0.lock().await.is_empty());
            }
            (Expected::Missing, Err(HarnessError::Operation(error))) => {
                assert!(
                    error.contains("no longer has this saved session"),
                    "{error}"
                );
                assert!(!error.contains("private"), "{error}");
                assert!(events.0.lock().await.is_empty());
            }
            (Expected::Continues { source, forked }, Ok(session)) => {
                let outcome = session
                    .send(turn(&format!("turn-{index}"), &prompt))
                    .await
                    .unwrap()
                    .await_outcome()
                    .await
                    .unwrap();
                assert_eq!(outcome.status, CompletionStatus::Completed);
                let reply: Reply =
                    serde_json::from_str(outcome.result_text.as_deref().unwrap()).unwrap();
                let continues = capabilities.restores() || capabilities.fork;
                assert_eq!(
                    session.provider_resume_id().map(ProviderResumeId::as_str),
                    continues.then_some(reply.session.as_str())
                );
                assert_eq!(
                    session.close().await.unwrap().status,
                    SessionCloseStatus::Closed
                );

                let mut transcript = source
                    .map(|index| store.sessions[index].1.clone())
                    .unwrap_or_default();
                transcript.push(prompt);
                let expected_session = match (source, forked) {
                    (Some(index), false) => store.sessions[index].0.clone(),
                    _ => reply.session.clone(),
                };
                assert_eq!(
                    reply,
                    Reply {
                        session: expected_session,
                        model: "chosen".into(),
                        transcript: transcript.clone(),
                    }
                );
                match (source, forked) {
                    (Some(index), false) => store.sessions[index].1 = transcript,
                    _ => {
                        assert!(store.sessions.iter().all(|(id, _)| *id != reply.session));
                        store.sessions.push((reply.session, transcript));
                    }
                }
            }
            (_, Err(error)) => panic!("{route:?} failed unexpectedly: {error}"),
            (_, Ok(_)) => panic!("{route:?} started a session the agent must refuse"),
        }
    }
}
