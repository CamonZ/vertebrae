//! What could be wrong with a branch, as its review keeps it: what a
//! repeated report does, who may close a finding, and where its code is now.
//!
//! A finding is known by its source and the key that source gave it, so a
//! rerun never duplicates one. Its status is stored. Where it is follows
//! from the code and is worked out on every read.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use vertebrae_worktree_changes::chunks::ChangeChunk;
use vertebrae_worktree_changes::files::relative;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    Behaviour,
    MissingTest,
    Design,
    Other,
}

/// Ordered with the worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    High,
    Medium,
    Low,
}

/// 1-based, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct FindingLines {
    pub start: u32,
    pub end: u32,
}

/// A finding as its source words it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(deny_unknown_fields)]
pub struct FindingInput {
    /// The source's own name for the problem: the same one on every run.
    pub key: String,
    pub kind: FindingKind,
    pub severity: FindingSeverity,
    pub title: String,
    pub problem: String,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub suggested_fix: Option<String>,
    /// What shows it: a command and its result, a rule ID or a `vtb://` link.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub evidence: Option<String>,
    /// The file it is in, with `lines`; neither when it is about the whole
    /// change.
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub path: Option<String>,
    #[serde(default)]
    #[cfg_attr(feature = "specta", specta(optional))]
    pub lines: Option<FindingLines>,
}

/// Read a report's findings. Fails on the first bad one, naming it by its
/// key, or by its position when it has none.
pub fn read_findings(findings: Vec<Value>) -> Result<Vec<FindingInput>, String> {
    let mut keys = HashSet::new();

    findings
        .into_iter()
        .enumerate()
        .map(|(position, finding)| {
            let name = match finding.get("key").and_then(Value::as_str) {
                Some(key) if !key.trim().is_empty() => named(key),
                _ => format!("Finding {}", position + 1),
            };
            let mut read: FindingInput =
                serde_json::from_value(finding).map_err(|error| format!("{name}: {error}"))?;
            if let Some(problem) = read.problem_with_itself() {
                return Err(format!("{name}: {problem}"));
            }
            if let Some(path) = &mut read.path {
                // As the chunks name it.
                *path = relative(path).map_err(|error| format!("{name}: {error}"))?;
            }
            if !keys.insert(read.key.clone()) {
                return Err(format!("{name}: this key is in the report twice"));
            }

            Ok(read)
        })
        .collect()
}

fn named(key: &str) -> String {
    format!("Finding \"{key}\"")
}

impl FindingInput {
    fn problem_with_itself(&self) -> Option<&'static str> {
        if self.key.trim().is_empty() {
            return Some("a finding needs a key");
        }
        if self.title.trim().is_empty() || self.problem.trim().is_empty() {
            return Some("a finding needs a title and a problem");
        }
        match (&self.path, self.lines) {
            (None, None) => None,
            (Some(_), Some(FindingLines { start, end })) if start == 0 || end < start => {
                Some("its lines are not a range")
            }
            (Some(_), Some(_)) => None,
            _ => Some("name both the path and the lines, or neither"),
        }
    }

    /// Where it is in the revision with these `chunks`, whose file at its
    /// path reads `text`. Fails, naming the finding, when it is nowhere.
    pub fn anchored(
        self,
        chunks: &[ChangeChunk],
        text: Option<&str>,
    ) -> Result<AnchoredFinding, String> {
        let anchor = match (&self.path, self.lines) {
            (Some(path), Some(lines)) => Some(
                FindingAnchor::of(path, lines, chunks, text)
                    .map_err(|problem| format!("{}: {problem}", named(&self.key)))?,
            ),
            _ => None,
        };

        Ok(AnchoredFinding {
            reported: self,
            anchor,
        })
    }
}

/// The code a finding is on, as it was when last reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct FindingAnchor {
    pub path: String,
    /// The line it sits on: the first of its lines that has text, one the
    /// branch changes if there is any.
    pub line: u32,
    /// What that line reads.
    pub code: String,
    /// The chunk that shows the line; `None` for code outside the diff.
    pub chunk: Option<AnchoredChunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct AnchoredChunk {
    pub fingerprint: String,
    /// Its enclosing declarations; empty when it is in none.
    pub scope: String,
    /// Which of the file's chunks with this content it was, from 0.
    pub nth: u32,
    /// How far down the chunk the line is.
    pub offset: u32,
}

/// The file's chunks that show lines of it, each with the first and last.
fn shown<'a>(
    chunks: &'a [ChangeChunk],
    path: &'a str,
) -> impl Iterator<Item = (&'a ChangeChunk, u32, u32)> + Clone {
    chunks
        .iter()
        .filter(move |chunk| chunk.path == path)
        .filter_map(|chunk| chunk.lines.map(|lines| (chunk, lines.start, lines.end)))
}

/// `text`'s lines from `start` to `end`, numbered.
fn numbered(text: &str, start: u32, end: u32) -> impl Iterator<Item = (u32, &str)> {
    (1..)
        .zip(text.lines())
        .skip_while(move |(line, _)| *line < start)
        .take_while(move |(line, _)| *line <= end)
}

/// The line reading `code` from `start` to `end` that is nearest to `near`.
fn copy_of(code: &str, text: &str, (start, end): (u32, u32), near: u32) -> Option<u32> {
    if code.trim().is_empty() {
        return None;
    }

    numbered(text, start, end)
        .filter(|(_, read)| *read == code)
        .map(|(line, _)| line)
        .min_by_key(|line| line.abs_diff(near))
}

impl FindingAnchor {
    fn of(
        path: &str,
        FindingLines { start, end }: FindingLines,
        chunks: &[ChangeChunk],
        text: Option<&str>,
    ) -> Result<Self, String> {
        let text = text.ok_or_else(|| format!("{path} is not a text file of this revision"))?;
        let total = text.lines().count();
        if usize::try_from(end).map_or(true, |end| end > total) {
            return Err(format!(
                "lines {start}–{end} are outside {path}, which has {total}"
            ));
        }
        let holding = |line: u32| {
            shown(chunks, path).find(|(_, first, last)| (*first..=*last).contains(&line))
        };
        let written = || numbered(text, start, end).filter(|(_, code)| !code.trim().is_empty());
        let (line, code) = written()
            .find(|(line, _)| holding(*line).is_some())
            .or_else(|| written().next())
            .unwrap_or((start, ""));
        let chunk = holding(line).map(|(chunk, first, _)| {
            let before = shown(chunks, path)
                .take_while(|(other, ..)| !std::ptr::eq(*other, chunk))
                .filter(|(other, ..)| other.fingerprint == chunk.fingerprint)
                .count();

            AnchoredChunk {
                fingerprint: chunk.fingerprint.clone(),
                scope: chunk.scope.clone(),
                nth: u32::try_from(before).unwrap_or(u32::MAX),
                offset: line - first,
            }
        });

        Ok(Self {
            path: path.to_owned(),
            line,
            code: code.to_owned(),
            chunk,
        })
    }

    /// Whether both are on code with the same content.
    fn same_code(&self, other: &Self) -> bool {
        self.path == other.path
            && match (&self.chunk, &other.chunk) {
                (Some(own), Some(other)) => own.fingerprint == other.fingerprint,
                (None, None) => self.code == other.code,
                _ => false,
            }
    }

    /// Where it is in the revision with these `chunks`, whose file at its
    /// path reads `text`; `None` when that file is gone.
    fn placed(&self, chunks: &[ChangeChunk], text: Option<&str>) -> FindingPlacement {
        let text = text.unwrap_or_default();
        let Some(own) = &self.chunk else {
            return match copy_of(&self.code, text, (1, u32::MAX), self.line) {
                Some(line) => FindingPlacement::InPlace { line },
                None => FindingPlacement::Gone,
            };
        };
        let shown = shown(chunks, &self.path);
        let down = |first: u32, last: u32| first.saturating_add(own.offset).min(last);

        let same = shown
            .clone()
            .filter(|(chunk, ..)| chunk.fingerprint == own.fingerprint);
        let nth = usize::try_from(own.nth).unwrap_or(usize::MAX);
        if let Some((_, first, last)) = same.clone().nth(nth).or_else(|| same.last()) {
            let near = down(first, last);
            let line = copy_of(&self.code, text, (first, last), near).unwrap_or(near);
            return FindingPlacement::InPlace { line };
        }

        let in_scope = |chunk: &ChangeChunk| !own.scope.is_empty() && chunk.scope == own.scope;
        shown
            .clone()
            .filter_map(|(chunk, first, last)| {
                let line = copy_of(&self.code, text, (first, last), self.line)?;
                Some((!in_scope(chunk), line.abs_diff(self.line), line))
            })
            .min()
            .map(|(.., line)| line)
            .or_else(|| {
                shown
                    .clone()
                    .find(|(chunk, ..)| in_scope(chunk))
                    .map(|(_, first, last)| down(first, last))
            })
            .map_or(FindingPlacement::Gone, |line| FindingPlacement::Changed {
                line,
            })
    }
}

/// A finding with the code it is on; none when it is about the whole change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchoredFinding {
    pub reported: FindingInput,
    pub anchor: Option<FindingAnchor>,
}

/// Where a finding is in a revision. `line` is in the file at its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingPlacement {
    WholeChange,
    InPlace {
        line: u32,
    },
    /// The code around it was edited since it was reported.
    Changed {
        line: u32,
    },
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingStatus {
    Open,
    Fixed {
        by: String,
        note: Option<String>,
    },
    /// Only a person dismisses.
    Dismissed {
        by: String,
        reason: String,
    },
    /// Its source's latest complete report no longer has it.
    Withdrawn,
}

impl FindingStatus {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Fixed { .. } => "fixed",
            Self::Dismissed { .. } => "dismissed",
            Self::Withdrawn => "withdrawn",
        }
    }
}

/// A finding a review keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Finding {
    pub id: String,
    pub source: String,
    /// The run that last reported it, when the source named one.
    pub run: Option<String>,
    /// The revision it was last reported on, which is kept meanwhile.
    pub revision_id: String,
    pub reported_at: String,
    pub reported: FindingInput,
    /// `None` when it is about the whole change.
    pub anchor: Option<FindingAnchor>,
    pub status: FindingStatus,
}

/// All a source has to say about one revision, or part of it.
#[derive(Debug, Clone)]
pub struct FindingReport {
    pub source: String,
    pub run: Option<String>,
    pub revision_id: String,
    pub reported_at: String,
    /// Nothing is left out: the source's open findings that are not here are
    /// withdrawn.
    pub complete: bool,
    pub findings: Vec<AnchoredFinding>,
}

/// What a report did, by the findings' keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ReportedFindings {
    pub created: Vec<String>,
    pub updated: Vec<String>,
    pub reopened: Vec<String>,
    pub kept_dismissed: Vec<String>,
    pub withdrawn: Vec<String>,
}

impl FindingReport {
    /// The findings this report makes or changes, and what it did to each.
    /// `known` may hold other sources' findings, which it never touches.
    pub fn apply(
        self,
        known: Vec<Finding>,
        new_id: impl Fn() -> String,
    ) -> (Vec<Finding>, ReportedFindings) {
        let mut outcome = ReportedFindings::default();
        let mut left: Vec<Finding> = known
            .into_iter()
            .filter(|finding| finding.source == self.source)
            .collect();
        let mut changed = Vec::with_capacity(self.findings.len());

        for AnchoredFinding { reported, anchor } in self.findings {
            let key = reported.key.clone();
            let before = left
                .iter()
                .position(|finding| finding.reported.key == key)
                .map(|at| left.remove(at));
            let (id, status) = match before {
                Some(before) => {
                    let (status, keys) = before.reported_again(anchor.as_ref(), &mut outcome);
                    keys.push(key);
                    (before.id, status)
                }
                None => {
                    outcome.created.push(key);
                    (new_id(), FindingStatus::Open)
                }
            };
            changed.push(Finding {
                id,
                source: self.source.clone(),
                run: self.run.clone(),
                revision_id: self.revision_id.clone(),
                reported_at: self.reported_at.clone(),
                reported,
                anchor,
                status,
            });
        }

        if self.complete {
            for finding in left {
                if finding.status == FindingStatus::Open {
                    outcome.withdrawn.push(finding.reported.key.clone());
                    changed.push(Finding {
                        status: FindingStatus::Withdrawn,
                        ..finding
                    });
                }
            }
        }

        (changed, outcome)
    }
}

impl Finding {
    /// Its status once its source reports it again on the code at `anchor`,
    /// and which of the outcomes that is.
    fn reported_again<'a>(
        &self,
        anchor: Option<&FindingAnchor>,
        outcome: &'a mut ReportedFindings,
    ) -> (FindingStatus, &'a mut Vec<String>) {
        let unchanged = match (&self.anchor, anchor) {
            (Some(before), Some(now)) => before.same_code(now),
            (None, None) => true,
            _ => false,
        };
        match &self.status {
            FindingStatus::Open => (FindingStatus::Open, &mut outcome.updated),
            // A person's dismissal holds until the code it was about changes.
            FindingStatus::Dismissed { .. } if unchanged => {
                (self.status.clone(), &mut outcome.kept_dismissed)
            }
            FindingStatus::Dismissed { .. }
            | FindingStatus::Fixed { .. }
            | FindingStatus::Withdrawn => (FindingStatus::Open, &mut outcome.reopened),
        }
    }

    /// A person says it does not apply. False when it is not open.
    pub fn dismiss(&mut self, by: &str, reason: &str) -> bool {
        self.close(FindingStatus::Dismissed {
            by: by.to_owned(),
            reason: reason.to_owned(),
        })
    }

    /// `by` says it is fixed. False when it is not open: a person's
    /// dismissal stays.
    pub fn fix(&mut self, by: &str, note: Option<String>) -> bool {
        self.close(FindingStatus::Fixed {
            by: by.to_owned(),
            note,
        })
    }

    pub fn reopen(&mut self) {
        self.status = FindingStatus::Open;
    }

    fn close(&mut self, status: FindingStatus) -> bool {
        let open = self.status == FindingStatus::Open;
        if open {
            self.status = status;
        }

        open
    }

    /// Where it is in the revision with these `chunks`, whose file at its
    /// path reads `text`; `None` when that file is gone.
    pub fn placed(&self, chunks: &[ChangeChunk], text: Option<&str>) -> FindingPlacement {
        self.anchor
            .as_ref()
            .map_or(FindingPlacement::WholeChange, |anchor| {
                anchor.placed(chunks, text)
            })
    }
}

#[cfg(test)]
mod tests;
