//! A review's story: which chunk is told where, and how far the code has
//! moved since.
//!
//! The model never decides what the reader sees. A story names chunks by
//! what survives a rebase, and [`Story::place`] finds them again in any
//! later revision: every chunk of it lands in exactly one place, whatever
//! the model wrote. Whether the story is stale follows from that and is
//! never stored.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;

use serde::{Deserialize, Serialize};
use vertebrae_worktree_changes::chunks::ChangeChunk;

use super::diagrams::{Diagram, Numbers};
use super::{
    ChapterOutline, NewChapter, PlacedRef, ReviewStoryAmendment, ReviewStoryDraft, StoryHunk,
    StoryOutline, ToldHunk,
};

/// A review's story as kept, told of the chunks of one revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Story {
    /// What the change does, in a few words. Blank when the model gave none.
    pub title: String,
    pub explanation: String,
    pub chapters: Vec<StoryChapter>,
    /// What nobody has shown to work. None in stories from before it was asked.
    #[serde(default)]
    pub unverified: Vec<String>,
    #[serde(default)]
    pub diagrams: Vec<Diagram<ChunkName>>,
}

/// A chunk by what survives a rebase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkName {
    pub path: String,
    pub fingerprint: String,
    pub scope: String,
}

impl ChunkName {
    fn of(chunk: &ChangeChunk) -> Self {
        Self {
            path: chunk.path.clone(),
            fingerprint: chunk.fingerprint.clone(),
            scope: chunk.scope.clone(),
        }
    }

    fn is(&self, path: &str, fingerprint: &str, scope: &str) -> bool {
        self.path == path && self.fingerprint == fingerprint && self.scope == scope
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoryChapter {
    pub title: String,
    pub summary: String,
    pub chunks: Vec<ToldChunk>,
}

/// A chunk by what survives a rebase, and why it is where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToldChunk {
    pub path: String,
    pub fingerprint: String,
    pub scope: String,
    pub why: String,
    /// The reason is of older code: the model gave no new one when asked.
    #[serde(default)]
    pub outdated: bool,
}

/// A story over a revision's chunks, each named by its position there and in
/// exactly one of `chapters`, `left_out` and `new`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Placement {
    /// Those with a chunk left.
    pub chapters: Vec<PlacedChapter>,
    /// The story was written with these in view and does not tell them.
    pub left_out: Vec<u32>,
    /// Not there when the story was written.
    pub new: Vec<u32>,
    /// How many chunks the story tells that are no longer there.
    pub gone: u32,
    /// Linked to `chapters` by position, with each part's chunk.
    pub diagrams: Vec<Diagram<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacedChapter {
    pub title: String,
    pub summary: String,
    pub chunks: Vec<PlacedChunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct PlacedChunk {
    pub chunk: u32,
    pub why: String,
    /// The declaration has other content than the reason was written for.
    pub changed: bool,
}

/// How far a revision is from its story.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct Staleness {
    pub new: u32,
    pub changed: u32,
    pub gone: u32,
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

impl Placement {
    /// `None` while the story still fits.
    pub fn staleness(&self) -> Option<Staleness> {
        let changed = self
            .chapters
            .iter()
            .flat_map(|chapter| &chapter.chunks)
            .filter(|chunk| chunk.changed)
            .count();
        let found = Staleness {
            new: count(self.new.len()),
            changed: count(changed),
            gone: self.gone,
        };

        (found.new + found.changed + found.gone > 0).then_some(found)
    }
}

/// Positions of chunks not yet placed, by a name several may share.
struct Unplaced<K>(HashMap<K, VecDeque<usize>>);

impl<K: Eq + Hash> Unplaced<K> {
    fn new<'a>(chunks: &'a [ChangeChunk], name: impl Fn(&'a ChangeChunk) -> K) -> Self {
        let mut positions: HashMap<K, VecDeque<usize>> = HashMap::new();
        for (position, chunk) in chunks.iter().enumerate() {
            positions
                .entry(name(chunk))
                .or_default()
                .push_back(position);
        }

        Self(positions)
    }

    /// The first chunk of that name not placed yet, which now is.
    fn take(&mut self, name: &K, placed: &mut [bool]) -> Option<usize> {
        let positions = self.0.get_mut(name)?;
        while let Some(position) = positions.pop_front() {
            if !std::mem::replace(&mut placed[position], true) {
                return Some(position);
            }
        }
        None
    }
}

impl Story {
    /// The story over `now`, written (or last fitted) over `seen`.
    ///
    /// A chunk with the same content is the same chunk, in its own
    /// declaration first when several are alike. What the story left out
    /// comes next, so it is never taken for a changed one. Then a told chunk
    /// that is gone is the one now in its declaration, marked changed.
    pub fn place(&self, seen: &[ChangeChunk], now: &[ChangeChunk]) -> Placement {
        let told: Vec<&ToldChunk> = self.chapters.iter().flat_map(|c| &c.chunks).collect();
        let mut placed = vec![false; now.len()];
        let mut at: Vec<Option<(usize, bool)>> = vec![None; told.len()];

        let mut exact = Unplaced::new(now, |c| {
            (c.path.as_str(), c.fingerprint.as_str(), c.scope.as_str())
        });
        for (chunk, at) in told.iter().zip(&mut at) {
            let name = (
                chunk.path.as_str(),
                chunk.fingerprint.as_str(),
                chunk.scope.as_str(),
            );
            *at = exact.take(&name, &mut placed).map(|p| (p, chunk.outdated));
        }
        let mut alike = Unplaced::new(now, |c| (c.path.as_str(), c.fingerprint.as_str()));
        for (chunk, at) in told.iter().zip(&mut at).filter(|(_, at)| at.is_none()) {
            let name = (chunk.path.as_str(), chunk.fingerprint.as_str());
            *at = alike.take(&name, &mut placed).map(|p| (p, chunk.outdated));
        }

        let left_out = self.left_out(seen, now, &mut placed);

        let mut declared = Unplaced::new(now, |c| (c.path.as_str(), c.scope.as_str()));
        for (chunk, at) in told.iter().zip(&mut at) {
            if at.is_none() && !chunk.scope.is_empty() {
                let name = (chunk.path.as_str(), chunk.scope.as_str());
                *at = declared.take(&name, &mut placed).map(|p| (p, true));
            }
        }

        let gone = count(at.iter().filter(|at| at.is_none()).count());
        let mut each_at = at.iter().copied();
        let mut chapters: Vec<PlacedChapter> = self
            .chapters
            .iter()
            .map(|chapter| PlacedChapter {
                title: chapter.title.clone(),
                summary: chapter.summary.clone(),
                chunks: chapter
                    .chunks
                    .iter()
                    .zip(each_at.by_ref())
                    .filter_map(|(told, at)| {
                        at.map(|(position, changed)| PlacedChunk {
                            chunk: count(position),
                            why: told.why.clone(),
                            changed,
                        })
                    })
                    .collect(),
            })
            .collect();
        let numbers = Numbers::of_kept(chapters.iter().map(|c| !c.chunks.is_empty()));
        chapters.retain(|chapter| !chapter.chunks.is_empty());

        Placement {
            chapters,
            left_out,
            new: positions(&placed),
            gone,
            diagrams: self.placed_diagrams(&told, &at, now, &numbers),
        }
    }

    /// The diagrams linked to the chapters' new `numbers`, with each part's
    /// chunk in `now`, where `at` says each `told` one is. A part may stand
    /// for a chunk the story does not tell.
    fn placed_diagrams(
        &self,
        told: &[&ToldChunk],
        at: &[Option<(usize, bool)>],
        now: &[ChangeChunk],
        numbers: &Numbers,
    ) -> Vec<Diagram<u32>> {
        let now_at = |name: ChunkName| {
            let told = told
                .iter()
                .position(|c| name.is(&c.path, &c.fingerprint, &c.scope));
            let position = match told {
                Some(told) => at[told].map(|(position, _)| position),
                None => now
                    .iter()
                    .position(|c| name.is(&c.path, &c.fingerprint, &c.scope)),
            };
            position.map(count)
        };
        let diagrams = self.diagrams.iter().cloned();
        diagrams
            .map(|d| d.with_code(now_at).renumbered(numbers))
            .collect()
    }

    /// The chunks of `now` that were in `seen` and that the story does not
    /// tell. As many of equal content as it left out then, and no more.
    fn left_out(&self, seen: &[ChangeChunk], now: &[ChangeChunk], placed: &mut [bool]) -> Vec<u32> {
        let mut untold: HashMap<(&str, &str), usize> = HashMap::new();
        for chunk in seen {
            *untold.entry((&chunk.path, &chunk.fingerprint)).or_default() += 1;
        }
        for chunk in self.chapters.iter().flat_map(|chapter| &chapter.chunks) {
            if let Some(left) = untold.get_mut(&(chunk.path.as_str(), chunk.fingerprint.as_str())) {
                *left = left.saturating_sub(1);
            }
        }

        let mut left_out = Vec::new();
        for (position, chunk) in now.iter().enumerate() {
            let Some(left) = untold.get_mut(&(chunk.path.as_str(), chunk.fingerprint.as_str()))
            else {
                continue;
            };
            if *left > 0 && !placed[position] {
                *left -= 1;
                placed[position] = true;
                left_out.push(count(position));
            }
        }
        left_out
    }

    /// The model's draft of `chunks`, named as [`hunk_id`] names them. A
    /// chunk named twice stays where it was named first; names of none, and
    /// chapters left empty, are dropped, and so is what a diagram links to
    /// them.
    pub fn from_draft(draft: ReviewStoryDraft, chunks: &[ChangeChunk]) -> Self {
        let mut ids = Ids::new(0..chunks.len());
        let hunks = Ids::new(0..chunks.len());
        let mut chapters: Vec<StoryChapter> = draft
            .chapters
            .into_iter()
            .map(|chapter| StoryChapter {
                title: chapter.title.trim().to_owned(),
                summary: chapter.summary.trim().to_owned(),
                chunks: chapter
                    .refs
                    .into_iter()
                    .filter_map(|r| Some(told(&chunks[ids.take(&r.hunk)?], &r.why)))
                    .collect(),
            })
            .collect();
        let numbers = Numbers::of_kept(chapters.iter().map(|c| !c.chunks.is_empty()));
        chapters.retain(|chapter| !chapter.chunks.is_empty());
        let unverified = draft.unverified.iter().map(|text| text.trim());
        let diagrams = draft.diagrams.into_iter().map(|diagram| {
            diagram
                .renumbered(&numbers)
                .with_code(|hunk| Some(ChunkName::of(&chunks[*hunks.0.get(&hunk)?])))
        });

        Self {
            title: draft.title.trim().to_owned(),
            explanation: draft.explanation.trim().to_owned(),
            chapters,
            unverified: unverified
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
                .collect(),
            diagrams: diagrams.collect(),
        }
    }
}

fn positions(placed: &[bool]) -> Vec<u32> {
    let left = placed.iter().enumerate().filter(|(_, placed)| !**placed);
    left.map(|(position, _)| count(position)).collect()
}

fn told(chunk: &ChangeChunk, why: &str) -> ToldChunk {
    ToldChunk {
        path: chunk.path.clone(),
        fingerprint: chunk.fingerprint.clone(),
        scope: chunk.scope.clone(),
        why: why.trim().to_owned(),
        outdated: false,
    }
}

/// What the model calls the chunk asked about at `index`.
pub fn hunk_id(index: usize) -> String {
    format!("h{}", index + 1)
}

/// The chunks the model was asked about, each to be taken once.
struct Ids(HashMap<String, usize>);

impl Ids {
    fn new(asked: impl IntoIterator<Item = usize>) -> Self {
        let named = asked.into_iter().enumerate();
        Self(named.map(|(i, chunk)| (hunk_id(i), chunk)).collect())
    }

    fn take(&mut self, id: &str) -> Option<usize> {
        self.0.remove(id)
    }
}

/// Bringing a story up to date with a revision: what is asked of the model,
/// and the story its answer gives.
#[derive(Debug, Clone)]
pub struct Fit {
    story: Story,
    placement: Placement,
}

impl Fit {
    pub fn new(story: Story, placement: Placement) -> Self {
        Self { story, placement }
    }

    fn changed(&self) -> impl Iterator<Item = (usize, &PlacedChunk)> {
        self.placement
            .chapters
            .iter()
            .enumerate()
            .flat_map(|(at, chapter)| chapter.chunks.iter().map(move |chunk| (at, chunk)))
            .filter(|(_, chunk)| chunk.changed)
    }

    /// The chunks to ask the model about: the new, then the changed. Empty
    /// when chunks only went.
    pub fn asked(&self) -> Vec<usize> {
        let changed = self.changed().map(|(_, chunk)| chunk.chunk);
        let new = self.placement.new.iter().copied();
        new.chain(changed).map(|chunk| chunk as usize).collect()
    }

    /// Where each changed chunk is told now, and the reason to replace.
    pub fn told(&self) -> Vec<ToldHunk> {
        self.changed()
            .enumerate()
            .map(|(index, (chapter, chunk))| ToldHunk {
                hunk: hunk_id(self.placement.new.len() + index),
                chapter,
                why: chunk.why.clone(),
            })
            .collect()
    }

    pub fn outline(&self) -> StoryOutline {
        StoryOutline {
            explanation: self.story.explanation.clone(),
            chapters: self
                .placement
                .chapters
                .iter()
                .map(|chapter| ChapterOutline {
                    title: chapter.title.clone(),
                    summary: chapter.summary.clone(),
                })
                .collect(),
        }
    }

    /// The story of `chunks`, the revision it was placed over. A changed
    /// chunk keeps its chapter and takes its new reason; without one it
    /// stays marked. New chunks go at the end of the chapter the model
    /// named. Everything else stays as it was told; diagrams go on showing
    /// the chapters and code they did.
    pub fn apply(self, amendment: ReviewStoryAmendment, chunks: &[ChangeChunk]) -> Story {
        let mut ids = Ids::new(self.asked());
        let mut reasons: HashMap<usize, String> = HashMap::new();
        let mut added: HashMap<usize, Vec<ToldChunk>> = HashMap::new();
        let existing = self.placement.chapters.len();
        let chapters = existing + amendment.chapters.len();
        let new: HashSet<usize> = self.placement.new.iter().map(|&at| at as usize).collect();
        for r in amendment.refs {
            let Some(&chunk) = ids.0.get(&r.hunk) else {
                continue;
            };
            let into = r.chapter as usize;
            if !new.contains(&chunk) {
                if !r.why.trim().is_empty() {
                    reasons.insert(chunk, r.why.trim().to_owned());
                    ids.take(&r.hunk);
                }
            } else if into < chapters {
                added
                    .entry(into)
                    .or_default()
                    .push(told(&chunks[chunk], &r.why));
                ids.take(&r.hunk);
            }
        }

        let diagrams = self.placement.diagrams.into_iter().map(|diagram| {
            diagram.with_code(|chunk| Some(ChunkName::of(chunks.get(chunk as usize)?)))
        });
        let diagrams = diagrams.collect();
        // None of these is empty, so they keep their numbers.
        let kept = self
            .placement
            .chapters
            .into_iter()
            .map(|chapter| retold(chapter, &mut reasons, chunks));
        let fresh = amendment
            .chapters
            .into_iter()
            .map(|NewChapter { title, summary }| StoryChapter {
                title: title.trim().to_owned(),
                summary: summary.trim().to_owned(),
                chunks: Vec::new(),
            });
        let chapters = kept
            .chain(fresh)
            .enumerate()
            .map(|(at, mut chapter)| {
                chapter.chunks.extend(added.remove(&at).unwrap_or_default());
                chapter
            })
            .filter(|chapter| !chapter.chunks.is_empty())
            .collect();

        Story {
            chapters,
            diagrams,
            ..self.story
        }
    }
}

impl Story {
    /// This story of `story_of` as one of `now`, which an edit whose reason is
    /// known made out of `seen`. What it changed keeps its place and its
    /// reason. What it added is told for `reason`, in the chapter of the
    /// nearest change of the same file, or in the last.
    ///
    /// `None` when the story was stale on `seen`: it stays as it is.
    pub fn after_edit(
        self,
        story_of: &[ChangeChunk],
        seen: &[ChangeChunk],
        now: &[ChangeChunk],
        reason: &str,
    ) -> Option<Self> {
        if self.place(story_of, seen).staleness().is_some() {
            return None;
        }
        let mut placement = self.place(story_of, now);
        for chunk in placement.chapters.iter_mut().flat_map(|c| &mut c.chunks) {
            chunk.changed = false;
        }

        let last = count(placement.chapters.len().saturating_sub(1));
        let refs = placement.new.iter().enumerate().map(|(index, &chunk)| {
            let path = &now[chunk as usize].path;
            let near = placement
                .chapters
                .iter()
                .enumerate()
                .flat_map(|(at, chapter)| chapter.chunks.iter().map(move |told| (at, told.chunk)))
                .filter(|(_, told)| now[*told as usize].path == *path)
                .min_by_key(|(_, told)| told.abs_diff(chunk));

            PlacedRef {
                hunk: hunk_id(index),
                chapter: near.map_or(last, |(at, _)| count(at)),
                why: reason.to_owned(),
            }
        });
        let refs: Vec<_> = refs.collect();
        let chapters = placement.chapters.is_empty() && !refs.is_empty();
        let chapters = chapters.then(|| NewChapter {
            title: "Changed in a discussion".to_owned(),
            summary: String::new(),
        });
        let amendment = ReviewStoryAmendment {
            chapters: chapters.into_iter().collect(),
            refs,
        };

        Some(Fit::new(self, placement).apply(amendment, now))
    }
}

/// A placed chapter as told of `chunks`, with new reasons by chunk position.
fn retold(
    chapter: PlacedChapter,
    reasons: &mut HashMap<usize, String>,
    chunks: &[ChangeChunk],
) -> StoryChapter {
    let chunks = chapter.chunks.into_iter().map(|placed| {
        let position = placed.chunk as usize;
        let reason = reasons.remove(&position);
        ToldChunk {
            outdated: placed.changed && reason.is_none(),
            ..told(&chunks[position], reason.as_deref().unwrap_or(&placed.why))
        }
    });

    StoryChapter {
        title: chapter.title,
        summary: chapter.summary,
        chunks: chunks.collect(),
    }
}

/// `asked` of `chunks`, each with its text, as the model reads them.
pub fn hunks(chunks: &[(ChangeChunk, String)], asked: &[usize]) -> Vec<StoryHunk> {
    asked
        .iter()
        .enumerate()
        .map(|(index, &position)| {
            let (chunk, text) = &chunks[position];
            StoryHunk {
                walk_id: None,
                id: hunk_id(index),
                path: chunk.path.clone(),
                scope: chunk.scope.clone(),
                patch: text.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
