//! Stories kept in this app: a PR's stories while it has no ticket to keep
//! them, until one is saved to a ticket. One file per PR in the app's data
//! directory, holding its stories by head, newest last; PR names compare
//! without case, as GitHub's do.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{invalid, ReviewStoryPr};
use crate::commands::CommandError;

/// A PR keeps at most this many heads' stories; the oldest go first.
pub(super) const HEADS_PER_PR: usize = 8;
/// A story larger than this is refused.
const MAX_STORY_BYTES: usize = 8 * 1024 * 1024;
const DIRECTORY: &str = "review-stories";

/// Reads and writes of one file never interleave.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
struct Entry {
    head: String,
    story: Value,
}

fn file(root: &Path, pr: &ReviewStoryPr) -> PathBuf {
    root.join(DIRECTORY)
        .join(pr.owner.to_lowercase())
        .join(pr.repo.to_lowercase())
        .join(format!("{}.json", pr.number))
}

fn read(path: &Path) -> Vec<Entry> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn validate_head(head: &str) -> Result<(), CommandError> {
    if !head.is_empty() && head.len() <= 64 && head.chars().all(|c| c.is_ascii_alphanumeric()) {
        Ok(())
    } else {
        Err(invalid("Expected the PR's head commit."))
    }
}

fn io_error(error: std::io::Error) -> CommandError {
    invalid(&format!("Could not keep the story in this app: {error}"))
}

/// The PR's story for `head`, else its newest; none when it keeps none.
pub(super) fn load(root: &Path, pr: &ReviewStoryPr, head: &str) -> Option<String> {
    let _held = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let entries = read(&file(root, pr));
    entries
        .iter()
        .find(|entry| entry.head == head)
        .or(entries.last())
        .map(|entry| entry.story.to_string())
}

/// Keep `body` as the PR's newest story, for `head`.
#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
pub(super) fn save(
    root: &Path,
    pr: &ReviewStoryPr,
    head: &str,
    body: &str,
) -> Result<(), CommandError> {
    validate_head(head)?;
    if body.len() > MAX_STORY_BYTES {
        return Err(invalid("The story is too large to keep."));
    }
    let story: Value = serde_json::from_str(body)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| invalid("A review story is a JSON object."))?;
    let _held = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = file(root, pr);
    let mut entries = read(&path);
    entries.retain(|entry| entry.head != head);
    entries.push(Entry {
        head: head.to_string(),
        story,
    });
    let excess = entries.len().saturating_sub(HEADS_PER_PR);
    entries.drain(..excess);
    let parent = path.parent().expect("a story file has a directory");
    fs::create_dir_all(parent).map_err(io_error)?;
    let staged = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(&entries).expect("stories serialize");
    let written = fs::write(&staged, bytes).and_then(|()| fs::rename(&staged, &path));
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written.map_err(io_error)
}

/// Forget every story kept here for the PR.
pub(super) fn forget(root: &Path, pr: &ReviewStoryPr) -> Result<(), CommandError> {
    let _held = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match fs::remove_file(file(root, pr)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io_error(error)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;

    fn pr(owner: &str, number: u32) -> ReviewStoryPr {
        ReviewStoryPr {
            owner: owner.into(),
            repo: "Repo".into(),
            number,
        }
    }

    /// Generated saves, reads, forgets and corrupted files against a model
    /// (per PR, its (head, story) list, newest last, at most HEADS_PER_PR):
    /// - a PR reads the story saved for its head, else its newest, else none;
    /// - saving a head again replaces its story and makes it newest;
    /// - the oldest heads go first past the bound;
    /// - PRs differing only in case are the same PR;
    /// - forgetting a PR leaves no story, and leaves other PRs' alone;
    /// - a file that is not stories reads as none.
    #[hegel::test(test_cases = 100)]
    fn kept_stories_read_by_pr_and_head_newest_first_within_the_bound(tc: hegel::TestCase) {
        let root = tempfile::tempdir().unwrap();
        let prs = [pr("o", 1), pr("O", 1), pr("o", 2), pr("x", 3)];
        let canonical = |i: usize| if i == 1 { 0 } else { i };
        let mut model: Vec<Vec<(String, String)>> = vec![Vec::new(); prs.len()];
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(40));
        for n in 0..steps {
            let p = tc.draw(
                gs::integers::<usize>()
                    .min_value(0)
                    .max_value(prs.len() - 1),
            );
            let head = format!(
                "h{}",
                tc.draw(gs::integers::<u8>().min_value(0).max_value(10))
            );
            let kept = &mut model[canonical(p)];
            match tc.draw(gs::integers::<u8>().min_value(0).max_value(5)) {
                0..=2 => {
                    let body = format!(r#"{{"n":{n}}}"#);
                    save(root.path(), &prs[p], &head, &body).unwrap();
                    kept.retain(|(h, _)| *h != head);
                    kept.push((head.clone(), body));
                    let excess = kept.len().saturating_sub(HEADS_PER_PR);
                    kept.drain(..excess);
                }
                3 => {
                    forget(root.path(), &prs[p]).unwrap();
                    kept.clear();
                }
                4 => {
                    let path = file(root.path(), &prs[p]);
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(&path, b"{not stories").unwrap();
                    kept.clear();
                }
                _ => {}
            }
            for (q, other) in prs.iter().enumerate() {
                let mine = &model[canonical(q)];
                let expected = mine
                    .iter()
                    .find(|(h, _)| *h == head)
                    .or(mine.last())
                    .map(|(_, body)| body.clone());
                assert_eq!(load(root.path(), other, &head), expected);
            }
        }
    }

    #[test]
    fn only_a_head_and_a_json_object_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let pr = pr("o", 1);
        assert!(save(root.path(), &pr, "", "{}").is_err());
        assert!(save(root.path(), &pr, "../x", "{}").is_err());
        assert!(save(root.path(), &pr, "abc", "[]").is_err());
        assert!(save(root.path(), &pr, "abc", "{").is_err());
        assert_eq!(load(root.path(), &pr, "abc"), None);
        forget(root.path(), &pr).unwrap();
    }
}
