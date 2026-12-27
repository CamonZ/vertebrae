use super::*;
use hegel::{generators as gs, TestCase};

const REVIEW: &str = "refs/vertebrae/reviews/r1";

pub(crate) struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    /// `main` with a few files, and `feature` on top of it, checked out.
    pub(crate) fn new() -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fixture.git(&["init", "-q", "-b", "main"]);
        fixture.git(&["config", "user.email", "test@example.com"]);
        fixture.git(&["config", "user.name", "Test"]);
        fixture.git(&["config", "commit.gpgsign", "false"]);
        fixture.write("a.rs", "fn a() -> u32 {\n    1\n}\n");
        fixture.write("b.txt", "one\ntwo\n");
        fixture.commit("base");
        fixture.git(&["checkout", "-q", "-b", "feature"]);
        fixture
    }

    pub(crate) fn root(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        let output = crate::fixture_git()
            .arg("-C")
            .arg(self.root())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().into()
    }

    pub(crate) fn write(&self, path: &str, contents: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    pub(crate) fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
    }

    pub(crate) fn capture(&self) -> Capture {
        capture(self.root(), Some(self.root()), "feature", "refs/heads/main").unwrap()
    }

    /// What `commit` holds at `path`.
    fn held(&self, commit: &str, path: &str) -> String {
        self.git(&["show", &format!("{commit}:{path}")])
    }

    /// The index file's bytes, every file on disk, and the refs.
    fn state(&self) -> (Vec<u8>, String, String) {
        let files = self
            .git(&["ls-files", "-co"])
            .lines()
            .map(|path| {
                let contents = fs::read(self.root().join(path)).unwrap_or_default();
                format!("{path} {contents:?}\n")
            })
            .collect();
        (
            fs::read(self.root().join(".git/index")).unwrap(),
            files,
            self.git(&["for-each-ref"]),
        )
    }
}

#[test]
fn a_clean_branch_has_no_snapshot() {
    let fixture = Fixture::new();
    fixture.write("b.txt", "one\n2\n");
    fixture.commit("change");

    let capture = fixture.capture();

    assert_eq!(capture.head, fixture.git(&["rev-parse", "feature"]));
    assert_eq!(capture.merge_base, fixture.git(&["rev-parse", "main"]));
    assert_eq!(capture.snapshot, None);
    assert_eq!(capture.tip(), capture.head);
}

#[test]
fn staged_unstaged_untracked_and_deleted_files_are_held_and_nothing_is_touched() {
    let fixture = Fixture::new();
    fixture.write("staged.txt", "staged\n");
    fixture.git(&["add", "staged.txt"]);
    fixture.write("twice.txt", "staged first\n");
    fixture.git(&["add", "twice.txt"]);
    fixture.write("twice.txt", "then edited\n");
    fixture.write("a.rs", "fn a() -> u32 {\n    2\n}\n");
    fixture.write("deep/new.txt", "untracked\n");
    fixture.write(".gitignore", "*.log\n");
    fixture.write("noise.log", "ignored\n");
    fs::remove_file(fixture.root().join("b.txt")).unwrap();
    let before = fixture.state();

    let capture = fixture.capture();

    assert_eq!(fixture.state(), before);
    let snapshot = capture.snapshot.clone().unwrap();
    assert_eq!(fixture.held(&snapshot, "staged.txt"), "staged");
    assert_eq!(fixture.held(&snapshot, "twice.txt"), "then edited");
    assert_eq!(fixture.held(&snapshot, "deep/new.txt"), "untracked");
    assert!(fixture.held(&snapshot, "a.rs").contains('2'));
    assert_eq!(
        fixture.git(&["ls-tree", "-r", "--name-only", &snapshot]),
        ".gitignore\na.rs\ndeep/new.txt\nstaged.txt\ntwice.txt"
    );
    assert_eq!(
        fixture.git(&["rev-parse", &format!("{snapshot}^")]),
        capture.head
    );
    assert_eq!(fixture.capture(), capture);
}

#[cfg(unix)]
#[test]
fn modes_symlinks_and_a_file_that_became_a_directory_are_held() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let fixture = Fixture::new();
    fixture.write("run.sh", "#!/bin/sh\n");
    fs::set_permissions(
        fixture.root().join("run.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    symlink("nowhere", fixture.root().join("link")).unwrap();
    fs::remove_file(fixture.root().join("b.txt")).unwrap();
    fixture.write("b.txt/inner", "now a directory\n");

    let snapshot = fixture.capture().snapshot.unwrap();
    let tree = fixture.git(&["ls-tree", "-r", &snapshot]);

    assert!(tree.contains("b.txt/inner"), "{tree}");
    assert!(tree
        .lines()
        .any(|l| l.starts_with("100755") && l.ends_with("run.sh")));
    assert!(tree
        .lines()
        .any(|l| l.starts_with("120000") && l.ends_with("link")));
    assert_eq!(fixture.held(&snapshot, "link"), "nowhere");
}

#[test]
fn a_file_too_large_to_copy_is_named_and_still_moves_the_capture() {
    let fixture = Fixture::new();
    let large = fs::File::create(fixture.root().join("large.bin")).unwrap();
    large.set_len(FILE_LIMIT + 1).unwrap();

    let first = fixture.capture();
    large.set_len(FILE_LIMIT + 2).unwrap();
    let second = fixture.capture();

    assert_eq!(first.snapshot, None);
    assert_eq!(first.omitted[0].path, "large.bin");
    assert_ne!(first, second);
}

#[test]
fn a_branch_checked_out_nowhere_is_read_from_its_ref() {
    let fixture = Fixture::new();
    fixture.write("b.txt", "committed\n");
    fixture.commit("change");
    let head = fixture.git(&["rev-parse", "feature"]);
    fixture.git(&["checkout", "-q", "main"]);
    fixture.write("b.txt", "someone else's edit\n");

    let captured = capture(fixture.root(), None, "feature", "refs/heads/main").unwrap();
    assert_eq!((captured.head, captured.snapshot), (head, None));

    // A worktree on another branch is never read as this one's.
    assert!(capture(
        fixture.root(),
        Some(fixture.root()),
        "feature",
        "refs/heads/main"
    )
    .is_err());
}

#[test]
fn a_retained_capture_survives_a_rebase_and_gc_until_released() {
    let fixture = Fixture::new();
    fixture.write("b.txt", "first\n");
    fixture.commit("first");
    fixture.write("untracked", "kept\n");
    let capture = fixture.capture();
    retain(fixture.root(), &format!("{REVIEW}/one"), &capture).unwrap();
    retain(fixture.root(), &format!("{REVIEW}/two"), &capture).unwrap();
    fs::remove_file(fixture.root().join("untracked")).unwrap();
    fixture.git(&["reset", "-q", "--hard", "main"]);
    fixture.git(&["reflog", "expire", "--expire=now", "--all"]);

    release_others(fixture.root(), REVIEW, &["one".into()]).unwrap();
    fixture.git(&["gc", "-q", "--prune=now"]);
    assert_eq!(fixture.held(capture.tip(), "untracked"), "kept");
    assert_eq!(
        fixture.git(&["for-each-ref", "--format=%(refname)", REVIEW]),
        format!("{REVIEW}/one")
    );

    release_others(fixture.root(), REVIEW, &[]).unwrap();
    assert_eq!(fixture.git(&["for-each-ref", REVIEW]), "");
}

/// Whatever is staged, edited, added or deleted, the snapshot is what
/// `git add -A` would commit, and capturing changes nothing.
#[hegel::test(test_cases = 25)]
fn a_snapshot_is_the_tree_git_would_commit(tc: TestCase) {
    let fixture = Fixture::new();
    for _ in 0..tc.draw(gs::integers::<u32>().max_value(6)) {
        let path = tc.draw(gs::sampled_from(vec!["a.rs", "b.txt", "c/d.txt", "e"]));
        match tc.draw(gs::integers::<u32>().max_value(3)) {
            0 => drop(fs::remove_file(fixture.root().join(path))),
            1 => {
                fixture.git(&["add", "-A"]);
            }
            text => fixture.write(path, &format!("text {text}\n")),
        }
    }
    let before = fixture.state();

    let capture = fixture.capture();

    assert_eq!(fixture.state(), before);
    let captured = fixture.git(&["rev-parse", &format!("{}^{{tree}}", capture.tip())]);
    fixture.git(&["add", "-A"]);
    assert_eq!(captured, fixture.git(&["write-tree"]));
}
