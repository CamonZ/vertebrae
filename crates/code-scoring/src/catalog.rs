//! The canonical Probe Catalog: every classifier head the model ships, what
//! each of its probes means, and the rule that turns probabilities into the
//! review signals people see. Probabilities stay raw in [`Scores`]; callers
//! read [`Scores::signals`] instead of re-deriving thresholds or polarity.
mod aposd;
mod descriptors;
mod domain;
mod testing;

use crate::head::{Head, UnitKind};
use crate::Scores;
use serde::Serialize;

/// The code unit a head scores, which is also the scope its signals describe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ProbeScope {
    Block,
    Hunk,
    Diff,
    File,
    Function,
    TestPair,
}

/// Which probability is the concern: a smell fires when its probe is likely;
/// a missing quality fires when the quality its probe detects is unlikely.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Smell,
    MissingQuality,
}

/// How to check and act on a heuristic review signal.
#[derive(Debug, Serialize, specta::Type)]
pub struct Review {
    pub polarity: Polarity,
    /// What a reviewer checks to decide whether the signal is a real issue.
    pub verify: &'static [&'static str],
    /// How to remediate the signal when it is real.
    pub guidance: &'static str,
}

/// One probe (label) of a head. Orientation descriptors have no review: they
/// describe the code rather than flag a concern.
#[derive(Debug, Serialize, specta::Type)]
pub struct Probe {
    pub id: &'static str,
    /// Plain-English name; for a missing quality, it names the absence.
    pub label: &'static str,
    pub meaning: &'static str,
    pub review: Option<Review>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct ProbeHead {
    pub name: &'static str,
    pub scope: ProbeScope,
    pub probes: &'static [Probe],
}

impl ProbeHead {
    pub fn probe(&self, id: &str) -> Option<&'static Probe> {
        self.probes.iter().find(|probe| probe.id == id)
    }
}

/// Confidence that a fired signal is present: the probe's probability for a
/// smell, its complement for a missing quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ConfidenceBand {
    Moderate,
    Strong,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct ConfidenceBands {
    /// A review signal fires at this confidence.
    pub fires_at: f32,
    /// A fired signal is strong from this confidence.
    pub strong_at: f32,
}

pub const BANDS: ConfidenceBands = ConfidenceBands {
    fires_at: 0.5,
    strong_at: 0.8,
};

impl ConfidenceBand {
    fn of(confidence: f32) -> Option<Self> {
        if confidence >= BANDS.strong_at {
            Some(Self::Strong)
        } else if confidence >= BANDS.fires_at {
            Some(Self::Moderate)
        } else {
            None
        }
    }
}

/// A fired heuristic review signal.
#[derive(Clone, Debug, PartialEq, Serialize, specta::Type)]
pub struct Signal {
    pub head: &'static str,
    pub probe: &'static str,
    pub confidence: f32,
    pub band: ConfidenceBand,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct ProbeCatalog {
    pub bands: &'static ConfidenceBands,
    pub heads: &'static [ProbeHead],
}

pub const CATALOG: ProbeCatalog = ProbeCatalog {
    bands: &BANDS,
    heads: HEADS,
};

pub fn head(name: &str) -> Option<&'static ProbeHead> {
    HEADS.iter().find(|head| head.name == name)
}

impl Scores {
    /// The review signals these scores fire, strongest first. Descriptors,
    /// probes the model hides from the UI and unknown probes never fire.
    pub fn signals(&self) -> Vec<Signal> {
        let mut signals: Vec<_> = self
            .heads
            .iter()
            .filter_map(|(name, predictions)| Some((head(name)?, predictions)))
            .flat_map(|(head, predictions)| {
                predictions.iter().filter_map(move |(id, probability)| {
                    if self.ui_hidden_probes.contains(id) {
                        return None;
                    }
                    let probe = head.probe(id)?;
                    let confidence = match probe.review.as_ref()?.polarity {
                        Polarity::Smell => *probability,
                        Polarity::MissingQuality => 1.0 - probability,
                    };
                    Some(Signal {
                        head: head.name,
                        probe: probe.id,
                        confidence,
                        band: ConfidenceBand::of(confidence)?,
                    })
                })
            })
            .collect();
        signals.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
        signals
    }
}

impl Scores {
    /// A hunk's expected importance, from 0 to 1: each importance label's
    /// weight times its probability. `None` when the importance head did
    /// not read these scores.
    pub fn hunk_importance(&self) -> Option<f32> {
        let predictions = self.heads.get(Head::HunkImportance.spec().name)?;

        Some(
            predictions
                .iter()
                .filter_map(|(label, probability)| {
                    let (_, weight) = descriptors::IMPORTANCE_WEIGHTS
                        .iter()
                        .find(|(name, _)| name == label)?;

                    Some(probability * weight)
                })
                .sum(),
        )
    }
}

/// A head's catalog entry: its name and scope come from the model's head
/// registry, so the catalog cannot drift from what the scorer runs.
const fn entry(head: Head, probes: &'static [Probe]) -> ProbeHead {
    let spec = head.spec();
    ProbeHead {
        name: spec.name,
        scope: match spec.kind {
            UnitKind::Block => ProbeScope::Block,
            UnitKind::Hunk => ProbeScope::Hunk,
            UnitKind::Diff => ProbeScope::Diff,
            UnitKind::File => ProbeScope::File,
            UnitKind::Function => ProbeScope::Function,
            UnitKind::TestPair => ProbeScope::TestPair,
        },
        probes,
    }
}

const fn descriptor(id: &'static str, label: &'static str, meaning: &'static str) -> Probe {
    Probe {
        id,
        label,
        meaning,
        review: None,
    }
}

const fn smell(
    id: &'static str,
    label: &'static str,
    meaning: &'static str,
    verify: &'static [&'static str],
    guidance: &'static str,
) -> Probe {
    Probe {
        id,
        label,
        meaning,
        review: Some(Review {
            polarity: Polarity::Smell,
            verify,
            guidance,
        }),
    }
}

const fn missing(
    id: &'static str,
    label: &'static str,
    meaning: &'static str,
    verify: &'static [&'static str],
    guidance: &'static str,
) -> Probe {
    Probe {
        id,
        label,
        meaning,
        review: Some(Review {
            polarity: Polarity::MissingQuality,
            verify,
            guidance,
        }),
    }
}

/// Every head the model ships, in [`Head::ALL`] order.
pub(crate) const HEADS: &[ProbeHead] = &[
    entry(Head::BlockForm, descriptors::FORM),
    entry(Head::BlockSubject, descriptors::SUBJECT),
    entry(Head::BlockFlags, descriptors::BLOCK_FLAGS),
    entry(Head::HunkDoing, descriptors::DOING),
    entry(Head::HunkImportance, descriptors::IMPORTANCE),
    entry(Head::AposdDiff, aposd::DIFF),
    entry(Head::AposdFile, aposd::FILE),
    entry(Head::AposdFn, aposd::FUNCTION),
    entry(Head::TestQuality, testing::FILE),
    entry(Head::ConcurrencyAndActors, domain::CONCURRENCY),
    entry(Head::ResilienceAndObservability, domain::RESILIENCE),
    entry(Head::TypeAndDomain, domain::TYPES),
    entry(Head::ArchitectureAndDdd, domain::ARCHITECTURE),
    entry(Head::DistributedAndOtp, domain::DISTRIBUTED),
    entry(Head::TestCaseQuality, testing::CASE),
    entry(Head::TestPairQuality, testing::PAIR),
];

#[cfg(test)]
mod tests;
