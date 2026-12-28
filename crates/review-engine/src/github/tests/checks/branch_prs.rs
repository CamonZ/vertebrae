//! Which pull request a branch is shown with.

use super::*;
use crate::github::{branch_prs, pr_text, publishing_remote, BranchMerge, BranchPr, PrBranch};
use crate::review_story::ReviewStoryPr;
use vertebrae_github::PullRequestMerge;

fn of_branch(
    number: u64,
    state: PullRequestState,
    head_repo: &str,
    updated: &str,
) -> BranchPullRequest {
    BranchPullRequest {
        summary: PullRequestSummary {
            state,
            updated_at: Some(updated.into()),
            ..summary(number, "feature/x", Some(head_repo))
        },
        head_oid: format!("head-{number}"),
        merged: (state == PullRequestState::Merged).then(|| PullRequestMerge {
            at: updated.into(),
            base_oid: "base".into(),
        }),
    }
}

fn wanted(name: &str) -> PrBranch {
    PrBranch {
        name: name.into(),
        remote: None,
        pr: None,
    }
}

async fn found(lookup: &FakeLookup, remotes: &[(&str, &str)], branch: PrBranch) -> BranchPr {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main", remotes);
    branch_prs(dir.path().to_owned(), vec![branch], lookup)
        .await
        .unwrap()
        .remove(0)
}

fn number(found: &BranchPr) -> u32 {
    match found {
        BranchPr::Found { pr, .. } => pr.number,
        other => panic!("no pull request: {other:?}"),
    }
}

#[tokio::test]
async fn an_open_pull_request_goes_first_then_the_last_updated() {
    let own = "example/demo-repo";
    let mut prs = vec![
        of_branch(1, PullRequestState::Merged, own, "2026-12-03"),
        of_branch(2, PullRequestState::Open, own, "2026-12-01"),
        of_branch(3, PullRequestState::Closed, own, "2026-12-04"),
        of_branch(4, PullRequestState::Open, "bob/demo-repo", "2026-12-05"),
    ];
    let answer = |prs: &[BranchPullRequest]| FakeLookup {
        of_branches: HashMap::from([(
            own.into(),
            Ok(HashMap::from([("feature/x".to_owned(), prs.to_vec())])),
        )]),
        ..FakeLookup::default()
    };

    let open = found(&answer(&prs), &[ORIGIN], wanted("feature/x")).await;
    assert_eq!(number(&open), 2);
    assert!(matches!(open, BranchPr::Found { head, .. } if head == "head-2"));
    prs.remove(1);
    let last = found(&answer(&prs), &[ORIGIN], wanted("feature/x")).await;
    assert_eq!(number(&last), 3);
    let merged = found(&answer(&prs[..1]), &[ORIGIN], wanted("feature/x")).await;
    let at = |merge: BranchMerge| (merge.at, merge.base);
    assert!(matches!(
        merged,
        BranchPr::Found { merged: Some(merge), .. }
            if at(merge.clone()) == ("2026-12-03".into(), "base".into())
    ));
    let fork = found(&answer(&prs[2..]), &[ORIGIN], wanted("feature/x")).await;
    assert_eq!(fork, BranchPr::None);
}

#[tokio::test]
async fn what_is_missing_is_said_for_each_branch() {
    let unreachable = GitHubError::Network {
        message: "Could not connect to GitHub".into(),
    };
    let lookup = FakeLookup {
        of_branches: HashMap::from([("example/demo-repo".into(), Err(unreachable))]),
        ..FakeLookup::default()
    };

    let failed = found(&lookup, &[ORIGIN], wanted("feature/x")).await;
    assert!(
        matches!(&failed, BranchPr::Failed { failure } if failure.message.contains("connect")),
        "{failed:?}"
    );
    for (remotes, branch) in [(vec![], "feature/x"), (vec![ORIGIN], "main")] {
        let none = found(&FakeLookup::default(), &remotes, wanted(branch)).await;
        assert!(matches!(none, BranchPr::NotApplicable { .. }), "{none:?}");
    }
}

#[tokio::test]
async fn the_pull_request_a_review_names_is_read_and_not_looked_for() {
    let lookup = FakeLookup {
        checks: HashMap::from([(
            "example/demo-repo".into(),
            Ok(batch(vec![(9, Ok(snapshot(9, Vec::new())))], None)),
        )]),
        ..FakeLookup::default()
    };
    let named = PrBranch {
        pr: Some(crate::review_story::ReviewStoryPr {
            owner: "example".into(),
            repo: "demo-repo".into(),
            number: 9,
        }),
        ..wanted("feature/x")
    };

    assert_eq!(number(&found(&lookup, &[ORIGIN], named).await), 9);
    assert_eq!(lookup.calls(), ["checks example/demo-repo [9]"]);
}

/// A branch made from `origin/main` tracks it, yet is published under its
/// own name.
#[tokio::test]
async fn a_branch_is_looked_up_under_its_own_name() {
    let dir = tempfile::tempdir().unwrap();
    let fork = ("fork", "https://github.com/me/demo-repo.git");
    let repo = init_repo(dir.path(), "main", &[ORIGIN, fork]);
    let mut config = repo.config().unwrap();
    config.set_str("branch.feature/x.remote", "origin").unwrap();
    config
        .set_str("branch.feature/x.merge", "refs/heads/main")
        .unwrap();
    assert_eq!(
        publishing_remote(&repo, "feature/x").as_deref(),
        Some("origin")
    );
    config
        .set_str("branch.feature/x.pushRemote", "fork")
        .unwrap();
    assert_eq!(
        publishing_remote(&repo, "feature/x").as_deref(),
        Some("fork")
    );

    let own = of_branch(5, PullRequestState::Open, "me/demo-repo", "2026-12-01");
    let lookup = FakeLookup {
        of_branches: HashMap::from([
            (
                "example/demo-repo".into(),
                Ok(HashMap::from([("feature/x".into(), vec![own])])),
            ),
            ("me/demo-repo".into(), Ok(HashMap::new())),
        ]),
        ..FakeLookup::default()
    };
    let found = branch_prs(dir.path().to_owned(), vec![wanted("feature/x")], &lookup)
        .await
        .unwrap();
    assert_eq!(number(&found[0]), 5);
}

#[tokio::test]
async fn the_text_of_a_pull_request_is_read_from_the_branchs_own_remotes() {
    let dir = tempfile::tempdir().unwrap();
    init_repo(dir.path(), "main", &[ORIGIN]);
    let text = PullRequestText {
        title: "Retry".into(),
        body: "Why".into(),
    };
    let lookup = FakeLookup {
        texts: HashMap::from([(7, text.clone())]),
        ..FakeLookup::default()
    };
    let read = |owner: &str| {
        let pr = ReviewStoryPr {
            owner: owner.into(),
            repo: "demo-repo".into(),
            number: 7,
        };
        let (root, lookup) = (dir.path().to_owned(), &lookup);
        async move { pr_text(root, "feature/x".into(), &pr, lookup).await }
    };

    assert_eq!(read("example").await, Ok(text));
    assert!(read("stranger").await.is_err());
    assert_eq!(lookup.calls(), ["text example/demo-repo 7"]);
}
