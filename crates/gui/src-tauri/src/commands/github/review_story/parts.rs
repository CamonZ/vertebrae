use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use futures::stream::{self, StreamExt};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use super::prompt::{
    compose_prompt, compose_schema, preamble, Ask, Brief, ComposePart, ComposeSection,
};
use super::{
    invalid, DraftChapter, NewChapter, ReviewStoryAmendment, ReviewStoryDraft, StoryHunk,
    StoryOutline,
};
use crate::commands::CommandError;
use crate::local_chat::{
    LocalChatSessionError, RunActivity, RunProgress, RunProgressSink, RunStop,
};

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub(super) prompt_bytes: usize,
    pub(super) part_hunks: usize,
    pub(super) part_bytes: usize,
    pub(super) most_hunks: usize,
    pub(super) concurrency: usize,
}

pub(super) const LIMITS: Limits = Limits {
    prompt_bytes: 600_000,
    part_hunks: 40,
    part_bytes: 120_000,
    most_hunks: 6_000,
    concurrency: 6,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReviewStoryPhase {
    Writing,
    Reading { done: u32, parts: u32 },
    Composing,
}

#[derive(Clone)]
pub(super) struct Progress {
    report: Arc<dyn Fn(ReviewStoryPhase, RunProgress) + Send + Sync>,
    tally: Arc<Mutex<Tally>>,
}

struct Tally {
    phase: ReviewStoryPhase,
    tools: Vec<u32>,
    activity: RunActivity,
}

impl Progress {
    pub(super) fn new(
        report: impl Fn(ReviewStoryPhase, RunProgress) + Send + Sync + 'static,
    ) -> Self {
        Self {
            report: Arc::new(report),
            tally: Arc::new(Mutex::new(Tally {
                phase: ReviewStoryPhase::Writing,
                tools: Vec::new(),
                activity: RunActivity::Starting,
            })),
        }
    }

    fn update(&self, change: impl FnOnce(&mut Tally)) {
        let (phase, progress) = {
            let mut tally = self.tally.lock().unwrap_or_else(|p| p.into_inner());
            change(&mut tally);
            (
                tally.phase,
                RunProgress {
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

    fn run(&self) -> RunProgressSink {
        let slot = {
            let mut tally = self.tally.lock().unwrap_or_else(|p| p.into_inner());
            tally.tools.push(0);
            tally.tools.len() - 1
        };
        let this = self.clone();
        RunProgressSink::new(move |progress| {
            this.update(|tally| {
                tally.tools[slot] = progress.tools;
                tally.activity = progress.activity;
            });
        })
    }
}

pub(super) struct Question {
    pub(super) prompt: String,
    pub(super) schema: Value,
    pub(super) progress: RunProgressSink,
}

pub(super) struct Asking<'a, F> {
    pub(super) brief: Brief<'a>,
    pub(super) limits: Limits,
    pub(super) ask: F,
    pub(super) stop: &'a RunStop,
    pub(super) progress: Progress,
}

enum Failure {
    Transient(CommandError),
    Final(CommandError),
}

impl From<LocalChatSessionError> for Failure {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    fn from(error: LocalChatSessionError) -> Self {
        let message = CommandError {
            message: error.to_string(),
        };
        match error {
            LocalChatSessionError::RunFailed(_) => Self::Transient(message),
            _ => Self::Final(message),
        }
    }
}

fn stopped() -> CommandError {
    CommandError {
        message: LocalChatSessionError::RunStopped {}.to_string(),
    }
}

const NO_CHAPTER: u32 = u32::MAX;

enum PartOutcome<A> {
    Read(A),
    Unread(CommandError),
    Fatal(CommandError),
}

impl<A> From<Result<A, CommandError>> for PartOutcome<A> {
    fn from(read: Result<A, CommandError>) -> Self {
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
        if self.explanation.trim().is_empty() {
            self.explanation = later.explanation;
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

pub(super) fn plan(
    paths: &[&str],
    sizes: &[usize],
    preamble: usize,
    limits: &Limits,
) -> Result<Vec<Vec<usize>>, CommandError> {
    let count = paths.len();
    if count == 0 {
        return Err(invalid("A story needs at least one hunk."));
    }
    if count > limits.most_hunks {
        return Err(invalid(&format!(
            "This PR has {count} hunks; a story can be written for at most {}.",
            limits.most_hunks
        )));
    }
    let budget = limits
        .part_bytes
        .min(limits.prompt_bytes)
        .saturating_sub(preamble);
    if sizes.iter().any(|&size| size > budget) {
        return Err(invalid(
            "This PR is too large to write a story for, even in parts.",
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

pub(super) fn partition(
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

impl<F, Fut> Asking<'_, F>
where
    F: Fn(Question) -> Fut,
    Fut: Future<Output = Result<Value, LocalChatSessionError>>,
{
    pub(super) async fn write(&self) -> Result<ReviewStoryDraft, CommandError> {
        let about = self.brief.about();
        let sections = self.sections();
        let most = self.limits.most_hunks;
        let longest = preamble(
            Ask::Part {
                number: most,
                of: most,
            },
            &about,
        )
        .len();
        let parts = self.plan(&sections, longest)?;
        let of = parts.len();
        if of == 1 {
            return self
                .read_parts::<ReviewStoryDraft>(&parts, &sections, |_| Ask::Story, &about, 0)
                .await?
                .pop()
                .ok_or_else(|| invalid("The model wrote no review story. Try again."));
        }
        let read = self
            .read_parts::<ReviewStoryDraft>(
                &parts,
                &sections,
                |number| Ask::Part { number, of },
                &about,
                0,
            )
            .await?;
        self.compose(&about, read).await
    }

    pub(super) async fn amend(
        &self,
        outline: &StoryOutline,
    ) -> Result<ReviewStoryAmendment, CommandError> {
        let about = self.brief.about();
        let sections = self.sections();
        let ask = Ask::Amend(outline);
        let parts = self.plan(&sections, preamble(ask, &about).len())?;
        let existing = outline.chapters.len();
        let read = self
            .read_parts::<ReviewStoryAmendment>(&parts, &sections, |_| ask, &about, existing)
            .await?;
        Ok(merged(existing, read))
    }

    fn hunks(&self) -> &[StoryHunk] {
        &self.brief.request.hunks
    }

    fn sections(&self) -> Vec<String> {
        self.hunks()
            .iter()
            .map(|hunk| self.brief.hunk(hunk))
            .collect()
    }

    fn plan(&self, sections: &[String], preamble: usize) -> Result<Vec<Vec<usize>>, CommandError> {
        let paths: Vec<&str> = self.hunks().iter().map(|h| h.path.as_str()).collect();
        let sizes: Vec<usize> = sections.iter().map(String::len).collect();
        plan(&paths, &sizes, preamble, &self.limits)
    }

    async fn answer<T: DeserializeOwned>(
        &self,
        prompt: String,
        schema: Value,
    ) -> Result<T, Failure> {
        if self.stop.is_stopped() {
            return Err(Failure::Final(stopped()));
        }
        let value = (self.ask)(Question {
            prompt,
            schema,
            progress: self.progress.run(),
        })
        .await?;
        serde_json::from_value(value).map_err(|error| {
            tracing::warn!(%error, "The model's answer was not a review story");
            Failure::Transient(invalid(
                "The model's answer was not a review story. Try again.",
            ))
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn read_parts<'o, A: Answer>(
        &self,
        parts: &[Vec<usize>],
        sections: &[String],
        ask: impl Fn(usize) -> Ask<'o>,
        about: &str,
        existing: usize,
    ) -> Result<Vec<A>, CommandError> {
        self.progress.enter(if parts.len() == 1 {
            ReviewStoryPhase::Writing
        } else {
            ReviewStoryPhase::Reading {
                done: 0,
                parts: u32::try_from(parts.len()).unwrap_or(u32::MAX),
            }
        });
        // Made before they are streamed: a stream of a closure's futures
        // is not known to be `Send` across the command's await.
        let reads: Vec<_> = parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let ask = ask(index + 1);
                async move {
                    let read = self
                        .read_part::<A>(part, sections, ask, about, existing)
                        .await;
                    (index, read)
                }
            })
            .collect();
        let mut reading = stream::iter(reads).buffer_unordered(self.limits.concurrency.max(1));
        let mut read: Vec<Option<A>> = parts.iter().map(|_| None).collect();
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

    #[expect(
        clippy::too_many_arguments,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    async fn read_part<A: Answer>(
        &self,
        part: &[usize],
        sections: &[String],
        ask: Ask<'_>,
        about: &str,
        existing: usize,
    ) -> PartOutcome<A> {
        let ids: HashSet<&str> = part.iter().map(|&i| self.hunks()[i].id.as_str()).collect();
        let prompt_of = |hunks: &[usize]| {
            let mut prompt = preamble(ask, about);
            for &i in hunks {
                prompt.push_str(&sections[i]);
            }
            prompt
        };
        let (mut first, lacking) = match self.answer::<A>(prompt_of(part), ask.schema()).await {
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
            Err(Failure::Final(error)) => return PartOutcome::Fatal(error),
            Err(Failure::Transient(error)) => (Err(error), part.to_vec()),
        };
        if lacking.is_empty() {
            return first.into();
        }
        match self.answer::<A>(prompt_of(&lacking), ask.schema()).await {
            Ok(mut second) => match &mut first {
                Ok(first) => first.join(second, existing),
                Err(_) => {
                    second.settle(existing);
                    first = Ok(second);
                }
            },
            Err(Failure::Final(error)) => return PartOutcome::Fatal(error),
            Err(Failure::Transient(error)) => {
                tracing::warn!(error = %error.message, "A story part's hunks stay unplaced");
            }
        }
        first.into()
    }

    async fn compose(
        &self,
        about: &str,
        parts: Vec<ReviewStoryDraft>,
    ) -> Result<ReviewStoryDraft, CommandError> {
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
        let prompt = compose_prompt(about, &self.compose_parts(&parts, &ids));
        let explanation = parts
            .iter()
            .map(|part| part.explanation.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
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
            self.composed(prompt).await?
        };
        Ok(match composed {
            Some(composed) => ReviewStoryDraft {
                explanation: if composed.explanation.trim().is_empty() {
                    explanation
                } else {
                    composed.explanation
                },
                chapters: joined(composed.chapters, sections),
            },
            None => ReviewStoryDraft {
                explanation,
                chapters: joined(Vec::new(), sections),
            },
        })
    }

    fn compose_parts<'p>(
        &'p self,
        parts: &'p [ReviewStoryDraft],
        ids: &'p [Vec<String>],
    ) -> Vec<ComposePart<'p>> {
        let paths: HashMap<&str, &str> = self
            .hunks()
            .iter()
            .map(|h| (h.id.as_str(), h.path.as_str()))
            .collect();
        parts
            .iter()
            .zip(ids)
            .map(|(part, ids)| ComposePart {
                explanation: &part.explanation,
                sections: part
                    .chapters
                    .iter()
                    .zip(ids)
                    .map(|(chapter, id)| {
                        let mut files: Vec<&str> = Vec::new();
                        for path in chapter
                            .refs
                            .iter()
                            .filter_map(|r| paths.get(r.hunk.as_str()))
                        {
                            if !files.contains(path) {
                                files.push(path);
                            }
                        }
                        ComposeSection {
                            id,
                            title: &chapter.title,
                            summary: &chapter.summary,
                            hunks: chapter.refs.len(),
                            files,
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    async fn composed(&self, prompt: String) -> Result<Option<Composed>, CommandError> {
        for _ in 0..2 {
            match self
                .answer::<Composed>(prompt.clone(), compose_schema())
                .await
            {
                Ok(composed) => return Ok(Some(composed)),
                Err(Failure::Final(error)) => return Err(error),
                Err(Failure::Transient(error)) => {
                    tracing::warn!(error = %error.message, "The story's parts were not joined");
                }
            }
        }
        Ok(None)
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(super) struct Composed {
    pub(super) explanation: String,
    pub(super) chapters: Vec<ComposedChapter>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(super) struct ComposedChapter {
    pub(super) title: String,
    pub(super) summary: String,
    pub(super) sections: Vec<String>,
}

pub(super) fn joined(
    composed: Vec<ComposedChapter>,
    sections: Vec<(String, DraftChapter)>,
) -> Vec<DraftChapter> {
    let mut unused: HashMap<String, DraftChapter> = HashMap::new();
    let order: Vec<String> = sections.iter().map(|(id, _)| id.clone()).collect();
    unused.extend(sections);
    let mut chapters: Vec<DraftChapter> = composed
        .into_iter()
        .filter_map(|chapter| {
            let refs: Vec<_> = chapter
                .sections
                .iter()
                .filter_map(|id| unused.remove(id))
                .flat_map(|section| section.refs)
                .collect();
            (!refs.is_empty()).then_some(DraftChapter {
                title: chapter.title,
                summary: chapter.summary,
                refs,
            })
        })
        .collect();
    chapters.extend(order.iter().filter_map(|id| unused.remove(id)));
    chapters
}

pub(super) fn merged(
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
