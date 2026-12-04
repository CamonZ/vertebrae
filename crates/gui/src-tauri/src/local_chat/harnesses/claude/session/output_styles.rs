//! The output styles a Claude session can use, and which one it gets.

use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use crate::local_chat::harnesses::claude::args::builtin_claude_output_styles;
use crate::local_chat::LocalChatPersonalityOption;

/// Working directories whose styles are remembered at once; the one used
/// longest ago goes first.
const REMEMBERED_WORKING_DIRS: usize = 32;

/// The styles last read for recently used working directories. They are
/// read again when a style file is added, removed or rewritten.
#[derive(Debug, Default)]
pub(super) struct OutputStyleCache {
    /// Least recently used first.
    remembered: Mutex<VecDeque<RememberedStyles>>,
}

#[derive(Debug)]
struct RememberedStyles {
    working_dir: PathBuf,
    managed_root: Option<PathBuf>,
    files: Vec<StyleFile>,
    styles: Vec<LocalChatPersonalityOption>,
}

/// One style file as it was listed: enough to tell it was replaced or
/// edited in place without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StyleFile {
    path: PathBuf,
    name: OsString,
    modified: Option<SystemTime>,
    len: u64,
}

impl OutputStyleCache {
    /// The styles sessions in `working_dir` can use. All filesystem access
    /// happens off the async runtime.
    pub(super) async fn styles(
        self: &std::sync::Arc<Self>,
        working_dir: PathBuf,
        managed_root: Option<PathBuf>,
    ) -> Vec<LocalChatPersonalityOption> {
        let cache = std::sync::Arc::clone(self);
        tokio::task::spawn_blocking(move || cache.read(&working_dir, managed_root.as_deref()))
            .await
            .unwrap_or_else(|_| builtin_claude_output_styles())
    }

    /// Lists the style files, then reads them only when the listing differs
    /// from the remembered one. The cache is not locked while the
    /// filesystem is read.
    fn read(
        &self,
        working_dir: &Path,
        managed_root: Option<&Path>,
    ) -> Vec<LocalChatPersonalityOption> {
        let files = style_files(&output_style_directories(working_dir, managed_root));
        let is_for = |remembered: &RememberedStyles| {
            remembered.working_dir == working_dir
                && remembered.managed_root.as_deref() == managed_root
        };
        let previous = {
            let mut remembered = self.lock();
            let position = remembered.iter().position(is_for);
            position.and_then(|position| remembered.remove(position))
        };
        let styles = match previous {
            Some(previous) if previous.files == files => previous.styles,
            _ => read_styles(&files),
        };
        let mut remembered = self.lock();
        remembered.retain(|other| !is_for(other));
        remembered.push_back(RememberedStyles {
            working_dir: working_dir.to_path_buf(),
            managed_root: managed_root.map(Path::to_path_buf),
            files,
            styles: styles.clone(),
        });
        while remembered.len() > REMEMBERED_WORKING_DIRS {
            remembered.pop_front();
        }
        styles
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<RememberedStyles>> {
        self.remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) fn discover_claude_output_styles(
    working_dir: &Path,
    managed_root: Option<&Path>,
) -> Vec<LocalChatPersonalityOption> {
    read_styles(&style_files(&output_style_directories(
        working_dir,
        managed_root,
    )))
}

/// Every directory that can define an output style for a session in
/// `working_dir`, lowest precedence first.
fn output_style_directories(working_dir: &Path, managed_root: Option<&Path>) -> Vec<PathBuf> {
    let home = dirs::home_dir().map(|home| home.join(".claude/output-styles"));
    let mut ancestors = working_dir
        .ancestors()
        .map(|path| path.join(".claude/output-styles"))
        .collect::<Vec<_>>();
    ancestors.reverse();
    let managed = managed_root.map(|root| root.join("output-styles"));
    home.into_iter().chain(ancestors).chain(managed).collect()
}

/// The `.md` files of `directories`, in the order they take effect: by
/// directory, then by file name.
fn style_files(directories: &[PathBuf]) -> Vec<StyleFile> {
    let mut files = Vec::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        let mut listed: Vec<StyleFile> = entries
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    == Some("md")
            })
            .map(|entry| {
                let metadata = entry.metadata().ok();
                StyleFile {
                    path: entry.path(),
                    name: entry.file_name(),
                    modified: metadata
                        .as_ref()
                        .and_then(|metadata| metadata.modified().ok()),
                    len: metadata.map_or(0, |metadata| metadata.len()),
                }
            })
            .collect();
        listed.sort_by(|left, right| left.name.cmp(&right.name));
        files.extend(listed);
    }
    files
}

fn read_styles(files: &[StyleFile]) -> Vec<LocalChatPersonalityOption> {
    let mut styles = builtin_claude_output_styles()
        .into_iter()
        .map(|style| (style.id.clone(), style))
        .collect::<BTreeMap<_, _>>();
    for file in files {
        let Ok(contents) = std::fs::read_to_string(&file.path) else {
            continue;
        };
        let Some(name) = output_style_name(&contents).or_else(|| {
            file.path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        }) else {
            continue;
        };
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        styles.insert(
            name.clone(),
            LocalChatPersonalityOption {
                id: name.clone(),
                label: name,
                is_default: false,
            },
        );
    }
    styles.into_values().collect()
}

fn output_style_name(contents: &str) -> Option<String> {
    let mut lines = contents.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    for line in lines {
        let line = line.trim();
        if line == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            return Some(value.trim().trim_matches(['\"', '\'']).to_string());
        }
    }
    None
}

pub(super) fn resolve_requested_claude_output_style(
    requested: Option<&str>,
    available: &[LocalChatPersonalityOption],
    is_resume: bool,
) -> (Option<String>, Option<String>) {
    let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) else {
        return (None, None);
    };
    if is_resume {
        return (
            None,
            Some(format!(
                "Claude output style '{}' is session-scoped; the resumed conversation keeps its existing style.",
                safe_style_id(requested)
            )),
        );
    }
    if available.iter().any(|style| style.id == requested) {
        return (Some(requested.to_string()), None);
    }
    (
        None,
        Some(format!(
            "Claude output style '{}' is unavailable in the installed Claude Code configuration; using the provider default.",
            safe_style_id(requested)
        )),
    )
}

fn safe_style_id(value: &str) -> String {
    value
        .chars()
        .flat_map(|character| character.escape_default())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hegel::{generators as gs, TestCase};

    use super::*;

    /**
     * Remembered output styles against the uncached discovery as oracle,
     * over generated histories of style files appearing, disappearing and
     * being rewritten in place (renamed in their frontmatter) in a project's
     * and its parent's style directories, with sessions starting in either
     * and more working directories in use than the cache remembers. Nothing
     * but the filesystem tells the cache a file changed. A session always
     * sees exactly the styles a fresh discovery would find, and the cache
     * never remembers more than its bound.
     */
    #[hegel::test(test_cases = 100)]
    fn remembered_output_styles_match_a_fresh_discovery(tc: TestCase) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let styled = [root.path().to_path_buf(), project.clone()];
        let cache = Arc::new(OutputStyleCache::default());
        let mut revision = 0_usize;

        for _ in 0..tc.draw(gs::integers::<usize>().max_value(30)) {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    // Any of more working directories than the cache holds.
                    let nested =
                        tc.draw(gs::integers::<usize>().max_value(REMEMBERED_WORKING_DIRS + 8));
                    let working_dir = match nested {
                        0 => root.path().to_path_buf(),
                        1 => project.clone(),
                        nested => project.join(format!("nested-{nested}")),
                    };
                    let styles = runtime.block_on(cache.styles(working_dir.clone(), None));
                    assert_eq!(styles, discover_claude_output_styles(&working_dir, None));
                    assert!(cache.lock().len() <= REMEMBERED_WORKING_DIRS);
                }
                change => {
                    let directory = styled[tc.draw(gs::integers::<usize>().max_value(1))]
                        .join(".claude/output-styles");
                    let style = directory.join(format!(
                        "style-{}.md",
                        tc.draw(gs::integers::<u8>().max_value(3))
                    ));
                    if change == 1 && style.exists() {
                        std::fs::remove_file(&style).unwrap();
                    } else {
                        revision += 1;
                        std::fs::create_dir_all(&directory).unwrap();
                        // A longer name each time: a rewrite within one
                        // filesystem timestamp tick still changes the length.
                        let name = "s".repeat(revision);
                        std::fs::write(&style, format!("---\nname: {name}\n---\n")).unwrap();
                    }
                }
            }
        }
    }
}
