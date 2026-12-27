use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use futures::stream::{self, StreamExt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::diagrams::Numbers;
use super::prompt::{
    compose_prompt, compose_schema, preamble, Ask, Brief, ComposePart, ComposeSection, Telling,
};
use super::{
    invalid, Diagram, DraftChapter, NewChapter, ReviewStoryAmendment, ReviewStoryDraft, StoryError,
    StoryHunk, StoryOutline,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub prompt_bytes: usize,
    pub part_hunks: usize,
    pub part_bytes: usize,
    pub most_hunks: usize,
    pub concurrency: usize,
}

pub const LIMITS: Limits = Limits {
    prompt_bytes: 600_000,
    part_hunks: 40,
    part_bytes: 120_000,
    most_hunks: 6_000,
    concurrency: 6,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReviewStoryPhase {
    Writing,
    Reading { done: u32, parts: u32 },
    Composing,
}

/// Generic progress snapshot for a review-story structured model run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryRunProgress<A> {
    pub tools: u32,
    pub activity: A,
}

/// Sink notified when a single structured model run reports progress.
#[derive(Clone)]
pub struct StoryRunProgressSink<A>(Arc<dyn Fn(StoryRunProgress<A>) + Send + Sync>);

impl<A> StoryRunProgressSink<A> {
    pub fn new(report: impl Fn(StoryRunProgress<A>) + Send + Sync + 'static) -> Self {
        Self(Arc::new(report))
    }

    pub fn report(&self, progress: StoryRunProgress<A>) {
        (self.0)(progress);
    }
}

/// Cooperative cancellation token shared across all parts of a review story.
#[derive(Clone, Default)]
pub struct StoryStop(CancellationToken);

impl StoryStop {
    pub fn new(token: CancellationToken) -> Self {
        Self(token)
    }

    pub fn token(&self) -> CancellationToken {
        self.0.clone()
    }

    pub fn is_stopped(&self) -> bool {
        self.0.is_cancelled()
    }

    pub fn stop(&self) {
        self.0.cancel();
    }

    pub async fn stopped(&self) {
        self.0.cancelled().await;
    }
}

/// Outcome error from a single structured model invocation.
#[derive(Debug, Clone)]
pub enum StoryRunFailure {
    Transient(StoryError),
    Final(StoryError),
}

#[derive(Clone)]
pub struct Progress<A> {
    report: Arc<dyn Fn(ReviewStoryPhase, StoryRunProgress<A>) + Send + Sync>,
    tally: Arc<Mutex<Tally<A>>>,
}

struct Tally<A> {
    phase: ReviewStoryPhase,
    tools: Vec<u32>,
    activity: A,
}

impl<A: Clone + Send + Sync + 'static> Progress<A> {
    pub fn new(
        initial_activity: A,
        report: impl Fn(ReviewStoryPhase, StoryRunProgress<A>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            report: Arc::new(report),
            tally: Arc::new(Mutex::new(Tally {
                phase: ReviewStoryPhase::Writing,
                tools: Vec::new(),
                activity: initial_activity,
            })),
        }
    }

    fn update(&self, change: impl FnOnce(&mut Tally<A>)) {
        let (phase, progress) = {
            let mut tally = self.tally.lock().unwrap_or_else(|p| p.into_inner());
            change(&mut tally);
            (
                tally.phase,
                StoryRunProgress {
                    tools: tally.tools.iter().sum(),
                    activity: tally.activity.clone(),
                },
            )
        };
        (self.report)(phase, progress);
    }

    fn enter(&self, phase: ReviewStoryPhase) {
        self.update(|tally| tally.phase = phase);
    }

    fn part_read(&self) {
        self.update(|tally| {
            if let ReviewStoryPhase::Reading { done, .. } = &mut tally.phase {
                *done += 1;
            }
        });
    }

    fn run(&self) -> StoryRunProgressSink<A> {
        let slot = {
            let mut tally = self.tally.lock().unwrap_or_else(|p| p.into_inner());
            tally.tools.push(0);
            tally.tools.len() - 1
        };
        let this = self.clone();
        StoryRunProgressSink::new(move |progress| {
            this.update(|tally| {
                tally.tools[slot] = progress.tools;
                tally.activity = progress.activity;
            });
        })
    }
}

pub struct Question<A> {
    pub prompt: String,
    pub schema: Value,
    pub progress: StoryRunProgressSink<A>,
}

pub struct Asking<'a, A, F> {
    pub brief: Brief<'a>,
    pub limits: Limits,
    pub ask: F,
    pub stop: &'a StoryStop,
    pub progress: Progress<A>,
}

fn stopped() -> StoryError {
    StoryError {
        message: "Run was stopped".to_owned(),
    }
}

const NO_CHAPTER: u32 = u32::MAX;

enum PartOutcome<T> {
    Read(T),
    Unread(StoryError),
    Fatal(StoryError),
}

impl<T> From<Result<T, StoryError>> for PartOutcome<T> {
    fn from(read: Result<T, StoryError>) -> Self {
        match read {
            Ok(answer) => Self::Read(answer),
            Err(error) => Self::Unread(error),
        }
    }
}

trait Answer: DeserializeOwned {
    fn settle(&mut self, _existing: usize) {}
    fn placed(&self, ids: &HashSet<&str>) -> HashSet<String>;
    fn join(&mut self, later: Self, existing: usize);
}

impl Answer for ReviewStoryDraft {
    fn placed(&self, ids: &HashSet<&str>) -> HashSet<String> {
        self.chapters
            .iter()
            .flat_map(|chapter| &chapter.refs)
            .filter(|r| ids.contains(r.hunk.as_str()))
            .map(|r| r.hunk.clone())
            .collect()
    }

    fn join(&mut self, later: Self, _existing: usize) {
        if self.title.trim().is_empty() {
            self.title = later.title;
        }
        if self.explanation.trim().is_empty() {
            self.explanation = later.explanation;
        }
        // What was asked again is a few hunks: its diagrams show only those.
        if self.unverified.is_empty() {
            self.unverified = later.unverified;
        }
        self.chapters.extend(later.chapters);
    }
}

impl Answer for ReviewStoryAmendment {
    fn settle(&mut self, existing: usize) {
        let chapters = existing + self.chapters.len();
        for r in &mut self.refs {
            if r.chapter as usize >= chapters {
                r.chapter = NO_CHAPTER;
            }
        }
    }

    fn placed(&self, ids: &HashSet<&str>) -> HashSet<String> {
        self.refs
            .iter()
            .filter(|r| r.chapter != NO_CHAPTER && ids.contains(r.hunk.as_str()))
            .map(|r| r.hunk.clone())
            .collect()
    }

    fn join(&mut self, mut later: Self, existing: usize) {
        later.settle(existing);
        let offset = u32::try_from(self.chapters.len()).unwrap_or(NO_CHAPTER);
        self.refs.extend(later.refs.into_iter().map(|mut r| {
            if r.chapter != NO_CHAPTER && r.chapter as usize >= existing {
                r.chapter = r.chapter.saturating_add(offset);
            }
            r
        }));
        self.chapters.extend(later.chapters);
    }
}

pub fn plan(
    paths: &[&str],
    sizes: &[usize],
    preamble: usize,
    limits: &Limits,
) -> Result<Vec<Vec<usize>>, StoryError> {
    let count = paths.len();
    if count == 0 {
        return Err(invalid("A story needs at least one hunk."));
    }
    if count > limits.most_hunks {
        return Err(invalid(&format!(
            "This change has {count} hunks; a story can be written for at most {}.",
            limits.most_hunks
        )));
    }
    let budget = limits
        .part_bytes
        .min(limits.prompt_bytes)
        .saturating_sub(preamble);
    if sizes.iter().any(|&size| size > budget) {
        return Err(invalid(
            "This change is too large to write a story for, even in parts.",
        ));
    }
    let bytes: usize = sizes.iter().sum();
    if count <= limits.part_hunks && bytes <= budget {
        return Ok(vec![(0..count).collect()]);
    }
    let parts = count
        .div_ceil(limits.part_hunks)
        .max(bytes.div_ceil(budget.max(1)));
    Ok(partition(paths, sizes, count.div_ceil(parts), budget))
}

fn affinity(path: &str) -> (Vec<&str>, &str) {
    match path.rsplit_once('/') {
        Some((dir, file)) => (dir.split('/').collect(), file),
        None => (Vec::new(), path),
    }
}

pub fn partition(
    paths: &[&str],
    sizes: &[usize],
    max_hunks: usize,
    max_bytes: usize,
) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..paths.len()).collect();
    order.sort_by_key(|&i| affinity(paths[i]));
    let mut parts = Vec::new();
    let mut part: Vec<usize> = Vec::new();
    let mut bytes = 0;
    let fits = |hunks: usize, size: usize| hunks <= max_hunks && size <= max_bytes;
    for file in order.chunk_by(|&a, &b| paths[a] == paths[b]) {
        let file_bytes: usize = file.iter().map(|&i| sizes[i]).sum();
        if !part.is_empty()
            && !fits(part.len() + file.len(), bytes + file_bytes)
            && fits(file.len(), file_bytes)
        {
            parts.push(std::mem::take(&mut part));
            bytes = 0;
        }
        for &i in file {
            if !part.is_empty() && !fits(part.len() + 1, bytes + sizes[i]) {
                parts.push(std::mem::take(&mut part));
                bytes = 0;
            }
            part.push(i);
            bytes += sizes[i];
        }
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

impl<A, F, Fut> Asking<'_, A, F>
where
    A: Clone + Send + Sync + 'static,
    F: Fn(Question<A>) -> Fut,
    Fut: Future<Output = Result<Value, StoryRunFailure>>,
{
    pub async fn write(&self) -> Result<ReviewStoryDraft, StoryError> {
        let about = self.brief.about();
        let sections = self.sections();
        let telling = self.brief.subject.telling();
        let most = self.limits.most_hunks;
        let longest = preamble(
            Ask::Part {
                number: most,
                of: most,
                telling,
            },
            &about,
        )
        .len();
        let parts = self.plan(&sections, longest)?;
        let of = parts.len();
        if of == 1 {
            return self
                .read_parts::<ReviewStoryDraft>(
                    &parts,
                    |_| Ask::Story(telling),
                    (&sections, &about, 0),
                )
                .await?
                .pop()
                .ok_or_else(|| invalid("The model wrote no review story. Try again."));
        }
        let read = self
            .read_parts::<ReviewStoryDraft>(
                &parts,
                |number| Ask::Part {
                    number,
                    of,
                    telling,
                },
                (&sections, &about, 0),
            )
            .await?;
        self.compose(telling, &about, read).await
    }

    pub async fn amend(&self, outline: &StoryOutline) -> Result<ReviewStoryAmendment, StoryError> {
        let about = self.brief.about();
        let sections = self.sections();
        let ask = Ask::Amend(outline);
        let parts = self.plan(&sections, preamble(ask, &about).len())?;
        let existing = outline.chapters.len();
        let read = self
            .read_parts::<ReviewStoryAmendment>(&parts, |_| ask, (&sections, &about, existing))
            .await?;
        Ok(merged(existing, read))
    }

    fn hunks(&self) -> &[StoryHunk] {
        self.brief.hunks
    }

    fn sections(&self) -> Vec<String> {
        self.hunks()
            .iter()
            .map(|hunk| self.brief.hunk(hunk))
            .collect()
    }

    fn plan(&self, sections: &[String], preamble: usize) -> Result<Vec<Vec<usize>>, StoryError> {
        let paths: Vec<&str> = self.hunks().iter().map(|h| h.path.as_str()).collect();
        let sizes: Vec<usize> = sections.iter().map(String::len).collect();
        plan(&paths, &sizes, preamble, &self.limits)
    }

    async fn answer<T: DeserializeOwned>(
        &self,
        prompt: String,
        schema: Value,
    ) -> Result<T, StoryRunFailure> {
        if self.stop.is_stopped() {
            return Err(StoryRunFailure::Final(stopped()));
        }
        let value = (self.ask)(Question {
            prompt,
            schema,
            progress: self.progress.run(),
        })
        .await?;
        serde_json::from_value(value).map_err(|error| {
            tracing::warn!(%error, "The model's answer was not a review story");
            StoryRunFailure::Transient(invalid(
                "The model's answer was not a review story. Try again.",
            ))
        })
    }

    async fn read_parts<'o, T: Answer>(
        &self,
        parts: &[Vec<usize>],
        ask: impl Fn(usize) -> Ask<'o>,
        context: (&[String], &str, usize),
    ) -> Result<Vec<T>, StoryError> {
        self.progress.enter(if parts.len() == 1 {
            ReviewStoryPhase::Writing
        } else {
            ReviewStoryPhase::Reading {
                done: 0,
                parts: u32::try_from(parts.len()).unwrap_or(u32::MAX),
            }
        });
        let reads: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let ask = ask(index + 1);
                async move { (index, self.read_part::<T>(part, ask, context).await) }
            })
            .collect();
        let mut reading = stream::iter(reads).buffer_unordered(self.limits.concurrency.max(1));
        let mut read: Vec<Option<T>> = parts.iter().map(|_| None).collect();
        let mut fatal = None;
        let mut first_failure = None;
        while let Some((index, result)) = reading.next().await {
            match result {
                PartOutcome::Read(answer) => {
                    read[index] = Some(answer);
                    self.progress.part_read();
                }
                PartOutcome::Unread(failure) => {
                    tracing::warn!(part = index, error = %failure.message, "A story part was not read");
                    first_failure.get_or_insert(failure);
                    self.progress.part_read();
                }
                PartOutcome::Fatal(error) => {
                    if fatal.is_none() {
                        self.stop.stop();
                        fatal = Some(error);
                    }
                }
            }
        }
        if let Some(error) = fatal {
            return Err(error);
        }
        match first_failure {
            Some(failure) if read.iter().all(Option::is_none) => Err(failure),
            _ => Ok(read.into_iter().flatten().collect()),
        }
    }

    async fn read_part<T: Answer>(
        &self,
        part: &[usize],
        ask: Ask<'_>,
        context: (&[String], &str, usize),
    ) -> PartOutcome<T> {
        let (sections, about, existing) = context;
        let ids: HashSet<&str> = part.iter().map(|&i| self.hunks()[i].id.as_str()).collect();
        let prompt_of = |hunks: &[usize]| {
            let mut prompt = preamble(ask, about);
            for &i in hunks {
                prompt.push_str(&sections[i]);
            }
            prompt
        };
        let (mut first, lacking) = match self.answer::<T>(prompt_of(part), ask.schema()).await {
            Ok(mut answer) => {
                answer.settle(existing);
                let kept = answer.placed(&ids);
                let lacking: Vec<usize> = part
                    .iter()
                    .copied()
                    .filter(|&i| !kept.contains(&self.hunks()[i].id))
                    .collect();
                (Ok(answer), lacking)
            }
            Err(StoryRunFailure::Final(error)) => return PartOutcome::Fatal(error),
            Err(StoryRunFailure::Transient(error)) => (Err(error), part.to_vec()),
        };
        if lacking.is_empty() {
            return first.into();
        }
        match self.answer::<T>(prompt_of(&lacking), ask.schema()).await {
            Ok(mut second) => match &mut first {
                Ok(first) => first.join(second, existing),
                Err(_) => {
                    second.settle(existing);
                    first = Ok(second);
                }
            },
            Err(StoryRunFailure::Final(error)) => return PartOutcome::Fatal(error),
            Err(StoryRunFailure::Transient(error)) => {
                tracing::warn!(error = %error.message, "A story part's hunks stay unplaced");
            }
        }
        first.into()
    }

    async fn compose(
        &self,
        telling: Telling,
        about: &str,
        parts: Vec<ReviewStoryDraft>,
    ) -> Result<ReviewStoryDraft, StoryError> {
        let mut next = 0;
        let ids: Vec<Vec<String>> = parts
            .iter()
            .map(|part| {
                part.chapters
                    .iter()
                    .map(|_| {
                        next += 1;
                        format!("s{next}")
                    })
                    .collect()
            })
            .collect();
        let prompt = compose_prompt(telling, about, &self.compose_parts(&parts, &ids));
        let explanation = parts
            .iter()
            .map(|part| part.explanation.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let unverified: Vec<String> = parts
            .iter()
            .flat_map(|part| part.unverified.clone())
            .collect();
        let sections: Vec<(String, DraftChapter)> = ids
            .into_iter()
            .flatten()
            .zip(parts.into_iter().flat_map(|part| part.chapters))
            .collect();
        let composed = if sections.is_empty() {
            None
        } else if prompt.len() > self.limits.prompt_bytes {
            tracing::warn!(
                bytes = prompt.len(),
                "The story's parts are too long to join; kept in order"
            );
            None
        } else {
            self.progress.enter(ReviewStoryPhase::Composing);
            self.composed(telling, prompt).await?
        };
        Ok(match composed {
            Some(composed) => composed.told(explanation, sections),
            None => ReviewStoryDraft {
                // No part's title names the whole.
                title: String::new(),
                explanation,
                chapters: joined(Vec::new(), sections),
                unverified,
                diagrams: Vec::new(),
            },
        })
    }

    fn compose_parts<'p>(
        &'p self,
        parts: &'p [ReviewStoryDraft],
        ids: &'p [Vec<String>],
    ) -> Vec<ComposePart<'p>> {
        let hunks: HashMap<&str, &StoryHunk> =
            self.hunks().iter().map(|h| (h.id.as_str(), h)).collect();
        parts
            .iter()
            .zip(ids)
            .map(|(part, ids)| ComposePart {
                explanation: &part.explanation,
                unverified: &part.unverified,
                sections: part
                    .chapters
                    .iter()
                    .zip(ids)
                    .map(|(chapter, id)| ComposeSection {
                        id,
                        title: &chapter.title,
                        summary: &chapter.summary,
                        hunks: chapter
                            .refs
                            .iter()
                            .filter_map(|r| hunks.get(r.hunk.as_str()).copied())
                            .collect(),
                    })
                    .collect(),
            })
            .collect()
    }

    async fn composed(
        &self,
        telling: Telling,
        prompt: String,
    ) -> Result<Option<Composed>, StoryError> {
        for _ in 0..2 {
            match self
                .answer::<Composed>(prompt.clone(), compose_schema(telling))
                .await
            {
                Ok(composed) => return Ok(Some(composed)),
                Err(StoryRunFailure::Final(error)) => return Err(error),
                Err(StoryRunFailure::Transient(error)) => {
                    tracing::warn!(error = %error.message, "The story's parts were not joined");
                }
            }
        }
        Ok(None)
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Composed {
    pub title: String,
    pub explanation: String,
    pub chapters: Vec<ComposedChapter>,
    #[serde(default)]
    pub unverified: Vec<String>,
    #[serde(default)]
    pub diagrams: Vec<Diagram<String>>,
}

impl Composed {
    /// The story of `sections` in these chapters. `explanation` stands in
    /// for one the model left out.
    fn told(self, explanation: String, sections: Vec<(String, DraftChapter)>) -> ReviewStoryDraft {
        let (chapters, numbers) = gathered(self.chapters, sections);
        let diagrams = self.diagrams.into_iter();
        ReviewStoryDraft {
            title: self.title,
            explanation: if self.explanation.trim().is_empty() {
                explanation
            } else {
                self.explanation
            },
            chapters,
            unverified: self.unverified,
            diagrams: diagrams.map(|d| d.renumbered(&numbers)).collect(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ComposedChapter {
    pub title: String,
    pub summary: String,
    pub sections: Vec<String>,
}

pub fn joined(
    composed: Vec<ComposedChapter>,
    sections: Vec<(String, DraftChapter)>,
) -> Vec<DraftChapter> {
    gathered(composed, sections).0
}

/// The chapters of `sections`, and the number each composed one has there.
fn gathered(
    composed: Vec<ComposedChapter>,
    sections: Vec<(String, DraftChapter)>,
) -> (Vec<DraftChapter>, Numbers) {
    let mut unused: HashMap<String, DraftChapter> = HashMap::new();
    let order: Vec<String> = sections.iter().map(|(id, _)| id.clone()).collect();
    unused.extend(sections);
    let mut chapters: Vec<DraftChapter> = composed
        .into_iter()
        .map(|chapter| DraftChapter {
            title: chapter.title,
            summary: chapter.summary,
            refs: chapter
                .sections
                .iter()
                .filter_map(|id| unused.remove(id))
                .flat_map(|section| section.refs)
                .collect(),
        })
        .collect();
    let numbers = Numbers::of_kept(chapters.iter().map(|chapter| !chapter.refs.is_empty()));
    chapters.retain(|chapter| !chapter.refs.is_empty());
    chapters.extend(order.iter().filter_map(|id| unused.remove(id)));

    (chapters, numbers)
}

pub fn merged(
    existing: usize,
    parts: impl IntoIterator<Item = ReviewStoryAmendment>,
) -> ReviewStoryAmendment {
    let mut all = ReviewStoryAmendment {
        chapters: Vec::new(),
        refs: Vec::new(),
    };
    for part in parts {
        all.join(part, existing);
    }
    let mut chapters: Vec<NewChapter> = Vec::new();
    let mut by_title: HashMap<String, u32> = HashMap::new();
    let renumbered: Vec<u32> = all
        .chapters
        .into_iter()
        .map(|chapter| {
            let key = chapter.title.trim().to_lowercase();
            *by_title.entry(key).or_insert_with(|| {
                chapters.push(chapter);
                u32::try_from(existing + chapters.len() - 1).unwrap_or(u32::MAX)
            })
        })
        .collect();
    for r in &mut all.refs {
        if let Some(index) = (r.chapter as usize)
            .checked_sub(existing)
            .and_then(|new| renumbered.get(new))
        {
            r.chapter = *index;
        }
    }
    ReviewStoryAmendment {
        chapters,
        refs: all.refs,
    }
}
