use hegel::{generators as gs, TestCase};

use super::*;
use crate::capture::tests::Fixture;

const MAIN: &str = "refs/heads/main";

/// A remote-tracking ref, without a remote behind it.
fn fetched(fixture: &Fixture, remote: &str, branch: &str) {
    let reference = format!("refs/remotes/{remote}/{branch}");
    fixture.git(&["update-ref", &reference, "main"]);
}

fn names(list: &[Branch]) -> Vec<(&str, Option<&str>)> {
    list.iter()
        .map(|branch| (branch.name.as_str(), branch.remote.as_deref()))
        .collect()
}

/// Every branch appears once: under Local when it is local, else once for
/// each remote it is on.
#[hegel::test(test_cases = 25)]
fn a_branch_that_is_local_is_listed_only_as_local(tc: TestCase) {
    let fixture = Fixture::new();
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    fixture.git(&["remote", "add", "team/fork", "nowhere"]);
    let mut local = vec!["feature", "main"];
    let mut remote = Vec::new();
    for name in ["one", "topic/two", "HEAD-like", "main"] {
        if name != "main" && tc.draw(gs::booleans()) {
            fixture.git(&["branch", name]);
            local.push(name);
        }
        for on in ["origin", "team/fork"] {
            if tc.draw(gs::booleans()) {
                fetched(&fixture, on, name);
                remote.push((name, Some(on)));
            }
        }
    }
    remote.retain(|(name, _)| !local.contains(name));

    let found = branches(fixture.root()).unwrap();

    let mut listed = names(&found.local);
    listed.sort_unstable();
    let mut wanted: Vec<_> = local.into_iter().map(|name| (name, None)).collect();
    wanted.sort_unstable();
    assert_eq!(listed, wanted);
    let mut listed = names(&found.remote);
    listed.sort_unstable();
    remote.sort_unstable();
    assert_eq!(listed, remote);
    assert_eq!(found.remotes, ["origin", "team/fork"]);
}

#[test]
fn the_remotes_default_branch_pointer_is_no_branch() {
    let fixture = Fixture::new();
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    fetched(&fixture, "origin", "trunk");
    let head = "refs/remotes/origin/HEAD";
    fixture.git(&["symbolic-ref", head, "refs/remotes/origin/trunk"]);

    let found = branches(fixture.root()).unwrap();

    assert_eq!(names(&found.remote), [("trunk", Some("origin"))]);
}

#[test]
fn remotes_are_named_without_reading_branches() {
    let fixture = Fixture::new();
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    fixture.git(&["remote", "add", "team/fork", "nowhere"]);
    // Whatever reads the refs now fails.
    std::fs::write(fixture.root().join(".git/packed-refs"), "not a ref\n").unwrap();
    assert!(branches(fixture.root()).is_err());

    let found = remotes(fixture.root()).unwrap();

    assert_eq!(found, ["origin", "team/fork"]);
}

#[test]
fn the_last_committed_to_comes_first() {
    let fixture = Fixture::new();
    let later = "2099-01-01T00:00:00Z";
    let tree = fixture.git(&["rev-parse", "main^{tree}"]);
    let output = crate::fixture_git()
        .arg("-C")
        .arg(fixture.root())
        .args(["commit-tree", "-m", "later", &tree])
        .env("GIT_COMMITTER_DATE", later)
        .output()
        .unwrap();
    let commit = String::from_utf8(output.stdout).unwrap();
    fixture.git(&["branch", "zz-newest", commit.trim()]);

    let found = branches(fixture.root()).unwrap();

    assert_eq!(found.local[0].name, "zz-newest");
    assert_eq!(found.local[0].committed, 4_070_908_800);
}

#[test]
fn a_size_is_what_the_review_would_hold() {
    let fixture = Fixture::new();
    fixture.write("a.rs", "fn a() -> u32 {\n    2\n}\n");
    fixture.commit("change");
    let committed = measure(fixture.root(), "feature", None, MAIN).unwrap();
    assert_eq!((committed.files, committed.uncommitted), (1, 0));

    fixture.write("b.txt", "one\nthree\n");
    fixture.write("new.txt", "new\n");
    let dirty = measure(fixture.root(), "feature", None, MAIN).unwrap();
    let held = crate::chunks::chunks(fixture.root(), &fixture.capture()).unwrap();
    assert_eq!((dirty.files, dirty.uncommitted), (3, 2));
    assert_eq!(dirty.chunks as usize, held.len());

    let main = measure(fixture.root(), "main", None, MAIN).unwrap();
    assert_eq!((main.files, main.chunks, main.uncommitted), (0, 0, 0));
}

#[test]
fn a_remote_branch_is_measured_where_it_is() {
    let fixture = Fixture::new();
    fixture.write("a.rs", "fn a() -> u32 {\n    2\n}\n");
    fixture.commit("change");
    fixture.git(&["update-ref", "refs/remotes/origin/theirs", "feature"]);
    fixture.write("b.txt", "not theirs\n");

    let size = measure(fixture.root(), "theirs", Some("origin"), MAIN).unwrap();

    assert_eq!((size.files, size.uncommitted), (1, 0));
    assert!(measure(fixture.root(), "gone", Some("origin"), MAIN).is_err());
}

#[test]
fn only_a_fetch_of_every_branch_counts_as_one() {
    let fixture = Fixture::new();
    fetched(&fixture, "origin", "one");
    fetched(&fixture, "origin", "two");
    let fetch_head = fixture.root().join(".git/FETCH_HEAD");
    let last = || last_fetch(fixture.root()).unwrap();
    assert_eq!(last(), None);

    // A failed fetch leaves it empty, and one branch is one line.
    std::fs::write(&fetch_head, "").unwrap();
    assert_eq!(last(), None);
    std::fs::write(&fetch_head, "abc\t\tbranch 'one' of x\n").unwrap();
    assert_eq!(last(), None);

    std::fs::write(
        &fetch_head,
        "abc\t\tbranch 'one' of x\nabc\t\tbranch 'two' of x\n",
    )
    .unwrap();
    let by_user = last().unwrap();
    std::fs::write(&fetch_head, "").unwrap();
    note_fetch(fixture.root()).unwrap();
    assert!(last().unwrap() >= by_user);
}
