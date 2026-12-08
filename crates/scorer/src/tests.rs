//! The scorer's state against a reference model of its queue, driven by
//! random submits, cancels and disconnects from several clients at both
//! priorities, with the test as the (fake) model.

use crate::queue::ClientId;
use crate::state::State;
use hegel::{generators as gs, TestCase};
use std::collections::{BTreeMap, HashMap};
use tokio::sync::mpsc;
use vertebrae_code_scoring::{
    wire::{JobName, ModelVersion, Priority, Rejection, Request, Response, Units},
    Job, Outcome, Scores, Source,
};
use vertebrae_syntax::semantic::LineSpan;

const KEYS: usize = 4;
const CAPACITY: usize = 8;
const SLOTS: usize = 3;

fn jobs() -> Vec<Job> {
    (0..KEYS)
        .map(|i| {
            Source::new("src/lib.rs", format!("fn f{i}() {{}}\n"))
                .function(LineSpan { start: 1, end: 1 })
                .unwrap()
        })
        .collect()
}

/// What the fake model answers for a job: its key, so each result names
/// the unit it was read from.
fn fake(key: &str) -> Outcome {
    Outcome::Scored(Scores {
        gguf_sha256: key.to_owned(),
        heads: Default::default(),
        ui_hidden_probes: vec![],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Queued,
    Waiting(u64),
    Delivered,
    Cancelled,
}

#[derive(Debug)]
struct Unit {
    client: ClientId,
    job: String,
    index: usize,
    key: usize,
    priority: Priority,
    status: Status,
}

/// The queue as the contract states it, kept without turn queues: the next
/// unit is the first queued unit of the job that least recently had a turn
/// (or was submitted), at the highest priority with queued units.
#[derive(Default)]
struct Reference {
    units: Vec<Unit>,
    last_turn: HashMap<(ClientId, String), u64>,
    clock: u64,
    running: Option<(usize, u64)>,
    runs: u64,
}

impl Reference {
    fn held(&self) -> usize {
        self.units
            .iter()
            .filter(|u| matches!(u.status, Status::Queued | Status::Waiting(_)))
            .count()
    }

    fn unfinished(&self, client: ClientId, job: &str) -> bool {
        self.units.iter().any(|u| {
            u.client == client
                && u.job == job
                && matches!(u.status, Status::Queued | Status::Waiting(_))
        })
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;

        self.clock
    }

    fn submit(&mut self, client: ClientId, job: &str, priority: Priority, keys: &[usize]) {
        let turn = self.tick();
        self.last_turn.insert((client, job.to_owned()), turn);

        for (index, &key) in keys.iter().enumerate() {
            let status = match self.running {
                Some((running, run)) if running == key => Status::Waiting(run),
                _ => Status::Queued,
            };

            self.units.push(Unit {
                client,
                job: job.to_owned(),
                index,
                key,
                priority,
                status,
            });
        }
    }

    fn cancel(&mut self, client: ClientId, job: Option<&str>) {
        for unit in &mut self.units {
            if unit.client == client
                && job.is_none_or(|job| unit.job == job)
                && matches!(unit.status, Status::Queued | Status::Waiting(_))
            {
                unit.status = Status::Cancelled;
            }
        }
    }

    fn start(&mut self) -> Option<usize> {
        let best = [Priority::Interactive, Priority::Background]
            .into_iter()
            .find_map(|priority| {
                self.units
                    .iter()
                    .filter(|u| u.status == Status::Queued && u.priority == priority)
                    .min_by_key(|u| (self.last_turn[&(u.client, u.job.clone())], u.index))
            })?;

        let (key, job) = (best.key, (best.client, best.job.clone()));
        let turn = self.tick();
        self.last_turn.insert(job, turn);

        self.runs += 1;
        let run = self.runs;

        for unit in &mut self.units {
            if unit.status == Status::Queued && unit.key == key {
                unit.status = Status::Waiting(run);
            }
        }

        self.running = Some((key, run));

        Some(key)
    }

    fn finish(&mut self) -> Vec<(ClientId, String, usize)> {
        let Some((_, run)) = self.running.take() else {
            return vec![];
        };

        let mut answered = vec![];
        for unit in &mut self.units {
            if unit.status == Status::Waiting(run) {
                unit.status = Status::Delivered;
                answered.push((unit.client, unit.job.clone(), unit.index));
            }
        }

        answered.sort();
        answered
    }
}

struct Harness {
    state: State,
    reference: Reference,
    jobs: Vec<Job>,
    slots: Vec<(ClientId, mpsc::Receiver<Response>)>,
    next_client: u64,
    next_job: u64,
    running: Option<usize>,
    results: BTreeMap<(ClientId, String, usize), usize>,
}

impl Harness {
    fn new() -> Self {
        let mut harness = Self {
            state: State::new(CAPACITY),
            reference: Reference::default(),
            jobs: jobs(),
            slots: vec![],
            next_client: 0,
            next_job: 0,
            running: None,
            results: BTreeMap::new(),
        };

        for _ in 0..SLOTS {
            let client = harness.connect();
            harness.slots.push(client);
        }

        harness
    }

    fn connect(&mut self) -> (ClientId, mpsc::Receiver<Response>) {
        // Room for every answer the queue can hold: no client here is slow.
        let (outbox, inbox) = mpsc::channel(CAPACITY + 1);

        let client = ClientId(self.next_client);
        self.next_client += 1;
        self.state.connect(client, outbox);

        (client, inbox)
    }

    fn key_of(&self, job: &Job) -> usize {
        self.jobs.iter().position(|j| j.key() == job.key()).unwrap()
    }

    /// Lets the model take the next unit, as the server does after every
    /// event, checking it is the unit the reference expects.
    fn start(&mut self) {
        if self.running.is_some() {
            assert!(
                self.state.start().is_none(),
                "the model reads one unit at a time"
            );
            return;
        }

        let started = self.state.start().map(|job| self.key_of(&job));
        let interactive_queued = self
            .reference
            .units
            .iter()
            .any(|u| u.status == Status::Queued && u.priority == Priority::Interactive);

        let expected = self.reference.start();
        assert_eq!(started, expected, "the next unit");

        if let Some(key) = started {
            let started_background = self
                .reference
                .units
                .iter()
                .filter(|u| matches!(u.status, Status::Waiting(_)) && u.key == key)
                .all(|u| u.priority == Priority::Background);

            assert!(
                !(interactive_queued && started_background),
                "background ran before queued interactive work"
            );
        }

        self.running = started;
    }

    fn expect(&mut self, slot: usize, response: Option<Response>) {
        let got = self.slots[slot].1.try_recv().ok();
        assert_eq!(got, response);
    }

    fn submit(&mut self, tc: &TestCase) {
        let slot = tc.draw(gs::integers::<usize>().max_value(SLOTS - 1));
        let client = self.slots[slot].0;
        let priority = tc.draw(gs::sampled_from(vec![
            Priority::Interactive,
            Priority::Background,
        ]));
        let keys: Vec<usize> = tc.draw(
            gs::vecs(gs::integers::<usize>().max_value(KEYS - 1))
                .min_size(1)
                .max_size(4),
        );

        let unfinished: Vec<String> = self
            .reference
            .units
            .iter()
            .filter(|u| u.client == client && self.reference.unfinished(client, &u.job))
            .map(|u| u.job.clone())
            .collect();
        let job = match unfinished.first() {
            Some(job) if tc.draw(gs::weighted_booleans(0.1)) => job.clone(),
            _ => {
                self.next_job += 1;
                self.next_job.to_string()
            }
        };

        let units = keys.iter().map(|&key| self.jobs[key].clone()).collect();
        self.state.request(
            client,
            Request::Submit {
                job: job.as_str().into(),
                priority,
                model: ModelVersion::pinned(),
                units: Units::new(units).unwrap(),
            },
        );

        let name = JobName::from(job.as_str());
        let refusal = if self.reference.unfinished(client, &job) {
            Some(Rejection::DuplicateJob { job: name })
        } else if self.reference.held() + keys.len() > CAPACITY {
            Some(Rejection::QueueFull {
                job: name,
                capacity: CAPACITY,
            })
        } else {
            self.reference.submit(client, &job, priority, &keys);
            None
        };

        let got = self.slots[slot].1.try_recv().ok();
        match (refusal, got) {
            (None, None) => {}
            (Some(expected), Some(Response::Error(rejection))) => {
                assert_eq!(rejection, expected);
            }
            (expected, got) => panic!("expected refusal {expected:?}, got {got:?}"),
        }
    }

    fn cancel(&mut self, tc: &TestCase) {
        let slot = tc.draw(gs::integers::<usize>().max_value(SLOTS - 1));
        let client = self.slots[slot].0;
        let job = tc
            .draw(gs::integers::<u64>().max_value(self.next_job + 1))
            .to_string();

        self.state.request(
            client,
            Request::Cancel {
                job: job.as_str().into(),
            },
        );
        self.reference.cancel(client, Some(&job));

        self.expect(
            slot,
            Some(Response::Cancelled {
                job: job.as_str().into(),
            }),
        );
        self.expect(slot, None);
    }

    fn disconnect(&mut self, tc: &TestCase) {
        let slot = tc.draw(gs::integers::<usize>().max_value(SLOTS - 1));
        let client = self.slots[slot].0;

        self.state.disconnect(client);
        self.reference.cancel(client, None);

        let fresh = self.connect();
        self.slots[slot] = fresh;
    }

    /// The model finishes its unit; exactly the units waiting on it are
    /// answered, each with that unit's result.
    fn finish(&mut self) {
        let Some(key) = self.running.take() else {
            return;
        };

        self.state.finish(fake(&self.jobs[key].key()));
        let expected = self.reference.finish();

        let mut answered = vec![];
        for (client, inbox) in &mut self.slots {
            while let Ok(response) = inbox.try_recv() {
                let Response::Result { job, unit, outcome } = response else {
                    panic!("unexpected {response:?}");
                };

                assert_eq!(outcome, fake(&self.jobs[key].key()));
                answered.push((*client, job.to_string(), unit));
            }
        }

        answered.sort();
        assert_eq!(answered, expected);

        for unit in answered {
            *self.results.entry(unit).or_default() += 1;
        }
    }
}

/// Model: every non-cancelled unit gets exactly one result, carrying its
/// own key's scores; no background unit starts while interactive work is
/// queued; jobs at one priority take turns; a key queued or submitted
/// while it runs is read once for all; nothing starts or answers for a
/// unit after its cancel is acknowledged; a full queue refuses at once.
#[hegel::test(test_cases = 300)]
fn the_queue_matches_its_reference_model(tc: TestCase) {
    let mut harness = Harness::new();
    let steps = tc.draw(gs::integers::<usize>().max_value(60));

    for _ in 0..steps {
        match tc.draw(gs::integers::<u8>().max_value(9)) {
            0..=3 => harness.submit(&tc),
            4 => harness.cancel(&tc),
            5 => harness.disconnect(&tc),
            _ => harness.finish(),
        }
        harness.start();
    }

    while harness.running.is_some() {
        harness.finish();
        harness.start();
    }

    assert!(harness
        .reference
        .units
        .iter()
        .all(|u| matches!(u.status, Status::Delivered | Status::Cancelled)));

    for unit in &harness.reference.units {
        let delivered = harness
            .results
            .get(&(unit.client, unit.job.clone(), unit.index))
            .copied()
            .unwrap_or(0);
        let expected = usize::from(unit.status == Status::Delivered);
        assert_eq!(delivered, expected, "{unit:?}");
    }

    for (_, inbox) in &mut harness.slots {
        assert!(inbox.try_recv().is_err());
    }

    harness.slots.clear();
    for client in 0..harness.next_client {
        harness.state.disconnect(ClientId(client));
    }
    assert!(harness.state.is_idle());
}

#[test]
fn a_submit_for_another_model_is_refused() {
    let mut state = State::new(CAPACITY);
    let (outbox, mut inbox) = mpsc::channel(4);
    state.connect(ClientId(0), outbox);

    state.request(
        ClientId(0),
        Request::Submit {
            job: "1".into(),
            priority: Priority::Interactive,
            model: "another".into(),
            units: Units::new(jobs()).unwrap(),
        },
    );

    assert_eq!(
        inbox.try_recv(),
        Ok(Response::Error(Rejection::ModelMismatch {
            job: "1".into(),
            expected: ModelVersion::pinned(),
            actual: "another".into(),
        }))
    );
    assert!(state.start().is_none());
}

/// A client that leaves its outbox full is let go, with its work: its
/// queued units never run, and what it sends next queues nothing.
#[test]
fn a_client_that_stops_reading_is_disconnected() {
    let mut state = State::new(CAPACITY);
    let (slow, _unread) = mpsc::channel(1);
    let (reading, mut inbox) = mpsc::channel(CAPACITY);
    state.connect(ClientId(0), slow);
    state.connect(ClientId(1), reading);

    let jobs = jobs();
    let submit = |job: &str, units: Vec<Job>| Request::Submit {
        job: job.into(),
        priority: Priority::Background,
        model: ModelVersion::pinned(),
        units: Units::new(units).unwrap(),
    };

    // The slow client's acknowledgement fills its outbox.
    state.request(ClientId(0), Request::Cancel { job: "x".into() });
    state.request(
        ClientId(0),
        submit("1", vec![jobs[0].clone(), jobs[1].clone()]),
    );
    state.request(ClientId(1), submit("2", vec![jobs[0].clone()]));

    assert_eq!(state.start(), Some(jobs[0].clone()));
    state.finish(fake(&jobs[0].key()));

    assert_eq!(
        inbox.try_recv(),
        Ok(Response::Result {
            job: "2".into(),
            unit: 0,
            outcome: fake(&jobs[0].key()),
        })
    );
    assert_eq!(state.start(), None, "the slow client's queued unit is gone");

    state.request(ClientId(0), submit("3", vec![jobs[2].clone()]));
    assert_eq!(state.start(), None, "a let-go client queues nothing");

    state.disconnect(ClientId(1));
    assert!(state.is_idle());
}

#[test]
fn the_only_argument_is_the_data_directory() {
    let parse = |args: &[&str]| crate::data_dir_argument(args.iter().map(Into::into));

    assert_eq!(parse(&[]), Ok(None));
    assert_eq!(parse(&["--data-dir", "/d"]), Ok(Some("/d".into())));

    for wrong in [
        &["--data-dir"][..],
        &["/d"],
        &["--data-dir", "/d", "x"],
        &["--dir", "/d"],
    ] {
        assert!(parse(wrong).is_err(), "{wrong:?}");
    }
}
