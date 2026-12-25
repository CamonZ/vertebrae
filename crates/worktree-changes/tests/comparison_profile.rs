//! Repeatable profiling workload and equivalence tests for worktree refresh and
//! comparison hot paths (`comparison.rs`, `totals.rs`, `git.rs`, `patch.rs`).
//!
//! Run the timed workload with:
//! `forge test --release -p vertebrae-worktree-changes --test comparison_profile -- --ignored --nocapture`

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::TempDir;
use vertebrae_worktree_changes::comparison::{
    choices, load_comparison, ComparisonEndpoint, ComparisonRequest, WorktreeChanges,
};
use vertebrae_worktree_changes::git::{self, Limits, MarkerReason};
use vertebrae_worktree_changes::patch::FileStatus;

fn fixture_git() -> Command {
    let mut command = Command::new("git");
    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
    ] {
        command.env_remove(variable);
    }
    command
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z");
    command
}

fn git_ok(root: &Path, args: &[&str]) {
    let output = fixture_git()
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

struct WorkloadRepo {
    _root_dir: TempDir,
    _linked_holder: TempDir,
    root: PathBuf,
    linked: PathBuf,
}

/// Deterministic representative repository:
/// - 400 tracked files across nested directories
/// - 300 packed refs (`refs/heads/packed-*`)
/// - 1 linked worktree on a diverged feature branch
/// - 100 committed changes on the feature branch (modifications, additions,
///   deletions, renames, binary, `.gitattributes` `-diff`, unusual paths)
/// - 40 working-tree changes (staged, unstaged, untracked, renamed, binary,
///   unusual paths, and 2 oversized >512 KiB files)
fn build_representative_repo(
    tracked_files: usize,
    packed_refs: usize,
    committed_changes: usize,
    dirty_changes: usize,
) -> WorkloadRepo {
    let root_dir = tempfile::tempdir().expect("tempdir");
    let root = root_dir.path().to_path_buf();

    git_ok(&root, &["init", "-b", "main"]);
    git_ok(&root, &["config", "user.email", "bench@example.com"]);
    git_ok(&root, &["config", "user.name", "Bench"]);

    fs::write(root.join(".gitattributes"), "attr_binary -diff\n").expect("write gitattributes");
    fs::write(root.join("attr_binary"), "line1\nline2\n").expect("write attr_binary");
    fs::write(root.join("rename_src.txt"), "alpha\nbeta\ngamma\ndelta\n")
        .expect("write rename_src");
    fs::write(root.join("wt_rename_src.txt"), "one\ntwo\nthree\nfour\n")
        .expect("write wt_rename_src");

    for i in 0..tracked_files {
        let dir = root.join(format!("pkg_{:02}/sub_{:02}", i % 10, (i / 10) % 5));
        fs::create_dir_all(&dir).expect("mkdir");
        let content = format!(
            "// file {i}\n{}\n",
            (0..40)
                .map(|line| format!("pub fn item_{i}_{line}() -> usize {{ {line} }}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        fs::write(dir.join(format!("mod_{i:04}.rs")), content).expect("write tracked");
    }

    git_ok(&root, &["add", "."]);
    git_ok(&root, &["commit", "-q", "-m", "initial"]);
    git_ok(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git_ok(
        &root,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );

    // Create packed refs so ref iteration exercises packed-refs storage.
    for i in 0..packed_refs {
        git_ok(
            &root,
            &["update-ref", &format!("refs/heads/packed-{i:04}"), "HEAD"],
        );
    }
    git_ok(&root, &["pack-refs", "--all"]);

    // Feature branch with committed changes.
    git_ok(&root, &["checkout", "-q", "-b", "feature"]);
    for i in 0..committed_changes {
        let path = root.join(format!(
            "pkg_{:02}/sub_{:02}/mod_{i:04}.rs",
            i % 10,
            (i / 10) % 5
        ));
        let mut content = fs::read_to_string(&path).expect("read tracked");
        content.push_str(&format!(
            "pub fn added_on_feature_{i}() -> usize {{ {i} }}\n"
        ));
        fs::write(&path, content).expect("modify tracked");
    }
    git_ok(&root, &["mv", "rename_src.txt", "rename_dst.txt"]);
    fs::write(
        root.join("rename_dst.txt"),
        "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    )
    .expect("edit renamed");
    fs::write(root.join("attr_binary"), "line1\nline2\nline3\n").expect("edit attr_binary");
    fs::write(root.join(":(exclude)unusual\tλ.txt"), "magic path\n").expect("write unusual");
    fs::write(root.join("committed_bin.dat"), [0_u8, 1, 2, 3, 255]).expect("write bin");
    git_ok(&root, &["add", "."]);
    git_ok(&root, &["commit", "-q", "-m", "feature changes"]);

    // Linked worktree on a separate branch.
    let linked_holder = tempfile::tempdir().expect("linked holder");
    let linked = linked_holder.path().join("linked worktree");
    git_ok(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "linked-branch",
            linked.to_str().expect("utf8"),
            "feature",
        ],
    );
    fs::write(linked.join("linked_only.txt"), "from linked\n").expect("write linked");
    git_ok(&linked, &["add", "."]);
    git_ok(&linked, &["commit", "-q", "-m", "linked commit"]);

    // Working-tree edits on `root` (feature branch).
    for i in committed_changes..(committed_changes + dirty_changes).min(tracked_files) {
        let path = root.join(format!(
            "pkg_{:02}/sub_{:02}/mod_{i:04}.rs",
            i % 10,
            (i / 10) % 5
        ));
        let mut content = fs::read_to_string(&path).expect("read tracked");
        content.push_str(&format!("// dirty edit {i}\n"));
        fs::write(&path, content).expect("write dirty");
    }
    git_ok(&root, &["mv", "wt_rename_src.txt", "wt_rename_dst.txt"]);
    fs::write(
        root.join("wt_rename_dst.txt"),
        "one\ntwo\nthree\nfour\nfive\n",
    )
    .expect("edit wt rename");
    let exec_path = root.join("script.sh");
    fs::write(&exec_path, "#!/bin/sh\necho hi\n").expect("write script");
    fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o755)).expect("chmod");
    fs::write(root.join("untracked space\tλ.txt"), "untracked\n").expect("write untracked");
    fs::write(root.join("wt_bin.dat"), [0_u8, 42, 0, 99]).expect("write wt bin");
    fs::write(root.join("oversized_a.txt"), "line\n".repeat(120_000)).expect("write oversized a");
    fs::write(root.join("oversized_b.txt"), "line\n".repeat(120_000)).expect("write oversized b");

    WorkloadRepo {
        _root_dir: root_dir,
        _linked_holder: linked_holder,
        root,
        linked,
    }
}

fn measure<T>(iterations: usize, mut f: impl FnMut() -> T) -> (Duration, Duration, T) {
    let mut times = Vec::with_capacity(iterations);
    let mut last = None;
    for _ in 0..iterations {
        let start = Instant::now();
        last = Some(f());
        times.push(start.elapsed());
    }
    times.sort();
    let median = times[times.len() / 2];
    let total: Duration = times.iter().copied().sum();
    let mean = total / iterations as u32;
    (median, mean, last.expect("at least one iteration"))
}

fn assert_changes_digest(changes: &WorktreeChanges) -> String {
    let json = serde_json::to_string(changes).expect("serialize");
    vertebrae_worktree_changes::fingerprint::fnv1a64(&json)
}

#[test]
fn representative_repo_preserves_ordering_semantics_and_digests() {
    let repo = build_representative_repo(60, 50, 20, 10);

    // 1. Packed refs + linked worktree choices
    let all_choices = choices(&repo.root).expect("choices");
    assert!(all_choices.iter().any(|c| matches!(
        &c.endpoint,
        ComparisonEndpoint::Ref(name) if name == "refs/heads/packed-0049"
    )));
    assert!(all_choices.iter().any(|c| matches!(
        &c.endpoint,
        ComparisonEndpoint::Worktree(path)
            if Path::new(path).canonicalize().ok() == repo.linked.canonicalize().ok()
    )));

    // 2. Uncommitted (HEAD -> WorkingTree)
    let uncommitted = load_comparison(
        &repo.root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Head),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
    .expect("uncommitted");
    assert_eq!(
        uncommitted.base_branch.as_deref(),
        Some("refs/remotes/origin/main")
    );
    assert!(uncommitted.files.iter().any(|f| {
        f.path == "wt_rename_dst.txt"
            && f.old_path.as_deref() == Some("wt_rename_src.txt")
            && f.status == FileStatus::Renamed
    }));
    assert!(uncommitted
        .files
        .iter()
        .any(|f| f.path == "untracked space\tλ.txt" && f.status == FileStatus::Added));
    assert!(uncommitted
        .files
        .iter()
        .any(|f| f.path == "wt_bin.dat" && f.marker == Some(MarkerReason::Binary)));
    assert!(uncommitted.files.iter().any(|f| {
        f.path == "oversized_a.txt"
            && f.marker == Some(MarkerReason::TooLarge)
            && f.totals.additions == 120_000
    }));

    // Verify ordering: non-marker entries come before marker entries, and markers are sorted by path.
    let first_marker = uncommitted
        .files
        .iter()
        .position(|f| f.marker.is_some())
        .expect("has markers");
    assert!(uncommitted.files[first_marker..]
        .iter()
        .all(|f| f.marker.is_some()));
    let marker_paths: Vec<&str> = uncommitted.files[first_marker..]
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    let mut sorted_markers = marker_paths.clone();
    sorted_markers.sort_unstable();
    assert_eq!(marker_paths, sorted_markers);

    // 3. Commit-to-commit (main -> feature)
    let commit_to_commit = load_comparison(
        &repo.root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("refs/heads/main".into())),
            target: ComparisonEndpoint::Ref("refs/heads/feature".into()),
            merge_base: false,
        },
    )
    .expect("commit-to-commit");
    assert!(commit_to_commit.files.iter().any(|f| {
        f.path == "rename_dst.txt"
            && f.old_path.as_deref() == Some("rename_src.txt")
            && f.status == FileStatus::Renamed
            && f.totals.additions == 1
    }));
    assert!(commit_to_commit
        .files
        .iter()
        .any(|f| f.path == ":(exclude)unusual\tλ.txt" && f.status == FileStatus::Added));
    assert!(commit_to_commit
        .files
        .iter()
        .any(|f| f.path == "attr_binary" && f.totals.binary_files == 1));
    assert!(commit_to_commit
        .files
        .iter()
        .any(|f| f.path == "committed_bin.dat" && f.marker == Some(MarkerReason::Binary)));

    // 4. Linked worktree endpoint (main -> linked worktree)
    let linked_cmp = load_comparison(
        &repo.root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("refs/heads/feature".into())),
            target: ComparisonEndpoint::Worktree(repo.linked.to_str().expect("utf8").into()),
            merge_base: true,
        },
    )
    .expect("linked comparison");
    assert_eq!(linked_cmp.files.len(), 1);
    assert_eq!(linked_cmp.files[0].path, "linked_only.txt");
    assert_eq!(linked_cmp.totals.additions, 1);

    // 5. Snapshot settle agreement (Content + Opaque oversized files)
    let limits = Limits::default();
    let snap_a = git::snapshot(&repo.root, &limits, "feature").expect("snap a");
    let snap_b = git::snapshot(&repo.root, &limits, "feature").expect("snap b");
    assert!(snap_a.agrees_with(&snap_b));

    // Modify one oversized file and verify snapshot digest detects the change.
    fs::write(
        repo.root.join("oversized_a.txt"),
        "changed\n".repeat(120_000),
    )
    .expect("modify oversized");
    let snap_c = git::snapshot(&repo.root, &limits, "feature").expect("snap c");
    assert!(!snap_a.agrees_with(&snap_c));
}

#[test]
fn side_same_as_and_gitattributes_force_text_and_typechange_preserve_semantics() {
    use std::os::unix::fs::symlink;
    use std::sync::Arc;
    use vertebrae_worktree_changes::git::{CacheBudget, Side};

    // Digest equivalence across Content and Opaque sides (budget-exhausted cache).
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    git_ok(root, &["init", "-b", "main"]);
    git_ok(root, &["config", "user.email", "bench@example.com"]);
    git_ok(root, &["config", "user.name", "Bench"]);
    fs::write(
        root.join(".gitattributes"),
        "forced_text diff\nforced_bin -diff\n",
    )
    .expect("write attrs");
    fs::write(root.join("forced_text"), b"a\0b\n").expect("write forced_text");
    fs::write(root.join("forced_bin"), "hello\n").expect("write forced_bin");
    fs::write(root.join("type_target"), "regular\n").expect("write type_target");
    git_ok(root, &["add", "."]);
    git_ok(root, &["commit", "-q", "-m", "base"]);

    fs::write(root.join("forced_text"), b"a\0b\nc\n").expect("edit forced_text");
    fs::write(root.join("forced_bin"), "hello\nworld\n").expect("edit forced_bin");
    fs::remove_file(root.join("type_target")).expect("rm type_target");
    symlink("forced_bin", root.join("type_target")).expect("symlink type_target");

    let wt = load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Head),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
    .expect("wt comparison");
    let forced_text = wt
        .files
        .iter()
        .find(|f| f.path == "forced_text")
        .expect("forced_text");
    assert_eq!(forced_text.totals.binary_files, 0);
    assert_eq!(forced_text.totals.additions, 1);

    let forced_bin = wt
        .files
        .iter()
        .find(|f| f.path == "forced_bin")
        .expect("forced_bin");
    assert_eq!(forced_bin.totals.binary_files, 1);
    assert_eq!(forced_bin.totals.additions, 0);

    let type_target = wt
        .files
        .iter()
        .find(|f| f.path == "type_target")
        .expect("type_target");
    assert_eq!(type_target.totals.binary_files, 0);
    assert_eq!(type_target.totals.additions, 1);
    assert_eq!(type_target.totals.deletions, 1);

    // Content vs Opaque with matching/mismatching digests.
    let zero_budget_limits = Limits {
        cache_paths: 0,
        ..Limits::default()
    };
    let mut zero_budget = CacheBudget::new(&zero_budget_limits);
    let opaque = git::read_side(root, "forced_bin", &zero_budget_limits, &mut zero_budget);
    let matching_content = Side::Content {
        mode: git::DEFAULT_MODE,
        bytes: Arc::from(b"hello\nworld\n".as_slice()),
    };
    let mismatching_content = Side::Content {
        mode: git::DEFAULT_MODE,
        bytes: Arc::from(b"hello\nother\n".as_slice()),
    };
    assert!(matching_content.same_as(&opaque));
    assert!(opaque.same_as(&matching_content));
    assert!(!mismatching_content.same_as(&opaque));
    assert!(!opaque.same_as(&mismatching_content));
}

#[test]
#[ignore = "repeatable performance profiling workload; run with --release --ignored --nocapture"]
fn profile_worktree_comparison_and_refresh() {
    let repo = build_representative_repo(400, 300, 100, 40);
    let iterations = 5;

    let (med_uncommitted, mean_uncommitted, uncommitted) = measure(iterations, || {
        load_comparison(
            &repo.root,
            ComparisonRequest {
                base: Some(ComparisonEndpoint::Head),
                target: ComparisonEndpoint::WorkingTree,
                merge_base: false,
            },
        )
        .expect("uncommitted")
    });

    let (med_whole, mean_whole, whole) = measure(iterations, || {
        load_comparison(
            &repo.root,
            ComparisonRequest {
                base: None,
                target: ComparisonEndpoint::WorkingTree,
                merge_base: true,
            },
        )
        .expect("whole branch")
    });

    let (med_commits, mean_commits, commits) = measure(iterations, || {
        load_comparison(
            &repo.root,
            ComparisonRequest {
                base: Some(ComparisonEndpoint::Ref("refs/heads/main".into())),
                target: ComparisonEndpoint::Ref("refs/heads/feature".into()),
                merge_base: false,
            },
        )
        .expect("commit to commit")
    });

    let linked_str = repo.linked.to_str().expect("utf8").to_owned();
    let (med_linked, mean_linked, linked) = measure(iterations, || {
        load_comparison(
            &repo.root,
            ComparisonRequest {
                base: Some(ComparisonEndpoint::Ref("refs/heads/main".into())),
                target: ComparisonEndpoint::Worktree(linked_str.clone()),
                merge_base: true,
            },
        )
        .expect("linked worktree")
    });

    let (med_choices, mean_choices, all_choices) =
        measure(iterations, || choices(&repo.root).expect("choices"));

    let limits = Limits::default();
    let snap_ref = git::snapshot(&repo.root, &limits, "feature").expect("snap ref");
    let (med_snap, mean_snap, agreed) = measure(iterations, || {
        let snap = git::snapshot(&repo.root, &limits, "feature").expect("snap");
        snap.agrees_with(&snap_ref)
    });
    assert!(agreed);

    let (med_agrees, mean_agrees, _) = measure(50, || snap_ref.agrees_with(&snap_ref));

    println!("=== worktree-changes repeatable profile (400 tracked, 300 packed refs, 100 committed, 40 dirty + 2 oversized) ===");
    println!(
        "uncommitted (HEAD->WT):     median={:?} mean={:?} files={} (+{}/-{} bin={}) digest={}",
        med_uncommitted,
        mean_uncommitted,
        uncommitted.files.len(),
        uncommitted.totals.additions,
        uncommitted.totals.deletions,
        uncommitted.totals.binary_files,
        assert_changes_digest(&uncommitted),
    );
    println!(
        "whole_branch (base->WT):    median={:?} mean={:?} files={} (+{}/-{} bin={}) digest={}",
        med_whole,
        mean_whole,
        whole.files.len(),
        whole.totals.additions,
        whole.totals.deletions,
        whole.totals.binary_files,
        assert_changes_digest(&whole),
    );
    println!(
        "commit_to_commit (100+):    median={:?} mean={:?} files={} (+{}/-{} bin={}) digest={}",
        med_commits,
        mean_commits,
        commits.files.len(),
        commits.totals.additions,
        commits.totals.deletions,
        commits.totals.binary_files,
        assert_changes_digest(&commits),
    );
    println!(
        "linked_worktree (packed):   median={:?} mean={:?} files={} (+{}/-{} bin={}) digest={}",
        med_linked,
        mean_linked,
        linked.files.len(),
        linked.totals.additions,
        linked.totals.deletions,
        linked.totals.binary_files,
        assert_changes_digest(&linked),
    );
    println!(
        "choices (300 packed refs):  median={:?} mean={:?} count={}",
        med_choices,
        mean_choices,
        all_choices.len(),
    );
    println!(
        "snapshot + agrees_with:     median={:?} mean={:?} dirty={}",
        med_snap,
        mean_snap,
        snap_ref.dirty.len(),
    );
    println!(
        "agrees_with only (50x):     median={:?} mean={:?}",
        med_agrees, mean_agrees,
    );
}
