//! A story's diagrams, and the chapters and code they are linked to.
//!
//! A link is followed through everything that renumbers chapters or moves
//! code. One that leads nowhere is dropped; its diagram stays.

use serde::{Deserialize, Serialize};

/// A playable diagram. `Code` is how its parts name a chunk: by the model's
/// hunk ID, by what survives a rebase, or by its position in a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Diagram<Code> {
    pub title: String,
    /// A flow spec, as written: only the viewer can tell whether it is valid.
    pub source: String,
    pub shows: Shown,
    pub parts: Vec<PartCode<Code>>,
}

/// The chapters a diagram shows, by position in its story.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Shown {
    pub chapter: Option<u32>,
    /// Beats that show another chapter.
    pub beats: Vec<BeatChapter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct BeatChapter {
    pub beat: String,
    pub chapter: u32,
}

/// The code a part of a diagram stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PartCode<Code> {
    pub part: String,
    pub code: Code,
}

impl<Code> Diagram<Code> {
    /// The diagram with its code named another way; parts whose code has no
    /// such name lead nowhere.
    pub fn with_code<Other>(self, name: impl Fn(Code) -> Option<Other>) -> Diagram<Other> {
        let parts = self
            .parts
            .into_iter()
            .filter_map(|PartCode { part, code }| {
                let code = name(code)?;
                Some(PartCode { part, code })
            });

        Diagram {
            title: self.title,
            source: self.source,
            shows: self.shows,
            parts: parts.collect(),
        }
    }

    /// The diagram once its story's chapters have the `numbers` they are given.
    pub fn renumbered(self, numbers: &Numbers) -> Self {
        let Shown { chapter, beats } = self.shows;
        let beats = beats
            .into_iter()
            .filter_map(|BeatChapter { beat, chapter }| {
                let chapter = numbers.of(chapter)?;
                Some(BeatChapter { beat, chapter })
            });

        Self {
            shows: Shown {
                chapter: chapter.and_then(|chapter| numbers.of(chapter)),
                beats: beats.collect(),
            },
            ..self
        }
    }
}

/// The new number of each chapter; `None` for one that is dropped.
pub struct Numbers(Vec<Option<u32>>);

impl Numbers {
    /// Of chapters of which only the `kept` ones stay, in the same order.
    pub fn of_kept(kept: impl IntoIterator<Item = bool>) -> Self {
        let mut next = 0..;
        let number = |kept: bool| kept.then(|| next.next()).flatten();
        Self(kept.into_iter().map(number).collect())
    }

    fn of(&self, chapter: u32) -> Option<u32> {
        *self.0.get(chapter as usize)?
    }
}
