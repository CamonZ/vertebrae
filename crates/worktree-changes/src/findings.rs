//! The review findings a ticket's scored units raise: each fired signal with
//! what the Probe Catalog says it means and how to check it, ranked so the
//! likeliest concerns in the most important hunks come first.
//!
//! Findings are fast heuristics to verify against the surrounding code, not
//! required edits.

use std::collections::HashMap;

use crate::scores::UnitScore;
use crate::units::UnitScope;
use vertebrae_code_scoring::catalog::{self, ConfidenceBand, Probe, Review};
use vertebrae_code_scoring::Signal;
use vertebrae_syntax::semantic::LineSpan;

#[derive(Debug, Clone)]
pub struct Finding<'a> {
    pub unit: &'a UnitScore,
    pub signal: Signal,
    pub probe: &'static Probe,
    pub review: &'static Review,
    /// The expected importance, from 0 to 1, of the most important hunk of
    /// the unit's file that the unit overlaps; 0 when it overlaps none.
    pub importance: f32,
}

/// The signals `units` fire at `min_confidence` or above on paths `keep`
/// accepts: the strongest band first, then the most important hunk, then
/// the likeliest signal.
pub fn findings<'a>(
    units: &'a [UnitScore],
    min_confidence: f32,
    keep: impl Fn(&str) -> bool,
) -> Vec<Finding<'a>> {
    let hunks = hunks_by_path(units);

    let mut findings: Vec<Finding<'a>> = units
        .iter()
        .filter(|unit| keep(&unit.path))
        .flat_map(|unit| {
            let importance = importance(&hunks, unit);

            unit.scores
                .signals()
                .into_iter()
                .filter(|signal| signal.confidence >= min_confidence)
                .filter_map(move |signal| {
                    let probe = catalog::head(signal.head)?.probe(signal.probe)?;

                    Some(Finding {
                        unit,
                        review: probe.review.as_ref()?,
                        probe,
                        signal,
                        importance,
                    })
                })
        })
        .collect();

    findings.sort_by(|a, b| {
        strength(b.signal.band)
            .cmp(&strength(a.signal.band))
            .then(b.importance.total_cmp(&a.importance))
            .then(b.signal.confidence.total_cmp(&a.signal.confidence))
    });

    findings
}

fn strength(band: ConfidenceBand) -> u8 {
    match band {
        ConfidenceBand::Moderate => 0,
        ConfidenceBand::Strong => 1,
    }
}

/// Each file's hunks, as their lines and expected importance.
fn hunks_by_path(units: &[UnitScore]) -> HashMap<&str, Vec<(LineSpan, f32)>> {
    let mut hunks: HashMap<&str, Vec<(LineSpan, f32)>> = HashMap::new();

    for unit in units {
        if let (UnitScope::Hunk { .. }, Some(importance)) =
            (&unit.scope, unit.scores.hunk_importance())
        {
            hunks
                .entry(unit.path.as_str())
                .or_default()
                .push((unit.lines, importance));
        }
    }

    hunks
}

fn importance(hunks: &HashMap<&str, Vec<(LineSpan, f32)>>, unit: &UnitScore) -> f32 {
    hunks
        .get(unit.path.as_str())
        .into_iter()
        .flatten()
        .filter(|(lines, _)| lines.overlaps(unit.lines.start, unit.lines.end))
        .map(|(_, importance)| *importance)
        .fold(0.0, f32::max)
}

#[cfg(test)]
mod tests;
