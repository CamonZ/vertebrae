use super::args::builtin_claude_output_styles;
use crate::local_chat::LocalChatPersonalityOption;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
pub(super) fn discover_claude_output_styles(
    working_dir: &Path,
    managed_root: Option<&Path>,
) -> Vec<LocalChatPersonalityOption> {
    let files = output_style_directories(working_dir, managed_root)
        .into_iter()
        .flat_map(|dir| {
            let mut files: Vec<_> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "md"))
                .collect();
            files.sort();
            files
        });
    let mut styles = builtin_claude_output_styles()
        .into_iter()
        .map(|style| (style.id.clone(), style))
        .collect::<BTreeMap<_, _>>();
    for file in files {
        let Ok(contents) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Some(name) = output_style_name(&contents).or_else(|| {
            file.file_stem()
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
