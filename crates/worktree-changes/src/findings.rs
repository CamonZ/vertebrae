//! The review findings a ticket's scored units raise: each fired signal with
//! what the Probe Catalog says it means and how to check it, ranked so the
//! likeliest concerns in the most important hunks come first.
//!
//! Findings are fast heuristics to verify against the surrounding code, not
//! required edits.

use std::collections::{HashMap, HashSet};

use crate::scores::UnitScore;
use crate::units::UnitScope;
use vertebrae_code_scoring::catalog::{self, ConfidenceBand, Probe, Review};
use vertebrae_code_scoring::Signal;
use vertebrae_syntax::semantic::LineSpan;

#[derive(Debug, Clone)]
pub struct Finding<'a> {
    pub unit: &'a UnitScore,
    /// Names the finding by its signal, file and function, without lines or
    /// content, so it holds while code around it moves. No other finding of
    /// the same units has it, whatever the filters leave out.
    pub key: String,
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
    let mut keys = HashSet::new();

    let mut findings: Vec<Finding<'a>> = units
        .iter()
        .map(|unit| (unit, keyed_signals(unit, &mut keys)))
        .filter(|(unit, _)| keep(&unit.path))
        .flat_map(|(unit, signals)| {
            let importance = importance(&hunks, unit);

            signals
                .into_iter()
                .filter(|(_, signal)| signal.confidence >= min_confidence)
                .filter_map(move |(key, signal)| {
                    let probe = catalog::head(signal.head)?.probe(signal.probe)?;

                    Some(Finding {
                        unit,
                        key,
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

/// The signals `unit` fires, each with a key not yet in `taken`. Functions
/// of one name in one file are told apart by their order.
fn keyed_signals(unit: &UnitScore, taken: &mut HashSet<String>) -> Vec<(String, Signal)> {
    unit.scores
        .signals()
        .into_iter()
        .map(|signal| {
            let mut key = format!("{}/{}:{}", signal.head, signal.probe, unit.path);
            if !unit.name.is_empty() {
                key = format!("{key}:{}", unit.name);
            }
            let first = key.clone();
            let mut nth = 1;
            while !taken.insert(key.clone()) {
                nth += 1;
                key = format!("{first}#{nth}");
            }

            (key, signal)
        })
        .collect()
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
