//! Which jobs of a workflow run each job needed. GitHub gives a run's jobs
//! only by name, so a name is matched to the job of the workflow file that
//! made it. A name that fits none, or more than one, is reported: a chain
//! built on a guess would look like a fact.

use super::RunLookup;
use crate::github::GithubFailure;
use serde::{de::IgnoredAny, Deserialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use vertebrae_github::{ActionsJob, ActionsRun, ReferencedWorkflow, RepoRef};

/// Between the names of a calling job and the job it called.
const CALL: &str = " / ";
/// GitHub nests workflow calls no deeper than this.
const MAX_DEPTH: usize = 10;

/// Why the needs of a run's jobs are not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unknown {
    Unreadable {
        path: String,
        failure: GithubFailure,
    },
    Unmatched {
        reason: String,
    },
}

fn unmatched(reason: impl Into<String>) -> Unknown {
    Unknown::Unmatched {
        reason: reason.into(),
    }
}

/// One `needs` entry: its name in the workflow file and the run's jobs it
/// stands for, more than one for a matrix or a called workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Need {
    pub key: String,
    pub jobs: Vec<usize>,
}

#[derive(Deserialize)]
struct WorkflowYaml {
    jobs: BTreeMap<String, JobYaml>,
}

#[derive(Deserialize)]
struct JobYaml {
    name: Option<String>,
    needs: Option<NeedsYaml>,
    uses: Option<String>,
    strategy: Option<StrategyYaml>,
}

#[derive(Deserialize)]
struct StrategyYaml {
    matrix: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NeedsYaml {
    One(String),
    Many(Vec<String>),
}

/// A workflow file at a commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileAt {
    repo: RepoRef,
    path: String,
    sha: String,
}

struct JobDef {
    name: NamePattern,
    matrix: bool,
    needs: Vec<String>,
    calls: Option<FileAt>,
}

type Jobs = BTreeMap<String, JobDef>;

/// A job's `name`, with a gap for each expression.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NamePattern {
    literals: Vec<String>,
    /// GitHub adds a matrix's values, as in `test (linux, 20)`, to a name
    /// that does not mention the matrix itself.
    adds_values: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fit {
    Exact,
    /// Through an expression's or a matrix's value.
    Filled,
}

impl NamePattern {
    fn new(template: &str, matrix: bool) -> Self {
        let mut literals = Vec::new();
        let mut names_matrix = false;
        let mut rest = template;
        while let Some((before, (expression, after))) = rest
            .split_once("${{")
            .and_then(|(before, tail)| Some((before, tail.split_once("}}")?)))
        {
            literals.push(before.to_owned());
            names_matrix |= expression.contains("matrix");
            rest = after;
        }
        literals.push(rest.to_owned());
        Self {
            literals,
            adds_values: matrix && !names_matrix,
        }
    }

    fn fills(&self, text: &str) -> Option<Fit> {
        let [first, middle @ .., last] = self.literals.as_slice() else {
            return (self.literals.first()? == text).then_some(Fit::Exact);
        };
        let mut rest = text
            .strip_prefix(first.as_str())?
            .strip_suffix(last.as_str())?;
        for literal in middle {
            rest = rest.split_once(literal.as_str())?.1;
        }
        Some(Fit::Filled)
    }

    fn fit(&self, text: &str) -> Option<Fit> {
        self.fills(text).or_else(|| {
            let values = text.strip_suffix(')').filter(|_| self.adds_values)?;
            values
                .match_indices(" (")
                .any(|(at, _)| self.fills(&text[..at]).is_some())
                .then_some(Fit::Filled)
        })
    }
}

/// One level of a job's place: a job of a workflow file, and the name this
/// instance of it has in the run.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Step {
    key: String,
    instance: String,
}

/// From the run's own workflow file down through the workflows it called.
type Place = Vec<Step>;

struct Reading {
    place: Place,
    exact: bool,
    /// Made once, not once per value of a matrix.
    single: bool,
}

/// The workflow files a run was made from.
pub(super) struct Workflows {
    main: FileAt,
    files: HashMap<FileAt, Jobs>,
}

/// The commit whose workflow file the run used. A pull request's run is made
/// from the merge of its head into its base, which GitHub names only through
/// the workflows called from the same commit; otherwise it gives the head.
fn commit_of<'a>(run: &'a ActionsRun, repo: &RepoRef) -> Result<&'a str, Unknown> {
    if run.event == "pull_request_target" {
        return Err(unmatched(
            "the run used its base branch's workflow file, and GitHub does not say at which commit",
        ));
    }
    let own = format!("{}/", repo.full_name()).to_ascii_lowercase();
    let merge = run.referenced_workflows.iter().find(|called| {
        called.path.to_ascii_lowercase().starts_with(&own)
            && called
                .git_ref
                .as_deref()
                .is_some_and(|name| name.starts_with("refs/pull/"))
    });
    Ok(merge.map_or(&run.head_sha, |called| &called.sha))
}

/// The file `uses` names, among those the run says it called.
fn called_file(
    uses: &str,
    from: &FileAt,
    referenced: &[ReferencedWorkflow],
) -> Result<FileAt, Unknown> {
    let not_listed = || unmatched(format!("GitHub does not list the called workflow {uses}"));
    let called = match uses.strip_prefix("./") {
        Some(local) => {
            let wanted = format!("{}/{local}", from.repo.full_name());
            let mut same = referenced.iter().filter(|called| {
                let path = called.path.split('@').next().unwrap_or_default();
                path.eq_ignore_ascii_case(&wanted)
            });
            same.clone()
                .find(|called| called.sha == from.sha)
                .or_else(|| same.next().filter(|_| same.next().is_none()))
        }
        None => referenced
            .iter()
            .find(|called| called.path.eq_ignore_ascii_case(uses)),
    }
    .ok_or_else(not_listed)?;

    let path = called.path.split('@').next().unwrap_or_default();
    let mut parts = path.splitn(3, '/');
    let (Some(owner), Some(name), Some(file)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(not_listed());
    };
    Ok(FileAt {
        repo: RepoRef::new(from.repo.host.clone(), owner, name),
        path: file.to_owned(),
        sha: called.sha.clone(),
    })
}

fn parse(text: &str, at: &FileAt, referenced: &[ReferencedWorkflow]) -> Result<Jobs, Unknown> {
    let workflow: WorkflowYaml = serde_saphyr::from_str(text)
        .map_err(|_| unmatched(format!("{} is not a workflow file", at.path)))?;
    workflow
        .jobs
        .into_iter()
        .map(|(key, job)| {
            let matrix = job
                .strategy
                .is_some_and(|strategy| strategy.matrix.is_some());
            let template = job.name.filter(|name| !name.is_empty());
            let def = JobDef {
                name: NamePattern::new(template.as_deref().unwrap_or(&key), matrix),
                matrix,
                needs: match job.needs {
                    None => Vec::new(),
                    Some(NeedsYaml::One(need)) => vec![need],
                    Some(NeedsYaml::Many(needs)) => needs,
                },
                calls: job
                    .uses
                    .map(|uses| called_file(&uses, at, referenced))
                    .transpose()?,
            };
            Ok((key, def))
        })
        .collect()
}

impl Workflows {
    pub(super) async fn read<L: RunLookup>(
        repo: &RepoRef,
        run: &ActionsRun,
        lookup: &L,
    ) -> Result<Self, Unknown> {
        let main = FileAt {
            repo: repo.clone(),
            path: run.path.clone(),
            sha: commit_of(run, repo)?.to_owned(),
        };
        let mut files = HashMap::new();
        let mut wanted = HashSet::from([main.clone()]);
        // Every file but the first is one of the run's referenced workflows,
        // so this ends.
        while !wanted.is_empty() {
            let reads = wanted.into_iter().map(|at| async {
                let text = lookup.workflow_file(&at.repo, &at.path, &at.sha).await;
                (at, text)
            });
            for (at, text) in futures::future::join_all(reads).await {
                let text = text.map_err(|err| Unknown::Unreadable {
                    path: at.path.clone(),
                    failure: err.into(),
                })?;
                let jobs = parse(&text, &at, &run.referenced_workflows)?;
                files.insert(at, jobs);
            }
            wanted = files
                .values()
                .flat_map(BTreeMap::values)
                .filter_map(|job| job.calls.clone())
                .filter(|called| !files.contains_key(called))
                .collect();
        }
        Ok(Self { main, files })
    }

    fn jobs(&self, at: &FileAt) -> impl Iterator<Item = (&String, &JobDef)> {
        self.files.get(at).into_iter().flatten()
    }

    /// Every way to read `name` as a job of the file `at`. `unexpanded` is a
    /// job that never ran: a call is then listed by its own name alone.
    fn readings(&self, at: &FileAt, name: &str, unexpanded: bool, depth: usize) -> Vec<Reading> {
        let mut readings = Vec::new();
        for (key, job) in self.jobs(at) {
            let step = |instance: &str| Step {
                key: key.clone(),
                instance: instance.to_owned(),
            };
            if job.calls.is_none() || unexpanded {
                if let Some(fit) = job.name.fit(name) {
                    readings.push(Reading {
                        place: vec![step(name)],
                        exact: fit == Fit::Exact,
                        single: !job.matrix,
                    });
                }
            }
            let Some(called) = job.calls.as_ref().filter(|_| depth < MAX_DEPTH) else {
                continue;
            };
            for (cut, _) in name.match_indices(CALL).take(MAX_DEPTH) {
                let Some(fit) = job.name.fit(&name[..cut]) else {
                    continue;
                };
                let inner = &name[cut + CALL.len()..];
                for mut reading in self.readings(called, inner, unexpanded, depth + 1) {
                    reading.place.insert(0, step(&name[..cut]));
                    reading.exact &= fit == Fit::Exact;
                    reading.single &= !job.matrix;
                    readings.push(reading);
                }
            }
        }
        readings
    }

    /// The only reading of a job's name, or the only one without a filled gap.
    fn reading(&self, job: &ActionsJob) -> Result<Reading, Unknown> {
        let unexpanded = job.completed_at.is_some() && job.started_at.is_none();
        let mut readings = self.readings(&self.main, &job.name, unexpanded, 0);
        if readings.len() > 1 && readings.iter().filter(|reading| reading.exact).count() == 1 {
            readings.retain(|reading| reading.exact);
        }
        match (readings.pop(), readings.is_empty()) {
            (Some(reading), true) => Ok(reading),
            (None, _) => Err(unmatched(format!(
                "no job in the workflow file has the name “{}”",
                job.name
            ))),
            (Some(_), false) => Err(unmatched(format!(
                "more than one job in the workflow file could be “{}”",
                job.name
            ))),
        }
    }

    /// The `needs` of a place: its own, else those of the job that called its
    /// workflow, with the level they are written at.
    fn needs_at(&self, place: &Place) -> (usize, &[String]) {
        let mut at = Some(&self.main);
        let mut nearest: (usize, &[String]) = (0, &[]);
        for (level, step) in place.iter().enumerate() {
            let job = at
                .and_then(|at| self.files.get(at))
                .and_then(|jobs| jobs.get(&step.key));
            if let Some(job) = job.filter(|job| !job.needs.is_empty()) {
                nearest = (level, &job.needs);
            }
            at = job.and_then(|job| job.calls.as_ref());
        }
        nearest
    }

    /// What each job needed, by its index in `jobs`.
    pub(super) fn needs(&self, jobs: &[ActionsJob]) -> Result<Vec<Vec<Need>>, Unknown> {
        let mut places = Vec::with_capacity(jobs.len());
        let mut singles = HashSet::new();
        for job in jobs {
            let reading = self.reading(job)?;
            if reading.single && !singles.insert(reading.place.clone()) {
                return Err(unmatched(format!(
                    "the run has more than one job named “{}”",
                    job.name
                )));
            }
            places.push(reading.place);
        }

        places
            .iter()
            .zip(jobs)
            .map(|(place, job)| {
                let (level, needs) = self.needs_at(place);
                needs
                    .iter()
                    .map(|key| {
                        let needed: Vec<usize> = places
                            .iter()
                            .enumerate()
                            .filter(|(_, other)| {
                                other.get(level).is_some_and(|step| step.key == *key)
                                    && other[..level] == place[..level]
                            })
                            .map(|(index, _)| index)
                            .collect();
                        if needed.is_empty() {
                            return Err(unmatched(format!(
                                "GitHub lists no job for {key}, which “{}” needs",
                                job.name
                            )));
                        }
                        Ok(Need {
                            key: key.clone(),
                            jobs: needed,
                        })
                    })
                    .collect()
            })
            .collect()
    }
}
