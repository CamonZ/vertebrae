//! What `split_changes` and `score` return to scripts, converted to Rhai
//! values through serde: never file contents or raw head probabilities, and
//! hunk text only when a split asks for byte-bounded patches.

use rhai::Dynamic;
use serde::Serialize;
use vertebrae_code_scoring::catalog::ConfidenceBand;
use vertebrae_syntax::semantic::LineSpan;
use vertebrae_worktree_changes::comparison::{ComparisonSnapshot, WorktreeChange};
use vertebrae_worktree_changes::excerpt;
use vertebrae_worktree_changes::findings::Finding;
use vertebrae_worktree_changes::patch::FileStatus;
use vertebrae_worktree_changes::scores::{Document, UnitRef};
use vertebrae_worktree_changes::units::{ScoringUnit, UnitScope};

use crate::script_worker::HostError;

pub(super) const PREAMBLE: &str = "These findings are fast heuristics from a local code classifier, not review verdicts. \
Verify each one against the surrounding code before acting, and drop it when the code does not bear it out; \
none is a mandatory edit.";

#[derive(Serialize)]
pub(super) struct Split<'a> {
    base: &'a str,
    target: &'a str,
    working_tree: bool,
    files: Vec<FileUnits<'a>>,
}

impl<'a> Split<'a> {
    pub(super) fn new(comparison: &'a ComparisonSnapshot, files: Vec<FileUnits<'a>>) -> Self {
        Self {
            base: &comparison.base_commit,
            target: &comparison.target_commit,
            working_tree: comparison.working_tree,
            files,
        }
    }
}

#[derive(Serialize)]
pub(super) struct FileUnits<'a> {
    path: &'a str,
    old_path: Option<&'a str>,
    status: FileStatus,
    #[serde(flatten)]
    cut: Cut,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Cut {
    Units {
        units: Vec<UnitValue>,
    },
    Failed {
        units: [UnitValue; 0],
        error: String,
    },
}

pub(super) struct Patches<'a> {
    pub(super) max_bytes: usize,
    pub(super) scores: Option<&'a Document>,
}

impl<'a> FileUnits<'a> {
    pub(super) fn new(
        change: &'a WorktreeChange,
        cut: Result<Vec<ScoringUnit>, String>,
        patches: Option<&Patches>,
    ) -> Self {
        let cut = match cut {
            Ok(units) => Cut::Units {
                units: unit_values(&change.path, units, patches),
            },
            Err(error) => Cut::Failed { units: [], error },
        };

        Self {
            path: &change.path,
            old_path: change.old_path.as_deref(),
            status: change.status,
            cut,
        }
    }
}

#[derive(Serialize)]
struct UnitValue {
    #[serde(flatten)]
    scope: UnitScope,
    lines: LineSpan,
    key: String,
    declarations: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    #[serde(flatten)]
    patch: Option<PatchValue>,
}

#[derive(Serialize)]
struct PatchValue {
    patch: String,
    cut_short: bool,
    hints: Option<String>,
}

fn unit_values(path: &str, units: Vec<ScoringUnit>, patches: Option<&Patches>) -> Vec<UnitValue> {
    let keyed: Vec<(String, ScoringUnit)> = units
        .into_iter()
        .map(|unit| (unit.job.key(), unit))
        .collect();

    let refs: Vec<UnitRef> = match patches {
        Some(_) => keyed
            .iter()
            .map(|(key, unit)| UnitRef {
                path: path.to_owned(),
                scope: unit.scope.clone(),
                lines: unit.lines,
                key: key.clone(),
            })
            .collect(),
        None => Vec::new(),
    };

    keyed
        .into_iter()
        .map(|(key, unit)| UnitValue {
            patch: patches.and_then(|patches| patch_value(path, &unit, patches, &refs)),
            key,
            declarations: unit.declarations.iter().map(ToString::to_string).collect(),
            scope: unit.scope,
            lines: unit.lines,
            fingerprint: unit.fingerprint,
        })
        .collect()
}

fn patch_value(
    path: &str,
    unit: &ScoringUnit,
    patches: &Patches,
    refs: &[UnitRef],
) -> Option<PatchValue> {
    let UnitScope::Hunk { id } = &unit.scope else {
        return None;
    };
    let (patch, cut_short) = excerpt::cut(unit.patch.as_deref()?, patches.max_bytes);

    Some(PatchValue {
        patch: patch.to_owned(),
        cut_short,
        hints: patches
            .scores
            .and_then(|scores| scores.hints_among(refs, path, id)),
    })
}

#[derive(Serialize)]
pub(super) struct Report<'a> {
    ticket: vertebrae_core::TaskId,
    complete: bool,
    preamble: &'static str,
    findings: Vec<FindingValue<'a>>,
    omitted: usize,
}

impl<'a> Report<'a> {
    pub(super) fn new(
        ticket: vertebrae_core::TaskId,
        complete: bool,
        found: &'a [Finding<'a>],
        limit: usize,
        has_lines: impl Fn(&str) -> bool,
    ) -> Self {
        let findings: Vec<FindingValue> = found
            .iter()
            .take(limit)
            .map(|finding| FindingValue::new(finding, has_lines(&finding.unit.path)))
            .collect();

        Self {
            ticket,
            complete,
            preamble: PREAMBLE,
            omitted: found.len() - findings.len(),
            findings,
        }
    }
}

#[derive(Serialize)]
struct FindingValue<'a> {
    key: &'a str,
    path: &'a str,
    #[serde(flatten)]
    scope: &'a UnitScope,
    /// `None` for a file the branch deletes or empties.
    lines: Option<LineSpan>,
    unit_key: &'a str,
    signal: SignalValue,
    meaning: &'static str,
    verify: &'static [&'static str],
    guidance: &'static str,
}

#[derive(Serialize)]
struct SignalValue {
    id: &'static str,
    head: &'static str,
    label: &'static str,
    confidence: f64,
    band: ConfidenceBand,
}

impl<'a> FindingValue<'a> {
    fn new(finding: &'a Finding<'a>, has_lines: bool) -> Self {
        let unit = finding.unit;
        let signal = &finding.signal;

        Self {
            key: &finding.key,
            path: &unit.path,
            scope: &unit.scope,
            lines: has_lines.then_some(unit.lines),
            unit_key: &unit.key,
            signal: SignalValue {
                id: signal.probe,
                head: signal.head,
                label: finding.probe.label,
                confidence: rounded(signal.confidence),
                band: signal.band,
            },
            meaning: finding.probe.meaning,
            verify: finding.review.verify,
            guidance: finding.review.guidance,
        }
    }
}

pub(super) fn to_dynamic(value: impl Serialize) -> Result<Dynamic, HostError> {
    rhai::serde::to_dynamic(value)
        .map_err(|error| HostError::invalid(format!("Could not return the result: {error}")))
}

fn rounded(confidence: f32) -> f64 {
    (f64::from(confidence) * 100.0).round() / 100.0
}
