//! The code-scoring model runtime: llama.cpp and the heads. Only the
//! `vtb-scorer` process (`src/main.rs`) runs it, so one loaded model serves
//! every caller through the scorer's queue (see `vertebrae-scorer`).

mod backbone;

use std::path::{Path, PathBuf};
use vertebrae_code_scoring::{Gates, Job, Outcome, Scores};

/// Scores each job of `jobs` in order, reporting its outcome to `done`
/// before taking the next. The model loads from `directory()` when a job
/// arrives and stays loaded while the directory stays the same; a job with
/// no directory, or whose model does not load, is unavailable with the
/// reason.
pub fn serve(
    jobs: impl IntoIterator<Item = Job>,
    directory: impl Fn() -> Option<PathBuf>,
    mut done: impl FnMut(Outcome),
) {
    let mut jobs = jobs.into_iter();
    let mut next = jobs.next();

    while let Some(job) = next.take() {
        let Some(dir) = directory() else {
            done(Outcome::Unavailable(
                "no code-scoring model is installed".into(),
            ));
            next = jobs.next();
            continue;
        };

        next = serve_from(&dir, job, &mut jobs, &directory, &mut done);
    }
}

/// Scores `first` and the jobs after it with the model in `dir`, until the
/// jobs end or `directory()` names another; returns the job that found it
/// changed.
fn serve_from(
    dir: &Path,
    first: Job,
    jobs: &mut impl Iterator<Item = Job>,
    directory: &impl Fn() -> Option<PathBuf>,
    done: &mut impl FnMut(Outcome),
) -> Option<Job> {
    let model = match backbone::Model::load(dir) {
        Ok(model) => model,
        Err(error) => {
            done(outcome(dir, Err(error)));
            return jobs.next();
        }
    };
    let mut context = match model.new_context() {
        Ok(context) => context,
        Err(error) => {
            done(outcome(dir, Err(error)));
            return jobs.next();
        }
    };

    let mut gates = Gates::default();
    let mut job = first;
    loop {
        done(outcome(dir, model.score(&mut context, &job, &mut gates)));

        job = jobs.next()?;
        if directory().as_deref() != Some(dir) {
            return Some(job);
        }
    }
}

fn outcome(dir: &Path, result: anyhow::Result<Scores>) -> Outcome {
    match result {
        Ok(scores) => Outcome::Scored(scores),
        Err(error) => {
            tracing::warn!(directory = ?dir, %error, "code scoring unavailable");
            Outcome::Unavailable(format!("{error:#}"))
        }
    }
}

#[cfg(test)]
mod tests;
