use super::*;
use std::{path::Path, process::Command};
use vertebrae_worktree_changes::git::Limits;

fn git(path: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    for var in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        command.env_remove(var);
    }
    let output = command.args(args).current_dir(path).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn crlf_selection_comparison_accepts_rendered_text_and_rejects_edits() {
    assert!(selected_text_matches("a\r\nb\r\n", "a\nb"));
    assert!(selected_text_matches("a\r\nb\r\n", "a\r\nb\r"));
    assert!(!selected_text_matches("a\r\nb\r\n", "a\nc"));
}

use super::super::review_threads::draw_link;
use hegel::generators as gs;

/// A generated anchor source of each kind.
fn source_of(tc: &hegel::TestCase) -> ReviewAnchorSource {
    match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => ReviewAnchorSource::Worktree { commit: None },
        1 => ReviewAnchorSource::Worktree {
            commit: Some("b".repeat(40)),
        },
        2 => ReviewAnchorSource::FullFile { turn: None },
        _ => ReviewAnchorSource::ToolCall {
            chat_id: "chat".into(),
            tool_use_id: tc.draw(gs::text().min_size(1).max_size(8)),
        },
    }
}

/// A selection keeps the home its source implies, whatever the text, and
/// only the links it asked for; a GitHub thread is a worktree thread that
/// reads that thread through a context link (never its origin), accepted
/// only on worktree content and with a node ID, and it never compares text
/// (GitHub's anchor, not a UI selection, says which lines).
#[hegel::test(test_cases = 200)]
fn subject_decides_the_catalog_home_and_links(tc: hegel::TestCase) {
    let source = source_of(&tc);
    let snippet: String = tc.draw(gs::text().max_size(12));
    let selected: String = tc.draw(gs::text().max_size(12));
    let selection = ReviewAnchorSubject::Selection {
        selected_text: selected.clone(),
    };
    let (home_kind, tool_use_id, origin_ref) = match &source {
        ReviewAnchorSource::ToolCall { tool_use_id, .. } => {
            (ReviewThreadHome::ToolCall, Some(tool_use_id.clone()), None)
        }
        ReviewAnchorSource::Worktree { .. } => (ReviewThreadHome::Worktree, None, None),
        ReviewAnchorSource::FullFile { .. } => (
            ReviewThreadHome::Worktree,
            None,
            Some("full-file:null".to_string()),
        ),
    };
    let drawn: Vec<(ReviewThreadLink, bool)> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
        .map(|_| draw_link(&tc))
        .collect();
    let links: Vec<_> = drawn.iter().map(|(link, _)| link.clone()).collect();
    let requested_valid = drawn.iter().all(|(_, valid)| *valid);
    let mut unique: Vec<ReviewThreadLink> = Vec::new();
    for link in &links {
        if !unique.contains(link) {
            unique.push(link.clone());
        }
    }
    match catalog_home(&source, &selection, links.clone()) {
        Ok(home) => {
            assert!(requested_valid);
            assert_eq!(
                home,
                CatalogHome {
                    home_kind,
                    tool_use_id: tool_use_id,
                    origin_ref: origin_ref,
                    links: unique.clone(),
                }
            );
        }
        Err(error) => {
            assert!(!requested_valid);
            assert!(matches!(error, ReviewAnchorError::ContentUnavailable));
        }
    }
    assert_eq!(
        subject_matches(&snippet, &selection),
        selected_text_matches(&snippet, &selected)
    );

    let id: String = tc.draw(gs::text().max_size(20));
    let github = ReviewAnchorSubject::GithubThread {
        github_thread_id: id.clone(),
    };
    assert!(subject_matches(&snippet, &github));
    let valid = vertebrae_github::is_valid_node_id(&id);
    // The thread's own context link comes first; the requested ones follow,
    // each once (asking for the same thread again adds nothing).
    let mut github_links = vec![ReviewThreadLink::context(id.clone())];
    for link in &links {
        if !github_links.contains(link) {
            github_links.push(link.clone());
        }
    }
    match (catalog_home(&source, &github, links.clone()), &source) {
        (Ok(home), ReviewAnchorSource::Worktree { .. }) => {
            assert!(valid && requested_valid, "{id:?} {links:?}");
            assert_eq!(home.home_kind, ReviewThreadHome::Worktree);
            assert_eq!(home.tool_use_id, None);
            assert_eq!(home.origin_ref, None);
            assert_eq!(home.links, github_links);
        }
        (Ok(_), _) => panic!("GitHub threads anchor only on worktree content"),
        (Err(error), source) => {
            assert!(matches!(error, ReviewAnchorError::ContentUnavailable));
            assert!(
                !valid
                    || !requested_valid
                    || !matches!(source, ReviewAnchorSource::Worktree { .. })
            );
        }
    }
}

fn entity_of(tc: &hegel::TestCase) -> ReviewCodeEntity {
    let path: String = tc.draw(gs::text().min_size(1).max_size(12));
    let start = tc.draw(gs::integers::<u32>().min_value(1).max_value(500));
    let end = start + tc.draw(gs::integers::<u32>().max_value(40));
    match tc.draw(gs::integers::<u8>().max_value(3)) {
        0 => ReviewCodeEntity::Function {
            path,
            name: tc.draw(gs::optional(gs::text().max_size(10))),
            start,
            end,
        },
        1 => ReviewCodeEntity::Block { path, start, end },
        2 => ReviewCodeEntity::File { path },
        _ => ReviewCodeEntity::Diff { path },
    }
}

#[hegel::test(test_cases = 200)]
fn a_code_entity_is_kept_as_its_worktree_discussion_origin(tc: hegel::TestCase) {
    let source = source_of(&tc);
    let entity = entity_of(&tc);
    let snippet: String = tc.draw(gs::text().max_size(12));
    let selected: String = tc.draw(gs::text().max_size(12));
    let subject = ReviewAnchorSubject::CodeEntity {
        selected_text: selected.clone(),
        entity: entity.clone(),
    };

    assert_eq!(
        subject_matches(&snippet, &subject),
        selected_text_matches(&snippet, &selected)
    );

    match (catalog_home(&source, &subject, Vec::new()), &source) {
        (Ok(home), ReviewAnchorSource::Worktree { .. }) => {
            assert_eq!(home.home_kind, ReviewThreadHome::Worktree);
            assert_eq!(home.tool_use_id, None);
            assert!(home.links.is_empty());

            let origin = home.origin_ref.expect("an entity origin");
            let kept = origin.strip_prefix("entity:").expect("the entity prefix");

            assert_eq!(
                serde_json::from_str::<ReviewCodeEntity>(kept).unwrap(),
                entity
            );
        }
        (Ok(_), _) => panic!("code entities anchor only on worktree content"),
        (Err(error), source) => {
            assert!(matches!(error, ReviewAnchorError::ContentUnavailable));
            assert!(!matches!(source, ReviewAnchorSource::Worktree { .. }));
        }
    }
}

fn working_location(path: &str) -> ReviewAnchorLocation {
    ReviewAnchorLocation {
        path: path.into(),
        side: ReviewThreadSide::Right,
        source: ReviewAnchorSource::Worktree { commit: None },
    }
}

#[test]
fn full_file_anchor_maps_lines_in_a_clean_file_without_diff_hunks() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    let path = dir.path().join("a");
    std::fs::write(&path, "first\nselected\nthird\n").unwrap();
    git(dir.path(), &["add", "a"]);
    git(
        dir.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "fixture",
        ],
    );
    let mut location = working_location("a");
    location.source = ReviewAnchorSource::FullFile { turn: None };
    let head = repo.blob(b"").unwrap();
    let bytes = worktree_content(&repo, head, &location).unwrap().unwrap();
    let range = ReviewLineRange {
        start_line: 2,
        line: 2,
    };
    let snippet = std::str::from_utf8(range.slice(&bytes).unwrap()).unwrap();
    assert!(selected_text_matches(snippet, "selected"));
    assert!(!selected_text_matches(snippet, "unsaved"));

    let thread_id = Uuid::new_v4();
    let blob = capture(&repo, thread_id, &bytes).unwrap();
    drop(repo);
    let repo = Repository::open(dir.path()).unwrap();
    let retained = repo
        .find_blob(repo.refname_to_id(&ref_name(thread_id)).unwrap())
        .unwrap();
    assert_eq!(range.slice(retained.content()).unwrap(), b"selected\n");

    std::fs::write(path, "inserted\nfirst\nselected\nthird\n").unwrap();
    let mapped = map_thread(
        &repo,
        head,
        ReviewMappingRequest {
            thread_id,
            original_blob_id: blob.to_string(),
            range,
            location,
        },
    );
    assert_eq!(mapped.status, ReviewMappingStatus::Open);
    assert_eq!((mapped.start_line, mapped.line), (Some(3), Some(3)));
}

/// A selection in the working tree maps onto a commit's copy of the file
/// by its unchanged lines; changed lines or a missing file are outdated.
#[test]
fn a_selection_maps_onto_a_commit_only_where_its_lines_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Repository::init(path).unwrap();
    std::fs::write(path.join("a"), "first\nselected\nthird\n").unwrap();
    git(path, &["add", "a"]);
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "published",
        ],
    );
    let (repo, head) = open(path.to_str().unwrap()).unwrap();
    let published = |file: &str| ReviewAnchorLocation {
        path: file.into(),
        side: ReviewThreadSide::Right,
        source: ReviewAnchorSource::Worktree {
            commit: Some(head.to_string()),
        },
    };
    let at = |start_line, line| ReviewLineRange { start_line, line };
    let map = |range, onto: &ReviewAnchorLocation| {
        map_selection(&repo, head, &working_location("a"), range, onto)
    };

    std::fs::write(path.join("a"), "inserted\nfirst\nselected\nchanged\n").unwrap();
    assert_eq!(
        map(at(3, 3), &published("a")),
        MappedReviewRange {
            start_line: Some(2),
            line: Some(2),
            status: ReviewMappingStatus::Open,
        }
    );
    for (range, onto) in [(at(4, 4), published("a")), (at(3, 3), published("b"))] {
        assert_eq!(
            map(range, &onto),
            MappedReviewRange {
                start_line: None,
                line: None,
                status: ReviewMappingStatus::Outdated,
            }
        );
    }
    // A multi-line selection moves as one when all of it is unchanged.
    std::fs::write(path.join("a"), "inserted\nfirst\nselected\nthird\n").unwrap();
    assert_eq!(
        map(at(2, 3), &published("a")),
        MappedReviewRange {
            start_line: Some(1),
            line: Some(2),
            status: ReviewMappingStatus::Open,
        }
    );
    assert_eq!(
        map(at(9, 9), &published("a")).status,
        ReviewMappingStatus::Unavailable
    );
    // A removed line is shown from the base: it maps onto the base's side.
    let base = |file: &str| ReviewAnchorLocation {
        path: file.into(),
        side: ReviewThreadSide::Left,
        source: ReviewAnchorSource::Worktree {
            commit: Some(head.to_string()),
        },
    };
    assert_eq!(
        map_selection(&repo, head, &base("a"), at(3, 3), &base("a")),
        MappedReviewRange {
            start_line: Some(3),
            line: Some(3),
            status: ReviewMappingStatus::Open,
        }
    );
    // Chat tool-call content is not the worktree's: nothing to map.
    let tool_call = ReviewAnchorLocation {
        path: "a".into(),
        side: ReviewThreadSide::Right,
        source: ReviewAnchorSource::ToolCall {
            chat_id: "chat".into(),
            tool_use_id: "tool".into(),
        },
    };
    assert_eq!(
        map_selection(&repo, head, &tool_call, at(1, 1), &published("a")).status,
        ReviewMappingStatus::Unavailable
    );
}

#[test]
fn invalid_threads_do_not_prevent_a_valid_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    std::fs::write(dir.path().join("valid"), "shift\nselected\n").unwrap();
    std::fs::write(dir.path().join("binary"), b"selected\0\n").unwrap();
    std::fs::write(dir.path().join("non-utf8"), [0xff]).unwrap();
    std::fs::write(
        dir.path().join("large"),
        vec![b'a'; Limits::default().side_bytes as usize + 1],
    )
    .unwrap();
    let valid = Uuid::new_v4();
    let blob = capture(&repo, valid, b"selected\n").unwrap();
    let other_blob = repo.blob(b"different\n").unwrap();
    use ReviewMappingStatus::{Open, Outdated, Unavailable};
    let requests = [
        (Uuid::new_v4(), blob, "valid", 1, Unavailable, None),
        (valid, other_blob, "valid", 1, Unavailable, None),
        (valid, blob, "binary", 1, Outdated, None),
        (valid, blob, "non-utf8", 1, Outdated, None),
        (valid, blob, "large", 1, Unavailable, None),
        (valid, blob, "missing", 1, Outdated, None),
        (valid, blob, "valid", 2, Unavailable, None),
        (valid, blob, "valid", 1, Open, Some(2)),
    ];
    for (thread_id, original, path, line, status, position) in requests {
        let mapped = map_thread(
            &repo,
            blob,
            ReviewMappingRequest {
                thread_id,
                original_blob_id: original.to_string(),
                location: working_location(path),
                range: ReviewLineRange {
                    start_line: line,
                    line,
                },
            },
        );
        assert_eq!(mapped.status, status, "{path}, line {line}");
        assert_eq!((mapped.start_line, mapped.line), (position, position));
    }
}

#[test]
fn git_failure_is_unavailable_and_a_retry_maps_normally() {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    std::fs::write(dir.path().join("a"), "selected\n").unwrap();
    let thread_id = Uuid::new_v4();
    let blob = capture(&repo, thread_id, b"selected\n").unwrap();
    let request = |location| ReviewMappingRequest {
        thread_id,
        original_blob_id: blob.to_string(),
        range: ReviewLineRange {
            start_line: 1,
            line: 1,
        },
        location,
    };
    // Ask Git for a commit which is temporarily unavailable locally.
    let mut location = working_location("a");
    location.source = ReviewAnchorSource::Worktree {
        commit: Some("a".repeat(40)),
    };
    let failed = map_thread(&repo, blob, request(location));
    assert_eq!(failed.status, ReviewMappingStatus::Unavailable);
    assert_eq!((failed.start_line, failed.line), (None, None));
    let retry = map_thread(&repo, blob, request(working_location("a")));
    assert_eq!(retry.status, ReviewMappingStatus::Open);
    assert_eq!((retry.start_line, retry.line), (Some(1), Some(1)));
}

#[test]
fn left_side_reads_the_explicit_base_commit_and_rejects_trees() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Repository::init(path).unwrap();
    std::fs::create_dir(path.join("folder")).unwrap();
    std::fs::write(path.join("folder/file"), "base\n").unwrap();
    git(path, &["add", "folder"]);
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "base",
        ],
    );
    let (repo, base) = open(path.to_str().unwrap()).unwrap();
    std::fs::write(path.join("folder/file"), "head\n").unwrap();
    git(path, &["add", "folder/file"]);
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "head",
        ],
    );
    let (_, head) = open(path.to_str().unwrap()).unwrap();
    let mut location = ReviewAnchorLocation {
        path: "folder/file".into(),
        side: ReviewThreadSide::Left,
        source: ReviewAnchorSource::Worktree {
            commit: Some(base.to_string()),
        },
    };
    assert_eq!(
        worktree_content(&repo, head, &location).unwrap().as_deref(),
        Some(&b"base\n"[..])
    );
    location.path = "folder".into();
    assert!(matches!(
        worktree_content(&repo, head, &location),
        Err(ReviewAnchorError::ContentUnavailable)
    ));
}

#[cfg(unix)]
#[test]
fn worktree_content_rejects_a_symlinked_parent() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    std::fs::write(outside.path().join("a"), "outside").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
    assert!(matches!(
        worktree_content(&repo, repo.blob(b"").unwrap(), &working_location("link/a")),
        Err(ReviewAnchorError::InvalidPath)
    ));
}

#[test]
fn tool_anchor_uses_the_post_image_and_rejects_the_left_side() {
    use crate::local_chat::{annotations::LocalChatAnnotation, events::LocalChatEventSink};
    use serde_json::json;

    let worktree = tempfile::tempdir().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(worktree.path()).unwrap();
    std::fs::write(worktree.path().join("a"), "later edit\n").unwrap();
    let annotations =
        LocalChatAnnotationStore::new(Ok(directory.path().into()), LocalChatEventSink::inert());
    let entry = LocalChatAnnotation::new(
        "chat",
        "tool",
        "worktree_delta",
        json!({
            "review_post_images": {"a": "post-image\n"},
        }),
    );
    assert!(entry
        .clone()
        .frontend()
        .payload
        .get("review_post_images")
        .is_none());
    annotations.append(entry).unwrap();

    let mut location = ReviewAnchorLocation {
        path: "a".into(),
        side: ReviewThreadSide::Right,
        source: ReviewAnchorSource::ToolCall {
            chat_id: "chat".into(),
            tool_use_id: "tool".into(),
        },
    };
    let head = repo.blob(b"").unwrap();
    assert_eq!(
        content(&repo, head, &location, &annotations)
            .unwrap()
            .as_deref(),
        Some(&b"post-image\n"[..])
    );
    location.side = ReviewThreadSide::Left;
    assert!(matches!(
        content(&repo, head, &location, &annotations),
        Err(ReviewAnchorError::ContentUnavailable)
    ));
}

#[test]
fn requires_a_repository_with_a_first_commit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let worktree = path.to_str().unwrap();
    assert!(matches!(
        open(worktree),
        Err(ReviewAnchorError::NotRepository)
    ));
    Repository::init(path).unwrap();
    assert!(matches!(open(worktree), Err(ReviewAnchorError::UnbornHead)));
}

#[test]
fn nested_folder_resolves_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    Repository::init(path).unwrap();
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ],
    );
    let (repo, _) = open(path.to_str().unwrap()).unwrap();
    let nested = path.join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert_eq!(
        open(nested.to_str().unwrap()).unwrap().0.path(),
        repo.path()
    );
}

#[test]
fn retained_blob_survives_gc_and_release_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let repo = Repository::init(path).unwrap();
    let thread = Uuid::new_v4();
    let original = b"uncommitted\n";
    let id = capture(&repo, thread, original).unwrap();
    assert!(capture(&repo, thread, original).is_err());
    assert!(capture(&repo, thread, b"other\n").is_err());
    git(path, &["gc", "--prune=now"]);
    assert_eq!(repo.find_blob(id).unwrap().content(), original);
    assert_eq!(repo.refname_to_id(&ref_name(thread)).unwrap(), id);
    assert!(repo.index().unwrap().is_empty());
    release(&repo, thread).unwrap();
    release(&repo, thread).unwrap();
    assert!(repo.find_reference(&ref_name(thread)).is_err());
}

fn committed_repository(contents: &str) -> (tempfile::TempDir, Repository) {
    let dir = tempfile::tempdir().unwrap();
    let repo = Repository::init(dir.path()).unwrap();
    std::fs::write(dir.path().join("a"), contents).unwrap();
    git(dir.path(), &["add", "a"]);
    git(
        dir.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "-m",
            "fixture",
        ],
    );
    (dir, repo)
}

fn numbered(lines: impl Iterator<Item = i64>, name: &str) -> String {
    lines.map(|index| format!("{name}-{index}\n")).collect()
}

/// A discussion whose recorded edit replaced lines `from..to` of its file
/// with new lines keeps its anchor when the edit left its lines alone, and
/// otherwise moves onto every line the edit left in their place. Edits it
/// did not record (the main chat's) never move it; one made after its own
/// edit decides only whether the moved anchor is still open there.
#[hegel::test(test_cases = 40)]
fn a_discussion_follows_only_its_own_edit_of_its_lines(tc: hegel::TestCase) {
    use crate::local_chat::annotations::LocalChatAnnotation;
    use serde_json::json;

    let count = tc.draw(gs::integers::<i64>().min_value(2).max_value(12));
    let start = tc.draw(gs::integers::<i64>().min_value(0).max_value(count - 1));
    let end = tc.draw(gs::integers::<i64>().min_value(start + 1).max_value(count));
    let from = tc.draw(gs::integers::<i64>().min_value(0).max_value(count));
    let to = tc.draw(gs::integers::<i64>().min_value(from).max_value(count));
    let inserted = tc.draw(gs::integers::<i64>().min_value(0).max_value(3));
    tc.assume(to > from || inserted > 0);
    let recorded = tc.draw(gs::booleans());
    let main_chat = tc.draw(gs::sampled_from(vec!["idle", "prepends", "rewrites"]));

    let inside = if from == to {
        start < from && from < end
    } else {
        from < end && to > start
    };
    let (kept_start, kept_end) = (start.min(from), end.max(to) + inserted - (to - from));
    let original = numbered(0..count, "line");
    let edited =
        numbered(0..from, "line") + &numbered(0..inserted, "new") + &numbered(to..count, "line");
    let worktree = match main_chat {
        "prepends" => format!("main\n{edited}"),
        "rewrites" => edited
            .lines()
            .enumerate()
            .map(|(index, line)| {
                if index as i64 == kept_start {
                    "main"
                } else {
                    line
                }
                .to_owned()
                    + "\n"
            })
            .collect(),
        _ => edited.clone(),
    };
    let (dir, repo) = committed_repository(&original);
    std::fs::write(dir.path().join("a"), &worktree).unwrap();

    let thread_id = Uuid::new_v4();
    let thread = ReviewMappingRequest {
        thread_id,
        original_blob_id: capture(&repo, thread_id, original.as_bytes())
            .unwrap()
            .to_string(),
        range: ReviewLineRange {
            start_line: start as u32 + 1,
            line: end as u32,
        },
        location: working_location("a"),
    };
    let entries: Vec<_> = recorded
        .then(|| {
            LocalChatAnnotation::new(
                "discussion",
                "edit",
                "worktree_delta",
                json!({
                    "worktree": dir.path().to_string_lossy(),
                    "files": [{"path": "a"}],
                    "review_post_images": {"a": edited},
                }),
            )
        })
        .into_iter()
        .collect();

    let head = anchors::open_head(&repo).unwrap();
    let followed = followed_edit(&repo, head, &thread, &entries).unwrap();

    if !recorded || !inside || kept_end <= kept_start {
        assert!(followed.is_none());
        return;
    }
    let followed = followed.unwrap();
    let kept = ReviewLineRange {
        start_line: kept_start as u32 + 1,
        line: kept_end as u32,
    };
    assert_eq!(followed.post_image, edited.as_bytes());
    assert_eq!(followed.range, kept);
    assert_eq!(
        followed.position,
        match main_chat {
            "prepends" => Some(ReviewLineRange {
                start_line: kept.start_line + 1,
                line: kept.line + 1,
            }),
            "rewrites" => None,
            _ => Some(kept),
        }
    );
}

/// Only the discussion's latest edit of the file, recorded in this
/// checkout, is followed: another checkout's or another file's edit is not.
#[test]
fn only_the_latest_edit_of_the_file_in_this_checkout_is_followed() {
    use crate::local_chat::annotations::LocalChatAnnotation;
    use serde_json::json;

    let (dir, _repo) = committed_repository("one\n");
    let checkout = dir.path().canonicalize().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let delta = |worktree: &Path, path: &str, image: &str| {
        LocalChatAnnotation::new(
            "discussion",
            format!("{}-{path}-{image}", worktree.display()),
            "worktree_delta",
            json!({
                "worktree": worktree.to_string_lossy(),
                "files": [{"path": path}],
                "review_post_images": {path: image},
            }),
        )
    };
    let entries = vec![
        delta(dir.path(), "a", "first\n"),
        delta(dir.path(), "a", "latest\n"),
        delta(elsewhere.path(), "a", "other checkout\n"),
        delta(dir.path(), "b", "other file\n"),
    ];

    assert_eq!(
        discussion_post_image(&entries, &checkout, "a").as_deref(),
        Some(&b"latest\n"[..])
    );
    assert!(discussion_post_image(&entries[2..], &checkout, "a").is_none());
}
