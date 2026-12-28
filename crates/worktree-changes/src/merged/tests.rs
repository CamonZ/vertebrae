use super::*;
use crate::capture::tests::Fixture;
use crate::chunks::chunks;

const BASE: &str = "refs/heads/main";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Method {
    Commit,
    Squash,
    Rebase,
    /// The base is only moved forward.
    Forward,
}

/// `feature` with two commits, one of them on a file the base changes too,
/// checked out; the base moved on since.
fn branch() -> Fixture {
    let fixture = Fixture::new();
    let long: String = (0..30).map(|line| format!("line {line}\n")).collect();
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("long.txt", &long);
    fixture.commit("long");
    fixture.git(&["checkout", "-q", "-B", "feature"]);
    fixture.write("long.txt", &long.replace("line 2\n", "branch\n"));
    fixture.commit("one");
    fixture.write("new.rs", "fn new() {}\n");
    fixture.commit("two");
    fixture
}

fn base_moves(fixture: &Fixture) {
    fixture.git(&["checkout", "-q", "main"]);
    let long = std::fs::read_to_string(fixture.root().join("long.txt")).unwrap();
    fixture.write("long.txt", &long.replace("line 27\n", "base\n"));
    fixture.commit("base moves");
    fixture.git(&["checkout", "-q", "feature"]);
}

fn merge(fixture: &Fixture, method: Method) {
    fixture.git(&["checkout", "-q", "main"]);
    match method {
        Method::Commit => {
            fixture.git(&["merge", "-q", "--no-ff", "-m", "merge", "feature"]);
        }
        Method::Squash => {
            fixture.git(&["merge", "-q", "--squash", "feature"]);
            fixture.git(&["commit", "-q", "-m", "squashed"]);
        }
        Method::Rebase => {
            fixture.git(&["cherry-pick", "main..feature"]);
        }
        Method::Forward => {
            fixture.git(&["merge", "-q", "--ff-only", "feature"]);
        }
    }
    fixture.git(&["checkout", "-q", "feature"]);
}

fn read_now(fixture: &Fixture, before: Before<'_>) -> Reading {
    read(
        fixture.root(),
        Some(fixture.root()),
        "feature",
        BASE,
        before,
    )
    .unwrap()
}

fn paths(fixture: &Fixture, capture: &Capture) -> Vec<String> {
    let mut paths: Vec<_> = chunks(fixture.root(), capture)
        .unwrap()
        .into_iter()
        .map(|chunk| chunk.path)
        .collect();
    paths.dedup();
    paths
}

fn base_work(fixture: &Fixture) {
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("later.txt", "later\n");
    fixture.commit("later");
    fixture.git(&["checkout", "-q", "feature"]);
}

#[test]
fn a_branch_merged_earlier_reads_as_it_was_merged() {
    for method in [Method::Commit, Method::Squash, Method::Rebase] {
        let fixture = branch();
        base_moves(&fixture);
        let open = read_now(&fixture, Before::default());
        assert_eq!(open.merge, None, "{method:?}");

        merge(&fixture, method);
        let landed = fixture.git(&["rev-parse", "main"]);
        base_work(&fixture);
        let merged = read_now(&fixture, Before::default());

        assert_eq!(merged.capture, open.capture, "{method:?}");
        let merge = merged.merge.unwrap();
        assert_eq!(merge.commit, Some(landed.clone()), "{method:?}");
        let at = fixture.git(&["show", "-s", "--format=%ct", &landed]);
        assert_eq!(merge.at, Some(at.parse().unwrap()), "{method:?}");
    }
}

#[test]
fn the_base_moving_onto_the_branch_keeps_what_was_shown() {
    let fixture = branch();
    let open = read_now(&fixture, Before::default()).capture.unwrap();
    merge(&fixture, Method::Forward);
    base_work(&fixture);

    let before = Before {
        shown: Some(&open),
        own: Some(&open),
        merge: None,
    };
    let merged = read_now(&fixture, before);
    assert_eq!(merged.capture, Some(open));
    assert!(merged.merge.unwrap().at.is_some());

    // Git alone cannot tell it from a branch that never had a commit.
    let first = read_now(&fixture, Before::default());
    assert_eq!(first.merge, None);
    assert!(paths(&fixture, &first.capture.unwrap()).is_empty());
}

#[test]
fn a_branch_that_never_had_changes_has_none() {
    let fixture = Fixture::new();
    base_work(&fixture);
    base_work(&fixture);

    let read = read_now(&fixture, Before::default());
    assert_eq!(read.merge, None);
    assert!(paths(&fixture, &read.capture.unwrap()).is_empty());
}

#[test]
fn commits_made_after_the_merge_are_what_is_new() {
    for method in [
        Method::Commit,
        Method::Squash,
        Method::Rebase,
        Method::Forward,
    ] {
        let fixture = branch();
        let open = read_now(&fixture, Before::default()).capture.unwrap();
        merge(&fixture, method);
        let merged = read_now(
            &fixture,
            Before {
                shown: Some(&open),
                own: Some(&open),
                merge: None,
            },
        );
        let merge = merged.merge.unwrap();
        fixture.write("after.rs", "fn after() {}\n");
        fixture.commit("after");

        let before = Before {
            merge: Some(&merge),
            shown: Some(&open),
            own: Some(&open),
        };
        let now = read_now(&fixture, before).capture.unwrap();
        assert_eq!(now.merge_base, merge.head, "{method:?}");
        assert_eq!(paths(&fixture, &now), ["after.rs"], "{method:?}");
    }
}

#[test]
fn uncommitted_work_is_added_to_what_was_merged() {
    let fixture = branch();
    merge(&fixture, Method::Commit);
    fixture.write("b.txt", "uncommitted\n");

    let read = read_now(&fixture, Before::default());
    let shown = paths(&fixture, &read.capture.unwrap());
    assert_eq!(shown, ["b.txt", "long.txt", "new.rs"]);
}

/// After the merge the branch was moved to the base, or deleted.
#[test]
fn a_branch_that_moved_to_the_base_or_is_gone_keeps_its_changes() {
    for method in [Method::Commit, Method::Squash, Method::Rebase] {
        for gone in [false, true] {
            let fixture = branch();
            base_moves(&fixture);
            let open = read_now(&fixture, Before::default()).capture.unwrap();
            merge(&fixture, method);
            fixture.git(&["reset", "-q", "--hard", "main"]);
            let head = fixture.git(&["rev-parse", "main"]);
            let empty = Capture {
                merge_base: head.clone(),
                head,
                ..open.clone()
            };
            if gone {
                fixture.git(&["checkout", "-q", "main"]);
                fixture.git(&["branch", "-q", "-D", "feature"]);
            }
            let look = |shown| {
                let before = Before {
                    shown: Some(shown),
                    own: Some(&open),
                    merge: None,
                };
                let worktree = (!gone).then(|| fixture.root());
                read(fixture.root(), worktree, "feature", BASE, before).unwrap()
            };

            let emptied = look(&empty);
            assert_eq!(emptied.capture.as_ref(), Some(&open), "{method:?} {gone}");
            assert_eq!(emptied.merge.unwrap().head, open.head);
            let kept = look(&open);
            assert_eq!(kept.capture.is_none(), gone, "{method:?}");
            assert!(kept.merge.is_some());
        }
    }
}

#[test]
fn a_merge_that_was_taken_back_is_forgotten() {
    let fixture = branch();
    let open = read_now(&fixture, Before::default()).capture.unwrap();
    merge(&fixture, Method::Commit);
    let merge = read_now(&fixture, Before::default()).merge.unwrap();
    fixture.git(&["branch", "-q", "-f", "main", "main^"]);

    let before = Before {
        merge: Some(&merge),
        shown: Some(&open),
        own: Some(&open),
    };
    let read = read_now(&fixture, before);
    assert_eq!(read.merge, None);
    assert_eq!(read.capture, Some(open));
}

#[test]
fn a_branch_dropped_without_a_merge_has_no_changes() {
    let fixture = branch();
    let open = read_now(&fixture, Before::default()).capture.unwrap();
    base_moves(&fixture);
    fixture.git(&["reset", "-q", "--hard", "main"]);

    let before = Before {
        shown: Some(&open),
        own: Some(&open),
        merge: None,
    };
    let read = read_now(&fixture, before);
    assert_eq!(read.merge, None);
    assert!(paths(&fixture, &read.capture.unwrap()).is_empty());
}

#[test]
fn a_pull_request_tells_of_a_merge_git_cannot_see() {
    let fixture = branch();
    let base = fixture.git(&["rev-parse", "main"]);
    let head = fixture.git(&["rev-parse", "feature"]);
    let told = |head: &str| Told {
        head: head.into(),
        base: base.clone(),
        at: Some(7),
    };
    let heard = |head: &str| heard(fixture.root(), "feature", BASE, &told(head), None).unwrap();
    let whole = Merge {
        head: head.clone(),
        merge_base: base.clone(),
        commit: None,
        at: Some(7),
    };

    // Squashed with other edits, so that nothing in the base matches it.
    assert_eq!(heard(&head), Some(whole.clone()));
    let first = fixture.git(&["rev-parse", "feature^"]);
    let earlier = super::heard(fixture.root(), "feature", BASE, &told(&first), Some(&whole));
    assert_eq!(earlier.unwrap(), None, "a later one is known");
    assert_eq!(heard(&"0".repeat(40)), None, "not here");
    // Pushed onto the base.
    merge(&fixture, Method::Forward);
    assert_eq!(heard(&head), Some(whole.clone()));
    // The branch here lacks the last commit that was merged.
    fixture.git(&["branch", "-q", "-f", "main", &base]);
    fixture.git(&["reset", "-q", "--hard", "feature^"]);
    let own = fixture.git(&["rev-parse", "feature"]);
    let stale = heard(&head).unwrap();
    assert_eq!((stale.head, stale.merge_base), (own, base.clone()));
    // It never had a commit here.
    fixture.git(&["reset", "-q", "--hard", "main"]);
    assert_eq!(heard(&head), Some(whole.clone()));
    // It is about something else now.
    fixture.write("other.txt", "other\n");
    fixture.commit("other");
    assert_eq!(heard(&head), None);
    fixture.git(&["checkout", "-q", "main"]);
    fixture.git(&["branch", "-q", "-D", "feature"]);
    assert_eq!(heard(&head), Some(whole));
}

#[test]
fn a_merged_branch_is_measured_as_it_was_merged() {
    let fixture = branch();
    let measure = || crate::branches::measure(fixture.root(), "feature", None, BASE).unwrap();
    let open = measure();
    assert_eq!(open.files, 2);
    merge(&fixture, Method::Commit);
    assert_eq!(measure(), open);
}
