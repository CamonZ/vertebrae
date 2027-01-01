use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};
use tokio::time::Instant;
use vertebrae_sacrum_client::{EnrolledLocation, LocatedProject, ProjectAtLocation};

use super::*;

const POLL: Duration = Duration::from_millis(50);
const HEADLESS: usize = 0;
const DESKTOP: usize = 1;
const PEERS: usize = 3;
const PROJECTS: usize = 2;

/// What one poll sees: the state of each project, by index, at each peer.
type States = BTreeMap<(usize, usize), Availability>;

fn daemon(peer: usize) -> Uuid {
    Uuid::from_u128(0x10 + peer as u128)
}

fn location(peer: usize) -> Uuid {
    Uuid::from_u128(0x20 + peer as u128)
}

fn project(index: usize) -> ProjectId {
    Uuid::from_u128(0x30 + index as u128).into()
}

/// The list for `states`. Peers left out of `peers` are not enrolled. Projects
/// list their locations in the opposite order, so that positions never match.
fn listed(states: &States, peers: &[usize]) -> ProjectLocations {
    ProjectLocations {
        locations: peers
            .iter()
            .map(|&peer| EnrolledLocation {
                id: location(peer),
                daemon_id: daemon(peer),
                name: format!("peer {peer}"),
                online: true,
                last_reported_at: None,
            })
            .collect(),
        projects: (0..PROJECTS)
            .map(|index| LocatedProject {
                id: project(index),
                name: format!("project {index}"),
                slug: format!("project-{index}"),
                locations: peers
                    .iter()
                    .rev()
                    .filter_map(|&peer| {
                        let state = *states.get(&(index, peer))?;
                        Some(ProjectAtLocation {
                            location_id: location(peer),
                            state,
                            reported: None,
                        })
                    })
                    .collect(),
                requires_approval: true,
                checkouts: Vec::new(),
            })
            .collect(),
    }
}

/// Wait for project 0 at the headless peer while poll `n` sees `history[n]`,
/// and every later poll the last entry. Returns the outcome and the time taken.
fn wait(history: &[ProjectLocations], timeout: Duration) -> (Result<(), String>, Duration) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();

    runtime.block_on(async {
        let started = Instant::now();
        let mut polls = 0;
        let outcome = wait_until_ready_at(project(0), daemon(HEADLESS), timeout, async || {
            let seen = history[polls.min(history.len() - 1)].clone();
            polls += 1;
            seen
        })
        .await;
        (outcome, started.elapsed())
    })
}

#[hegel::composite]
fn poll(tc: &TestCase) -> (States, Vec<usize>) {
    let states = [
        None,
        Some(Availability::Requested),
        Some(Availability::Provisioning),
        Some(Availability::Ready),
        Some(Availability::Offline),
        Some(Availability::Failed),
    ];
    let mut seen = States::new();
    for index in 0..PROJECTS {
        for peer in 0..PEERS {
            if let Some(state) = tc.draw(gs::sampled_from(states.to_vec())) {
                seen.insert((index, peer), state);
            }
        }
    }

    let peers = tc.draw(gs::vecs(gs::integers::<usize>().max_value(PEERS - 1)).unique(true));
    (seen, peers)
}

/// The model knows each report by peer and project, so it needs no lookup:
/// the wait ends at the first poll where the headless peer itself is ready.
#[hegel::test(test_cases = 500)]
fn only_the_intended_daemon_ends_the_wait(tc: TestCase) {
    let history = tc.draw(gs::vecs(poll()).min_size(1).max_size(6));
    let expected = history.iter().position(|(states, peers)| {
        peers.contains(&HEADLESS) && states.get(&(0, HEADLESS)) == Some(&Availability::Ready)
    });

    let lists: Vec<_> = history
        .iter()
        .map(|(states, peers)| listed(states, peers))
        .collect();
    let timeout = POLL * 10;
    let (outcome, elapsed) = wait(&lists, timeout);

    assert_eq!(outcome.is_ok(), expected.is_some(), "{outcome:?}");
    assert_eq!(
        elapsed,
        expected.map_or(timeout, |polls| POLL * polls as u32)
    );
}

#[test]
fn a_ready_peer_listed_first_does_not_stand_in_for_the_headless_one() {
    let at = |headless| {
        let states = States::from([
            ((0, DESKTOP), Availability::Ready),
            ((0, HEADLESS), headless),
            ((1, HEADLESS), Availability::Ready),
        ]);
        listed(&states, &[HEADLESS, DESKTOP])
    };
    let waiting = at(Availability::Provisioning);
    let timeout = Duration::from_secs(60);

    let (outcome, elapsed) = wait(std::slice::from_ref(&waiting), timeout);
    let error = outcome.unwrap_err();
    assert_eq!(elapsed, timeout);
    assert!(error.contains(&daemon(HEADLESS).to_string()), "{error}");
    assert!(error.contains("Provisioning"), "{error}");

    let delayed = [waiting.clone(), waiting, at(Availability::Ready)];
    assert_eq!(wait(&delayed, timeout), (Ok(()), POLL * 2));
}
