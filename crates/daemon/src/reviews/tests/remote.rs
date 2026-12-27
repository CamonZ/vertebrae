//! What asking the remote and Update do to a branch and its files.

use std::collections::BTreeMap;

use vertebrae_worktree_changes::sync::BranchSync;

use super::*;

/// The last two are not committed to begin with.
const FILES: [&str; 5] = ["a.rs", "b.txt", "c.txt", "ignored.log", "new/file.txt"];
const COMMITTED: usize = 3;

/// A review of `feature`, pushed and up to date, and a second clone that
/// pushes to it.
struct Pushed {
    world: World,
    review: String,
    checkout: PathBuf,
    other: PathBuf,
}

impl Pushed {
    async fn new() -> Self {
        let world = World::new();
        let app = world.app();
        write(&app, "b.txt", "b\n");
        write(&app, "c.txt", "c\n");
        write(&app, ".gitignore", "*.log\n");
        commit(&app, "files");
        git(&app, &["branch", "-f", "feature", "main"]);
        git(&app, &["push", "-q", "origin", "feature"]);
        let other = world.root().join("other");
        git(
            &world.root(),
            &["clone", "-q", "-b", "feature", "origin.git", "other"],
        );
        for (key, value) in [
            ("user.email", "o@example.com"),
            ("user.name", "Other"),
            ("commit.gpgsign", "false"),
        ] {
            git(&other, &["config", key, value]);
        }
        // What a user may have set, and Update must not follow.
        git(&app, &["config", "merge.autostash", "true"]);
        let opened = world.open("feature").await.unwrap();

        Self {
            review: opened.review.id.clone(),
            checkout: path_of(&opened),
            world,
            other,
        }
    }

    /// Commit to the branch elsewhere and push it; the new head.
    fn push(&self) -> String {
        git(&self.other, &["add", "-A", "-f"]);
        git(
            &self.other,
            &["commit", "-q", "--allow-empty", "-m", "elsewhere"],
        );
        git(&self.other, &["push", "-q", "origin", "feature"]);
        git(&self.other, &["rev-parse", "HEAD"])
    }

    async fn fetch(&self, pr_head: Option<&str>) -> BranchStanding {
        self.world
            .service
            .fetch_review_branch(self.review.clone(), pr_head.map(str::to_owned))
            .await
            .unwrap()
    }

    async fn update(&self) -> BranchUpdate {
        self.world
            .service
            .update_review_branch(self.review.clone(), None)
            .await
            .unwrap()
    }

    fn head(&self) -> String {
        git(&self.world.app(), &["rev-parse", "refs/heads/feature"])
    }

    fn files(&self) -> BTreeMap<&'static str, Option<String>> {
        FILES
            .into_iter()
            .map(|file| (file, fs::read_to_string(self.checkout.join(file)).ok()))
            .collect()
    }

    fn index(&self) -> String {
        git(&self.checkout, &["ls-files", "--stage"])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Work {
    None,
    Edit,
    Stage,
    Delete,
}

fn work() -> impl Strategy<Value = Vec<Work>> {
    let one = prop_oneof![
        3 => Just(Work::None),
        1 => Just(Work::Edit),
        1 => Just(Work::Stage),
        1 => Just(Work::Delete),
    ];
    prop::collection::vec(one, FILES.len()).prop_map(|mut work| {
        for absent in &mut work[COMMITTED..] {
            if *absent == Work::Delete {
                *absent = Work::None;
            }
        }
        work
    })
}

fn put(directory: &Path, file: &str, work: Work, contents: &str) {
    let path = directory.join(file);
    match work {
        Work::None => {}
        Work::Edit | Work::Stage => {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
        }
        Work::Delete => {
            let _ = fs::remove_file(&path);
        }
    }
    if work == Work::Stage {
        git(directory, &["add", "-f", "--", file]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, max_shrink_iters: 20, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn an_update_keeps_uncommitted_work_and_a_refused_one_changes_nothing(
        here in work(),
        there in work(),
    ) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let pushed = Pushed::new().await;
            for (file, work) in FILES.into_iter().zip(&there) {
                put(&pushed.other, file, *work, "theirs\n");
            }
            let published = pushed.push();
            for (file, work) in FILES.into_iter().zip(&here) {
                put(&pushed.checkout, file, *work, "mine\n");
            }
            let (head, files, index) = (pushed.head(), pushed.files(), pushed.index());
            let behind = pushed.fetch(None).await;
            assert_eq!(behind.sync, BranchSync::Behind { behind: 1 });
            assert_eq!((pushed.head(), pushed.files()), (head.clone(), files.clone()));

            match pushed.update().await {
                BranchUpdate::Updated => {
                    assert_eq!(pushed.head(), published);
                    let after = pushed.files();
                    for (file, work) in FILES.iter().zip(&here) {
                        if *work != Work::None {
                            assert_eq!(after[file], files[file], "{file}");
                        }
                    }
                }
                BranchUpdate::Refused { reason } => {
                    assert!(
                        matches!(reason, UpdateRefusal::UncommittedWork { .. }),
                        "{reason:?}"
                    );
                    assert_eq!(pushed.head(), head);
                    assert_eq!(pushed.files(), files);
                    assert_eq!(pushed.index(), index);
                    let both = here
                        .iter()
                        .zip(&there)
                        .any(|(here, there)| *here != Work::None && *there != Work::None);
                    assert!(both, "refused though no file was changed on both sides");
                }
            }
            assert_eq!(git(&pushed.checkout, &["stash", "list"]), "");
        });
    }
}

#[tokio::test]
async fn a_refusal_names_the_files_and_an_update_makes_a_revision() {
    let mut pushed = Pushed::new().await;
    write(&pushed.other, "a.rs", "theirs\n");
    pushed.push();
    pushed.fetch(None).await;
    write(&pushed.checkout, "a.rs", "mine\n");
    write(&pushed.checkout, "c.txt", "mine\n");

    let refused = BranchUpdate::Refused {
        reason: UpdateRefusal::UncommittedWork {
            paths: vec!["a.rs".into()],
            total: 1,
        },
    };
    assert_eq!(pushed.update().await, refused);

    git(&pushed.checkout, &["checkout", "-q", "a.rs"]);
    pushed.world.announced();
    assert_eq!(pushed.update().await, BranchUpdate::Updated);
    let review = pushed.world.service.get(pushed.review.clone()).await;
    let capture = review.unwrap().review.revision.capture;
    assert_eq!(capture.head, pushed.head());
    assert!(!pushed.world.announced().is_empty());
    assert_eq!(pushed.update().await, BranchUpdate::Updated);
}

#[tokio::test]
async fn only_a_branch_that_is_just_behind_is_updated() {
    let pushed = Pushed::new().await;
    let refused = |reason| BranchUpdate::Refused { reason };
    write(&pushed.checkout, "c.txt", "mine\n");
    commit(&pushed.checkout, "here");
    let head = pushed.head();
    assert_eq!(
        pushed.update().await,
        refused(UpdateRefusal::NotBehind),
        "ahead"
    );
    pushed.push();
    let standing = pushed.fetch(None).await;
    assert_eq!(
        standing.sync,
        BranchSync::Diverged {
            ahead: 1,
            behind: 1
        }
    );
    assert_eq!(pushed.update().await, refused(UpdateRefusal::NotBehind));
    assert_eq!(pushed.head(), head);
}

#[tokio::test]
async fn a_branch_checked_out_nowhere_moves_without_files() {
    let pushed = Pushed::new().await;
    let published = pushed.push();
    let removed = pushed
        .world
        .service
        .remove_worktree(pushed.review.clone(), false)
        .await;
    assert_eq!(removed.unwrap(), WorktreeRemoval::Removed);
    pushed.fetch(None).await;

    assert_eq!(pushed.update().await, BranchUpdate::Updated);
    assert_eq!(pushed.head(), published);
}

/// The pull request was merged and its branch deleted on the remote.
#[tokio::test]
async fn a_pull_requests_head_is_fetched_without_its_branch() {
    let pushed = Pushed::new().await;
    let published = pushed.push();
    let origin = pushed.world.root().join("origin.git");
    git(
        &origin,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    git(&origin, &["update-ref", "refs/pull/1/head", &published]);
    git(&origin, &["update-ref", "-d", "refs/heads/feature"]);

    let standing = pushed.fetch(Some(&published)).await;
    assert_eq!(standing.sync, BranchSync::Behind { behind: 1 });
    assert_eq!(standing.pushed, None);
    assert_eq!(pushed.fetch(None).await.sync, BranchSync::NotPushed);
}

#[tokio::test]
async fn an_unreachable_remote_leaves_what_was_last_known() {
    let pushed = Pushed::new().await;
    git(
        &pushed.world.app(),
        &["remote", "set-url", "origin", "../nowhere.git"],
    );

    let failed = pushed
        .world
        .service
        .fetch_review_branch(pushed.review.clone(), None)
        .await;
    assert_eq!(failed.unwrap_err().code(), "fetch_failed");
    let asked = vec![SyncBranch {
        name: "feature".into(),
        pr_head: None,
    }];
    let known = pushed
        .world
        .service
        .branch_standings(PROJECT.into(), asked)
        .await;
    assert_eq!(known.unwrap()[0].sync, BranchSync::InSync);
}
