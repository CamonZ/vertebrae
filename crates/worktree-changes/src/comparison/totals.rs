//! Count independently of the renderer's content and patch budgets. Libgit2
//! owns line statistics and binary classification; no Git subprocess is used.

use super::{ComparisonSnapshot, DiffTotals};
use crate::git::{self, GitError, Limits, Side};
use crate::patch::PatchStats;
use std::{collections::BTreeMap, path::Path};

const DIFFABLE_BYTES: u64 = 512 * 1024 * 1024;

const WHOLE_FILE: Limits = Limits {
    side_bytes: DIFFABLE_BYTES,
    cache_paths: 1,
    cache_bytes: DIFFABLE_BYTES,
    status_entries: 0,
    patch_bytes: 0,
    file_patch_bytes: None,
};

const BINARY: DiffTotals = DiffTotals {
    additions: 0,
    deletions: 0,
    binary_files: 1,
};

pub(super) struct Counter<'a> {
    pub(super) repo: &'a git2::Repository,
    pub(super) root: &'a Path,
    pub(super) comparison: &'a ComparisonSnapshot,
    pub(super) before: &'a BTreeMap<String, Side>,
    pub(super) after: &'a BTreeMap<String, Side>,
}

impl Counter<'_> {
    pub(super) fn count(
        &self,
        path: &str,
        old_path: Option<&str>,
        precomputed: Option<PatchStats>,
    ) -> Result<DiffTotals, GitError> {
        let old = old_path.unwrap_or(path);
        let old_attr = self.diff_attribute(old)?;
        let path_attr = if old_path.is_some() {
            self.diff_attribute(path)?
        } else {
            old_attr
        };
        let attributes = [old_attr, path_attr];

        if attributes.contains(&git2::AttrValue::False) {
            return Ok(BINARY);
        }

        if !attributes.contains(&git2::AttrValue::True) {
            if let Some(stats) = precomputed {
                return if stats.binary {
                    Ok(BINARY)
                } else {
                    Ok(DiffTotals {
                        additions: line_count(stats.additions)?,
                        deletions: line_count(stats.deletions)?,
                        binary_files: 0,
                    })
                };
            }
        }

        if self.comparison.working_tree {
            self.between_captured_sides(path, old, &attributes)
        } else {
            self.between_commits(path, old_path)
        }
    }

    fn between_commits(&self, path: &str, old_path: Option<&str>) -> Result<DiffTotals, GitError> {
        let base = self.tree(&self.comparison.base_commit)?;
        let target = self.tree(&self.comparison.target_commit)?;

        let mut options = git2::DiffOptions::new();
        options
            .ignore_submodules(true)
            .disable_pathspec_match(true)
            .pathspec(path);

        if let Some(old) = old_path {
            options.pathspec(old);
        }

        let mut diff =
            self.repo
                .diff_tree_to_tree(Some(&base), Some(&target), Some(&mut options))?;

        if old_path.is_some() {
            let mut find = git2::DiffFindOptions::new();
            find.renames(true).rename_threshold(50).rename_limit(50);
            diff.find_similar(Some(&mut find))?;
        }

        let stats = diff.stats()?;
        let mut binary_files = 0;

        for delta in diff.deltas() {
            if delta.flags().contains(git2::DiffFlags::BINARY) {
                binary_files += 1;
            }
        }

        Ok(DiffTotals {
            additions: line_count(stats.insertions())?,
            deletions: line_count(stats.deletions())?,
            binary_files,
        })
    }

    fn between_captured_sides(
        &self,
        path: &str,
        old_path: &str,
        attributes: &[git2::AttrValue<'_>; 2],
    ) -> Result<DiffTotals, GitError> {
        let old = whole(self.before.get(old_path), || self.committed(old_path))?;
        let new = whole(self.after.get(path), || Ok(self.on_disk(path)))?;

        if matches!(old, Side::Unreadable) || matches!(new, Side::Unreadable) {
            return Ok(DiffTotals::default());
        }

        let (Some(old), Some(new)) = (bytes(&old), bytes(&new)) else {
            return Ok(BINARY);
        };

        let mut options = git2::DiffOptions::new();
        options.force_text(attributes.contains(&git2::AttrValue::True));

        let patch = git2::Patch::from_buffers(old, None, new, None, Some(&mut options))?;
        let delta = patch.delta();

        if delta.old_file().is_binary() || delta.new_file().is_binary() {
            return Ok(BINARY);
        }

        let (_, additions, deletions) = patch.line_stats()?;

        Ok(DiffTotals {
            additions: line_count(additions)?,
            deletions: line_count(deletions)?,
            binary_files: 0,
        })
    }

    fn tree(&self, commit: &str) -> Result<git2::Tree<'_>, GitError> {
        Ok(self
            .repo
            .find_commit(git2::Oid::from_str(commit)?)?
            .tree()?)
    }

    fn diff_attribute(&self, path: &str) -> Result<git2::AttrValue<'_>, GitError> {
        let value =
            self.repo
                .get_attr_bytes(Path::new(path), "diff", git2::AttrCheckFlags::default())?;

        Ok(git2::AttrValue::from_bytes(value))
    }

    fn committed(&self, path: &str) -> Result<Side, GitError> {
        let requested = [(path.to_owned(), git::DEFAULT_MODE)];
        let mut sides = git::commit_sides_in(
            self.repo,
            &self.comparison.base_commit,
            &requested,
            &WHOLE_FILE,
        )?;

        Ok(sides.remove(path).unwrap_or(Side::Absent))
    }

    fn on_disk(&self, path: &str) -> Side {
        let mut budget = git::CacheBudget::new(&WHOLE_FILE);

        git::read_side(self.root, path, &WHOLE_FILE, &mut budget)
    }
}

fn whole(
    captured: Option<&Side>,
    reread: impl FnOnce() -> Result<Side, GitError>,
) -> Result<Side, GitError> {
    match captured {
        Some(Side::Opaque { .. }) => reread(),
        Some(side) => Ok(side.clone()),
        None => Ok(Side::Absent),
    }
}

fn bytes(side: &Side) -> Option<&[u8]> {
    match side {
        Side::Absent => Some(&[]),
        Side::Content { bytes, .. } => Some(bytes),
        Side::Opaque { .. } | Side::Unreadable => None,
    }
}

fn line_count(lines: usize) -> Result<u32, GitError> {
    u32::try_from(lines).map_err(|_| GitError::Malformed("diff totals overflow".into()))
}

#[cfg(test)]
mod tests {
    use super::super::comparison_tests::{fixture, git, git_ok, request};
    use super::super::{
        load_comparison, parse_numstat, ComparisonEndpoint, DiffTotals, FILE_LIMIT, LIST_LIMIT,
    };
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::Path;

    const TRACKED: [&str; 4] = ["original", "text", "binary", "generated"];

    #[derive(Clone, Copy, Debug)]
    enum Edit {
        Keep,
        Rewrite,
        Append,
        Delete,
        Binary,
        Executable,
        Symlink,
        Rename,
    }

    fn baseline() -> tempfile::TempDir {
        let dir = fixture();
        let root = dir.path();

        fs::write(root.join("text"), "a\nb\nc\n").unwrap();
        fs::write(root.join("binary"), [0, 1, 2, 3]).unwrap();
        fs::write(root.join("generated"), "x\ny\n").unwrap();
        fs::write(root.join(".gitattributes"), "generated -diff\n").unwrap();
        git_ok(root, &["add", "."]);
        git_ok(root, &["commit", "-m", "tracked"]);

        dir
    }

    fn apply(root: &Path, name: &str, edit: Edit, lines: usize) {
        let path = root.join(name);
        let generated: String = (0..lines).map(|line| format!("{name} {line}\n")).collect();

        match edit {
            Edit::Keep => {}
            Edit::Rewrite => fs::write(&path, generated).unwrap(),
            Edit::Append => {
                let mut contents = fs::read(&path).unwrap();
                contents.extend(generated.bytes());
                fs::write(&path, contents).unwrap();
            }
            Edit::Delete => fs::remove_file(&path).unwrap(),
            Edit::Binary => fs::write(&path, [0, 1, 2]).unwrap(),
            Edit::Executable => {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
            Edit::Symlink => {
                fs::remove_file(&path).unwrap();
                symlink("text", &path).unwrap();
            }
            Edit::Rename => fs::rename(&path, root.join(format!("moved {name}"))).unwrap(),
        }
    }

    fn observable_state(root: &Path) -> Vec<u8> {
        let status = git(root, &["status", "--porcelain=v2", "-z"], LIST_LIMIT).unwrap();
        let objects = git(root, &["count-objects", "-v"], LIST_LIMIT).unwrap();

        [status, objects].concat()
    }

    fn working_tree_totals(root: &Path) -> DiffTotals {
        load_comparison(
            root,
            request("HEAD", ComparisonEndpoint::WorkingTree, false),
        )
        .unwrap()
        .totals
    }

    fn numstat_totals(root: &Path) -> DiffTotals {
        git_ok(root, &["add", "-A"]);

        parse_numstat(&git(root, &["diff", "HEAD", "--numstat", "-z"], LIST_LIMIT).unwrap())
            .unwrap()
    }

    fn counts(totals: &DiffTotals) -> (u32, u32, u32) {
        (totals.additions, totals.deletions, totals.binary_files)
    }

    #[hegel::test]
    fn working_tree_totals_agree_with_git_numstat(tc: hegel::TestCase) {
        use hegel::generators as gs;

        let dir = baseline();
        let root = dir.path();

        for name in TRACKED {
            if tc.draw(gs::booleans()) {
                fs::write(root.join(name), format!("staged {name}\n")).unwrap();
                git_ok(root, &["add", "-A"]);
            }

            let edit = tc.draw(gs::sampled_from(vec![
                Edit::Keep,
                Edit::Rewrite,
                Edit::Append,
                Edit::Delete,
                Edit::Binary,
                Edit::Executable,
                Edit::Symlink,
                Edit::Rename,
            ]));
            let lines = tc.draw(gs::integers::<usize>().max_value(40));
            apply(root, name, edit, lines);

            if tc.draw(gs::booleans()) {
                git_ok(root, &["add", "-A"]);
            }
        }

        for index in 0..tc.draw(gs::integers::<usize>().max_value(3)) {
            let name = format!(":(literal) file {index}\tλ\n");
            let edit = tc.draw(gs::sampled_from(vec![Edit::Rewrite, Edit::Binary]));
            let lines = tc.draw(gs::integers::<usize>().max_value(40));
            apply(root, &name, edit, lines);

            if tc.draw(gs::booleans()) {
                git_ok(root, &["add", "-A"]);
            }
        }

        let observed = observable_state(root);
        let totals = working_tree_totals(root);

        assert_eq!(observed, observable_state(root));
        assert_eq!(counts(&totals), counts(&numstat_totals(root)));
    }

    #[test]
    fn oversized_tracked_file_totals_agree_with_git_numstat() {
        let dir = fixture();
        let root = dir.path();
        let committed = "line\n".repeat(FILE_LIMIT);

        fs::write(root.join("huge"), &committed).unwrap();
        git_ok(root, &["add", "."]);
        git_ok(root, &["commit", "-m", "huge"]);
        fs::write(root.join("huge"), format!("first\n{committed}last\n")).unwrap();
        fs::write(root.join("original"), "x\n".repeat(FILE_LIMIT)).unwrap();

        let totals = working_tree_totals(root);

        assert_eq!(counts(&totals), (FILE_LIMIT as u32 + 2, 2, 0));
        assert_eq!(counts(&totals), counts(&numstat_totals(root)));
    }

    #[test]
    fn totals_survive_a_file_rewritten_in_place_during_the_comparison() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Barrier;

        const LINES: usize = 600_000;
        const LOADS: usize = 100;

        let dir = fixture();
        let root = dir.path();
        let racing = root.join("racing");
        let tracked = root.join("original");
        let contents = "line\n".repeat(LINES);

        fs::write(root.join("stable"), "stable\n").unwrap();
        fs::write(&racing, &contents).unwrap();

        let start = Barrier::new(2);
        let done = AtomicBool::new(false);

        let loaded: Vec<_> = std::thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();

                while !done.load(Ordering::Relaxed) {
                    fs::write(&racing, &contents).unwrap();
                    fs::write(&tracked, &contents).unwrap();
                }
            });

            start.wait();

            let loaded = (0..LOADS)
                .map(|_| {
                    load_comparison(
                        root,
                        request("HEAD", ComparisonEndpoint::WorkingTree, false),
                    )
                })
                .collect();

            done.store(true, Ordering::Relaxed);

            loaded
        });

        for file in loaded.iter().flatten().flat_map(|result| &result.files) {
            match file.path.as_str() {
                "stable" => assert_eq!(file.totals.additions, 1),
                _ => assert!(file.totals.additions as usize <= LINES),
            }

            assert!(file.totals.deletions <= 2);
            assert_eq!(file.totals.binary_files, 0);
        }
    }
}
