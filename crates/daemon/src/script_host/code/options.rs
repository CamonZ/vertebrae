//! The options maps `split_changes` and `score` accept, validated into
//! typed values before any read.

use std::fmt;
use std::path::{Path, PathBuf};

use rhai::{Dynamic, FLOAT, INT, Map};
use vertebrae_code_scoring::catalog::BANDS;
use vertebrae_worktree_changes::comparison::{ComparisonEndpoint, ComparisonRequest};

use super::super::{bool_argument, id_text, map_argument, string_argument};
use crate::script_worker::HostError;

const SPLIT_KEYS: &[&str] = &[
    "worktree",
    "ticket",
    "base",
    "paths",
    "include_patches",
    "max_patch_bytes",
];
const SCORE_KEYS: &[&str] = &[
    "worktree",
    "ticket",
    "base",
    "paths",
    "min_confidence",
    "limit",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TicketRef {
    Id(vertebrae_core::TaskId),
    Short(String),
}

impl fmt::Display for TicketRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Id(id) => write!(f, "{id}"),
            Self::Short(prefix) => f.write_str(prefix),
        }
    }
}

/// The worktree whose whole branch is read, and which of its paths.
#[derive(Debug)]
pub(super) struct Worktree {
    /// The canonical worktree root.
    pub(super) root: PathBuf,
    pub(super) ticket: Option<TicketRef>,
    /// The ref the branch is read against; the default branch when absent.
    pub(super) base: Option<String>,
    /// Every path when empty.
    pub(super) paths: Vec<PathPrefix>,
}

impl Worktree {
    fn from_map(working_dir: &Path, options: Map, accepted: &[&str]) -> Result<Self, HostError> {
        let mut root = working_dir.to_path_buf();
        let mut ticket = None;
        let mut base = None;
        let mut paths = Vec::new();

        for (key, value) in options {
            match key.as_str() {
                "worktree" => root = working_dir.join(text(value, "worktree")?),
                "ticket" => ticket = Some(ticket_ref(text(value, "ticket")?)?),
                "base" => base = Some(text(value, "base")?),
                "paths" => paths = path_prefixes(value)?,
                other => {
                    return Err(HostError::invalid(format!(
                        "Unknown code option {other:?}; accepted keys are {}",
                        accepted.join(", ")
                    )));
                }
            }
        }

        Ok(Self {
            root: canonical_root(&root)?,
            ticket,
            base,
            paths,
        })
    }

    /// The comparison the GUI scores for a whole branch: the working tree
    /// against its merge base with `base`.
    pub(super) fn comparison(&self) -> ComparisonRequest {
        ComparisonRequest {
            base: self.base.clone().map(ComparisonEndpoint::Ref),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: true,
        }
    }

    pub(super) fn keeps(&self, path: &str) -> bool {
        self.paths.is_empty() || self.paths.iter().any(|prefix| prefix.contains(path))
    }
}

#[derive(Debug)]
pub(super) struct SplitOptions {
    pub(super) worktree: Worktree,
    pub(super) patches: Option<PatchBudget>,
}

impl SplitOptions {
    pub(super) fn parse(working_dir: &Path, options: Dynamic) -> Result<Self, HostError> {
        let mut options = map_argument(options, "Code options")?;

        let include_patches = options
            .remove("include_patches")
            .map(|value| bool_argument(value, "include_patches"))
            .transpose()?
            .unwrap_or(false);
        let budget = options
            .remove("max_patch_bytes")
            .map(PatchBudget::try_from)
            .transpose()?;

        let patches = match (include_patches, budget) {
            (true, budget) => Some(budget.unwrap_or_default()),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(HostError::invalid(
                    "max_patch_bytes needs include_patches: true",
                ));
            }
        };

        Ok(Self {
            worktree: Worktree::from_map(working_dir, options, SPLIT_KEYS)?,
            patches,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PatchBudget(usize);

impl PatchBudget {
    const DEFAULT: usize = 8_000;
    const MAX: usize = 64 * 1024;

    pub(super) fn get(self) -> usize {
        self.0
    }
}

impl Default for PatchBudget {
    fn default() -> Self {
        Self(Self::DEFAULT)
    }
}

impl TryFrom<Dynamic> for PatchBudget {
    type Error = HostError;

    fn try_from(value: Dynamic) -> Result<Self, HostError> {
        let type_name = value.type_name();
        let number: INT = value.as_int().map_err(|_| {
            HostError::invalid(format!(
                "max_patch_bytes must be an integer, got {type_name}"
            ))
        })?;

        usize::try_from(number)
            .ok()
            .filter(|bytes| (1..=Self::MAX).contains(bytes))
            .map(Self)
            .ok_or_else(|| {
                HostError::invalid(format!(
                    "max_patch_bytes must be between 1 and {}, got {number}",
                    Self::MAX
                ))
            })
    }
}

#[derive(Debug)]
pub(super) struct ScoreOptions {
    pub(super) worktree: Worktree,
    pub(super) min_confidence: Confidence,
    pub(super) limit: FindingLimit,
}

impl ScoreOptions {
    pub(super) fn parse(working_dir: &Path, options: Dynamic) -> Result<Self, HostError> {
        let mut options = map_argument(options, "Code options")?;

        let min_confidence = options
            .remove("min_confidence")
            .map(Confidence::try_from)
            .transpose()?
            .unwrap_or_default();
        let limit = options
            .remove("limit")
            .map(FindingLimit::try_from)
            .transpose()?
            .unwrap_or_default();

        Ok(Self {
            worktree: Worktree::from_map(working_dir, options, SCORE_KEYS)?,
            min_confidence,
            limit,
        })
    }
}

/// The lowest signal confidence returned, from 0 to 1.
#[derive(Debug, Clone, Copy)]
pub(super) struct Confidence(f32);

impl Confidence {
    pub(super) fn get(self) -> f32 {
        self.0
    }
}

impl Default for Confidence {
    fn default() -> Self {
        Self(BANDS.fires_at)
    }
}

impl TryFrom<Dynamic> for Confidence {
    type Error = HostError;

    fn try_from(value: Dynamic) -> Result<Self, HostError> {
        let type_name = value.type_name();
        let number = value
            .as_float()
            .or_else(|_| value.as_int().map(|int| int as FLOAT))
            .map_err(|_| {
                HostError::invalid(format!("min_confidence must be a number, got {type_name}"))
            })?;

        if !(0.0..=1.0).contains(&number) {
            return Err(HostError::invalid(format!(
                "min_confidence must be between 0 and 1, got {number}"
            )));
        }

        Ok(Self(number as f32))
    }
}

/// The most findings returned.
#[derive(Debug, Clone, Copy)]
pub(super) struct FindingLimit(usize);

impl FindingLimit {
    const DEFAULT: usize = 20;
    const MAX: usize = 200;

    pub(super) fn get(self) -> usize {
        self.0
    }
}

impl Default for FindingLimit {
    fn default() -> Self {
        Self(Self::DEFAULT)
    }
}

impl TryFrom<Dynamic> for FindingLimit {
    type Error = HostError;

    fn try_from(value: Dynamic) -> Result<Self, HostError> {
        let type_name = value.type_name();
        let number: INT = value.as_int().map_err(|_| {
            HostError::invalid(format!("limit must be an integer, got {type_name}"))
        })?;

        usize::try_from(number)
            .ok()
            .filter(|limit| (1..=Self::MAX).contains(limit))
            .map(Self)
            .ok_or_else(|| {
                HostError::invalid(format!(
                    "limit must be between 1 and {}, got {number}",
                    Self::MAX
                ))
            })
    }
}

/// A repository-relative path or directory, such as `crates/daemon`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PathPrefix(String);

impl PathPrefix {
    /// Whether `path` is this path or lies under it.
    fn contains(&self, path: &str) -> bool {
        path.strip_prefix(self.0.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

impl TryFrom<Dynamic> for PathPrefix {
    type Error = HostError;

    fn try_from(value: Dynamic) -> Result<Self, HostError> {
        let raw = text(value, "Each path")?;
        let prefix = raw.trim_end_matches('/');

        let relative = prefix
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."));

        if !relative {
            return Err(HostError::invalid(format!(
                "Each path must be relative to the worktree root, without `.` or `..` segments, got {raw:?}"
            )));
        }

        Ok(Self(prefix.to_owned()))
    }
}

/// Eight hex digits, lowercased: a ticket's short ID.
pub(super) fn short_id(text: &str) -> Option<String> {
    (text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

fn ticket_ref(text: String) -> Result<TicketRef, HostError> {
    match short_id(&text) {
        Some(short) => Ok(TicketRef::Short(short)),
        None => id_text(text, "ticket").map(TicketRef::Id),
    }
}

fn canonical_root(path: &Path) -> Result<PathBuf, HostError> {
    let canonical = path.canonicalize().map_err(|error| {
        HostError::invalid(format!(
            "Worktree {} is unavailable: {error}",
            path.display()
        ))
    })?;

    if !canonical.is_dir() {
        return Err(HostError::invalid(format!(
            "Worktree {} is not a directory",
            canonical.display()
        )));
    }

    Ok(canonical)
}

fn text(value: Dynamic, what: &str) -> Result<String, HostError> {
    let text = string_argument(value, what)?;

    if text.trim().is_empty() || text.contains('\0') {
        return Err(HostError::invalid(format!(
            "{what} must be a non-blank string without NUL bytes"
        )));
    }

    Ok(text)
}

fn path_prefixes(value: Dynamic) -> Result<Vec<PathPrefix>, HostError> {
    let type_name = value.type_name();

    value
        .try_cast::<rhai::Array>()
        .ok_or_else(|| HostError::invalid(format!("paths must be an array, got {type_name}")))?
        .into_iter()
        .map(PathPrefix::try_from)
        .collect()
}
