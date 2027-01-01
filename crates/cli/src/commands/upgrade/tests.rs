use std::cell::RefCell;

use hegel::{TestCase, generators as gs};

use super::*;

const VERSION: &str = "0.4.0";

/// What the daemon does for a while.
#[derive(Debug, Clone)]
enum Moment {
    Says(UpdateProgress),
    /// It is replaced, or checks its installation after it started.
    Silent {
        seconds: u64,
        starting: bool,
    },
}

fn progress(kind: u8, version: &str) -> UpdateProgress {
    let version = version.to_string();
    let reason = "no space".to_string();
    match kind {
        0 => UpdateProgress::Downloading {
            version,
            received_bytes: 1_000_000,
            total_bytes: 9_000_000,
        },
        1 => UpdateProgress::Waiting {
            version,
            reason: ActiveWork::Chat,
        },
        2 => UpdateProgress::Waiting {
            version,
            reason: ActiveWork::OpenApp,
        },
        3 => UpdateProgress::Installing { version },
        4 => UpdateProgress::Installed { version },
        5 => UpdateProgress::Failed { version, reason },
        6 => UpdateProgress::RolledBack { version, reason },
        _ => UpdateProgress::Held { version, reason },
    }
}

fn answer(progress: UpdateProgress) -> UpdateStatus {
    UpdateStatus {
        version: "0.3.0".to_string(),
        build: "aaaaaaa".to_string(),
        disabled: None,
        available: None,
        check_error: None,
        progress,
    }
}

/// An unfinished update, and the moments after it.
#[hegel::composite]
fn histories(tc: &TestCase) -> Vec<Moment> {
    let mut history = vec![Moment::Says(progress(0, VERSION))];
    for _ in 0..tc.draw(gs::integers::<u8>().max_value(8)) {
        history.push(if tc.draw(gs::booleans()) {
            Moment::Says(progress(
                tc.draw(gs::integers::<u8>().max_value(3)),
                VERSION,
            ))
        } else {
            Moment::Silent {
                seconds: tc.draw(gs::sampled_from(vec![1, 30, 299, 300, 301, 600, 601])),
                starting: tc.draw(gs::booleans()),
            }
        });
    }
    history.push(Moment::Says(
        match tc.draw(gs::integers::<u8>().max_value(6)) {
            // The daemon forgot it, or went on to another one.
            0 => UpdateProgress::None,
            1 => progress(3, "0.5.0"),
            2 => progress(4, "0.5.0"),
            ended => progress(ended + 1, VERSION),
        },
    ));
    history
}

/// What following must come to, read off the history.
fn expected(history: &[Moment]) -> Result<UpdateProgress, &'static str> {
    let mut silent = 0;
    for moment in history {
        match moment {
            Moment::Silent { seconds, .. } => silent += seconds,
            Moment::Says(progress) => {
                silent = 0;
                if progress.version() != Some(VERSION) {
                    return Err("interrupted");
                }
                if !progress.is_unfinished() {
                    return Ok(progress.clone());
                }
            }
        }
        if silent > RECONNECT_LIMIT.as_secs() {
            return Err("did not come back");
        }
    }
    unreachable!("the last moment ends the update")
}

/// One answer a second.
fn answers(history: &[Moment]) -> Vec<Result<UpdateStatus, DaemonError>> {
    let mut answers = Vec::new();
    for moment in history {
        match moment {
            Moment::Says(progress) => answers.push(Ok(answer(progress.clone()))),
            Moment::Silent { seconds, starting } => {
                for _ in 0..*seconds {
                    answers.push(if *starting {
                        let disabled = Some("This installation is still being checked".to_string());
                        Ok(UpdateStatus {
                            disabled,
                            ..answer(UpdateProgress::None)
                        })
                    } else {
                        Err(DaemonError::Unavailable("connection refused".to_string()))
                    });
                }
            }
        }
    }
    answers.reverse();
    answers
}

/// However the daemon is replaced, the command ends with the outcome of this
/// update, and repeats no line.
#[hegel::test(test_cases = 300)]
fn following_ends_with_the_outcome_of_the_update(tc: TestCase) {
    let history = tc.draw(histories());
    let answers = RefCell::new(answers(&history));
    let mut lines: Vec<String> = Vec::new();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let outcome = runtime.block_on(follow(
        VERSION,
        async || answers.borrow_mut().pop().unwrap(),
        |line| lines.push(line.to_string()),
    ));

    match (outcome, expected(&history)) {
        (Ok(status), Ok(progress)) => assert_eq!(status.progress, progress),
        (Err(error), Err(reason)) => assert!(error.to_string().contains(reason), "{error}"),
        (outcome, expected) => panic!("{outcome:?} instead of {expected:?}"),
    }
    assert!(lines.windows(2).all(|pair| pair[0] != pair[1]), "{lines:?}");
}
