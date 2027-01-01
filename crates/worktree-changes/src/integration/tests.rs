use std::collections::BTreeSet;

use hegel::{generators as gs, TestCase};

use super::*;
use crate::capture::tests::Fixture;

/// The commits that `from` leads back to, itself included.
fn history(parents: &[Vec<usize>], from: usize) -> BTreeSet<usize> {
    let mut found = BTreeSet::new();
    let mut open = vec![from];
    while let Some(commit) = open.pop() {
        if found.insert(commit) {
            open.extend(&parents[commit]);
        }
    }
    found
}

/// Any two commits of a history with merges and several roots, against sets of
/// ancestors, with and without uncommitted work.
#[hegel::test(test_cases = 60)]
fn a_relation_is_the_difference_of_two_histories(tc: TestCase) {
    let fixture = Fixture::new();
    let repo = git2::Repository::open(fixture.root()).unwrap();
    let author = git2::Signature::now("Test", "test@example.com").unwrap();
    let tree = repo.head().unwrap().peel_to_tree().unwrap();
    let mut parents: Vec<Vec<usize>> = Vec::new();
    let mut ids: Vec<git2::Oid> = Vec::new();
    for number in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(12)) {
        let of: BTreeSet<usize> = match number {
            0 => BTreeSet::new(),
            _ => tc
                .draw(gs::vecs(gs::integers::<usize>().max_value(number - 1)).max_size(2))
                .into_iter()
                .collect(),
        };
        let commits: Vec<_> = of
            .iter()
            .map(|parent| repo.find_commit(ids[*parent]).unwrap())
            .collect();
        let message = number.to_string();
        let commits: Vec<_> = commits.iter().collect();
        let id = repo.commit(None, &author, &author, &message, &tree, &commits);
        ids.push(id.unwrap());
        parents.push(of.into_iter().collect());
    }

    let any = gs::integers::<usize>().max_value(ids.len() - 1);
    let (head, tip) = (tc.draw(&any), tc.draw(&any));
    repo.set_head_detached(ids[head]).unwrap();
    if tc.draw(gs::booleans()) {
        fixture.write("uncommitted.txt", "work\n");
    }

    let (ours, theirs) = (history(&parents, head), history(&parents, tip));
    let expected = match (
        ours.difference(&theirs).count(),
        theirs.difference(&ours).count(),
    ) {
        (0, 0) => Relation::Fresh,
        (ahead, 0) => Relation::Ahead { ahead },
        (0, behind) => Relation::Behind { behind },
        (ahead, behind) => Relation::Diverged { ahead, behind },
    };
    assert_eq!(
        relation(fixture.root(), &ids[tip].to_string()).unwrap(),
        (ids[head].to_string(), expected)
    );

    // The same commit, as reported by another checkout.
    repo.set_head_detached(ids[0]).unwrap();
    let of = |commit: &str| relation_of(fixture.root(), commit, &ids[tip].to_string());
    assert_eq!(of(&ids[head].to_string()), Ok(Some(expected)));
    assert_eq!(of(&"ab".repeat(20)), Ok(None));
    assert!(of("no commit").is_err());
}

/// A shallow checkout whose commits are really ahead of the tip looks as if it
/// had diverged.
#[test]
fn an_incomplete_history_is_not_called_diverged() {
    let fixture = Fixture::new();
    let first = fixture.git(&["rev-parse", "HEAD"]);
    fixture.write("later.txt", "later\n");
    fixture.commit("later");
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let dir = tempfile::tempdir().unwrap();
    let shallow = dir.path().join("shallow");
    let origin = format!("file://{}", fixture.root().display());
    let path = shallow.to_str().unwrap();
    fixture.git(&["clone", "-q", "--depth=1", &origin, path]);

    assert_eq!(relation(&shallow, &head).unwrap().1, Relation::Fresh);
    fixture.git(&["branch", "old", &first]);
    fixture.git(&[
        "-C",
        path,
        "fetch",
        "-q",
        "--depth=1",
        "origin",
        "refs/heads/old",
    ]);
    assert!(has_commit(&shallow, &first).unwrap());
    assert!(relation(&shallow, &first).is_err());
    assert!(relation_of(&shallow, &head, &first).is_err());
}

#[test]
fn the_target_is_the_setting_else_the_remotes_default() {
    let fixture = Fixture::new();
    let read = || target(fixture.root()).map(|target| (target.remote, target.branch));
    assert!(read().is_err());

    fixture.git(&["remote", "add", "upstream", "nowhere"]);
    assert_eq!(read(), Ok(("upstream".into(), None)));
    fixture.git(&["remote", "add", "fork", "nowhere"]);
    assert!(read().is_err());
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    assert_eq!(read(), Ok(("origin".into(), None)));

    fixture.git(&["config", PR_TARGET, "release/next"]);
    assert_eq!(read(), Ok(("origin".into(), Some("release/next".into()))));
    for unusable in ["", "a..b", "--all", "*"] {
        fixture.git(&["config", PR_TARGET, unusable]);
        assert!(read().is_err(), "{unusable:?}");
    }
}

#[test]
fn worktrees_of_one_repository_have_one_target() {
    let fixture = Fixture::new();
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fixture.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        linked.to_str().unwrap(),
    ]);

    assert_eq!(target(&linked), target(fixture.root()));
}
