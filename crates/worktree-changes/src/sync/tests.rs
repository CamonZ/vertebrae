use hegel::{generators as gs, TestCase};

use super::*;
use crate::capture::tests::Fixture;

const PUSHED: &str = "refs/remotes/origin/feature";

fn of(fixture: &Fixture, pr_head: Option<&str>) -> Standing {
    standing(fixture.root(), "feature", Some("origin"), pr_head).unwrap()
}

/// What a state counts, as (ahead, behind).
fn counts(sync: BranchSync) -> (u32, u32) {
    match sync {
        BranchSync::InSync => (0, 0),
        BranchSync::Ahead { ahead } => (ahead, 0),
        BranchSync::Behind { behind } => (0, behind),
        BranchSync::Diverged { ahead, behind } => (ahead, behind),
        other => panic!("nothing was counted: {other:?}"),
    }
}

/// A history of commits, some of them merges, in which any two may be the
/// branch and what is published of it.
#[hegel::test(test_cases = 40)]
fn the_state_and_its_counts_are_gits_own(tc: TestCase) {
    let fixture = Fixture::new();
    let tree = fixture.git(&["rev-parse", "HEAD^{tree}"]);
    let mut commits = vec![fixture.git(&["rev-parse", "HEAD"])];
    for number in 0..tc.draw(gs::integers::<usize>().min_value(0).max_value(9)) {
        let last = commits.len() - 1;
        let parents: Vec<usize> = tc.draw(
            gs::vecs(gs::integers::<usize>().min_value(0).max_value(last))
                .min_size(1)
                .max_size(2),
        );
        let message = number.to_string();
        let mut args = vec!["commit-tree", &tree, "-m", &message];
        for (index, &parent) in parents.iter().enumerate() {
            if !parents[..index].contains(&parent) {
                args.extend(["-p", &commits[parent]]);
            }
        }
        let made = fixture.git(&args);
        commits.push(made);
    }
    let any = gs::integers::<usize>()
        .min_value(0)
        .max_value(commits.len() - 1);
    let (local, published) = (&commits[tc.draw(&any)], &commits[tc.draw(&any)]);
    fixture.git(&["update-ref", "refs/heads/feature", local]);

    let range = format!("{local}...{published}");
    let counted = fixture.git(&["rev-list", "--left-right", "--count", &range]);
    let wanted: Vec<u32> = counted
        .split_whitespace()
        .map(|number| number.parse().unwrap())
        .collect();

    let by_pr = of(&fixture, Some(published));
    assert_eq!(counts(by_pr.sync), (wanted[0], wanted[1]));
    assert_eq!(by_pr.pushed, None);
    fixture.git(&["update-ref", PUSHED, published]);
    let by_branch = of(&fixture, None);
    assert_eq!(by_branch.sync, by_pr.sync);
    assert_eq!(by_branch.published, by_pr.published);
}

#[test]
fn without_a_published_commit_there_is_nothing_to_count() {
    let fixture = Fixture::new();
    assert_eq!(of(&fixture, None).sync, BranchSync::NotPushed);
    // Following another branch does not publish this one.
    fixture.git(&["remote", "add", "origin", "nowhere"]);
    fixture.git(&["update-ref", "refs/remotes/origin/main", "main"]);
    fixture.git(&["branch", "-q", "--set-upstream-to=origin/main"]);
    assert_eq!(of(&fixture, None).sync, BranchSync::NotPushed);

    let elsewhere = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(of(&fixture, Some(elsewhere)).sync, BranchSync::NotFetched);
    let gone = standing(fixture.root(), "gone", None, None).unwrap();
    assert_eq!(gone.sync, BranchSync::NoBranch);
    assert!(standing(fixture.root(), "feature", None, Some("--all")).is_err());
}
