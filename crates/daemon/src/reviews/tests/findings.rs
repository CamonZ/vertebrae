use serde_json::{Value, json};
use vertebrae_review_engine::review_findings::{
    FindingPlacement, FindingSeverity, FindingStatus, ReportedFindings,
};

use super::*;

fn finding(key: &str) -> Value {
    json!({
        "key": key, "kind": "behaviour", "severity": "medium",
        "title": format!("{key} is wrong"), "problem": "It breaks.",
    })
}

pub(super) fn at(key: &str, path: &str, line: u32) -> Value {
    let mut finding = finding(key);
    finding["path"] = json!(path);
    finding["lines"] = json!({ "start": line, "end": line });
    finding
}

fn report(source: &str, revision: &str, findings: Vec<Value>) -> ReviewReport {
    ReviewReport {
        source: source.into(),
        run: None,
        revision: revision.into(),
        complete: true,
        findings,
    }
}

impl World {
    pub(super) async fn report(
        &self,
        review: &ReviewRecord,
        source: &str,
        findings: Vec<Value>,
    ) -> Result<ReportedFindings, ReviewError> {
        let report = report(source, &review.revision.id, findings);
        self.service
            .report_findings(review.id.clone(), report)
            .await
    }

    pub(super) async fn findings(&self, review_id: &str) -> Vec<PlacedFinding> {
        self.service.get(review_id.into()).await.unwrap().findings
    }
}

const SOURCES: [&str; 2] = ["code review", "code scores"];
const KEYS: [&str; 3] = ["one", "two", "three"];
/// The places in the text file; the last one is in the binary file.
const LINES: usize = PLACES - 1;

#[derive(Debug, Clone)]
enum Move {
    Edit(usize, u8),
    Commit,
    Rebase,
    Report {
        source: usize,
        complete: bool,
        /// Read before the last move.
        late: bool,
        bad: bool,
        /// Each key's place; `None` is about the whole change.
        findings: Vec<(usize, Option<usize>)>,
    },
    Dismiss(usize, usize),
    Reopen(usize, usize),
    Resolve(usize, usize),
}

fn a_move(tc: &TestCase) -> Move {
    let known = || (index(tc, SOURCES.len()), index(tc, KEYS.len()));
    match tc.draw(gs::integers::<u8>().max_value(15)) {
        0..=2 => Move::Edit(index(tc, LINES), content(tc)),
        3 => Move::Commit,
        4 => Move::Rebase,
        5..=10 => Move::Report {
            source: index(tc, SOURCES.len()),
            complete: tc.draw(gs::booleans()),
            late: tc.draw(gs::weighted_booleans(0.2)),
            bad: tc.draw(gs::weighted_booleans(0.15)),
            findings: tc
                .draw(gs::subsequences((0..KEYS.len()).collect::<Vec<_>>()))
                .into_iter()
                .map(|key| {
                    let placed = tc.draw(gs::weighted_booleans(0.8));
                    (key, placed.then(|| index(tc, LINES)))
                })
                .collect(),
        },
        11..=13 => {
            let (source, key) = known();
            Move::Dismiss(source, key)
        }
        14 => {
            let (source, key) = known();
            Move::Reopen(source, key)
        }
        _ => {
            let (source, key) = known();
            Move::Resolve(source, key)
        }
    }
}

/// The code a finding is on: a place and what it held.
type Code = Option<(usize, u8)>;

/// The rules of the review contract (`contract.ts`), told by code alone.
#[derive(Default)]
struct Contract(std::collections::BTreeMap<(usize, usize), (&'static str, Code)>);

impl Contract {
    fn report(&mut self, source: usize, complete: bool, findings: &[(usize, Code)]) {
        for (key, code) in findings {
            let status = match self.0.get(&(source, *key)) {
                Some(("dismissed", before)) if before == code => "dismissed",
                _ => "open",
            };
            self.0.insert((source, *key), (status, *code));
        }
        for ((by, key), (status, _)) in &mut self.0 {
            let left_out = !findings.iter().any(|(reported, _)| reported == key);
            if complete && *by == source && left_out && *status == "open" {
                *status = "withdrawn";
            }
        }
    }

    fn close(&mut self, finding: (usize, usize), status: &'static str) {
        if let Some((open @ "open", _)) = self.0.get_mut(&finding) {
            *open = status;
        }
    }
}

/// A revision as the test made it.
struct Read {
    revision: String,
    above: usize,
    contents: [u8; PLACES],
}

/// 1-based, under `above` lines.
fn line_of(place: usize, above: usize) -> u32 {
    u32::try_from(above + place * 15 + 11).unwrap()
}

#[hegel::test(test_cases = 16, suppress_health_check = [HealthCheck::TooSlow])]
fn statuses_follow_the_contract_whatever_is_reported_and_edited(tc: hegel::TestCase) {
    let moves = tc.draw(
        gs::vecs(hegel::compose!(|tc| { a_move(tc) }))
            .min_size(1)
            .max_size(15),
    );

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let world = World::new();
        let (mut above, mut contents) = (0, [0; PLACES]);
        write_places(&world.app(), above, &contents);
        commit(&world.app(), "places");
        git(&world.app(), &["branch", "-f", "feature", "main"]);
        let opened = world.open("feature").await.unwrap();
        let (id, path) = (opened.review.id.clone(), path_of(&opened));
        let mut read = vec![Read {
            revision: opened.review.revision.id,
            above,
            contents,
        }];
        let mut contract = Contract::default();

        for step in moves {
            let listed = world.findings(&id).await;
            let id_of = |(source, key): (usize, usize)| {
                let found = listed.iter().find(|PlacedFinding { finding, .. }| {
                    finding.source == SOURCES[source] && finding.reported.key == KEYS[key]
                });
                found.map(|found| found.finding.id.clone())
            };
            match step {
                Move::Edit(place, content) => {
                    contents[place] = content;
                    write_places(&path, above, &contents);
                }
                Move::Commit => commit(&path, "change"),
                Move::Rebase => {
                    commit(&path, "before rebasing");
                    above += 1;
                    write_places(&world.app(), above, &[0; PLACES]);
                    commit(&world.app(), "main moves");
                    git(&path, &["rebase", "-q", "main"]);
                }
                Move::Report {
                    source,
                    complete,
                    late,
                    bad,
                    findings,
                } => {
                    let on = &read[read.len() - if late && read.len() > 1 { 2 } else { 1 }];
                    let mut inputs: Vec<Value> = findings
                        .iter()
                        .map(|(key, place)| match place {
                            Some(place) => at(KEYS[*key], "places.txt", line_of(*place, on.above)),
                            None => finding(KEYS[*key]),
                        })
                        .collect();
                    if bad {
                        inputs.push(at("bad", "places.txt", 900));
                    }
                    let report = ReviewReport {
                        complete,
                        ..report(SOURCES[source], &on.revision, inputs)
                    };
                    let reported = world.service.report_findings(id.clone(), report).await;
                    if bad {
                        assert!(reported.unwrap_err().to_string().contains("\"bad\""));
                    } else {
                        reported.unwrap();
                        let codes: Vec<(usize, Code)> = findings
                            .into_iter()
                            .map(|(key, place)| {
                                (key, place.map(|place| (place, on.contents[place])))
                            })
                            .collect();
                        contract.report(source, complete, &codes);
                    }
                }
                Move::Dismiss(source, key) => {
                    if let Some(finding) = id_of((source, key)) {
                        let open = contract.0[&(source, key)].0 == "open";
                        let dismissed = world
                            .service
                            .dismiss_finding(id.clone(), finding, "no".into())
                            .await;
                        assert_eq!(dismissed.is_ok(), open);
                        contract.close((source, key), "dismissed");
                    }
                }
                Move::Reopen(source, key) => {
                    if let Some(finding) = id_of((source, key)) {
                        world
                            .service
                            .reopen_finding(id.clone(), finding)
                            .await
                            .unwrap();
                        contract.0.get_mut(&(source, key)).unwrap().0 = "open";
                    }
                }
                Move::Resolve(source, key) => {
                    let resolved = world
                        .service
                        .resolve_finding(id.clone(), SOURCES[source].into(), KEYS[key].into(), None)
                        .await;
                    assert_eq!(resolved.is_ok(), id_of((source, key)).is_some());
                    contract.close((source, key), "fixed");
                }
            }

            let review = world.open("feature").await.unwrap().review;
            if read.last().unwrap().revision != review.revision.id {
                read.push(Read {
                    revision: review.revision.id.clone(),
                    above,
                    contents,
                });
            }
            let now: std::collections::BTreeMap<_, _> = world
                .findings(&id)
                .await
                .into_iter()
                .map(|PlacedFinding { finding, placement }| {
                    let source = SOURCES
                        .iter()
                        .position(|name| *name == finding.source)
                        .unwrap();
                    let key = KEYS
                        .iter()
                        .position(|name| *name == finding.reported.key)
                        .unwrap();
                    ((source, key), (finding.status.name(), placement))
                })
                .collect();
            let expected: std::collections::BTreeMap<_, _> = contract
                .0
                .iter()
                .map(|(name, (status, code))| {
                    let placement = match code {
                        None => FindingPlacement::WholeChange,
                        Some((place, content)) if contents[*place] == *content => {
                            FindingPlacement::InPlace {
                                line: line_of(*place, above),
                            }
                        }
                        Some(_) => FindingPlacement::Gone,
                    };
                    (*name, (*status, placement))
                })
                .collect();
            assert_eq!(now, expected);
            let open = expected
                .values()
                .filter(|(status, _)| *status == "open")
                .count();
            assert_eq!(review.open_finding_count as usize, open);
        }
    });
}

#[tokio::test]
async fn a_report_with_a_bad_finding_stores_none_and_announces_nothing() {
    let mut world = World::new();
    let review = world.open("feature").await.unwrap().review;
    world
        .report(&review, "s", vec![finding("known")])
        .await
        .unwrap();
    let before = world.findings(&review.id).await;
    world.announced();

    for (bad, problem) in [
        (at("late", "a.rs", 90), "lines 90–90 are outside a.rs"),
        (at("lost", "none.rs", 1), "none.rs is not a text file"),
        (at("away", "../a.rs", 1), "invalid worktree path"),
        (finding("good"), "in the report twice"),
    ] {
        let name = bad["key"].as_str().unwrap().to_owned();
        let refused = world.report(&review, "s", vec![finding("good"), bad]).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.code(), "invalid");
        let message = refused.to_string();
        assert!(
            message.starts_with(&format!("Finding \"{name}\"")) && message.contains(problem),
            "{message}"
        );
    }

    assert_eq!(world.findings(&review.id).await, before);
    assert_eq!(world.announced(), []);
}

#[tokio::test]
async fn a_report_needs_its_source_and_a_revision_of_the_review() {
    let world = World::new();
    let review = world.open("feature").await.unwrap().review;
    let other = world.open("main").await.unwrap().review;

    let nameless = world.report(&review, " ", vec![]).await;
    assert_eq!(nameless.unwrap_err().code(), "invalid");
    for revision in ["gone", other.revision.id.as_str()] {
        let refused = world
            .service
            .report_findings(
                review.id.clone(),
                report("s", revision, vec![finding("one")]),
            )
            .await;
        assert_eq!(refused.unwrap_err().code(), "not_found");
    }
    let gone = world
        .service
        .report_findings("gone".into(), report("s", "gone", vec![]))
        .await;
    assert_eq!(gone.unwrap_err().code(), "not_found");
}

#[tokio::test]
async fn a_finding_follows_its_code_and_stays_listed_once_that_is_gone() {
    let world = World::new();
    let base = format!("{}{BODY}", "// far above\n".repeat(20));
    write(&world.app(), "b.rs", &base);
    commit(&world.app(), "b");
    git(&world.app(), &["branch", "-f", "feature", "main"]);
    let path = path_of(&world.open("feature").await.unwrap());
    let ours = base.replace("    2;\n", "    4;\n");
    write(&path, "b.rs", &ours);
    let review = world.open("feature").await.unwrap().review;
    let mut worst = at("two", "b.rs", 26);
    worst["severity"] = json!("high");
    world
        .report(&review, "s", vec![finding("whole"), worst])
        .await
        .unwrap();
    let placed = async || {
        world.open("feature").await.unwrap();
        world
            .findings(&review.id)
            .await
            .into_iter()
            .map(|placed| (placed.finding.reported.severity, placed.placement))
            .collect::<Vec<_>>()
    };
    let whole = (FindingSeverity::Medium, FindingPlacement::WholeChange);
    let two = |placement| vec![(FindingSeverity::High, placement), whole];

    assert_eq!(placed().await, two(FindingPlacement::InPlace { line: 26 }));
    write(&path, "b.rs", &format!("// above\n{ours}"));
    assert_eq!(placed().await, two(FindingPlacement::InPlace { line: 27 }));
    write(&path, "b.rs", &ours.replace("22;", "23;"));
    assert_eq!(placed().await, two(FindingPlacement::Changed { line: 26 }));
    // Its line went, its function did not.
    write(&path, "b.rs", &base.replace("    2;\n", "    3;\n"));
    assert_eq!(placed().await, two(FindingPlacement::Changed { line: 26 }));
    fs::remove_file(path.join("b.rs")).unwrap();
    assert_eq!(placed().await, two(FindingPlacement::Gone));

    // The revision it was read in is held for as long as it is known.
    let kept = world.service.store.review_revisions(&review.id).unwrap();
    assert!(
        kept.iter()
            .any(|revision| revision.id == review.revision.id)
    );
    let id = world.findings(&review.id).await[0].finding.id.clone();
    world
        .service
        .dismiss_finding(review.id.clone(), id, " The file went. ".into())
        .await
        .unwrap();
    let closed = &world.findings(&review.id).await[0];
    assert_eq!(
        closed.finding.status,
        FindingStatus::Dismissed {
            by: "you".into(),
            reason: "The file went.".into()
        }
    );
    assert_eq!(closed.placement, FindingPlacement::Gone);
}

#[tokio::test]
async fn findings_survive_a_restart_and_go_with_their_review() {
    let mut world = World::new();
    let review = world.open("feature").await.unwrap().review;
    world.announced();
    let outcome = world.report(&review, "s", vec![finding("one")]).await;
    assert_eq!(outcome.unwrap().created, ["one"]);
    assert_eq!(world.announced().len(), 1);
    let listed = world.findings(&review.id).await;

    let restarted = world.restarted();
    assert_eq!(
        restarted.get(review.id.clone()).await.unwrap().findings,
        listed
    );
    let again = world.report(&review, "s", vec![finding("one")]).await;
    assert_eq!(again.unwrap().updated, ["one"]);
    assert_eq!(
        world.findings(&review.id).await[0].finding.id,
        listed[0].finding.id
    );

    let other = world.open("main").await.unwrap().review;
    let id = listed[0].finding.id.clone();
    for (review_id, reason, code) in [(&other.id, "no", "not_found"), (&review.id, " ", "invalid")]
    {
        let refused = world
            .service
            .dismiss_finding(review_id.clone(), id.clone(), reason.into());
        assert_eq!(refused.await.unwrap_err().code(), code);
    }

    world.service.delete(review.id.clone()).await.unwrap();
    assert_eq!(world.service.store.review_findings(&review.id).unwrap(), []);
}
