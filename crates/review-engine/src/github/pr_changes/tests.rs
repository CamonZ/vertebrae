use super::*;
use std::{fs, process::Command};

fn git_out(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.email=test@example.com", "-c", "user.name=Test"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn commit(root: &Path, path: &str, contents: &str) {
    fs::write(root.join(path), contents).unwrap();
    git_out(root, &["add", "."]);
    git_out(root, &["commit", "-q", "-m", path]);
}

fn rev(root: &Path, name: &str) -> String {
    git_out(root, &["rev-parse", name]).trim().to_owned()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git_out(dir.path(), &["init", "-q", "-b", "main"]);
    for index in 0..4 {
        commit(dir.path(), &format!("f{index}"), "one\ntwo\n");
    }
    dir
}

fn published(root: &Path, head: &str, base: &str) -> PublishedPr {
    PublishedPr {
        repo: "example/demo-repo".into(),
        number: 7,
        head_oid: rev(root, head),
        base_oid: rev(root, base),
    }
}

/// `git diff --numstat base...head`: GitHub's comparison, from the Git CLI
/// rather than the libgit2 renderer under test.
fn oracle(root: &Path, pr: &PublishedPr) -> (Vec<String>, u32, u32) {
    let range = format!("{}...{}", pr.base_oid, pr.head_oid);
    let mut paths = Vec::new();
    let (mut added, mut deleted) = (0, 0);
    for line in git_out(root, &["diff", "--no-renames", "--numstat", &range]).lines() {
        let mut fields = line.splitn(3, '\t');
        added += fields.next().unwrap().parse::<u32>().unwrap();
        deleted += fields.next().unwrap().parse::<u32>().unwrap();
        paths.push(fields.next().unwrap().to_owned());
    }
    paths.sort();
    (paths, added, deleted)
}

fn shown(changes: &PrChanges) -> (Vec<String>, u32, u32) {
    let mut paths: Vec<_> = changes
        .changes
        .files
        .iter()
        .map(|file| file.path.clone())
        .collect();
    paths.sort();
    let totals = &changes.changes.totals;
    (paths, totals.additions, totals.deletions)
}

const FILES: [&str; 4] = ["f0", "f1", "f2", "untracked"];

fn lines_at(root: &Path, commit: &str, path: &str) -> Vec<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &format!("{commit}:{path}")])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.lines().map(str::to_owned).collect()
}

fn worktree_lines(root: &Path, path: &str) -> Vec<String> {
    fs::read_to_string(root.join(path))
        .map(|text| text.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// Inserts, replaces or removes one line of a file. Every written line is
/// unique in its file and lines never move, so a diff's added lines are
/// exactly the new side's lines the old side lacks, and its removed lines
/// the reverse.
fn edit(tc: &hegel::TestCase, root: &Path, path: &str, text: String) {
    use hegel::generators as gs;
    let mut lines = worktree_lines(root, path);
    let at = tc.draw(gs::integers::<usize>().max_value(lines.len()));
    match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => lines.insert(at, text),
        _ if at == lines.len() => lines.push(text),
        1 => lines[at] = text,
        _ => {
            lines.remove(at);
        }
    }
    fs::write(
        root.join(path),
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>(),
    )
    .unwrap();
}

/// Per file, from content alone: the merge base → worktree comparison's
/// totals, and which of its lines the PR head lacks.
fn content_oracle(
    root: &Path,
    merge_base: &str,
    head: &str,
) -> (Vec<String>, u32, u32, Vec<LocalLines>) {
    let (mut paths, mut added, mut deleted, mut local) = (Vec::new(), 0, 0, Vec::new());
    for path in FILES {
        let before = lines_at(root, merge_base, path);
        let after = worktree_lines(root, path);
        let pr = lines_at(root, head, path);
        if before == after {
            continue;
        }
        paths.push(path.to_owned());
        let mut entry = (Vec::new(), Vec::new());
        for (index, line) in after.iter().enumerate() {
            if !before.contains(line) {
                added += 1;
                if !pr.contains(line) {
                    entry.0.push(index as u32 + 1);
                }
            }
        }
        for (index, line) in before.iter().enumerate() {
            if !after.contains(line) {
                deleted += 1;
                if pr.contains(line) {
                    entry.1.push(index as u32 + 1);
                }
            }
        }
        if !entry.0.is_empty() || !entry.1.is_empty() {
            local.push(LocalLines {
                path: path.to_owned(),
                additions: local_lines::ranges(entry.0),
                deletions: local_lines::ranges(entry.1),
            });
        }
    }
    (paths, added, deleted, local)
}

/// Generated histories: the base moves on after the fork, the branch gets
/// local commits and edits after publishing. On the PR's branch the view is
/// GitHub's base against the working tree, with exactly the lines the PR
/// head lacks marked local; anywhere else it is GitHub's own comparison.
#[hegel::test(test_cases = 40)]
fn pr_view_marks_exactly_the_lines_the_pr_head_lacks(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_out(root, &["init", "-q", "-b", "main"]);
    for path in &FILES[..3] {
        fs::write(root.join(path), format!("{path} a\n{path} b\n{path} c\n")).unwrap();
    }
    git_out(root, &["add", "."]);
    git_out(root, &["commit", "-q", "-m", "base"]);
    let mut counter = 0;
    let mut edits = |tc: &hegel::TestCase, tag: &str, count: u8, commit: bool| {
        for _ in 0..count {
            let path = FILES[tc.draw(gs::integers::<usize>().max_value(2))];
            counter += 1;
            edit(tc, root, path, format!("{tag} {counter}"));
            if commit {
                git_out(root, &["commit", "-q", "-am", tag]);
            }
        }
    };

    git_out(root, &["checkout", "-q", "-b", "feature"]);
    edits(
        &tc,
        "pr",
        tc.draw(gs::integers::<u8>().min_value(1).max_value(4)),
        true,
    );
    git_out(root, &["checkout", "-q", "main"]);
    edits(
        &tc,
        "base",
        tc.draw(gs::integers::<u8>().max_value(3)),
        true,
    );
    let pr = published(root, "feature", "main");
    let merge_base = git_out(root, &["merge-base", &pr.base_oid, &pr.head_oid])
        .trim()
        .to_owned();

    git_out(root, &["checkout", "-q", "feature"]);
    let commits = tc.draw(gs::integers::<u8>().max_value(3));
    edits(&tc, "local", commits, true);
    edits(
        &tc,
        "edit",
        tc.draw(gs::integers::<u8>().max_value(2)),
        false,
    );
    if tc.draw(gs::booleans()) {
        fs::write(root.join("untracked"), "new 1\nnew 2\n").unwrap();
    }
    let dirty = !git_out(root, &["status", "--porcelain"]).is_empty();

    let loaded = load_published(root, "feature", &pr).unwrap();
    let (paths, added, deleted, local) = content_oracle(root, &merge_base, &pr.head_oid);
    assert_eq!(shown(&loaded), (paths, added, deleted));
    assert_eq!(loaded.local_lines, local);
    let comparison = &loaded.changes.comparison;
    assert_eq!(comparison.base_commit, merge_base);
    assert_eq!(comparison.selected_base_commit, pr.base_oid);
    assert!(comparison.working_tree && comparison.merge_base);
    assert_eq!(
        loaded.local_work,
        LocalWork {
            commits: commits.into(),
            uncommitted: dirty
        }
    );

    // Another checkout's work is not the PR's: GitHub's comparison, unmarked.
    git_out(root, &["stash", "-q", "-u"]);
    git_out(root, &["checkout", "-q", "main"]);
    let elsewhere = load_published(root, "feature", &pr).unwrap();
    assert_eq!(shown(&elsewhere), oracle(root, &pr));
    assert_eq!(elsewhere.changes.comparison.target_commit, pr.head_oid);
    assert!(!elsewhere.changes.comparison.working_tree);
    assert_eq!(elsewhere.local_work, LocalWork::default());
    assert!(elsewhere.local_lines.is_empty());
}

/// A merged PR whose branch exists only as GitHub's pull ref: its head is
/// fetched by ID and its full diff opens, with no ref written.
#[tokio::test]
async fn merged_pr_without_its_branch_is_fetched_by_id_and_shown_in_full() {
    let author = repo();
    git_out(author.path(), &["checkout", "-q", "-b", "gone"]);
    commit(author.path(), "f1", "changed\n");
    commit(author.path(), "added", "new\n");
    let pr = published(author.path(), "gone", "main");

    let remote = tempfile::tempdir().unwrap();
    git_out(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    git_out(
        remote.path(),
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    let url = remote.path().to_str().unwrap();
    git_out(
        author.path(),
        &["push", "-q", url, "main", "gone:refs/pull/7/head"],
    );

    let holder = tempfile::tempdir().unwrap();
    let clone = holder.path().join("clone");
    git_out(
        holder.path(),
        &["clone", "-q", "--no-local", url, clone.to_str().unwrap()],
    );
    let refs_before = git_out(&clone, &["for-each-ref"]);

    let missing = missing_commits(&clone, &pr).unwrap();
    assert_eq!(missing, vec![pr.head_oid.clone()]);
    fetch(&clone, "origin", &missing).await.unwrap();
    assert!(missing_commits(&clone, &pr).unwrap().is_empty());
    assert_eq!(git_out(&clone, &["for-each-ref"]), refs_before);
    assert!(!clone.join(".git/FETCH_HEAD").exists());

    let loaded = load_published(&clone, "gone", &pr).unwrap();
    assert_eq!(shown(&loaded), (vec!["added".into(), "f1".into()], 2, 2));
    assert_eq!(shown(&loaded), oracle(&clone, &pr));
    assert_eq!(loaded.local_work, LocalWork::default());
}

#[tokio::test]
async fn bad_ids_and_unreachable_commits_fail_without_touching_refs() {
    let dir = repo();
    let root = dir.path();
    let mut pr = published(root, "HEAD", "HEAD");
    for bad in ["--upload-pack=touch", "HEAD", "abc", &"g".repeat(40)] {
        pr.head_oid = bad.into();
        assert!(matches!(
            missing_commits(root, &pr),
            Err(GitError::Malformed(_))
        ));
        assert!(load_published(root, "main", &pr).is_err());
    }

    let remote = tempfile::tempdir().unwrap();
    git_out(remote.path(), &["init", "-q", "--bare"]);
    git_out(
        root,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    let unknown = "1".repeat(40);
    let failure = fetch(root, "origin", std::slice::from_ref(&unknown))
        .await
        .unwrap_err();
    assert!(failure
        .message
        .starts_with("Could not fetch the pull request's commits"));
}

#[test]
fn the_pr_remote_is_found_by_its_github_repository() {
    let dir = repo();
    let root = dir.path();
    git_out(
        root,
        &[
            "remote",
            "add",
            "fork",
            "git@github.com:alice/demo-repo.git",
        ],
    );
    git_out(
        root,
        &[
            "remote",
            "add",
            "upstream",
            "https://github.com/example/demo-repo",
        ],
    );
    let repo = git::repository(root).unwrap();
    let target =
        vertebrae_github::parse_github_remote_url("https://github.com/Example/Demo-Repo.git")
            .unwrap();
    assert_eq!(remote_name(&repo, &target).as_deref(), Some("upstream"));
    let other =
        vertebrae_github::parse_github_remote_url("https://github.com/bob/demo-repo").unwrap();
    assert_eq!(remote_name(&repo, &other), None);
}
